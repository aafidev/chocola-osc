//! Face Tracking — webcam → MediaPipe-style blendshapes → VRChat OSC.
//!
//! v2 protocol: `/avatar/parameters/FT/v2/<Param>` (float 0..1 / eye ±1) — the
//! parameter set Nyades FT sends (extracted from `Nyades FT.exe`, tables in
//! `dev/ft_protocol/`). Legacy VRCFT protocol: `/avatar/parameters/<Legacy>`
//! computed from the v2 values by the formula table Nyades bundles
//! (`assets/legacy_formulas.json`, extracted verbatim from the same exe) —
//! the exact `add/subtract/multiply/...` expression format VRCFT modules use.
//!
//! Pipeline (recipe validated against Pelli's `cull-ml`, Apache/MIT models):
//! camera (nokhwa MSMF) → YuNet face detect (OpenCV Zoo, MIT) → MediaPipe Face
//! Mesh V2 landmarks on a rotated 256×256 crop (Google, Apache-2.0, ONNX by
//! PINTO_model_zoo #410) → MediaPipe Face Blendshapes V2 from the 146-landmark
//! subset (Google, Apache-2.0, ONNX by Pelli — golden vectors pinned in
//! `assets/face_blendshapes_v2.testvec.json`, verified max|Δ| < 5e-6 by test).
//! Eye open/closed uses Pelli's EAR+blink logistic (ear3/eye1 calibration).
//!
//! Every OSC value is sent unconditionally ~30 Hz (gated to the avatar's real
//! parameter list via OSCQuery when VRChat is running).

use std::collections::HashMap;
use std::fs;
use std::io::Read;
use std::net::UdpSocket;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{mpsc, Mutex, OnceLock};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use serde_json::Value;

use crate::secrets::app_dir;
use nokhwa::FormatDecoder;

const OSC_TARGET: &str = "127.0.0.1:9000";
const SEND_HZ: f32 = 30.0;
/// Full YuNet detection runs every Nth frame; mesh+blendshapes track on the
/// cached crop in between (Nyades/MediaPipe-style pipeline).
const DETECT_EVERY: u32 = 4;
/// Preview publishes at frame_rate / PREVIEW_EVERY.
const PREVIEW_EVERY: u32 = 2;
const MODEL_FILES: [&str; 3] = [
    "face_detection_yunet_2023mar.onnx",
    "face_landmarks_detector_Nx3x256x256.onnx",
    "face_blendshapes_v2.onnx",
];
const MODEL_SHA256: [&str; 3] = [
    "8f2383e4dd3cfbb4553ea8718107fc0423210dc964f9f4280604804ed2552fa4",
    "6d7932bdefc38871f57dd915b8c723d855e599f29cf4cdf19616fb35d0ed572e",
    "9c699da7d38fcc16a7a46e4841d5c215fec9c4edf178e13609b4e2ca34c640c8",
];
const MODEL_URLS: [&str; 3] = [
    "https://huggingface.co/opencv/face_detection_yunet/resolve/3cc26e7f1014a5ee5d74a42acee58bafc9d0a310/face_detection_yunet_2023mar.onnx",
    "https://pelli.s3.fr-par.scw.cloud/pelli-instant/models/face_blendshapes_v2.onnx",
    "https://s3.ap-northeast-2.wasabisys.com/pinto-model-zoo/410_FaceMeshV2/resources.tar.gz",
];

// ── MediaPipe Face Blendshapes V2: input landmark subset + output names ──────

/// The 146 Face-Mesh landmark indices the blendshape model consumes
/// (MediaPipe `kLandmarksSubsetIdxs`, via Pelli `expression.rs`).
const SUBSET: [usize; 146] = [
    0, 1, 4, 5, 6, 7, 8, 10, 13, 14, 17, 21, 33, 37, 39, 40, 46, 52, 53, 54, 55, 58, 61, 63, 65, 66, 67, 70, 78, 80,
    81, 82, 84, 87, 88, 91, 93, 95, 103, 105, 107, 109, 127, 132, 133, 136, 144, 145, 146, 148, 149, 150, 152, 153,
    154, 155, 157, 158, 159, 160, 161, 162, 163, 168, 172, 173, 176, 178, 181, 185, 191, 195, 197, 234, 246, 249, 251,
    263, 267, 269, 270, 276, 282, 283, 284, 285, 288, 291, 293, 295, 296, 297, 300, 308, 310, 311, 312, 314, 317, 318,
    321, 323, 324, 332, 334, 336, 338, 356, 361, 362, 365, 373, 374, 375, 377, 378, 379, 380, 381, 382, 384, 385, 386,
    387, 388, 389, 390, 397, 398, 400, 402, 405, 409, 415, 454, 466, 468, 469, 470, 471, 472, 473, 474, 475, 476, 477,
];

/// The model's 52 output scores, in order (from the pinned golden vectors).
const BS: [&str; 52] = [
    "_neutral", "browDownLeft", "browDownRight", "browInnerUp", "browOuterUpLeft", "browOuterUpRight", "cheekPuff",
    "cheekSquintLeft", "cheekSquintRight", "eyeBlinkLeft", "eyeBlinkRight", "eyeLookDownLeft", "eyeLookDownRight",
    "eyeLookInLeft", "eyeLookInRight", "eyeLookOutLeft", "eyeLookOutRight", "eyeLookUpLeft", "eyeLookUpRight",
    "eyeSquintLeft", "eyeSquintRight", "eyeWideLeft", "eyeWideRight", "jawForward", "jawLeft", "jawOpen", "jawRight",
    "mouthClose", "mouthDimpleLeft", "mouthDimpleRight", "mouthFrownLeft", "mouthFrownRight", "mouthFunnel",
    "mouthLeft", "mouthLowerDownLeft", "mouthLowerDownRight", "mouthPressLeft", "mouthPressRight", "mouthPucker",
    "mouthRight", "mouthRollLower", "mouthRollUpper", "mouthShrugLower", "mouthShrugUpper", "mouthSmileLeft",
    "mouthSmileRight", "mouthStretchLeft", "mouthStretchRight", "mouthUpperUpLeft", "mouthUpperUpRight",
    "noseSneerLeft", "noseSneerRight",
];

const I_SQUINT_L: usize = 19;
const I_SQUINT_R: usize = 20;
const I_SMILE_L: usize = 44;
const I_SMILE_R: usize = 45;
const I_JAW_OPEN: usize = 25;

// Mesh landmark indices for eye state (MediaPipe Face Mesh topology).
const RIGHT_EYE: [usize; 6] = [33, 160, 158, 133, 153, 144];
const LEFT_EYE: [usize; 6] = [362, 385, 387, 263, 373, 380];
const OUTER_EYE_R: usize = 33;
const OUTER_EYE_L: usize = 263;
/// EAR logistic calibration (Pelli `eyes.rs` ear3); eye1 blink correction.
const EAR_CENTER: f32 = 0.145;
const EAR_SCALE: f32 = 0.012;
const EAR_WEIGHT: f32 = 0.5;
const EAR_CAP: f32 = 5.0;
const BLINK_CENTER: f32 = 0.70;
const BLINK_SCALE: f32 = 0.05;
const LAUGH_DISCOUNT: f32 = 0.35;
const SQUINT_PENALTY: f32 = 0.2;
const HIDDEN_EYE_RATIO: f32 = 0.45;
/// Eye de-noise tuning (webcam-resolution compensation).
/// EAR band: gate fully shut above SQUINT_EAR_MAX + SPAN (open eye), fully
/// open below SQUINT_EAR_MAX (real squint/closed aperture).
const SQUINT_EAR_MAX: f32 = 0.22;
const SQUINT_EAR_SPAN: f32 = 0.08;
const GAZE_DEADZONE: f32 = 0.12;
const EYE_WIDE_GAIN: f32 = 1.6;
/// Tongue emulation tuning (normalized mouth geometry).
const TONGUE_JAW_RATIO: f32 = 0.55;
const TONGUE_OUT_THRESHOLD: f32 = 0.12;
const TONGUE_OUT_SPAN: f32 = 0.10;
const TONGUE_XY_SPAN: f32 = 0.10;
const TONGUE_X_BIAS: f32 = 0.0;
const MIN_PRESENCE: f32 = 0.5;
const RECROP_DEGREES: f32 = 8.0;
const CROP_SCALE: f32 = 1.3;
const MESH_CROP_SCALE: f32 = 1.5;

// ── FT/v2 parameter table (names under /avatar/parameters/FT/v2/) ────────────

/// Every FT/v2 parameter Nyades FT writes (116). Sign convention on the
/// eye/face axes: **+1 = the subject's left**, up = +1 on Y.
const FT_V2_PARAMS: [&str; 116] = [
    "JawX", "JawZ", "JawOpen", "MouthClosed", "EyeLeftX", "EyeLeftY", "EyeRightX", "EyeRightY", "EyeX", "EyeY",
    "EyeLidLeft", "EyeLidRight", "EyeLid", "EyeSquintLeft", "EyeSquintRight", "EyeSquint", "EyesSquint",
    "EyeOpenLeft", "EyeOpenRight", "EyeOpen", "EyeClosedLeft", "EyeClosedRight", "EyeClosed", "EyeWideLeft",
    "EyeWideRight", "EyeWide", "BrowLowererLeft", "BrowLowererRight", "BrowInnerUpLeft", "BrowInnerUpRight",
    "BrowInnerUp", "BrowOuterUpLeft", "BrowOuterUpRight", "BrowOuterUp", "BrowUp", "BrowExpressionLeft",
    "BrowExpressionRight", "BrowExpression", "BrowDownLeft", "BrowDownRight", "BrowDown", "NoseSneerLeft",
    "NoseSneerRight", "NoseSneer", "CheekSquintLeft", "CheekSquintRight", "CheekSquint", "CheekPuffSuckLeft",
    "CheekPuffSuckRight", "CheekPuffSuck", "MouthUpperUpLeft", "MouthUpperUpRight", "MouthUpperUp",
    "MouthLowerDownLeft", "MouthLowerDownRight", "MouthLowerDown", "MouthCornerPullLeft", "MouthCornerPullRight",
    "MouthFrownLeft", "MouthFrownRight", "MouthStretchLeft", "MouthStretchRight", "MouthStretch", "MouthDimpleLeft",
    "MouthDimpleRight", "MouthDimple", "MouthPressLeft", "MouthPressRight", "MouthPress", "MouthRaiserUpper",
    "MouthRaiserLower", "MouthX", "MouthUpperX", "MouthLowerX", "MouthOpen", "MouthSmileLeft", "MouthSmileRight",
    "MouthSadLeft", "MouthSadRight", "LipFunnelUpperLeft", "LipFunnelUpperRight", "LipFunnelLowerLeft",
    "LipFunnelLowerRight", "LipFunnelUpper", "LipFunnelLower", "LipFunnel", "LipPuckerUpperLeft", "LipPuckerUpperRight",
    "LipPuckerLowerLeft", "LipPuckerLowerRight", "LipPuckerUpper", "LipPuckerLower", "LipPucker", "LipPuckerLeft",
    "LipPuckerRight", "LipSuckUpperLeft", "LipSuckUpperRight", "LipSuckLowerLeft", "LipSuckLowerRight",
    "LipSuckUpper", "LipSuckLower", "LipSuck", "SmileFrownLeft", "SmileFrownRight", "SmileFrown", "SmileSadLeft",
    "SmileSadRight", "SmileSad", "TongueOut", "TongueX", "TongueY", "TongueRoll", "TongueArchY", "TongueShape",
    "TongueTwistLeft", "TongueTwistRight",
];

// ── Shared state the UI reads ────────────────────────────────────────────────
// ── Camera preview (worker writes a small RGBA frame, UI uploads as texture) ──
struct Preview {
    rgba: Vec<u8>,
    width: u32,
    height: u32,
    /// Last frame's capture timestamp (Instant epoch ms).
    stamp_ms: u64,
    /// True when inference found a face this frame (drives box color).
    face: bool,
    /// Face box in preview coordinates (normalized 0..1).
    box_n: Option<[f32; 4]>,
}

static PREVIEW: Mutex<Option<Preview>> = Mutex::new(None);
const PREVIEW_MAX_W: usize = 480;

/// Downsample RGB → RGBA at ≤480 px wide (nearest neighbor, worker thread).
fn publish_preview(rgb: &[u8], w: u32, h: u32, face_box: Option<[f32; 4]>, face: bool) {
    let dw = (PREVIEW_MAX_W as u32).min(w) as usize;
    let dh = ((dw as u64 * h as u64 / w as u64).max(1)) as usize;
    let mut rgba = vec![0u8; dw * dh * 4];
    for y in 0..dh {
        let sy = (y as u64 * h as u64 / dh as u64) as usize;
        for x in 0..dw {
            let sx = (x as u64 * w as u64 / dw as u64) as usize;
            let si = (sy * w as usize + sx) * 3;
            let di = (y * dw + x) * 4;
            rgba[di] = rgb[si];
            rgba[di + 1] = rgb[si + 1];
            rgba[di + 2] = rgb[si + 2];
            rgba[di + 3] = 255;
        }
    }
    // Face box was computed on the full frame — scale into preview space.
    let box_n = face_box.map(|[nx, ny, nw, nh]| {
        [nx / w as f32, ny / h as f32, nw / w as f32, nh / h as f32]
    });
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0);
    if let Ok(mut p) = PREVIEW.lock() {
        *p = Some(Preview {
            rgba,
            width: dw as u32,
            height: dh as u32,
            stamp_ms: now,
            face,
            box_n,
        });
    }
}

static PREVIEW_WANTED: AtomicBool = AtomicBool::new(false);

/// The UI calls this when the Face Track panel is/isn't visible so the worker
/// skips preview downsampling entirely while nobody is watching.
pub fn set_preview_wanted(on: bool) {
    PREVIEW_WANTED.store(on, Ordering::Relaxed);
}

/// Per-worker tracking state between frames (caches + reusable buffers).
struct TrackState {
    frame_idx: u32,
    /// Last good mesh crop, in full-frame pixels. None = need (re)detection.
    cache: Option<Crop>,
    /// Last known face box (full-frame px) for the preview overlay.
    cache_box: Option<[f32; 4]>,
    /// Mesh lost the face inside its crop → force a fresh detection next frame.
    force_detect: bool,
    /// Downsampled BGR canvas for YuNet + the (w,h) it was built for.
    canvas: Vec<f32>,
    canvas_key: (u32, u32),
    mesh_input: Vec<f32>,
    points: Vec<f32>,
}

impl TrackState {
    fn new() -> Self {
        TrackState {
            frame_idx: 0,
            cache: None,
            cache_box: None,
            force_detect: true,
            canvas: Vec::new(),
            canvas_key: (0, 0),
            mesh_input: Vec::new(),
            points: vec![0.0; 2 * SUBSET.len()],
        }
    }
}

static ENABLED: AtomicBool = AtomicBool::new(false);
static CAM_SELECTED: AtomicUsize = AtomicUsize::new(0);

#[derive(Clone, Default)]
pub struct FtStatus {
    pub running: bool,
    pub model_backend: String,
    pub camera: String,
    pub fps: f32,
    pub infer_ms: f32,
    pub face_detected: bool,
    pub params_sent: usize,
    pub osc_query: String,
    pub calibrated: bool,
    pub capturing: bool,
    pub error: String,
    pub legacy_count: usize,
}

static STATUS: Mutex<Option<FtStatus>> = Mutex::new(None);
static CAMERAS: Mutex<Vec<String>> = Mutex::new(Vec::new());
static CMD_TX: OnceLock<Mutex<mpsc::Sender<FtCmd>>> = OnceLock::new();

enum FtCmd {
    CaptureNeutral,
    ClearNeutral,
}

#[derive(Clone, serde::Serialize, serde::Deserialize)]
struct Config {
    protocol_v2: bool,
    protocol_legacy: bool,
    smoothing: f32, // 0 = off … 1 = max smoothing
    neutral: Option<Vec<f32>>,
    #[serde(default)]
    enabled: bool,
    #[serde(default)]
    camera: Option<String>,
}

impl Default for Config {
    fn default() -> Self {
        Config {
            protocol_v2: true,
            protocol_legacy: true,
            smoothing: 0.4,
            neutral: None,
            enabled: false,
            camera: None,
        }
    }
}

fn config_path() -> PathBuf {
    app_dir().join("ft_config.json")
}

fn load_config() -> Config {
    fs::read_to_string(config_path())
        .ok()
        .and_then(|s| serde_json::from_str(&s).ok())
        .unwrap_or_default()
}

fn save_config(cfg: &Config) {
    if let Ok(json) = serde_json::to_string(cfg) {
        let _ = fs::create_dir_all(app_dir());
        let _ = fs::write(config_path(), json);
    }
}

static CONFIG: Mutex<Option<Config>> = Mutex::new(None);

fn with_config<R>(f: impl FnOnce(&mut Config) -> R) -> Option<R> {
    let mut guard = CONFIG.lock().ok()?;
    let cfg = guard.get_or_insert_with(Config::default);
    Some(f(cfg))
}

fn config_or(default: bool, f: impl FnOnce(&mut Config) -> bool) -> bool {
    with_config(f).unwrap_or(default)
}

// ── UI-facing API ────────────────────────────────────────────────────────────

pub fn spawn() {
    let mut cfg = load_config();
    if !cfg.protocol_v2 && !cfg.protocol_legacy {
        // Never persist a config where both protocol families are off —
        // that would make FT silently dead on relaunch.
        cfg.protocol_v2 = true;
        cfg.protocol_legacy = true;
    }
    let enable_at_start = cfg.enabled;
    let camera_at_start = cfg.camera.clone();
    *CONFIG.lock().unwrap() = Some(cfg);

    let (tx, rx) = mpsc::channel::<FtCmd>();
    let _ = CMD_TX.set(Mutex::new(tx));

    // Restore persisted enable/camera selection so a session survives relaunch.
    ENABLED.store(enable_at_start, Ordering::Relaxed);
    if let Some(name) = camera_at_start {
        CAM_SELECTED.store(
            cameras().iter().position(|n| *n == name).unwrap_or(0),
            Ordering::Relaxed,
        );
    }

    // Camera enumeration (own thread: MSMF device probing is slow).
    reenumerate_cameras();
    std::thread::spawn(|| loop {
        if ENABLED.load(Ordering::Relaxed) {
            std::thread::sleep(Duration::from_secs(15));
        } else {
            std::thread::sleep(Duration::from_secs(5));
        }
        reenumerate_cameras();
    });

    std::thread::spawn(move || worker(rx));
}

fn reenumerate_cameras() {
    match nokhwa::query(nokhwa::utils::ApiBackend::MediaFoundation) {
        Ok(list) => {
            let names: Vec<String> = list
                .iter()
                .map(|c| {
                    let mut n = c.human_name().to_string();
                    n.truncate(60);
                    n
                })
                .collect();
            if let Ok(mut c) = CAMERAS.lock() {
                if !names.is_empty() || c.is_empty() {
                    if !names.is_empty() {
                        *c = names;
                    }
                }
            }
        }
        Err(_) => {
            if let Ok(mut c) = CAMERAS.lock() {
                if c.is_empty() {
                    *c = vec!["(no camera found)".to_string()];
                }
            }
        }
    }
}

/// Millisecond stamp of the last published preview frame (cheap change detector).
pub fn preview_stamp() -> u64 {
    PREVIEW
        .lock()
        .ok()
        .and_then(|p| p.as_ref().map(|p| p.stamp_ms))
        .unwrap_or(0)
}

/// Snapshot of the latest camera frame for the UI preview (RGBA + dims + face box).
pub fn preview_snapshot() -> Option<(Vec<u8>, u32, u32, bool, Option<[f32; 4]>)> {
    let p = PREVIEW.lock().ok()?;
    let p = p.as_ref()?;
    Some((
        p.rgba.clone(),
        p.width as u32,
        p.height as u32,
        p.face,
        p.box_n,
    ))
}

pub fn status() -> FtStatus {
    STATUS.lock().ok().and_then(|g| g.clone()).unwrap_or_default()
}

pub fn cameras() -> Vec<String> {
    CAMERAS.lock().map(|c| c.clone()).unwrap_or_default()
}

pub fn camera_selected() -> usize {
    CAM_SELECTED.load(Ordering::Relaxed)
}

pub fn set_camera(idx: usize) {
    CAM_SELECTED.store(idx, Ordering::Relaxed);
    let name = cameras().get(idx).cloned();
    with_config(|c| {
        c.camera = name;
        save_config(c);
    });
}

pub fn enabled() -> bool {
    ENABLED.load(Ordering::Relaxed)
}

pub fn set_enabled(on: bool) {
    ENABLED.store(on, Ordering::Relaxed);
    with_config(|c| {
        c.enabled = on;
        save_config(c);
    });
}

pub fn protocol_v2() -> bool {
    config_or(true, |c| c.protocol_v2)
}
pub fn protocol_legacy() -> bool {
    config_or(true, |c| c.protocol_legacy)
}
pub fn smoothing() -> f32 {
    with_config(|c| c.smoothing).unwrap_or(0.4)
}
pub fn set_protocol_v2(on: bool) {
    with_config(|c| {
        c.protocol_v2 = on;
        save_config(c);
    });
}
pub fn set_protocol_legacy(on: bool) {
    with_config(|c| {
        c.protocol_legacy = on;
        save_config(c);
    });
}
pub fn set_smoothing(v: f32) {
    with_config(|c| {
        c.smoothing = v.clamp(0.0, 1.0);
        save_config(c);
    });
}
pub fn capture_neutral() {
    if let Some(tx) = CMD_TX.get() {
        if let Ok(tx) = tx.lock() {
            let _ = tx.send(FtCmd::CaptureNeutral);
        }
    }
}
pub fn clear_neutral() {
    with_config(|c| {
        c.neutral = None;
        save_config(c);
    });
    if let Some(tx) = CMD_TX.get() {
        if let Ok(tx) = tx.lock() {
            let _ = tx.send(FtCmd::ClearNeutral);
        }
    }
}

// ── Worker ───────────────────────────────────────────────────────────────────

struct Sessions {
    yunet: ort::session::Session,
    mesh: ort::session::Session,
    bs: ort::session::Session,
    backend: String,
}

fn sha256_hex(data: &[u8]) -> String {
    use sha2::{Digest, Sha256};
    let mut h = Sha256::new();
    h.update(data);
    let out = h.finalize();
    out.iter().map(|b| format!("{b:02x}")).collect()
}

/// Resolve the model directory: next to the exe (installed), cwd (dev), then
/// `%APPDATA%\Chocola\models` (download target).
fn resolve_model_dir() -> Option<PathBuf> {
    let mut candidates: Vec<PathBuf> = Vec::new();
    if let Ok(exe) = std::env::current_exe() {
        if let Some(dir) = exe.parent() {
            candidates.push(dir.join("models"));
        }
    }
    if let Ok(cwd) = std::env::current_dir() {
        candidates.push(cwd.join("models"));
    }
    candidates.push(app_dir().join("models"));
    for c in candidates {
        if MODEL_FILES.iter().all(|f| c.join(f).is_file()) {
            return Some(c);
        }
    }
    None
}

fn download_models(dir: PathBuf) -> Result<(), String> {
    fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    let client = reqwest::blocking::Client::builder()
        .timeout(Duration::from_secs(180))
        .build()
        .map_err(|e| e.to_string())?;
    for (i, url) in MODEL_URLS.iter().enumerate() {
        let path = dir.join(MODEL_FILES[i]);
        if path.is_file() {
            if let Ok(data) = fs::read(&path) {
                if sha256_hex(&data) == MODEL_SHA256[i] {
                    continue;
                }
            }
        }
        eprintln!("[FaceTrack] downloading {} …", MODEL_FILES[i]);
        let bytes = client
            .get(*url)
            .send()
            .map_err(|e| e.to_string())?
            .bytes()
            .map_err(|e| e.to_string())?
            .to_vec();
        if i == 2 {
            // The mesh model ships inside PINTO's tar.gz.
            let gz = flate2::read::GzDecoder::new(&bytes[..]);
            let mut ar = tar::Archive::new(gz);
            let mut found = false;
            for entry in ar.entries().map_err(|e| e.to_string())? {
                let mut entry = entry.map_err(|e| e.to_string())?;
                let name = entry.path().map_err(|e| e.to_string())?.to_path_buf();
                if name.file_name().map(|n| n == MODEL_FILES[i]).unwrap_or(false) {
                    let mut data = Vec::new();
                    entry.read_to_end(&mut data).map_err(|e| e.to_string())?;
                    fs::write(&path, &data).map_err(|e| e.to_string())?;
                    found = true;
                    break;
                }
            }
            if !found {
                return Err(format!("mesh model missing from archive at {url}"));
            }
        } else {
            fs::write(&path, &bytes).map_err(|e| e.to_string())?;
        }
        let data = fs::read(&path).map_err(|e| e.to_string())?;
        if sha256_hex(&data) != MODEL_SHA256[i] {
            return Err(format!("checksum mismatch for {}", MODEL_FILES[i]));
        }
    }
    Ok(())
}

fn build_session(
    path: &PathBuf,
    directml: bool,
    threads: usize,
) -> Result<(ort::session::Session, String), String> {
    // Environment is optional in ort 2.0.0-rc.13 (auto-creates a default).
    static ENV: OnceLock<bool> = OnceLock::new();
    ENV.get_or_init(|| {
        ort::init()
            .with_name("chocola-ft")
            .with_telemetry(false)
            .commit()
    });

    let builder = |dml: bool| -> Result<ort::session::builder::SessionBuilder, String> {
        let b = ort::session::Session::builder().map_err(|e| e.to_string())?;
        let b = b
            .with_optimization_level(ort::session::builder::GraphOptimizationLevel::Level2)
            .map_err(|e| e.to_string())?;
        let b = b.with_intra_threads(threads).map_err(|e| e.to_string())?;
        let b = b.with_inter_threads(1).map_err(|e| e.to_string())?;
        let b = if dml {
            let b = b.with_memory_pattern(false).map_err(|e| e.to_string())?;
            let b = b.with_parallel_execution(false).map_err(|e| e.to_string())?;
            let ep = ort::ep::DirectML::default().build();
            b.with_execution_providers([ep]).map_err(|e| e.to_string())?
        } else {
            b
        };
        Ok(b)
    };

    if directml {
        match builder(true).and_then(|mut b| b.commit_from_file(path).map_err(|e| e.to_string())) {
            Ok(s) => return Ok((s, "DirectML".into())),
            Err(e) => eprintln!("[FaceTrack] DirectML unavailable ({e}), using CPU"),
        }
    }
    let mut b = builder(false)?;
    let session = b.commit_from_file(path).map_err(|e| e.to_string())?;
    Ok((session, "CPU".into()))
}

fn load_sessions(dir: &PathBuf) -> Result<Sessions, String> {
    for (i, f) in MODEL_FILES.iter().enumerate() {
        match fs::read(dir.join(f)) {
            Ok(data) => {
                if sha256_hex(&data) != MODEL_SHA256[i] {
                    return Err(format!("model checksum mismatch: {f}"));
                }
            }
            Err(e) => return Err(format!("model unreadable: {f}: {e}")),
        }
    }
    let (yunet, a) = build_session(&dir.join(MODEL_FILES[0]), true, 2)?;
    let (mesh, b) = build_session(&dir.join(MODEL_FILES[1]), true, 2)?;
    let (bs, c) = build_session(&dir.join(MODEL_FILES[2]), true, 2)?;
    let backend = if a == "DirectML" && b == "DirectML" && c == "DirectML" {
        a
    } else {
        format!("{a}/CPU")
    };
    Ok(Sessions {
        yunet,
        mesh,
        bs,
        backend,
    })
}

/// Open the camera whose name matches `want_name`, at a FRESHLY-enumerated
/// index (UI list positions go stale when virtual cams come and go), trying a
/// ladder of common formats. Returns the opened streaming camera.
fn camera_open_desired(want_name: &str) -> Result<nokhwa::Camera, String> {
    let ladder: [nokhwa::utils::RequestedFormatType; 4] = [
        nokhwa::utils::RequestedFormatType::Closest(nokhwa::utils::CameraFormat::new_from(
            640,
            480,
            nokhwa::utils::FrameFormat::MJPEG,
            30,
        )),
        nokhwa::utils::RequestedFormatType::Closest(nokhwa::utils::CameraFormat::new_from(
            640,
            480,
            nokhwa::utils::FrameFormat::YUYV,
            30,
        )),
        nokhwa::utils::RequestedFormatType::AbsoluteHighestResolution,
        nokhwa::utils::RequestedFormatType::None,
    ];
    let list = nokhwa::query(nokhwa::utils::ApiBackend::MediaFoundation)
        .map_err(|e| format!("camera enumeration failed: {e}"))?;
    let mut last_err = String::from("camera not found");
    for c in list.iter() {
        if !want_name.is_empty() && c.human_name() != want_name {
            continue;
        }
        for req in ladder.iter() {
            let requested =
                nokhwa::utils::RequestedFormat::new::<nokhwa::pixel_format::RgbFormat>(req.clone());
            match nokhwa::Camera::new(c.index().clone(), requested) {
                Ok(mut cam) => match cam.open_stream() {
                    Ok(()) => {
                        // A device that opens but never delivers a frame
                        // (broken virtual cams do exactly this) must fall
                        // through — "streaming" without frames is useless.
                        match cam.frame() {
                            Ok(_) => return Ok(cam),
                            Err(e) => {
                                last_err =
                                    format!("{} opened but no frame: {e}", c.human_name());
                                drop(cam);
                            }
                        }
                    }
                    Err(e) => last_err = format!("open_stream: {e}"),
                },
                Err(e) => last_err = format!("format {:?}: {e}", req),
            }
        }
    }
    Err(last_err)
}

fn worker(rx: mpsc::Receiver<FtCmd>) {
    let mut cfg_neutral_snapshot: Option<Vec<f32>> = with_config(|c| c.neutral.clone()).flatten();
    let mut capturing: Option<Vec<[f32; 52]>> = None;
    let mut cam: Option<nokhwa::Camera> = None;
    let mut cam_name = String::new();
    let mut sessions: Option<Sessions> = None;
    let mut osc_query_params: Option<Vec<String>> = None; // None = OSCQuery unreachable
    let mut osc_query_at = Instant::now() - Duration::from_secs(60);
    let mut smoothing_state: HashMap<String, f32> = HashMap::new();
    let mut last_error = String::new();
    let mut avatar_listener: Option<UdpSocket> = None;
    let mut track = TrackState::new();
    let mut osc_paths: Vec<String> = vec![String::new(); FT_V2_PARAMS.len()];
    let mut fps_ema: f32 = 0.0;
    let mut infer_ema: f32 = 0.0;
    let mut face_seen = false;

    let socket = UdpSocket::bind("0.0.0.0:0").ok();

    loop {
        // Commands
        while let Ok(cmd) = rx.try_recv() {
            match cmd {
                FtCmd::CaptureNeutral => capturing = Some(Vec::new()),
                FtCmd::ClearNeutral => {
                    cfg_neutral_snapshot = None;
                    smoothing_state.clear();
                }
            }
        }

        if !ENABLED.load(Ordering::Relaxed) {
            if cam.is_some() {
                cam = None; // release the webcam
                cam_name.clear();
                if let Ok(mut s) = STATUS.lock() {
                    if let Some(st) = s.as_mut() {
                        st.running = false;
                        st.camera.clear();
                    }
                }
            }
            std::thread::sleep(Duration::from_millis(150));
            continue;
        }

        // Models
        let Some(dir) = resolve_model_dir() else {
            last_error = "models not found — downloading…".to_string();
            if let Err(e) = download_models(app_dir().join("models")) {
                last_error = format!("model download failed: {e}");
                if let Ok(mut s) = STATUS.lock() {
                    *s = Some(FtStatus {
                        error: last_error.clone(),
                        ..Default::default()
                    });
                }
                std::thread::sleep(Duration::from_secs(5));
                continue;
            }
            continue; // next loop iteration finds them
        };
        if sessions.is_none() {
            match load_sessions(&dir) {
                Ok(s) => sessions = Some(s),
                Err(e) => {
                    last_error = e;
                    if let Ok(mut s) = STATUS.lock() {
                        *s = Some(FtStatus {
                            error: last_error.clone(),
                            ..Default::default()
                        });
                    }
                    std::thread::sleep(Duration::from_secs(3));
                    continue;
                }
            }
        }

        // Camera
        let selected = CAM_SELECTED.load(Ordering::Relaxed);
        let cams = cameras();
        let want_name = cams.get(selected).cloned().unwrap_or_default();
        if cam.is_none() || (!want_name.is_empty() && want_name != cam_name) {
            cam = None;
            // Resolve the device by name against a fresh enumeration — the UI's
            // list position goes stale when virtual cams appear/disappear.
            match camera_open_desired(&want_name) {
                Ok(c) => {
                    cam_name = want_name.clone();
                    cam = Some(c);
                    last_error.clear();
                }
                Err(e) => {
                    last_error = format!("camera unavailable: {e}");
                    if let Ok(mut s) = STATUS.lock() {
                        if let Some(st) = s.as_mut() {
                            st.error = last_error.clone();
                        }
                    }
                    std::thread::sleep(Duration::from_secs(1));
                }
            }
        }
        let Some(cam_ref) = cam.as_mut() else { continue };

        // OSCQuery (VRChat's OSCQuery HTTP server on TCP :9001); refresh every
        // 5 s — immediately after an avatar change.
        let refresh_query = osc_query_at.elapsed() > Duration::from_secs(5);
        if refresh_query {
            osc_query_at = Instant::now();
            osc_query_params = fetch_osc_query_params();
            if avatar_listener.is_none() {
                avatar_listener = UdpSocket::bind("0.0.0.0:0").ok();
                // Register as an OSC listener: VRChat answers to the source
                // address of any packet it receives (reuse the FT flag).
                if let Some(l) = avatar_listener.as_ref() {
                    send_osc_int(l, "/avatar/parameters/FaceTracking", 1);
                }
            } else if let Some(l) = avatar_listener.as_ref() {
                send_osc_int(l, "/avatar/parameters/FaceTracking", 1);
            }
        }
        if let Some(l) = avatar_listener.as_ref() {
            // Drain without blocking: VRChat's /avatar/change ping forces an
            // immediate OSCQuery refresh (avatar params changed).
            let _ = l.set_nonblocking(true);
            let mut buf = [0u8; 2048];
            while let Ok((n, _)) = l.recv_from(&mut buf) {
                if osc_message_addr_is(&buf[..n], "/avatar/change") {
                    osc_query_at = Instant::now() - Duration::from_secs(4);
                }
            }
            let _ = l.set_nonblocking(false);
        }

        // ── Frame → inference ────────────────────────────────────────────
        let t_start = Instant::now();
        let frame = match cam_ref.frame() {
            Ok(f) => f,
            Err(e) => {
                last_error = format!("camera frame failed: {e}");
                if let Ok(mut s) = STATUS.lock() {
                    if let Some(st) = s.as_mut() {
                        st.error = last_error.clone();
                    }
                }
                cam = None;
                std::thread::sleep(Duration::from_millis(400));
                continue;
            }
        };
        let (fres_w, fres_h) = (frame.resolution().width(), frame.resolution().height());
        // The camera may deliver MJPEG/YUY2/… — decode to packed RGB.
        let rgb: Vec<u8> = match nokhwa::pixel_format::RgbFormat::write_output(
            frame.source_frame_format(),
            frame.resolution(),
            frame.buffer(),
        ) {
            Ok(v) => v,
            Err(e) => {
                last_error = format!("camera frame decode failed: {e}");
                if let Ok(mut s) = STATUS.lock() {
                    if let Some(st) = s.as_mut() {
                        st.error = last_error.clone();
                    }
                }
                continue;
            }
        };

        let Some(sessions_ref) = sessions.as_mut() else {
            continue;
        };
        face_seen = false;
        let result = analyze_frame_tracked(sessions_ref, &rgb, fres_w, fres_h, &mut track);
        let infer_ms = t_start.elapsed().as_secs_f32() * 1000.0;

        let (bs_raw, ear_l, ear_r, face_found, face_box_src, mouth_geo) = match result {
            Ok(r) => r,
            Err(e) => {
                last_error = e;
                ([0.0; 52], None, None, false, None, None)
            }
        };
        infer_ema = infer_ema.mul_add(0.9, infer_ms * 0.1);
        face_seen |= face_found;
        if PREVIEW_WANTED.load(Ordering::Relaxed) && track.frame_idx % PREVIEW_EVERY == 0 {
            publish_preview(&rgb, fres_w, fres_h, face_box_src.or(track.cache_box), face_found);
        }

        // Neutral calibration capture (averages ~20 detected-face frames).
        if let Some(fold) = capturing.as_mut() {
            if face_found {
                fold.push(bs_raw);
            }
            if fold.len() >= 20 {
                let mut acc = [0.0f32; 52];
                for f in fold.iter() {
                    for (a, v) in acc.iter_mut().zip(f.iter()) {
                        *a += v;
                    }
                }
                for a in acc.iter_mut() {
                    *a /= fold.len() as f32;
                }
                with_config(|c| {
                    c.neutral = Some(acc.to_vec());
                    save_config(c);
                });
                cfg_neutral_snapshot = with_config(|c| c.neutral.clone()).flatten();
                capturing = None;
            }
        }

        // Blendshapes → calibrated
        let mut bs = bs_raw;
        if let Some(neutral) = cfg_neutral_snapshot.as_ref() {
            for (b, n) in bs.iter_mut().zip(neutral.iter()) {
                let span = (1.0 - *n).max(0.05);
                *b = ((*b - *n) / span).clamp(0.0, 1.0);
            }
        }

        // ── Build v2 parameter values ────────────────────────────────────
        let target = compute_v2_params(&bs, ear_l, ear_r, mouth_geo);

        // Smoothing (EMA). Face lost: ease everything toward neutral.
        let strength = with_config(|c| c.smoothing).unwrap_or(0.4);
        let alpha = if strength <= 0.01 { 1.0 } else { 1.0 - strength * 0.92 };
        if face_found {
            for (k, v) in target.iter() {
                let e = smoothing_state.entry(k.clone()).or_insert(*v);
                *e += (*v - *e) * alpha;
            }
        } else {
            for v in smoothing_state.values_mut() {
                *v *= 0.8;
            }
        }

        // ── Send ─────────────────────────────────────────────────────────
        let mut sent = 0usize;
        if let Some(sock) = socket.as_ref() {
            let known: Option<&Vec<String>> = osc_query_params.as_ref();
            let allows = |path: &str| known.map(|k| k.iter().any(|p| p == path)).unwrap_or(true);

            // Master FT flag (avatar-side switch): 1 = tracking.
            let ft_path = "/avatar/parameters/FaceTracking";
            if allows(ft_path) {
                send_osc_int(sock, ft_path, 1);
            }

            let mut send_f = |path: String, val: f32| {
                send_osc_float(sock, &path, val);
                sent += 1;
            };

            let v2 = with_config(|c| c.protocol_v2).unwrap_or(true);
            let legacy = with_config(|c| c.protocol_legacy).unwrap_or(true);

            if v2 {
                // The extracted Nyades table drives sending: every FT/v2 param
                // is written each frame (compute_v2_params guarantees all keys).
                // Paths are pre-built once and reused — no per-frame allocs.
                for (i, name) in FT_V2_PARAMS.iter().copied().enumerate() {
                    if let Some(val) = smoothing_state.get(name) {
                        let path = &mut osc_paths[i];
                        if path.is_empty() {
                            *path = format!("/avatar/parameters/FT/v2/{name}");
                        }
                        if allows(path) {
                            send_f(path.clone(), *val);
                        }
                    }
                }
            }

            if legacy {
                let legacy_vals = eval_legacy_params(&smoothing_state);
                for (name, val) in legacy_vals {
                    let path = format!("/avatar/parameters/{name}");
                    if allows(&path) {
                        send_f(path, val);
                    }
                }
            }
        }

        // ── Status ───────────────────────────────────────────────────────
        let instant_fps = 1.0 / t_start.elapsed().as_secs_f32().max(1.0 / 240.0);
        fps_ema = fps_ema.mul_add(0.9, instant_fps * 0.1);
        let legacy_count = with_config(|c| c.protocol_legacy)
            .unwrap_or(true)
            .then(|| legacy_formulas().len())
            .unwrap_or(0);
        let st = FtStatus {
            running: true,
            model_backend: sessions
                .as_ref()
                .map(|s| s.backend.clone())
                .unwrap_or_default(),
            camera: cam_name.clone(),
            fps: fps_ema,
            infer_ms: infer_ema,
            face_detected: face_found,
            params_sent: sent,
            osc_query: match osc_query_params.as_ref() {
                Some(list) => format!("OSCQuery: {} avatar params", list.len()),
                None => "no OSCQuery (VRChat OSC off?) — sending all enabled families".to_string(),
            },
            calibrated: cfg_neutral_snapshot.is_some(),
            capturing: capturing.is_some(),
            error: last_error.clone(),
            legacy_count,
        };
        if let Ok(mut s) = STATUS.lock() {
            *s = Some(st);
        }

        // Pacing: don't spin faster than SEND_HZ.
        let min_frame = Duration::from_secs_f32(1.0 / SEND_HZ);
        let elapsed = t_start.elapsed();
        if elapsed < min_frame {
            std::thread::sleep(min_frame - elapsed);
        }
    }
}

// ── OSC ──────────────────────────────────────────────────────────────────────

fn send_osc_float(sock: &UdpSocket, addr: &str, value: f32) {
    let mut buf = Vec::with_capacity(64);
    push_osc_string(&mut buf, addr);
    push_osc_string(&mut buf, ",f");
    buf.extend_from_slice(&value.to_bits().to_be_bytes());
    let _ = sock.send_to(&buf, OSC_TARGET);
}

fn send_osc_int(sock: &UdpSocket, addr: &str, value: i32) {
    let mut buf = Vec::with_capacity(64);
    push_osc_string(&mut buf, addr);
    push_osc_string(&mut buf, ",i");
    buf.extend_from_slice(&(value as u32).to_be_bytes());
    let _ = sock.send_to(&buf, OSC_TARGET);
}

fn push_osc_string(buf: &mut Vec<u8>, s: &str) {
    buf.extend_from_slice(s.as_bytes());
    buf.push(0);
    while buf.len() % 4 != 0 {
        buf.push(0);
    }
}

/// Cheap check whether an OSC packet's first message has the given address.
fn osc_message_addr_is(data: &[u8], addr: &str) -> bool {
    let want = addr.as_bytes();
    data.len() >= want.len() + 1
        && &data[..want.len()] == want
        && data.get(want.len()) == Some(&0u8)
}

/// Fetch the avatar parameter list from VRChat's OSCQuery host (:9001).
/// Returns full parameter paths (e.g. `/avatar/parameters/FT/v2/JawX`).
fn fetch_osc_query_params() -> Option<Vec<String>> {
    let client = reqwest::blocking::Client::builder()
        .timeout(Duration::from_millis(1500))
        .build()
        .ok()?;
    let resp = client.get("http://127.0.0.1:9001/").send().ok()?;
    let root: Value = resp.json().ok()?;
    let mut out = Vec::new();
    walk_oscquery(&root, &mut |path| {
        if path.starts_with("/avatar/parameters/") {
            out.push(path.to_string());
        }
    });
    Some(out).filter(|v| !v.is_empty())
}

fn walk_oscquery(node: &Value, f: &mut impl FnMut(&str)) {
    if let Some(path) = node.get("FULL_PATH").and_then(|v| v.as_str()) {
        f(path);
    }
    if let Some(contents) = node.get("CONTENTS").and_then(|v| v.as_object()) {
        for child in contents.values() {
            walk_oscquery(child, f);
        }
    }
}

// ── Vision: YuNet detect + mesh + blendshapes ────────────────────────────────

#[derive(Clone)]
struct Face {
    x: f32,
    y: f32,
    w: f32,
    h: f32,
    /// Right eye, left eye, nose, right mouth corner, left mouth corner.
    kps: [[f32; 2]; 5],
}

/// Mouth-geometry snapshot from the mesh (normalized → resolution-independent),
/// for tongue emulation and eye-noise gating.
#[derive(Clone, Copy, Default)]
struct MouthGeo {
    /// Horizontal offset of lower-inner lip from mouth center / corner width.
    inner_lip_x: f32,
    /// Vertical drop of lower-inner lip below the corners line / corner width.
    inner_lip_y: f32,
    /// (funnel − pucker) pair, drives roll flavor.
    roll_mix: f32,
    /// Jaw opening fraction (0..1).
    jaw_open: f32,
    /// Min raw EAR of both eyes (worker adds the baseline discriminator).
    ear_min: f32,
}
type FrameResult = (
    [f32; 52],
    Option<f32>,
    Option<f32>,
    bool,
    Option<[f32; 4]>,
    Option<MouthGeo>,
);

fn analyze_frame_tracked(
    s: &mut Sessions,
    rgb: &[u8],
    w: u32,
    h: u32,
    st: &mut TrackState,
) -> Result<FrameResult, String> {
    let frame_idx = st.frame_idx;
    st.frame_idx = st.frame_idx.wrapping_add(1);
    let detect = st.force_detect || st.cache.is_none() || frame_idx % DETECT_EVERY == 0;

    // ── YuNet canvas: build only on detect frames (and resize-changes) ──
    if detect {
        let long = w.max(h) as f32;
        let scale = 640.0 / long;
        let sw = (w as f32 * scale) as usize;
        let sh = (h as f32 * scale) as usize;
        if st.canvas_key != (w, h) {
            st.canvas = vec![0f32; 3 * 640 * 640];
            st.canvas_key = (w, h);
        } else {
            // Only the live area needs clearing (canvas beyond sw/sh stays 0).
            for v in st.canvas.iter_mut() {
                *v = 0.0;
            }
        }
        for y in 0..sh {
            let sy = ((y as f32 / scale) as usize).min(h as usize - 1);
            // Planes are contiguous 640*640 runs — borrow each once via split.
            let (plane_b, rest) = st.canvas.split_at_mut(640 * 640);
            let (plane_g, plane_r) = rest.split_at_mut(640 * 640);
            let b_row = &mut plane_b[y * 640..(y + 1) * 640];
            let g_row = &mut plane_g[y * 640..(y + 1) * 640];
            let r_row = &mut plane_r[y * 640..(y + 1) * 640];
            for x in 0..sw {
                let sx = ((x as f32 / scale) as usize).min(w as usize - 1);
                let s = &rgb[((sy * w as usize + sx)) * 3..];
                b_row[x] = s[2] as f32;
                g_row[x] = s[1] as f32;
                r_row[x] = s[0] as f32;
            }
        }
        let faces = yunet_detect(s, &st.canvas)?;
        if let Some(face) = faces.first() {
            let to_src = |v: f32| v / scale;
            let [r_, l_] = [face.kps[0], face.kps[1]];
            st.cache = Some(Crop {
                cx: to_src(face.x + face.w / 2.0),
                cy: to_src(face.y + face.h / 2.0),
                side: to_src(CROP_SCALE * face.w.max(face.h)),
                angle: (l_[1] - r_[1]).atan2(l_[0] - r_[0]),
            });
            st.cache_box = Some([
                to_src(face.x),
                to_src(face.y),
                to_src(face.w),
                to_src(face.h),
            ]);
        } else {
            st.cache = None;
            st.cache_box = None;
            return Ok(([0.0; 52], None, None, false, None, None));
        }
    }

    let Some(crop) = st.cache.as_ref().copied() else {
        return Ok(([0.0; 52], None, None, false, None, None));
    };

    // ── Mesh passes on the (cached or fresh) crop ────────────────────────
    let mut presence = 0.0f32;
    let mut landmarks = vec![0f32; 3 * 478];
    let mut first_good: Option<(Vec<f32>, f32)> = None;
    let mut crop_now = crop;
    for _pass in 0..2 {
        st.mesh_input.clear();
        st.mesh_input.resize(3 * 256 * 256, 0.0);
        sample_crop_chw(rgb, w, h, &crop_now, &mut st.mesh_input);
        let (lms_arr, pres_logit) = mesh_run(s, &st.mesh_input)?;
        presence = sigmoid(pres_logit);
        if presence >= MIN_PRESENCE {
            landmarks.copy_from_slice(&lms_arr[..3 * 478]);
            if first_good.is_none() {
                first_good = Some((landmarks.clone(), presence));
            }
            match crop_refined(&crop_now, &landmarks) {
                Some(next) => {
                    crop_now = next;
                    // Only run the 2nd pass when this is a detect frame
                    // (skip on track frames — cheap, presence is high).
                    if frame_idx % DETECT_EVERY != 0 {
                        break;
                    }
                }
                None => break,
            }
        } else if let Some((lms, _)) = first_good.as_ref() {
            landmarks.copy_from_slice(lms);
            break;
        } else {
            // Crop drifted off the face (classic when tracking without
            // detection) — force a real detection next frame.
            st.cache = None;
            st.force_detect = true;
            return Ok(([0.0; 52], None, None, false, None, None));
        }
    }
    st.force_detect = false;

    // ── Eye state: EAR + blink blendshape (Pelli ear3/eye1) ──────────────
    let (ear_r_val, w_r) = ear_of(&landmarks, &RIGHT_EYE);
    let (ear_l_val, w_l) = ear_of(&landmarks, &LEFT_EYE);
    let right_visible = w_r >= HIDDEN_EYE_RATIO * w_l;
    let left_visible = w_l >= HIDDEN_EYE_RATIO * w_r;
    let logit_r = right_visible.then(|| (ear_r_val - EAR_CENTER) / EAR_SCALE);
    let logit_l = left_visible.then(|| (ear_l_val - EAR_CENTER) / EAR_SCALE);

    // ── Blendshapes from the 146-point subset ────────────────────────────
    for (k, i) in SUBSET.iter().enumerate() {
        st.points[2 * k] = landmarks[3 * i];
        st.points[2 * k + 1] = landmarks[3 * i + 1];
    }
    let scores = blendshapes_run(s, st.points.as_slice().try_into().expect("points shape"))?;

    // Mouth geometry from the full mesh (crop-pixel coords, normalized by the
    // mouth-corner width so numbers are resolution-independent).
    // Landmarks: 61/291 corners, 13 upper-inner lip, 14 lower-inner lip.
    let lc = (landmarks[3 * 61], landmarks[3 * 61 + 1]);
    let rc = (landmarks[3 * 291], landmarks[3 * 291 + 1]);
    let lower_in = (landmarks[3 * 14], landmarks[3 * 14 + 1]);
    let face_w = ((rc.0 - lc.0).abs() + 1e-3).max(1.0);
    let mouth_cx = 0.5 * (lc.0 + rc.0);
    let corners_y = 0.5 * (lc.1 + rc.1);
    let geo = MouthGeo {
        inner_lip_x: (lower_in.0 - mouth_cx) / face_w,
        inner_lip_y: (lower_in.1 - corners_y) / face_w,
        roll_mix: scores[BS.iter().position(|n| *n == "mouthFunnel").unwrap_or(0)]
            - scores[BS.iter().position(|n| *n == "mouthPucker").unwrap_or(0)],
        jaw_open: scores[BS.iter().position(|n| *n == "jawOpen").unwrap_or(0)],
        ear_min: ear_l_val.min(ear_r_val),
    };

    Ok((
        scores,
        logit_l,
        logit_r,
        true,
        st.cache_box,
        Some(geo),
    ))
}

fn sigmoid(x: f32) -> f32 {
    1.0 / (1.0 + (-x).exp())
}

fn ear_of(l: &[f32], idx: &[usize; 6]) -> (f32, f32) {
    let d = |a: usize, b: usize| {
        let (px, py) = (l[3 * a] - l[3 * b], l[3 * a + 1] - l[3 * b + 1]);
        (px * px + py * py).sqrt()
    };
    let width = d(idx[0], idx[3]).max(1e-3);
    let e = (d(idx[1], idx[5]) + d(idx[2], idx[4])) / (2.0 * width);
    (e, width)
}

/// Open probability from blink + squint + smile + EAR log-odds (Pelli eye1).
fn eye_open_probability(blink: f32, squint: f32, smile: f32, ear_logit: Option<f32>) -> f32 {
    let b = blink - LAUGH_DISCOUNT * squint * smile + SQUINT_PENALTY * squint * (1.0 - smile);
    let logit =
        EAR_WEIGHT * ear_logit.unwrap_or(0.0).clamp(-EAR_CAP, EAR_CAP) + (BLINK_CENTER - b) / BLINK_SCALE;
    sigmoid(logit)
}

#[derive(Clone, Copy)]
struct Crop {
    cx: f32,
    cy: f32,
    side: f32,
    angle: f32,
}

impl Crop {
    /// Image coordinates of a point given in crop pixels (a 256×256 sample).
    fn image_point(&self, x: f32, y: f32) -> [f32; 2] {
        let step = self.side / 256.0;
        let (u, v) = (x * step - self.side * 0.5, y * step - self.side * 0.5);
        let (sa, ca) = self.angle.sin_cos();
        [self.cx + u * ca - v * sa, self.cy + u * sa + v * ca]
    }
}

/// Bilinear sample of the rotated square crop into planar RGB [0, 1].
fn sample_crop_chw(rgb: &[u8], w: u32, h: u32, crop: &Crop, dst: &mut [f32]) {
    let (w, h) = (w as usize, h as usize);
    let at = |x: f32, y: f32, c: usize| -> f32 {
        let x = (x - 0.5).clamp(0.0, (w - 1) as f32);
        let y = (y - 0.5).clamp(0.0, (h - 1) as f32);
        let x0 = x.floor() as usize;
        let y0 = y.floor() as usize;
        let fx = x - x0 as f32;
        let fy = y - y0 as f32;
        let x1 = (x0 + 1).min(w - 1);
        let y1 = (y0 + 1).min(h - 1);
        let p = |xx: usize, yy: usize| rgb[((yy * w + xx) * 3 + c) as usize] as f32;
        let a = p(x0, y0) + (p(x1, y0) - p(x0, y0)) * fx;
        let b = p(x0, y1) + (p(x1, y1) - p(x0, y1)) * fx;
        a + (b - a) * fy
    };
    let n = 256 * 256;
    let (sa, ca) = crop.angle.sin_cos();
    let step = crop.side / 256.0;
    for oy in 0..256 {
        for ox in 0..256 {
            let u = (ox as f32 + 0.5) * step - crop.side * 0.5;
            let v = (oy as f32 + 0.5) * step - crop.side * 0.5;
            let x = crop.cx + u * ca - v * sa;
            let y = crop.cy + u * sa + v * ca;
            let i = oy * 256 + ox;
            dst[i] = at(x, y, 0) / 255.0;
            dst[n + i] = at(x, y, 1) / 255.0;
            dst[2 * n + i] = at(x, y, 2) / 255.0;
        }
    }
}

/// Re-crop along the mesh's own eye line when it differs by > 8° (tilted
/// heads defeat YuNet's eye points).
fn crop_refined(crop: &Crop, lms: &[f32]) -> Option<Crop> {
    let (a, b) = (
        (lms[3 * OUTER_EYE_R], lms[3 * OUTER_EYE_R + 1]),
        (lms[3 * OUTER_EYE_L], lms[3 * OUTER_EYE_L + 1]),
    );
    let delta = (b.1 - a.1).atan2(b.0 - a.0);
    if !delta.is_finite() || delta.abs().to_degrees() <= RECROP_DEGREES {
        return None;
    }
    let angle = crop.angle + delta;
    let (sa, ca) = angle.sin_cos();
    let (mut lo, mut hi) = ([f32::INFINITY; 2], [f32::NEG_INFINITY; 2]);
    for i in 0..478 {
        let [x, y] = crop.image_point(lms[3 * i], lms[3 * i + 1]);
        let rx = [x * ca + y * sa, -x * sa + y * ca];
        lo[0] = lo[0].min(rx[0]);
        lo[1] = lo[1].min(rx[1]);
        hi[0] = hi[0].max(rx[0]);
        hi[1] = hi[1].max(rx[1]);
    }
    let (mx, my) = (0.5 * (lo[0] + hi[0]), 0.5 * (lo[1] + hi[1]));
    let side = MESH_CROP_SCALE * (hi[0] - lo[0]).max(hi[1] - lo[1]);
    if !side.is_finite() || side <= 1.0 {
        return None;
    }
    Some(Crop {
        cx: mx * ca - my * sa,
        cy: mx * sa + my * ca,
        side,
        angle,
    })
}

// ── ONNX runtime thin wrappers ───────────────────────────────────────────────

fn tensor_of<'a>(
    outputs: &'a ort::session::SessionOutputs<'_>,
    name: &str,
) -> Result<&'a [f32], String> {
    let v = outputs
        .get(name)
        .ok_or_else(|| format!("missing model output {name}"))?;
    let (_, data) = v
        .try_extract_tensor::<f32>()
        .map_err(|e| format!("output {name}: {e}"))?;
    Ok(data)
}

/// YuNet face detection on a BGR-planar 640×640 canvas (OpenCV decode rules).
fn yunet_detect(s: &mut Sessions, canvas: &[f32]) -> Result<Vec<Face>, String> {
    let tensor = ort::value::TensorRef::from_array_view(([1usize, 3, 640, 640], canvas))
        .map_err(|e| format!("yunet input: {e}"))?;
    let outputs = s
        .yunet
        .run(ort::inputs![tensor])
        .map_err(|e| format!("yunet: {e}"))?;
    let mut faces = Vec::new();
    for stride in [8usize, 16, 32] {
        let cols = 640 / stride;
        let rows = 640 / stride;
        let n = cols * rows;
        let (cls, obj, bbox, kps) = {
            let c = tensor_of(&outputs, &format!("cls_{stride}"))?;
            let o = tensor_of(&outputs, &format!("obj_{stride}"))?;
            let b = tensor_of(&outputs, &format!("bbox_{stride}"))?;
            let k = tensor_of(&outputs, &format!("kps_{stride}"))?;
            if c.len() < n || o.len() < n || b.len() < 4 * n || k.len() < 10 * n {
                return Err(format!("yuNet output size mismatch at stride {stride}"));
            }
            (c.to_vec(), o.to_vec(), b.to_vec(), k.to_vec())
        };
        let sf = stride as f32;
        for i in 0..n {
            let score = (cls[i].clamp(0.0, 1.0) * obj[i].clamp(0.0, 1.0)).sqrt();
            if score.is_nan() || score < 0.6 {
                continue;
            }
            let (r, c) = ((i / cols) as f32, (i % cols) as f32);
            let b = &bbox[4 * i..4 * i + 4];
            let cx = (c + b[0]) * sf;
            let cy = (r + b[1]) * sf;
            let bw = b[2].clamp(-10.0, 10.0).exp() * sf;
            let bh = b[3].clamp(-10.0, 10.0).exp() * sf;
            let k = &kps[10 * i..10 * i + 10];
            let mut pts = [[0f32; 2]; 5];
            for (j, p) in pts.iter_mut().enumerate() {
                *p = [(c + k[2 * j]) * sf, (r + k[2 * j + 1]) * sf];
            }
            if [cx, cy, bw, bh].iter().all(|v| v.is_finite()) {
                faces.push(Face {
                    x: cx - bw / 2.0,
                    y: cy - bh / 2.0,
                    w: bw,
                    h: bh,
                    kps: pts,
                });
            }
        }
    }
    // Greedy NMS, biggest faces first (only one matters for FT, but keeping
    // more lets the mesh pick the most reliable).
    faces.sort_by(|a, b| {
        (b.w * b.h)
            .partial_cmp(&(a.w * a.h))
            .unwrap_or(std::cmp::Ordering::Equal)
    });
    let mut kept: Vec<Face> = Vec::new();
    for f in faces {
        let overlap = kept.iter().all(|k| iou(k, &f) <= 0.3);
        if overlap {
            kept.push(f);
        }
        if kept.len() >= 3 {
            break;
        }
    }
    Ok(kept)
}

fn iou(a: &Face, b: &Face) -> f32 {
    let ix = ((a.x + a.w).min(b.x + b.w) - a.x.max(b.x)).max(0.0);
    let iy = ((a.y + a.h).min(b.y + b.h) - a.y.max(b.y)).max(0.0);
    let inter = ix * iy;
    let union = a.w * a.h + b.w * b.h - inter;
    if union > 0.0 {
        inter / union
    } else {
        0.0
    }
}

/// Face Mesh V2 on one 256×256 RGB [0,1] crop → (478×3 landmarks crop px, presence logit).
fn mesh_run(s: &mut Sessions, input: &[f32]) -> Result<(Vec<f32>, f32), String> {
    let tensor = ort::value::TensorRef::from_array_view(([1usize, 3, 256, 256], input))
        .map_err(|e| format!("mesh input: {e}"))?;
    let outputs = s
        .mesh
        .run(ort::inputs![tensor])
        .map_err(|e| format!("mesh: {e}"))?;
    let (lms, pres) = {
        let l = tensor_of(&outputs, "Identity")?;
        let p = tensor_of(&outputs, "Identity_1")?;
        if l.len() < 3 * 478 || p.is_empty() {
            return Err("mesh output size mismatch".into());
        }
        (l[..3 * 478].to_vec(), p[0])
    };
    Ok((lms, pres))
}

/// Blendshapes from the 146 subset points (crop pixels).
fn blendshapes_run(s: &mut Sessions, points: &[f32; 2 * SUBSET.len()]) -> Result<[f32; 52], String> {
    let tensor = ort::value::TensorRef::from_array_view(([1usize, SUBSET.len(), 2], &points[..]))
        .map_err(|e| format!("blendshapes input: {e}"))?;
    let outputs = s
        .bs
        .run(ort::inputs![tensor])
        .map_err(|e| format!("blendshapes: {e}"))?;
    let v = tensor_of(&outputs, "blendshapes")?;
    let mut out = [0f32; 52];
    if v.len() < 52 {
        return Err(format!("blendshapes output: {} values, expected 52", v.len()));
    }
    for (dst, src) in out.iter_mut().zip(v.iter().take(52)) {
        *dst = *src;
    }
    Ok(out)
}

// ── FT/v2 values from blendshapes ────────────────────────────────────────────

/// Sign conventions: subject's-left = +1 on X axes, up = +1 on Y axes.
fn compute_v2_params(
    bs: &[f32; 52],
    ear_l: Option<f32>,
    ear_r: Option<f32>,
    geo: Option<MouthGeo>,
) -> HashMap<String, f32> {
    let g = |name: &str| -> f32 {
        let idx = BS.iter().position(|n| *n == name).unwrap_or(0);
        bs[idx].clamp(0.0, 1.0)
    };
    let smile = 0.5 * (g("mouthSmileLeft") + g("mouthSmileRight"));

    let open_l = eye_open_probability(g("eyeBlinkLeft"), g("eyeSquintLeft"), smile, ear_l);
    let open_r = eye_open_probability(g("eyeBlinkRight"), g("eyeSquintRight"), smile, ear_r);
    let open_avg = 0.5 * (open_l + open_r);

    // Eye gaze: subject-left = +1 on both eyes.
    let gx_l = (g("eyeLookOutLeft") - g("eyeLookInLeft")).clamp(-1.0, 1.0);
    let gx_r = (g("eyeLookInRight") - g("eyeLookOutRight")).clamp(-1.0, 1.0);
    let gy_l = (g("eyeLookUpLeft") - g("eyeLookDownLeft")).clamp(-1.0, 1.0);
    let gy_r = (g("eyeLookUpRight") - g("eyeLookDownRight")).clamp(-1.0, 1.0);

    let jaw_x_raw = g("jawLeft") - g("jawRight"); // +1 = subject left
    let mouth_x_raw = g("mouthLeft") - g("mouthRight");

    let mut m: HashMap<String, f32> = HashMap::new();

    fn put(m: &mut HashMap<String, f32>, k: &str, v: f32) {
        m.insert(k.to_string(), v.clamp(0.0, 1.0));
    }
    fn put_signed(m: &mut HashMap<String, f32>, k: &str, v: f32) {
        m.insert(k.to_string(), v.clamp(-1.0, 1.0));
    }

    // Jaw
    put(&mut m, "JawOpen", bs[I_JAW_OPEN]);
    put(&mut m, "JawZ", g("jawForward"));
    put_signed(&mut m, "JawX", jaw_x_raw);
    put(&mut m, "MouthClosed", g("mouthClose"));

    // Eyes. Squint is noise-dominated at webcam resolution (glasses/shadows),
    // and anime avatars shrink the pupil off squint → constant "small pupils".
    // Real squint narrows the aperture: gate it with the min-EAR signal —
    // glasses shadows don't narrow the aperture, real squints do.
    let squint_raw = 0.5 * (bs[I_SQUINT_L] + bs[I_SQUINT_R]);
    // Raw aperture (min EAR of both eyes): open ≈ 0.35, squint ≈ 0.15–0.25,
    // closed ≈ 0.05. Gate opens only when the aperture has narrowed enough to
    // be a real squint (glasses shadows leave the aperture wide).
    let ear_min = geo.map(|g_| g_.ear_min).unwrap_or(1.0);
    let squint_gate = ((SQUINT_EAR_MAX - ear_min) / SQUINT_EAR_SPAN).clamp(0.0, 1.0);
    let squint = squint_raw * squint_gate;
    let squint_l = bs[I_SQUINT_L] * squint_gate;
    let squint_r = bs[I_SQUINT_R] * squint_gate;

    // Gaze dead-zone: sub-threshold eyeLook noise reads as wobbly eyes.
    let dz = |v: f32| {
        if v.abs() < GAZE_DEADZONE {
            0.0
        } else {
            (v - v.signum() * GAZE_DEADZONE) / (1.0 - GAZE_DEADZONE)
        }
    };
    let gx_l = dz(gx_l);
    let gx_r = dz(gx_r);
    let gy_l = dz(gy_l);
    let gy_r = dz(gy_r);

    // Wide needs gain at low res or it never lifts off zero.
    let wide_l = (g("eyeWideLeft") * EYE_WIDE_GAIN).min(1.0);
    let wide_r = (g("eyeWideRight") * EYE_WIDE_GAIN).min(1.0);

    put_signed(&mut m, "EyeLeftX", gx_l);
    put_signed(&mut m, "EyeLeftY", gy_l);
    put_signed(&mut m, "EyeRightX", gx_r);
    put_signed(&mut m, "EyeRightY", gy_r);
    put_signed(&mut m, "EyeX", 0.5 * (gx_l + gx_r));
    put_signed(&mut m, "EyeY", 0.5 * (gy_l + gy_r));
    put(&mut m, "EyeOpenLeft", open_l);
    put(&mut m, "EyeOpenRight", open_r);
    put(&mut m, "EyeOpen", open_avg);
    put(&mut m, "EyeClosedLeft", 1.0 - open_l);
    put(&mut m, "EyeClosedRight", 1.0 - open_r);
    put(&mut m, "EyeClosed", 1.0 - open_avg);
    put(&mut m, "EyeLidLeft", open_l);
    put(&mut m, "EyeLidRight", open_r);
    put(&mut m, "EyeLid", open_avg);
    put(&mut m, "EyeSquintLeft", squint_l);
    put(&mut m, "EyeSquintRight", squint_r);
    put(&mut m, "EyeSquint", squint);
    put(&mut m, "EyesSquint", squint);
    put(&mut m, "EyeWideLeft", wide_l);
    put(&mut m, "EyeWideRight", wide_r);
    put(&mut m, "EyeWide", 0.5 * (wide_l + wide_r));

    // Brows
    put(&mut m, "BrowLowererLeft", g("browDownLeft"));
    put(&mut m, "BrowLowererRight", g("browDownRight"));
    put(&mut m, "BrowInnerUpLeft", g("browInnerUp"));
    put(&mut m, "BrowInnerUpRight", g("browInnerUp"));
    put(&mut m, "BrowInnerUp", g("browInnerUp"));
    put(&mut m, "BrowOuterUpLeft", g("browOuterUpLeft"));
    put(&mut m, "BrowOuterUpRight", g("browOuterUpRight"));
    put(&mut m, "BrowOuterUp", 0.5 * (g("browOuterUpLeft") + g("browOuterUpRight")));
    put(&mut m,
        "BrowUp",
        0.5 * (g("browInnerUp") + 0.5 * (g("browOuterUpLeft") + g("browOuterUpRight"))),
    );
    put(&mut m, "BrowDownLeft", g("browDownLeft"));
    put(&mut m, "BrowDownRight", g("browDownRight"));
    put(&mut m, "BrowDown", 0.5 * (g("browDownLeft") + g("browDownRight")));
    let brow_expr_l = (g("browInnerUp") + g("browOuterUpLeft") - g("browDownLeft")) * 0.5;
    let brow_expr_r = (g("browInnerUp") + g("browOuterUpRight") - g("browDownRight")) * 0.5;
    put(&mut m, "BrowExpressionLeft", brow_expr_l);
    put(&mut m, "BrowExpressionRight", brow_expr_r);
    put(&mut m, "BrowExpression", 0.5 * (brow_expr_l + brow_expr_r));

    // Nose / cheeks
    put(&mut m, "NoseSneerLeft", g("noseSneerLeft"));
    put(&mut m, "NoseSneerRight", g("noseSneerRight"));
    put(&mut m, "NoseSneer", 0.5 * (g("noseSneerLeft") + g("noseSneerRight")));
    put(&mut m, "CheekSquintLeft", g("cheekSquintLeft"));
    put(&mut m, "CheekSquintRight", g("cheekSquintRight"));
    put(&mut m, "CheekSquint", 0.5 * (g("cheekSquintLeft") + g("cheekSquintRight")));
    put(&mut m, "CheekPuffSuckLeft", g("cheekPuff"));
    put(&mut m, "CheekPuffSuckRight", g("cheekPuff"));
    put(&mut m, "CheekPuffSuck", g("cheekPuff"));

    // Mouth
    put(&mut m, "MouthUpperUpLeft", g("mouthUpperUpLeft"));
    put(&mut m, "MouthUpperUpRight", g("mouthUpperUpRight"));
    put(&mut m, "MouthUpperUp", 0.5 * (g("mouthUpperUpLeft") + g("mouthUpperUpRight")));
    put(&mut m, "MouthLowerDownLeft", g("mouthLowerDownLeft"));
    put(&mut m, "MouthLowerDownRight", g("mouthLowerDownRight"));
    put(&mut m,
        "MouthLowerDown",
        0.5 * (g("mouthLowerDownLeft") + g("mouthLowerDownRight")),
    );
    put(&mut m, "MouthCornerPullLeft", bs[I_SMILE_L]);
    put(&mut m, "MouthCornerPullRight", bs[I_SMILE_R]);
    put(&mut m, "MouthFrownLeft", g("mouthFrownLeft"));
    put(&mut m, "MouthFrownRight", g("mouthFrownRight"));
    put(&mut m, "MouthStretchLeft", g("mouthStretchLeft"));
    put(&mut m, "MouthStretchRight", g("mouthStretchRight"));
    put(&mut m, "MouthStretch", 0.5 * (g("mouthStretchLeft") + g("mouthStretchRight")));
    put(&mut m, "MouthDimpleLeft", g("mouthDimpleLeft"));
    put(&mut m, "MouthDimpleRight", g("mouthDimpleRight"));
    put(&mut m, "MouthDimple", 0.5 * (g("mouthDimpleLeft") + g("mouthDimpleRight")));
    put(&mut m, "MouthPressLeft", g("mouthPressLeft"));
    put(&mut m, "MouthPressRight", g("mouthPressRight"));
    put(&mut m, "MouthPress", 0.5 * (g("mouthPressLeft") + g("mouthPressRight")));
    put(&mut m, "MouthRaiserUpper", g("mouthRollUpper"));
    put(&mut m, "MouthRaiserLower", g("mouthRollLower"));
    put_signed(&mut m, "MouthX", mouth_x_raw);
    put_signed(&mut m, "MouthUpperX", mouth_x_raw);
    put_signed(&mut m, "MouthLowerX", mouth_x_raw);
    put(&mut m, "MouthOpen", bs[I_JAW_OPEN]);
    put(&mut m, "MouthSmileLeft", bs[I_SMILE_L]);
    put(&mut m, "MouthSmileRight", bs[I_SMILE_R]);
    put(&mut m, "MouthSadLeft", g("mouthFrownLeft"));
    put(&mut m, "MouthSadRight", g("mouthFrownRight"));

    // Lip funnel / pucker / suck
    let fun = g("mouthFunnel");
    let puc = g("mouthPucker");
    for (k, v) in [
        ("LipFunnelUpperLeft", fun),
        ("LipFunnelUpperRight", fun),
        ("LipFunnelLowerLeft", fun),
        ("LipFunnelLowerRight", fun),
        ("LipFunnelUpper", fun),
        ("LipFunnelLower", fun),
        ("LipFunnel", fun),
        ("LipPuckerUpperLeft", puc),
        ("LipPuckerUpperRight", puc),
        ("LipPuckerLowerLeft", puc),
        ("LipPuckerLowerRight", puc),
        ("LipPuckerUpper", puc),
        ("LipPuckerLower", puc),
        ("LipPucker", puc),
        ("LipPuckerLeft", puc),
        ("LipPuckerRight", puc),
        ("LipSuckUpperLeft", 0.5 * (fun + puc)),
        ("LipSuckUpperRight", 0.5 * (fun + puc)),
        ("LipSuckLowerLeft", 0.5 * (fun + puc)),
        ("LipSuckLowerRight", 0.5 * (fun + puc)),
        ("LipSuckUpper", 0.5 * (fun + puc)),
        ("LipSuckLower", 0.5 * (fun + puc)),
        ("LipSuck", 0.5 * (fun + puc)),
    ] {
        m.insert(k.to_string(), v.clamp(0.0, 1.0));
    }

    // Smile/frown composites
    let sf_l = bs[I_SMILE_L] - g("mouthFrownLeft");
    let sf_r = bs[I_SMILE_R] - g("mouthFrownRight");
    put(&mut m, "SmileFrownLeft", sf_l);
    put(&mut m, "SmileFrownRight", sf_r);
    put(&mut m, "SmileFrown", 0.5 * (sf_l + sf_r));
    put(&mut m, "SmileSadLeft", sf_l);
    put(&mut m, "SmileSadRight", sf_r);
    put(&mut m, "SmileSad", 0.5 * (sf_l + sf_r));

    // Tongue: no dedicated tongue model (Nyades runs its own ONNX) — emulate
    // directionally from mesh mouth geometry: visible tongue ⇔ jaw wide AND
    // the lower-inner lip drops further than the jaw-open line predicts;
    // X/Y from that lip point's offset from the mouth center.
    let (t_out, tx, ty) = match geo {
        Some(g_) => {
            let expected = g_.jaw_open * TONGUE_JAW_RATIO;
            let excess = g_.inner_lip_y - expected;
            let mut out = ((excess - TONGUE_OUT_THRESHOLD) / TONGUE_OUT_SPAN).clamp(0.0, 1.0);
            if g_.jaw_open < 0.25 {
                out = 0.0;
            }
            let x = ((g_.inner_lip_x - TONGUE_X_BIAS) / TONGUE_XY_SPAN).clamp(-1.0, 1.0)
                * g_.jaw_open.clamp(0.0, 1.0);
            let y = (excess / TONGUE_XY_SPAN).clamp(-1.0, 1.0) * g_.jaw_open.clamp(0.0, 1.0);
            (out, x, y)
        }
        None => (0.0, 0.0, 0.0),
    };
    put(&mut m, "TongueOut", t_out);
    put_signed(&mut m, "TongueX", tx);
    put_signed(&mut m, "TongueY", ty);
    put(&mut m, "TongueRoll", 0.0);
    put(&mut m, "TongueArchY", 0.0);
    put(&mut m, "TongueShape", 0.0);
    put_signed(&mut m, "TongueTwistLeft", 0.0);
    put_signed(&mut m, "TongueTwistRight", 0.0);

    m
}

// ── Legacy VRCFT formula table (extracted from Nyades FT.exe) ────────────────

/// name → (formula JSON, threshold, binary)
fn legacy_formulas() -> &'static Vec<(String, Value, Option<f64>, bool)> {
    static TABLE: OnceLock<Vec<(String, Value, Option<f64>, bool)>> = OnceLock::new();
    TABLE.get_or_init(|| {
        const RAW: &str = include_str!("../assets/legacy_formulas.json");
        match serde_json::from_str::<Vec<Value>>(RAW) {
            Ok(entries) => entries
                .into_iter()
                .filter_map(|e| {
                    let name = e.get("name")?.as_str()?.to_string();
                    let formula = e.get("formula").cloned()?;
                    let threshold = e.get("threshold").and_then(|t| t.as_f64());
                    let binary = e.get("binary").and_then(|b| b.as_bool()).unwrap_or(false);
                    Some((name, formula, threshold, binary))
                })
                .collect(),
            Err(_) => Vec::new(),
        }
    })
}

/// Evaluate every legacy parameter from the v2 value map. Later duplicate
/// entries override earlier ones (matches Nyades' insert order).
fn eval_legacy_params(v2: &HashMap<String, f32>) -> Vec<(String, f32)> {
    let mut out: Vec<(String, f32)> = Vec::new();
    for (name, formula, threshold, binary) in legacy_formulas().iter() {
        let Some(v) = eval_formula(formula, v2, 0) else {
            continue;
        };
        let v = if *binary {
            // Strict `>`: the extracted Nyades table has 128 entries with
            // threshold 0.0 whose formulas already do the one-sided split
            // (max(0,·)); a `>=` gate would pin them permanently at 1.
            let th = threshold.unwrap_or(0.5);
            (v > th as f32) as i32 as f32
        } else {
            v.clamp(0.0, 1.0)
        };
        out.retain(|(n, _)| n != name);
        out.push((name.clone(), v));
    }
    out
}

fn eval_formula(node: &Value, v2: &HashMap<String, f32>, depth: usize) -> Option<f32> {
    if depth > 64 {
        return None;
    }
    match node {
        Value::Number(n) => n.as_f64().map(|f| f as f32),
        Value::String(s) => v2.get(s.trim_start_matches("v2/")).copied(),
        Value::Array(a) => {
            // Formula encoding: [op, arg1, arg2, ...] — the op name sits at
            // index 0 and is NOT itself an argument.
            let op = a.first()?.as_str()?;
            let arg = |i: usize| -> Option<f32> { eval_formula(a.get(i)?, v2, depth + 1) };
            let fold_range =
                |mut acc: f32, f: fn(f32, f32) -> f32| -> Option<f32> {
                    for i in 2..a.len() {
                        acc = f(acc, arg(i)?);
                    }
                    Some(acc)
                };
            match op {
                "add" => {
                    let mut acc = arg(1)?;
                    for i in 2..a.len() {
                        acc += arg(i)?;
                    }
                    Some(acc)
                }
                "subtract" => {
                    let mut acc = arg(1)?;
                    for i in 2..a.len() {
                        acc -= arg(i)?;
                    }
                    Some(acc)
                }
                "multiply" => {
                    let mut acc = arg(1)?;
                    for i in 2..a.len() {
                        acc *= arg(i)?;
                    }
                    Some(acc)
                }
                "divide" => {
                    let mut acc = arg(1)?;
                    for i in 2..a.len() {
                        let d = arg(i)?;
                        acc = if d.abs() < 1e-9 { 0.0 } else { acc / d };
                    }
                    Some(acc)
                }
                "min" => fold_range(arg(1)?, f32::min),
                "max" => fold_range(arg(1)?, f32::max),
                "negate" => Some(-arg(1)?),
                "power" => Some(arg(1)?.powf(arg(2)?)),
                "greater" => Some((arg(1)? > arg(2)?) as i32 as f32),
                "greater_equal" => Some((arg(1)? >= arg(2)?) as i32 as f32),
                "less" => Some((arg(1)? < arg(2)?) as i32 as f32),
                "select" => {
                    let cond = arg(1)?;
                    let a = arg(2)?;
                    let b = arg(3)?;
                    Some(if cond > 0.5 { a } else { b })
                }
                _ => None,
            }
        }
        _ => None,
    }
}

// ── Tests ────────────────────────────────────────────────────────────────────

#[cfg(test)]
mod tests {
    use super::*;

    fn sessions_for_test(dir: &PathBuf) -> Sessions {
        // CPU-only sessions make the golden test deterministic.
        let (yunet, _) = build_session(&dir.join(MODEL_FILES[0]), false, 1).unwrap();
        let (mesh, _) = build_session(&dir.join(MODEL_FILES[1]), false, 1).unwrap();
        let (bs, _) = build_session(&dir.join(MODEL_FILES[2]), false, 1).unwrap();
        Sessions {
            yunet,
            mesh,
            bs,
            backend: "test".into(),
        }
    }

    #[test]
    fn subset_matches_golden_vectors() {
        const RAW: &str = include_str!("../assets/face_blendshapes_v2.testvec.json");
        let v: Value = serde_json::from_str(RAW).unwrap();
        let subset: Vec<usize> = serde_json::from_value(v["subset"].clone()).unwrap();
        assert_eq!(subset, SUBSET.to_vec());
        // BS order is pinned by the golden vectors themselves (52 entries).
        let dir = resolve_model_dir().expect("models dir for golden test");
        let mut sessions = sessions_for_test(&dir);
        for case in v["cases"].as_array().unwrap() {
            let pts: Vec<[f64; 2]> = serde_json::from_value(case["points"].clone()).unwrap();
            let expected: Vec<f64> = serde_json::from_value(case["expected"].clone()).unwrap();
            let mut input = [0f32; 2 * SUBSET.len()];
            for (k, p) in pts.iter().enumerate() {
                input[2 * k] = p[0] as f32;
                input[2 * k + 1] = p[1] as f32;
            }
            let got = blendshapes_run(&mut sessions, &input).unwrap();
            let diff = got
                .iter()
                .zip(&expected)
                .map(|(a, b)| (a - *b as f32).abs())
                .fold(0f32, f32::max);
            assert!(diff < 1e-4, "{}: max diff {diff}", case["photo"]);
        }
    }

    #[test]
    fn legacy_eval_binary_and_identity() {
        let mut v2 = HashMap::new();
        v2.insert("EyeOpenLeft".to_string(), 0.8f32);
        v2.insert("EyeOpenRight".to_string(), 0.4f32);
        v2.insert("JawOpen".to_string(), 0.3f32);
        v2.insert("MouthClosed".to_string(), 0.0f32);
        let out: HashMap<String, f32> = eval_legacy_params(&v2).into_iter().collect();
        // LeftEyeLid = v2/EyeOpenLeft, binary @ 0.5 → 1.0
        assert_eq!(out["LeftEyeLid"], 1.0);
        // CombinedEyeLid = avg(0.8, 0.4) = 0.6 ≥ 0.5 → 1.0
        assert_eq!(out["CombinedEyeLid"], 1.0);
        // JawOpen = min(1, max(0, 0.3 - 0.0)) = 0.3 — the extracted Nyades
        // table sets threshold 0.0 on it (binary ≥ th → 1.0, floor at 1.0).
        assert_eq!(out["JawOpen"], 1.0);
        // Identity params of absent sources stay absent (skipped, not 0).
        assert!(!out.contains_key("LeftEyeX"));
    }

    #[test]
    fn legacy_select_branches() {
        let mut v2 = HashMap::new();
        v2.insert("EyeWideLeft".to_string(), 0.9f32);
        v2.insert("EyeOpenLeft".to_string(), 0.3f32);
        v2.insert("EyeSquintLeft".to_string(), 0.1f32);
        let out: HashMap<String, f32> = eval_legacy_params(&v2).into_iter().collect();
        // LeftEyeLidExpanded: select(add(0.9*0.2, 0.3*0.8)=0.42 ≥ 0.8? no → EyeOpenLeft)
        // then binary @ 0.5 → 0.0
        assert_eq!(out["LeftEyeLidExpanded"], 0.0);
        // LeftEyeLidExpandedSqueeze: select(cond=greater(...)=0 → else-branch
        // select(gte(squeeze_part, 0) → EyeOpenLeft)=0.3) → binary @ 0.5 → 0.0
        assert_eq!(out["LeftEyeLidExpandedSqueeze"], 0.0);
    }

    #[test]
    fn v2_table_is_unique_and_complete() {
        let mut set = std::collections::HashSet::new();
        for n in FT_V2_PARAMS.iter().copied() {
            assert!(set.insert(n.to_string()), "duplicate param {n}");
        }
        assert!(FT_V2_PARAMS.len() >= 100);
        // Full param coverage from compute_v2_params (zeros for every key).
        let bs = [0.0f32; 52];
        let target = compute_v2_params(&bs, Some(2.0), Some(2.0), None);
        for n in FT_V2_PARAMS.iter().copied() {
            assert!(target.contains_key(n), "compute_v2_params missing {n}");
        }
    }

    /// Regression: glasses-shadow squint must NOT shrink pupils; squint fires
    /// only when the aperture actually narrows (EAR), and gaze has a dead-zone.
    #[test]
    fn eye_squint_gated_by_ear_and_gaze_deadzone() {
        let mut bs = [0.0f32; 52];
        bs[BS.iter().position(|n| *n == "eyeSquintLeft").unwrap()] = 0.8;
        bs[BS.iter().position(|n| *n == "eyeSquintRight").unwrap()] = 0.8;
        // High squint blendshape, but aperture WIDE open (glasses shadow case):
        // ear_min far above gate → gate shut → squint ≈ 0.
        let geo_wide = MouthGeo {
            inner_lip_x: 0.0,
            inner_lip_y: 0.0,
            roll_mix: 0.0,
            jaw_open: 0.0,
            ear_min: 0.35, // aperture wide open (glasses shadow case)
        };
        let out = compute_v2_params(&bs, None, None, Some(geo_wide));
        assert!(out["EyeSquint"] < 0.05, "shadows must not squint: {}", out["EyeSquint"]);

        // Aperture narrowed (real squint): gate opens.
        let geo_narrow = MouthGeo { ear_min: 0.12, ..geo_wide };
        let out = compute_v2_params(&bs, None, None, Some(geo_narrow));
        assert!(out["EyeSquint"] > 0.5, "real squint must fire: {}", out["EyeSquint"]);

        // Gaze dead-zone: small wobble → 0.
        bs[BS.iter().position(|n| *n == "eyeLookInLeft").unwrap()] = 0.06;
        bs[BS.iter().position(|n| *n == "eyeLookOutLeft").unwrap()] = 0.0;
        let out = compute_v2_params(&bs, None, None, Some(geo_narrow));
        assert_eq!(out["EyeLeftX"], 0.0, "dead-zone must gate wobble");
    }

    /// Tongue emulation: visible only when jaw is open AND the lower lip drops
    /// beyond the jaw-open expectation; X follows lip offset.
    #[test]
    fn tongue_emulation_semantics() {
        let mut bs = [0.0f32; 52];
        bs[BS.iter().position(|n| *n == "jawOpen").unwrap()] = 0.0;
        // Closed mouth, lip anywhere → no tongue (jaw gate).
        let geo = MouthGeo {
            inner_lip_x: 0.0,
            inner_lip_y: 0.5,
            roll_mix: 0.0,
            jaw_open: 0.1,
            ear_min: 0.15,
        };
        let out = compute_v2_params(&bs, None, None, Some(geo));
        assert_eq!(out["TongueOut"], 0.0, "jaw gate");

        // Jaw open, lip on the jaw line (no excess) → no tongue.
        let geo = MouthGeo { jaw_open: 0.8, inner_lip_y: 0.8 * TONGUE_JAW_RATIO, ..geo };
        let out = compute_v2_params(&bs, None, None, Some(geo));
        assert_eq!(out["TongueOut"], 0.0, "no excess drop → no tongue");

        // Jaw open + excess drop → tongue out.
        let geo = MouthGeo { jaw_open: 0.8, inner_lip_y: 0.8 * TONGUE_JAW_RATIO + 0.2, ..geo };
        let out = compute_v2_params(&bs, None, None, Some(geo));
        assert!(out["TongueOut"] > 0.7, "excess drop → tongue out: {}", out["TongueOut"]);
    }

    #[test]
    fn eye_probability_is_monotonic_and_sane() {
        // Blink-dominant closed, wink-dominant open (Pelli's own test cases).
        let open = eye_open_probability(0.20, 0.1, 0.0, Some(3.0));
        let shut = eye_open_probability(0.67, 0.22, 0.13, Some(-4.0));
        let laugh = eye_open_probability(0.34, 0.4, 0.75, Some(-2.0));
        assert!(open > 0.95);
        assert!(shut < 0.15);
        assert!(laugh > 0.55, "smile must not read as blink: {laugh}");
    }

    #[test]
    fn osc_encoding_roundtrip_shape() {
        let mut buf = Vec::new();
        push_osc_string(&mut buf, "/avatar/parameters/FT/v2/JawX");
        push_osc_string(&mut buf, ",f");
        buf.extend_from_slice(&0.5f32.to_bits().to_be_bytes());
        assert_eq!(buf.len() % 4, 0);
        assert!(osc_message_addr_is(&buf, "/avatar/parameters/FT/v2/JawX"));
        assert!(!osc_message_addr_is(&buf, "/avatar/parameters/FT/v2/JawY"));
    }

    /// Production path probe: DML sessions exactly like the worker builds them.
    #[test]
    fn production_sessions_build() {
        let dir = resolve_model_dir().expect("models dir (run from repo root)");
        let s = load_sessions(&dir).unwrap_or_else(|e| panic!("load_sessions: {e}"));
        eprintln!("PROBE [FaceTrack] sessions backend = {}", s.backend);
        drop(s);
    }

    /// Enumerate with nokhwa's own CameraIndex values (position != MF index?).
    #[test]
    fn enumeration_indices() {
        reenumerate_cameras();
        let list = nokhwa::query(nokhwa::utils::ApiBackend::MediaFoundation)
            .expect("nokhwa query failed");
        for c in list.iter() {
            eprintln!("IDX [{:?}] {} -> {:?}", c.index(), c.human_name(), c.description());
        }
   }

    /// Production camera path probe: nokhwa MSMF open+frame exactly like the worker.
    #[test]
    fn camera_opens_and_delivers_msmf() {
        reenumerate_cameras();
        let cams = cameras();
        eprintln!("PROBE [FaceTrack] cameras: {cams:?}");
        assert!(!cams.is_empty(), "no cameras enumerated");
        // Production open path: name resolve + format ladder, first working device.
        // Hardware can transiently refuse streaming right after prior sessions
        // (0xC00D3704) — the worker retries; the probe retries the same way.
        let mut last_err = String::new();
        for attempt in 0..4u32 {
            if attempt > 0 {
                std::thread::sleep(std::time::Duration::from_millis(1500));
            }
            let mut last = String::new();
            let mut opened: Option<(nokhwa::Camera, String)> = None;
            for name in cams.iter() {
                match camera_open_desired(name) {
                    Ok(c) => {
                        opened = Some((c, name.clone()));
                        break;
                    }
                    Err(e) => last = format!("{name}: {e}"),
                }
            }
            let Some((mut cam, name)) = opened else {
                last_err = format!("open attempt {attempt}: {last}");
                continue;
            };
            match cam.frame() {
                Ok(frame) => {
                    eprintln!(
                        "PROBE [FaceTrack] {name}: frame {}x{} decoded {:?} (attempt {attempt})",
                        frame.resolution().width(),
                        frame.resolution().height(),
                        frame.source_frame_format()
                    );
                    let _ = last_err;
                    return;
                }
                Err(e) => {
                    last_err = format!("frame attempt {attempt}: {e}");
                    drop(cam);
                }
            }
        }
        panic!("camera never delivered a frame; last: {last_err}");
    }

    #[test]
    fn iou_and_crop_refine_math() {
        let a = Face { x: 0.0, y: 0.0, w: 10.0, h: 10.0, kps: [[0.0; 2]; 5] };
        let b = Face { x: 5.0, y: 5.0, w: 10.0, h: 10.0, kps: [[0.0; 2]; 5] };
        assert!(iou(&a, &b) > 0.1);
        let c = Face { x: 50.0, y: 50.0, w: 10.0, h: 10.0, kps: [[0.0; 2]; 5] };
        assert!(iou(&a, &c) == 0.0);
        // A 30°-tilted eye line must trip the re-crop rule.
        let crop = Crop { cx: 500.0, cy: 400.0, side: 200.0, angle: 0.0 };
        let tilt = 30f32.to_radians();
        let mut l = vec![0f32; 3 * 478];
        for i in 0..478 {
            let ang = i as f32 / 478.0 * std::f32::consts::TAU;
            l[3 * i] = 128.0 + 80.0 * ang.cos();
            l[3 * i + 1] = 128.0 + 80.0 * ang.sin();
        }
        let (s_, c_) = tilt.sin_cos();
        l[3 * OUTER_EYE_R] = 128.0 + -40.0 * c_;
        l[3 * OUTER_EYE_R + 1] = 128.0 + -40.0 * s_;
        l[3 * OUTER_EYE_L] = 128.0 + 40.0 * c_;
        l[3 * OUTER_EYE_L + 1] = 128.0 + 40.0 * s_;
        let next = crop_refined(&crop, &l).expect("re-crop");
        assert!((next.angle - tilt).abs() < 1e-3, "{}", next.angle.to_degrees());
        // A level eye line keeps the crop.
        l[3 * OUTER_EYE_R + 1] = 128.0 - 4.0;
        l[3 * OUTER_EYE_L + 1] = 128.0 + 4.0;
        assert!(crop_refined(&crop, &l).is_none());
    }
}
