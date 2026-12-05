//! WASAPI loopback → OSC loudness for the Perplexity shader Voice path.
//!
//! The shader does **not** read OSC. It reads world AudioLink (`_AudioTexture`)
//! or falls back to material `_VoiceAmp` (Animator-driven). Chocola captures
//! whatever is playing on the default output device (Spotify, YouTube, …)
//! and writes `/avatar/parameters/ChocolaAmp` (never `/Voice` — that endpoint
//! is read-only). An FX blend tree drives material `_VoiceAmp`.

use std::collections::HashMap;
use std::net::UdpSocket;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::sync::{LazyLock, Mutex};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use rosc::{decoder, encoder, OscMessage, OscPacket, OscType};
use serde::{Deserialize, Serialize};
use windows::core::GUID;
use windows::Win32::Media::Audio::{
    eCapture, eConsole, eMultimedia, eRender, IAudioCaptureClient, IAudioClient, IMMDeviceEnumerator,
    MMDeviceEnumerator, AUDCLNT_SHAREMODE_SHARED, AUDCLNT_STREAMFLAGS_LOOPBACK, DEVICE_STATE_ACTIVE,
    WAVEFORMATEX, WAVEFORMATEXTENSIBLE,
};
use windows::Win32::System::Com::{
    CoCreateInstance, CoInitializeEx, CoTaskMemFree, CoUninitialize, CLSCTX_ALL,
    COINIT_MULTITHREADED,
};

pub static ENABLED: AtomicBool = AtomicBool::new(false);
/// Last time (ms since START) a visualizer asked for the spectrum. Capture
/// also runs while this is recent, without sending OSC.
static VIS_WANTED_MS: AtomicU64 = AtomicU64::new(0);
static START: LazyLock<Instant> = LazyLock::new(Instant::now);
const VIS_LINGER_MS: u64 = 1500;
/// Current 0..1 amplitude, stored as f32 bits for the UI meter.
static LEVEL_BITS: AtomicU32 = AtomicU32::new(0);
static SESSION_GEN: AtomicU64 = AtomicU64::new(1);
static PACKETS: AtomicU64 = AtomicU64::new(0);

// ── Spectrum visualizer + Auto Tune state (UI reads these) ────────────────
/// Live spectrum: 32 log-spaced bins 0..1, smoothed for the visualizer.
static SPECTRUM: LazyLock<Mutex<[f32; 32]>> = LazyLock::new(|| Mutex::new([0.0; 32]));
/// Visualizer copy of the spectrum normalised to its recent peak, so bars
/// fill the height at any playback volume. (bins, running peak)
static VIS: Mutex<([f32; 32], f32)> = Mutex::new(([0.0; 32], 0.0));
/// Peaks below this are treated as silence rather than amplified.
const VIS_FLOOR: f32 = 0.004;
/// Final per-band drive values being sent to VRChat (for the band meters).
static BAND_OUT: LazyLock<Mutex<[f32; 4]>> = LazyLock::new(|| Mutex::new([0.0; 4]));
/// Auto Tune enable + learned adaptive gains.
static AUTOTUNE_ON: AtomicBool = AtomicBool::new(false);
static AUTOTUNE_GAIN: LazyLock<Mutex<[f32; 4]>> = LazyLock::new(|| Mutex::new([1.0; 4]));
static AUTOTUNE_MASTER: LazyLock<Mutex<f32>> = LazyLock::new(|| Mutex::new(1.0));
static AUTOTUNE_LOCKED: AtomicBool = AtomicBool::new(false);
/// Ticks with negligible adjustment — locks Auto Tune once converged.
static AT_STILL: AtomicU32 = AtomicU32::new(0);

/// Effective (gains, master) for this frame: preset values, adapted by
/// Auto Tune when enabled. Called once per packet — cheap mutex reads.
fn autotune_apply(p: &AudioPreset) -> ([f32; 4], f32) {
    if !AUTOTUNE_ON.load(Ordering::Relaxed) {
        return ([p.bass, p.low_mid, p.high_mid, p.treble], p.gain);
    }
    let g = AUTOTUNE_GAIN.lock().map(|m| *m).unwrap_or([1.0; 4]);
    let m = AUTOTUNE_MASTER.lock().map(|m| *m).unwrap_or(1.0);
    (
        [
            (p.bass * g[0]).clamp(0.0, 2.0),
            (p.low_mid * g[1]).clamp(0.0, 2.0),
            (p.high_mid * g[2]).clamp(0.0, 2.0),
            (p.treble * g[3]).clamp(0.0, 2.0),
        ],
        (p.gain * m).clamp(1.0, 10.0),
    )
}

fn now_ms() -> u64 {
    START.elapsed().as_millis() as u64
}

/// Spectrum for the music visualizer (32 bins, 0..1, smoothed) of what's
/// playing on the default output device — what you hear in your headphones —
/// regardless of the device picked for Shader Audio (often a Voicemeeter bus
/// that carries the mic). Calling this keeps its own loopback capture running
/// for a moment, so it only costs anything while a visualizer is on screen.
pub fn visualizer_spectrum() -> [f32; 32] {
    VIS_WANTED_MS.store(now_ms().max(1), Ordering::Relaxed);
    VIS.lock().map(|v| v.0).unwrap_or([0.0; 32])
}

fn vis_wanted() -> bool {
    let w = VIS_WANTED_MS.load(Ordering::Relaxed);
    w != 0 && now_ms().saturating_sub(w) < VIS_LINGER_MS
}

/// Shader Audio capture runs only for Shader Audio.
fn capture_wanted() -> bool {
    ENABLED.load(Ordering::Relaxed)
}

/// 32 log-spaced spectrum bins from an FFT magnitude buffer (128 linear bins
/// folded down). Written by the capture thread ~60 Hz: rises quickly, falls
/// smoothly, so bars move like a real analyzer instead of flickering.
pub fn publish_spectrum(mags: &[f32]) {
    if let Ok(mut s) = SPECTRUM.lock() {
        for (i, slot) in s.iter_mut().enumerate() {
            // Log-fold: bin i covers 2^((i+1)*7/32) .. 2^((i+2)*7/32) roughly.
            let lo = spectrum_bin_lo(i);
            let hi = spectrum_bin_hi(i);
            if hi <= lo {
                continue;
            }
            let mut mx = 0.0f32;
            for k in lo..hi.min(mags.len()) {
                mx = mx.max(mags[k]);
            }
            *slot = if mx > *slot { *slot + (mx - *slot) * 0.6 } else { *slot * 0.86 + mx * 0.14 };
        }
    }
}

/// Music visualizer bins from its own capture (same folding and feel as
/// `publish_spectrum`, normalised to the recent peak so bars fill the height
/// at any volume).
fn publish_vis(mags: &[f32], smooth: &mut [f32; 32]) {
    for (i, slot) in smooth.iter_mut().enumerate() {
        let (lo, hi) = (spectrum_bin_lo(i), spectrum_bin_hi(i));
        if hi <= lo {
            continue;
        }
        let mx = mags[lo..hi.min(mags.len())].iter().cloned().fold(0.0, f32::max);
        *slot = if mx > *slot { *slot + (mx - *slot) * 0.6 } else { *slot * 0.86 + mx * 0.14 };
    }
    if let Ok(mut vis) = VIS.lock() {
        // Running peak falls by half in ~2 s at 60 Hz.
        let peak = smooth.iter().cloned().fold(0.0, f32::max).max(vis.1 * 0.994);
        vis.1 = peak;
        let scale = 1.0 / peak.max(VIS_FLOOR);
        for (o, v) in vis.0.iter_mut().zip(smooth.iter()) {
            *o = (v * scale).min(1.0);
        }
    }
}
fn spectrum_bin_lo(i: usize) -> usize {
    // 128 linear bins -> 32 log groups over 2^0 .. 2^7
    let a = (i as f32 / 32.0) * 7.0;
    (2f32.powf(a) as usize).min(127)
}
fn spectrum_bin_hi(i: usize) -> usize {
    let a = ((i + 1) as f32 / 32.0) * 7.0;
    (2f32.powf(a) as usize).max(2).min(128)
}

/// UI: current spectrum snapshot (32 bins, 0..1).
pub fn spectrum() -> [f32; 32] {
    SPECTRUM.lock().map(|s| *s).unwrap_or([0.0; 32])
}
/// UI: final band drive values (Bass/LowMid/HighMid/Treble, 0..1).
pub fn band_out() -> [f32; 4] {
    BAND_OUT.lock().map(|b| *b).unwrap_or([0.0; 4])
}
/// UI: toggle Auto Tune.
pub fn set_autotune(on: bool) {
    AUTOTUNE_ON.store(on, Ordering::SeqCst);
    if on {
        AUTOTUNE_LOCKED.store(false, Ordering::SeqCst);
    }
}
pub fn autotune_on() -> bool {
    AUTOTUNE_ON.load(Ordering::Relaxed)
}
pub fn autotune_locked() -> bool {
    AUTOTUNE_LOCKED.load(Ordering::Relaxed)
}
/// UI: live-adaptive gains + master (what Auto Tune has learned so far).
pub fn autotune_values() -> ([f32; 4], f32) {
    let g = AUTOTUNE_GAIN.lock().map(|m| *m).unwrap_or([1.0; 4]);
    let m = AUTOTUNE_MASTER.lock().map(|m| *m).unwrap_or(1.0);
    (g, m)
}
/// Take what Auto Tune learned and bake it into the current preset.
pub fn bake_autotune() {
    let (g, m) = autotune_values();
    let mut p = current_preset();
    p.gain = (p.gain * m).clamp(1.0, 10.0);
    p.bass = (p.bass * g[0]).clamp(0.0, 2.0);
    p.low_mid = (p.low_mid * g[1]).clamp(0.0, 2.0);
    p.high_mid = (p.high_mid * g[2]).clamp(0.0, 2.0);
    p.treble = (p.treble * g[3]).clamp(0.0, 2.0);
    p.name = format!("{} (auto)", p.name.split(" (auto)").next().unwrap_or(&p.name));
    save_preset(&p);
}
static LAST_ERR: LazyLock<Mutex<String>> = LazyLock::new(|| Mutex::new(String::new()));
static CAPTURE_DEV: LazyLock<Mutex<String>> = LazyLock::new(|| Mutex::new(String::new()));

fn set_err(s: impl Into<String>) {
    if let Ok(mut g) = LAST_ERR.lock() {
        *g = s.into();
    }
}
fn set_dev(s: impl Into<String>) {
    if let Ok(mut g) = CAPTURE_DEV.lock() {
        *g = s.into();
    }
}

/// One-line status for the Shader Audio window.
pub fn ui_status() -> String {
    if !ENABLED.load(Ordering::Relaxed) {
        return "Idle — tick “Send desktop audio to avatar”.".into();
    }
    let err = LAST_ERR.lock().ok().map(|s| s.clone()).unwrap_or_default();
    if !err.is_empty() {
        return format!("Capture error: {err}");
    }
    let dev = CAPTURE_DEV.lock().ok().map(|s| s.clone()).unwrap_or_default();
    let pk = PACKETS.load(Ordering::Relaxed);
    let lvl = current_level();
    if pk == 0 {
        format!(
            "Opened “{}” but no loopback packets yet. Pick the device Windows volume mixer shows moving.",
            if dev.is_empty() { "default output" } else { &dev }
        )
    } else if lvl < 0.01 {
        let hint = if dev.to_lowercase().contains("voicemeeter") && !dev.to_lowercase().contains("out") {
            " That’s a Voicemeeter send. Pick “Voicemeeter Out” (mix/record) — that’s the mixed music."
        } else {
            " Music isn’t playing on this device. In Volume Mixer, see which device Spotify/Chrome uses."
        };
        format!(
            "Listening on “{}” ({pk} pkts) — silence.{hint}",
            if dev.is_empty() { "default output" } else { &dev }
        )
    } else {
        format!("Live on “{}”  ·  {:.0}%", if dev.is_empty() { "default output" } else { &dev }, lvl * 100.0)
    }
}

// ── Audio device selection ────────────────────────────────────────────────
// Empty string = default console render endpoint (Windows default output).
// Non-empty = specific device ID from enumerate_devices().
static DEVICE_ID: std::sync::LazyLock<Mutex<String>> =
    std::sync::LazyLock::new(|| Mutex::new(String::new()));

pub fn set_device_id(id: &str) {
    if let Ok(mut d) = DEVICE_ID.lock() {
        *d = id.to_string();
    }
    let path = crate::secrets::app_dir().join("audio_device.txt");
    let _ = std::fs::write(path, id);
    SESSION_GEN.fetch_add(1, Ordering::SeqCst);
}

pub fn get_device_id() -> String {
    DEVICE_ID.lock().map(|d| d.clone()).unwrap_or_default()
}

pub fn load_device_id() {
    if let Ok(id) = std::fs::read_to_string(crate::secrets::app_dir().join("audio_device.txt")) {
        if let Ok(mut d) = DEVICE_ID.lock() {
            *d = id.trim().to_string();
        }
    }
}

// ── Reactivity presets ───────────────────────────────────────────────────
/// Tuning for how captured audio maps to OSC values. Loaded live by the
/// capture loop, so slider changes apply while music is playing.
#[derive(Clone, Serialize, Deserialize)]
pub struct AudioPreset {
    pub name: String,
    pub gain: f32,
    pub attack_ms: f32,
    pub release_ms: f32,
    pub bass: f32,
    pub low_mid: f32,
    pub high_mid: f32,
    pub treble: f32,
}

/// (name, gain, attack_ms, release_ms, bass, low_mid, high_mid, treble)
const PRESET_BUILTINS: &[(&str, f32, f32, f32, f32, f32, f32, f32)] = &[
    ("Punchy", 5.5, 10.0, 120.0, 1.0, 0.9, 0.85, 0.8),
    ("Smooth", 4.0, 70.0, 450.0, 1.0, 1.0, 1.0, 1.0),
    ("Bass Boost", 6.0, 14.0, 150.0, 1.6, 1.0, 0.8, 0.7),
    ("Treble Sparkle", 5.0, 20.0, 220.0, 0.8, 0.9, 1.2, 1.5),
    ("Subtle", 2.5, 50.0, 600.0, 1.0, 1.0, 1.0, 1.0),
];

fn builtin_preset(name: &str) -> Option<AudioPreset> {
    PRESET_BUILTINS
        .iter()
        .find(|b| b.0 == name)
        .map(|b| AudioPreset {
            name: b.0.to_string(),
            gain: b.1,
            attack_ms: b.2,
            release_ms: b.3,
            bass: b.4,
            low_mid: b.5,
            high_mid: b.6,
            treble: b.7,
        })
}

fn default_preset() -> AudioPreset {
    builtin_preset("Punchy").expect("Punchy is a builtin")
}

static PRESET: LazyLock<Mutex<Option<AudioPreset>>> = LazyLock::new(|| Mutex::new(None));
static USER_PRESETS: LazyLock<Mutex<Option<Vec<AudioPreset>>>> =
    LazyLock::new(|| Mutex::new(None));
static SAVE_NAME: LazyLock<Mutex<String>> = LazyLock::new(|| Mutex::new(String::new()));

fn preset_path() -> std::path::PathBuf {
    crate::secrets::app_dir().join("shader_preset.json")
}
fn user_presets_path() -> std::path::PathBuf {
    crate::secrets::app_dir().join("shader_presets.json")
}

/// The active preset (file-cached; falls back to "Punchy").
pub fn current_preset() -> AudioPreset {
    if let Some(p) = PRESET.lock().ok().and_then(|g| g.clone()) {
        return p;
    }
    let p = std::fs::read_to_string(preset_path())
        .ok()
        .and_then(|s| serde_json::from_str(&s).ok())
        .unwrap_or_else(default_preset);
    if let Ok(mut g) = PRESET.lock() {
        *g = Some(p.clone());
    }
    p
}

pub fn save_preset(p: &AudioPreset) {
    if let Ok(mut g) = PRESET.lock() {
        *g = Some(p.clone());
    }
    if let Ok(j) = serde_json::to_string_pretty(p) {
        let _ = std::fs::write(preset_path(), j);
    }
}

fn user_presets() -> Vec<AudioPreset> {
    if let Some(v) = USER_PRESETS.lock().ok().and_then(|g| g.clone()) {
        return v;
    }
    let v: Vec<AudioPreset> = std::fs::read_to_string(user_presets_path())
        .ok()
        .and_then(|s| serde_json::from_str(&s).ok())
        .unwrap_or_default();
    if let Ok(mut g) = USER_PRESETS.lock() {
        *g = Some(v.clone());
    }
    v
}

fn store_user_presets(list: &[AudioPreset]) {
    if let Ok(mut g) = USER_PRESETS.lock() {
        *g = Some(list.to_vec());
    }
    if let Ok(j) = serde_json::to_string_pretty(list) {
        let _ = std::fs::write(user_presets_path(), j);
    }
}

pub fn preset_names() -> Vec<String> {
    let mut v: Vec<String> = PRESET_BUILTINS.iter().map(|b| b.0.to_string()).collect();
    v.extend(user_presets().into_iter().map(|p| p.name));
    v
}

pub fn apply_preset_by_name(name: &str) {
    let p = builtin_preset(name)
        .or_else(|| user_presets().into_iter().find(|u| u.name == name))
        .unwrap_or_else(default_preset);
    save_preset(&p);
}

/// Slider edits: keep builtins pristine, save under "<name> (edited)".
pub fn edit_preset_values(p: &AudioPreset) {
    let mut p = p.clone();
    if PRESET_BUILTINS.iter().any(|b| b.0 == p.name) {
        p.name = format!("{} (edited)", p.name);
    } else {
        let mut list = user_presets();
        if let Some(i) = list.iter().position(|u| u.name == p.name) {
            list[i] = p.clone();
            store_user_presets(&list);
        }
    }
    save_preset(&p);
}

pub fn is_user_preset(name: &str) -> bool {
    user_presets().iter().any(|u| u.name == name)
}

pub fn save_user_preset(name: &str, base: &AudioPreset) {
    let mut p = base.clone();
    p.name = name.to_string();
    let mut list = user_presets();
    if let Some(i) = list.iter().position(|u| u.name == name) {
        list[i] = p.clone();
    } else {
        list.push(p.clone());
    }
    store_user_presets(&list);
    save_preset(&p);
}

pub fn delete_user_preset(name: &str) {
    let mut list = user_presets();
    list.retain(|u| u.name != name);
    store_user_presets(&list);
    if current_preset().name == name {
        if let Ok(mut g) = PRESET.lock() {
            *g = None;
        }
        let _ = std::fs::remove_file(preset_path());
    }
}

pub fn get_save_name() -> String {
    SAVE_NAME.lock().map(|s| s.clone()).unwrap_or_default()
}
pub fn set_save_name(s: &str) {
    if let Ok(mut g) = SAVE_NAME.lock() {
        *g = s.to_string();
    }
}

/// Soft saturation: linear up to the 0.75 knee, tanh-compressed above.
/// Replaces the old hard clamp that pinned the amp flat at 1.0 during music.
fn soft_sat(x: f32) -> f32 {
    const KNEE: f32 = 0.75;
    if x <= KNEE {
        x
    } else {
        KNEE + (1.0 - KNEE) * ((x - KNEE) / (1.0 - KNEE)).tanh()
    }
}

/// One audio device for the UI dropdown.
/// `id` is `"R:{guid}"` (speakers, WASAPI loopback) or `"C:{guid}"` (recording / Voicemeeter mix).
pub struct AudioDevice {
    pub id: String,
    pub name: String,
    pub is_default: bool,
    pub capture: bool,
}

/// Enumerate active render (output) devices. Safe to call from UI thread.
pub fn enumerate_devices() -> Vec<AudioDevice> {
    let mut out = Vec::new();
    unsafe {
        let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
        let result = enumerate_devices_inner(&mut out);
        CoUninitialize();
        let _ = result;
    }
    out
}

unsafe fn enumerate_devices_inner(out: &mut Vec<AudioDevice>) -> windows::core::Result<()> {
    let enumerator: IMMDeviceEnumerator = CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)?;

    let default_render = enumerator
        .GetDefaultAudioEndpoint(eRender, eConsole)
        .ok()
        .and_then(|d| d.GetId().ok())
        .and_then(|id| pwstr_to_string(id.0))
        .unwrap_or_default();
    let default_capture = enumerator
        .GetDefaultAudioEndpoint(eCapture, eConsole)
        .ok()
        .and_then(|d| d.GetId().ok())
        .and_then(|id| pwstr_to_string(id.0))
        .unwrap_or_default();

    for (flow, prefix, default_id, capture) in [
        (eRender, "R:", default_render.as_str(), false),
        (eCapture, "C:", default_capture.as_str(), true),
    ] {
        let collection = enumerator.EnumAudioEndpoints(flow, DEVICE_STATE_ACTIVE)?;
        let count = collection.GetCount()?;
        for i in 0..count {
            let device = collection.Item(i)?;
            let raw = pwstr_to_string(device.GetId()?.0).unwrap_or_default();
            let name = get_device_friendly_name(&device);
            out.push(AudioDevice {
                id: format!("{prefix}{raw}"),
                name,
                is_default: raw == default_id,
                capture,
            });
        }
    }
    out.sort_by_key(|d| {
        let n = d.name.to_lowercase();
        let vm_out = d.capture && n.contains("voicemeeter") && n.contains("out");
        if vm_out && !n.contains("aux") && !n.contains("vaio3") {
            0u8
        } else if vm_out {
            1
        } else if d.capture && n.contains("voicemeeter") {
            2
        } else if d.is_default && !d.capture {
            3
        } else {
            4
        }
    });
    Ok(())
}

/// Convert a wide null-terminated string pointer to a Rust String.
/// Returns None if the pointer is null.
unsafe fn pwstr_to_string(raw: *const u16) -> Option<String> {
    if raw.is_null() {
        return None;
    }
    let mut len = 0usize;
    while *raw.add(len) != 0 {
        len += 1;
    }
    let slice = std::slice::from_raw_parts(raw, len);
    Some(String::from_utf16_lossy(slice))
}

unsafe fn get_device_friendly_name(
    device: &windows::Win32::Media::Audio::IMMDevice,
) -> String {
    use windows::Win32::UI::Shell::PropertiesSystem::{IPropertyStore, PROPERTYKEY};
    use windows::Win32::System::Com::STGM_READ;

    // PKEY_Device_FriendlyName = {a45c254e-df1c-4efd-8020-67d146a850e0}, 14
    let pkey = PROPERTYKEY {
        fmtid: windows::core::GUID::from_values(
            0xa45c254e,
            0xdf1c,
            0x4efd,
            [0x80, 0x20, 0x67, 0xd1, 0x46, 0xa8, 0x50, 0xe0],
        ),
        pid: 14,
    };

    let store: IPropertyStore = match device.OpenPropertyStore(STGM_READ) {
        Ok(s) => s,
        Err(_) => return "Unknown".into(),
    };

    let prop = match store.GetValue(&pkey as *const _) {
        Ok(p) => p,
        Err(_) => return "Unknown".into(),
    };

    // Check the PROPVARIANT type tag — must be VT_LPWSTR (31) for a string.
    let raw = prop.as_raw();
    let vt = raw.Anonymous.Anonymous.vt;
    // VT_LPWSTR = 31
    if vt != 31 {
        return format!("Unknown (vt={})", vt);
    }

    // PROPVARIANT → as_raw() → Anonymous union → Anonymous struct → Anonymous union → pwszVal
    let ptr = raw.Anonymous.Anonymous.Anonymous.pwszVal;
    pwstr_to_string(ptr).unwrap_or_else(|| "Unknown".into())
}

// ── VRChat OSC feedback (port 9001) ──────────────────────────────────────
// VRChat echoes every avatar parameter it actually has back out on 9001.
// Seeing our params echoed proves the pipeline works end-to-end; silence
// proves the avatar doesn't expose them (so no app could drive them).
static FB_LAST_SEEN_MS: AtomicU64 = AtomicU64::new(0);
static FB_VALUES: LazyLock<Mutex<HashMap<String, f32>>> =
    LazyLock::new(|| Mutex::new(HashMap::new()));

const FB_KEYS: [&str; 7] = [
    "/avatar/parameters/ChocolaAmp",
    "/avatar/parameters/audioLink_amplitude",
    "/avatar/parameters/audioLink_volume",
    "/avatar/parameters/Bass",
    "/avatar/parameters/LowMid",
    "/avatar/parameters/HighMid",
    "/avatar/parameters/Treble",
];

pub fn feedback_recent(within_ms: u64) -> bool {
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0);
    now.saturating_sub(FB_LAST_SEEN_MS.load(Ordering::Relaxed)) <= within_ms
}

pub fn feedback_value(key: &str) -> Option<f32> {
    FB_VALUES.lock().ok().and_then(|m| m.get(key).copied())
}

fn feedback_thread() {
    // 9001 is also VRChat's OSCQuery TCP port and can be held by another
    // instance/app — bind failure must NOT be terminal, or the VRChat
    // Feedback card would show "no echo" for the rest of the app's life.
    // Retry with backoff until the port frees up.
    let sock = loop {
        match UdpSocket::bind("127.0.0.1:9001") {
            Ok(s) => break s,
            Err(e) => {
                eprintln!("[ShaderAudio] feedback listener: {e} — retrying in 5s");
                std::thread::sleep(Duration::from_secs(5));
            }
        }
    };
    let mut buf = [0u8; 4096];
    loop {
        match sock.recv_from(&mut buf) {
            Ok((n, _)) => {
                if let Ok((_, OscPacket::Message(m))) = decoder::decode_udp(&buf[..n]) {
                    if FB_KEYS.contains(&m.addr.as_str()) {
                        FB_LAST_SEEN_MS.store(
                            SystemTime::now()
                                .duration_since(UNIX_EPOCH)
                                .map(|d| d.as_millis() as u64)
                                .unwrap_or(0),
                            Ordering::Relaxed,
                        );
                        if let Some(OscType::Float(v)) = m.args.first() {
                            if let Ok(mut map) = FB_VALUES.lock() {
                                map.insert(m.addr.clone(), *v);
                            }
                        }
                    }
                }
            }
            Err(_) => break,
        }
    }
}

#[allow(dead_code)]
const WAVE_FORMAT_PCM: u16 = 1;
const WAVE_FORMAT_IEEE_FLOAT: u16 = 3;
const WAVE_FORMAT_EXTENSIBLE: u16 = 0xFFFE;
#[allow(dead_code)]
const SUBTYPE_PCM: GUID = GUID::from_u128(0x00000001_0000_0010_8000_00aa00389b71);
const SUBTYPE_IEEE_FLOAT: GUID = GUID::from_u128(0x00000003_0000_0010_8000_00aa00389b71);

pub fn current_level() -> f32 {
    f32::from_bits(LEVEL_BITS.load(Ordering::Relaxed))
}

pub fn set_enabled(on: bool) {
    ENABLED.store(on, Ordering::SeqCst);
    let path = crate::secrets::app_dir().join("audiolink_osc.txt");
    let _ = std::fs::write(path, if on { "1" } else { "0" });
    SESSION_GEN.fetch_add(1, Ordering::SeqCst);
    if !on {
        LEVEL_BITS.store(0, Ordering::Relaxed);
        PACKETS.store(0, Ordering::Relaxed);
        set_err("");
        set_dev("");
    }
}

pub fn load_enabled() -> bool {
    std::fs::read_to_string(crate::secrets::app_dir().join("audiolink_osc.txt"))
        .map(|s| s.trim() == "1")
        .unwrap_or(false)
}

pub fn spawn() {
    ENABLED.store(load_enabled(), Ordering::SeqCst);
    load_device_id();
    std::thread::Builder::new()
        .name("chocola-osc-feedback".into())
        .spawn(feedback_thread)
        .expect("feedback thread");
    std::thread::Builder::new()
        .name("chocola-loopback".into())
        .spawn(capture_thread)
        .expect("loopback thread");
    std::thread::Builder::new()
        .name("chocola-music-vis".into())
        .spawn(vis_thread)
        .expect("visualizer thread");
}

/// Captures the default output device (eMultimedia, what music apps use)
/// for the music visualizer, restarting when Windows' default changes.
fn vis_thread() {
    unsafe {
        let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
    }
    let mut logged_err = String::new();
    loop {
        if !vis_wanted() {
            std::thread::sleep(Duration::from_millis(150));
            continue;
        }
        if let Err(e) = unsafe { vis_session() } {
            let msg = format!("{e}");
            if msg != logged_err {
                eprintln!("[Visualizer] capture error: {msg}");
                logged_err = msg;
            }
            std::thread::sleep(Duration::from_millis(1500));
        }
        if let Ok(mut vis) = VIS.lock() {
            *vis = ([0.0; 32], 0.0);
        }
    }
}

unsafe fn default_render_id(enumerator: &IMMDeviceEnumerator) -> Option<String> {
    let d = enumerator.GetDefaultAudioEndpoint(eRender, eMultimedia).ok()?;
    pwstr_to_string(d.GetId().ok()?.0)
}

/// Executable stem to look for, from the now-playing app ("Firefox" →
/// "firefox", "Edge" → "msedge").
fn app_exe_key(app: &str) -> Option<String> {
    let k = match app {
        "" => return None,
        "Edge" => "msedge".to_string(),
        "YouTube Music" => "youtube".to_string(),
        "Media Player" => "media".to_string(),
        "Apple Music" => "applemusic".to_string(),
        a => a.to_lowercase().replace(' ', ""),
    };
    Some(k)
}

/// Where the visualizer listens.
#[derive(Clone, Debug, PartialEq)]
enum VisTarget {
    /// The now-playing app's own audio (process loopback, Windows 10 2004+).
    /// Works whatever device it plays on — including Voicemeeter's virtual
    /// inputs, whose endpoint loopback is always silent.
    Process(u32),
    /// Endpoint loopback of an output device (fallback).
    Endpoint(String),
}

/// The audio-session process of the now-playing app (Spotify, the browser…):
/// the session with that executable, active ones first.
unsafe fn session_pid_for_app(enumerator: &IMMDeviceEnumerator, key: &str) -> Option<u32> {
    use windows::core::Interface;
    use windows::Win32::Media::Audio::{AudioSessionStateActive, IAudioSessionControl2, IAudioSessionManager2};
    let col = enumerator.EnumAudioEndpoints(eRender, DEVICE_STATE_ACTIVE).ok()?;
    let mut inactive = None;
    let mut names: std::collections::HashMap<u32, bool> = std::collections::HashMap::new();
    for i in 0..col.GetCount().ok()? {
        let Ok(dev) = col.Item(i) else { continue };
        let Ok(mgr) = dev.Activate::<IAudioSessionManager2>(CLSCTX_ALL, None) else { continue };
        let Ok(sessions) = mgr.GetSessionEnumerator() else { continue };
        for j in 0..sessions.GetCount().unwrap_or(0) {
            let Ok(ctl) = sessions.GetSession(j) else { continue };
            let Ok(ctl2) = ctl.cast::<IAudioSessionControl2>() else { continue };
            let Ok(pid) = ctl2.GetProcessId() else { continue };
            if pid == 0 {
                continue;
            }
            let is_app = *names.entry(pid).or_insert_with(|| {
                crate::win_util::exe_name(pid)
                    .and_then(|p| p.rsplit(['\\', '/']).next().map(|f| f.to_lowercase()))
                    .map_or(false, |f| f.trim_end_matches(".exe").contains(key))
            });
            if !is_app {
                continue;
            }
            if ctl.GetState().map_or(false, |s| s == AudioSessionStateActive) {
                return Some(pid);
            }
            inactive.get_or_insert(pid);
        }
    }
    inactive
}

unsafe fn vis_target(enumerator: &IMMDeviceEnumerator) -> Option<VisTarget> {
    let app = crate::player::current().map(|n| n.app).unwrap_or_default();
    if let Some(pid) = app_exe_key(&app).and_then(|k| session_pid_for_app(enumerator, &k)) {
        return Some(VisTarget::Process(pid));
    }
    default_render_id(enumerator).map(VisTarget::Endpoint)
}

#[windows::core::implement(windows::Win32::Media::Audio::IActivateAudioInterfaceCompletionHandler)]
struct ActivateDone(std::sync::mpsc::Sender<()>);

impl windows::Win32::Media::Audio::IActivateAudioInterfaceCompletionHandler_Impl for ActivateDone {
    fn ActivateCompleted(
        &self,
        _op: Option<&windows::Win32::Media::Audio::IActivateAudioInterfaceAsyncOperation>,
    ) -> windows::core::Result<()> {
        let _ = self.0.send(());
        Ok(())
    }
}

/// An IAudioClient capturing `pid`'s process tree.
unsafe fn process_loopback_client(pid: u32) -> windows::core::Result<IAudioClient> {
    use windows::core::Interface;
    use windows::Win32::Media::Audio::{
        ActivateAudioInterfaceAsync, IActivateAudioInterfaceCompletionHandler, AUDIOCLIENT_ACTIVATION_PARAMS,
        AUDIOCLIENT_ACTIVATION_PARAMS_0, AUDIOCLIENT_ACTIVATION_TYPE_PROCESS_LOOPBACK, AUDIOCLIENT_PROCESS_LOOPBACK_PARAMS,
        PROCESS_LOOPBACK_MODE_INCLUDE_TARGET_PROCESS_TREE, VIRTUAL_AUDIO_DEVICE_PROCESS_LOOPBACK,
    };
    let mut params = AUDIOCLIENT_ACTIVATION_PARAMS {
        ActivationType: AUDIOCLIENT_ACTIVATION_TYPE_PROCESS_LOOPBACK,
        Anonymous: AUDIOCLIENT_ACTIVATION_PARAMS_0 {
            ProcessLoopbackParams: AUDIOCLIENT_PROCESS_LOOPBACK_PARAMS {
                TargetProcessId: pid,
                ProcessLoopbackMode: PROCESS_LOOPBACK_MODE_INCLUDE_TARGET_PROCESS_TREE,
            },
        },
    };
    // PROPVARIANT { vt: VT_BLOB, blob: { cbSize, pBlobData } } laid out by hand
    // (windows-core keeps its raw PROPVARIANT private).
    #[repr(C)]
    struct BlobVariant {
        vt: u16,
        r1: u16,
        r2: u16,
        r3: u16,
        cb: u32,
        data: *mut u8,
    }
    let var = BlobVariant {
        vt: 65, // VT_BLOB
        r1: 0,
        r2: 0,
        r3: 0,
        cb: std::mem::size_of::<AUDIOCLIENT_ACTIVATION_PARAMS>() as u32,
        data: &mut params as *mut _ as *mut u8,
    };
    let (tx, rx) = std::sync::mpsc::channel();
    let handler: IActivateAudioInterfaceCompletionHandler = ActivateDone(tx).into();
    let op = ActivateAudioInterfaceAsync(
        VIRTUAL_AUDIO_DEVICE_PROCESS_LOOPBACK,
        &IAudioClient::IID,
        Some(&var as *const BlobVariant as *const windows::core::PROPVARIANT),
        &handler,
    )?;
    rx.recv_timeout(Duration::from_secs(5))
        .map_err(|_| windows::core::Error::from(windows::Win32::Foundation::E_FAIL))?;
    let mut hr = windows::core::HRESULT(0);
    let mut unk: Option<windows::core::IUnknown> = None;
    op.GetActivateResult(&mut hr, &mut unk)?;
    hr.ok()?;
    unk.ok_or_else(|| windows::core::Error::from(windows::Win32::Foundation::E_FAIL))?.cast()
}

unsafe fn vis_session() -> windows::core::Result<()> {
    use windows::Win32::Media::Audio::{AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM, AUDCLNT_STREAMFLAGS_EVENTCALLBACK};
    use windows::Win32::System::Threading::{CreateEventW, WaitForSingleObject};
    let enumerator: IMMDeviceEnumerator = CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)?;
    let target = vis_target(&enumerator).ok_or_else(|| windows::core::Error::from(windows::Win32::Foundation::E_FAIL))?;

    let event = CreateEventW(None, false, false, None)?;
    let (client, channels, bits, block, sample_rate, is_float, label) = match &target {
        VisTarget::Process(pid) => {
            let client = process_loopback_client(*pid)?;
            // Process loopback has no mix format; ask for 48 kHz stereo float.
            let fmt = WAVEFORMATEX {
                wFormatTag: WAVE_FORMAT_IEEE_FLOAT as u16,
                nChannels: 2,
                nSamplesPerSec: 48_000,
                nAvgBytesPerSec: 48_000 * 8,
                nBlockAlign: 8,
                wBitsPerSample: 32,
                cbSize: 0,
            };
            client.Initialize(
                AUDCLNT_SHAREMODE_SHARED,
                AUDCLNT_STREAMFLAGS_LOOPBACK | AUDCLNT_STREAMFLAGS_EVENTCALLBACK | AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM,
                200_000,
                0,
                &fmt,
                None,
            )?;
            let exe = crate::win_util::exe_name(*pid).and_then(|p| p.rsplit('\\').next().map(String::from)).unwrap_or_default();
            (client, 2usize, 32u16, 8usize, 48_000u32, true, format!("{exe} (pid {pid})"))
        }
        VisTarget::Endpoint(id) => {
            let device = enumerator.GetDevice(windows::core::PCWSTR(windows::core::HSTRING::from(id.as_str()).as_ptr()))?;
            let client: IAudioClient = device.Activate(CLSCTX_ALL, None)?;
            let mix = client.GetMixFormat()?;
            let fmt = *mix;
            let is_float = is_float_format(mix);
            let init = client.Initialize(
                AUDCLNT_SHAREMODE_SHARED,
                AUDCLNT_STREAMFLAGS_LOOPBACK | AUDCLNT_STREAMFLAGS_EVENTCALLBACK,
                200_000,
                0,
                mix,
                None,
            );
            CoTaskMemFree(Some(mix as *const _ as *const std::ffi::c_void));
            init?;
            (
                client,
                fmt.nChannels.max(1) as usize,
                fmt.wBitsPerSample,
                fmt.nBlockAlign as usize,
                fmt.nSamplesPerSec,
                is_float,
                get_device_friendly_name(&device),
            )
        }
    };
    client.SetEventHandle(event)?;
    let capture: IAudioCaptureClient = client.GetService()?;
    client.Start()?;
    println!("[Visualizer] Listening to {label}");

    let mut samples: Vec<f32> = Vec::with_capacity(FFT_N * 4);
    let mut owned: Vec<u8> = Vec::new();
    let mut smooth = [0.0f32; 32];
    let mut last = Instant::now();
    let mut checked = Instant::now();
    let mut got_audio = Instant::now();
    let result = loop {
        if !vis_wanted() {
            break Ok(());
        }
        // Follow the music: another app started playing, or the default changed.
        if checked.elapsed() >= Duration::from_secs(2) {
            checked = Instant::now();
            if vis_target(&enumerator).map_or(false, |t| t != target) {
                break Ok(());
            }
        }
        WaitForSingleObject(event, 50);
        loop {
            let mut data: *mut u8 = std::ptr::null_mut();
            let (mut frames, mut flags) = (0u32, 0u32);
            match capture.GetBuffer(&mut data, &mut frames, &mut flags, None, None) {
                Ok(()) if frames > 0 && !data.is_null() => {
                    owned.clear();
                    owned.extend_from_slice(std::slice::from_raw_parts(data, frames as usize * block));
                    let _ = capture.ReleaseBuffer(frames);
                    got_audio = Instant::now();
                    if flags & 1 != 0 {
                        samples.extend(std::iter::repeat(0.0).take(frames as usize));
                    } else {
                        decode_mono(&owned, channels, bits, is_float, &mut samples);
                    }
                }
                Ok(()) => {
                    let _ = capture.ReleaseBuffer(0);
                    break;
                }
                Err(e) => {
                    let _ = client.Stop();
                    let _ = windows::Win32::Foundation::CloseHandle(event);
                    return Err(e);
                }
            }
        }
        if last.elapsed() >= Duration::from_millis(16) {
            last = Instant::now();
            if samples.len() > FFT_N {
                let excess = samples.len() - FFT_N;
                samples.drain(..excess);
            }
            if samples.len() >= FFT_N {
                let (_, mags) = analyze_bands(&samples[..FFT_N], sample_rate);
                samples.clear();
                publish_vis(&mags, &mut smooth);
            } else if got_audio.elapsed() > Duration::from_millis(200) {
                // Process loopback sends nothing while the app is silent: let the bars fall.
                publish_vis(&[0.0; SPEC_BINS], &mut smooth);
            }
        }
    };
    let _ = client.Stop();
    let _ = windows::Win32::Foundation::CloseHandle(event);
    result
}

fn capture_thread() {
    loop {
        if !capture_wanted() {
            LEVEL_BITS.store(0, Ordering::Relaxed);
            std::thread::sleep(Duration::from_millis(200));
            continue;
        }
        match run_session() {
            Ok(()) => {
                std::thread::sleep(Duration::from_millis(200));
            }
            Err(e) => {
                let code = e.code().0 as u32;
                let msg = if code == 0x8889000A {
                    "0x8889000A device in use (exclusive/KS). Pick “Voicemeeter Out” (mix/record), not a hardware speaker Voicemeeter already owns.".to_string()
                } else {
                    format!("{e}")
                };
                eprintln!("[ShaderAudio] capture error: {msg}");
                set_err(msg);
                std::thread::sleep(Duration::from_millis(800));
            }
        }
    }
}

fn run_session() -> windows::core::Result<()> {
    unsafe {
        CoInitializeEx(None, COINIT_MULTITHREADED).ok()?;
    }
    let result = unsafe { run_session_inner() };
    unsafe {
        CoUninitialize();
    }
    result
}

unsafe fn run_session_inner() -> windows::core::Result<()> {
    let enumerator: IMMDeviceEnumerator = CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)?;

    let wanted_raw = get_device_id();
    let (want_capture, wanted_id) = if let Some(rest) = wanted_raw.strip_prefix("C:") {
        (true, rest)
    } else if let Some(rest) = wanted_raw.strip_prefix("R:") {
        (false, rest)
    } else {
        (false, wanted_raw.as_str())
    };

    let device = if wanted_id.is_empty() {
        enumerator.GetDefaultAudioEndpoint(eRender, eConsole)?
    } else {
        let flow = if want_capture { eCapture } else { eRender };
        let collection = enumerator.EnumAudioEndpoints(flow, DEVICE_STATE_ACTIVE)?;
        let count = collection.GetCount()?;
        let mut found = None;
        for i in 0..count {
            let d = collection.Item(i)?;
            let id = pwstr_to_string(d.GetId()?.0).unwrap_or_default();
            if id == wanted_id {
                found = Some(d);
                break;
            }
        }
        match found {
            Some(d) => d,
            None => {
                eprintln!("[ShaderAudio] Device '{wanted_id}' not found, falling back to default render");
                enumerator.GetDefaultAudioEndpoint(eRender, eConsole)?
            }
        }
    };
    let device_name = get_device_friendly_name(&device);
    let client: IAudioClient = device.Activate(CLSCTX_ALL, None)?;

    let mix = client.GetMixFormat()?;
    if mix.is_null() {
        return Err(windows::core::Error::from(
            windows::Win32::Foundation::E_FAIL,
        ));
    }
    let fmt = *mix;
    let channels = fmt.nChannels.max(1) as usize;
    let bits = fmt.wBitsPerSample;
    let tag = fmt.wFormatTag;
    let block = fmt.nBlockAlign as usize;
    let sample_rate = fmt.nSamplesPerSec;
    let is_float = is_float_format(mix);

    let flags = if want_capture && !wanted_id.is_empty() {
        0
    } else {
        AUDCLNT_STREAMFLAGS_LOOPBACK
    };
    let hns = 1_000_000i64;
    client.Initialize(
        AUDCLNT_SHAREMODE_SHARED,
        flags,
        hns,
        0,
        mix,
        None,
    )?;

    let capture: IAudioCaptureClient = client.GetService()?;
    client.Start()?;
    set_err("");
    set_dev(device_name.clone());
    PACKETS.store(0, Ordering::Relaxed);
    let gen = SESSION_GEN.load(Ordering::Relaxed);
    println!(
        "[ShaderAudio] Loopback started on '{}' ({} Hz, {} ch, {}-bit, {})",
        if device_name.is_empty() {
            "default device"
        } else {
            &device_name
        },
        sample_rate,
        channels,
        bits,
        if is_float { "float" } else { "pcm" }
    );

    let socket = UdpSocket::bind("127.0.0.1:0").ok();
    if socket.is_none() {
        set_err("could not bind UDP socket for OSC");
    }
    let mut env = 0.0f32;
    let mut env_t = Instant::now();
    let mut band_env = [0.0f32; 4];
    let mut last_send = Instant::now();
    let mut sample_buf: Vec<f32> = Vec::with_capacity(FFT_N * 4);
    let mut owned: Vec<u8> = Vec::new();

    while capture_wanted() && SESSION_GEN.load(Ordering::Relaxed) == gen {
        let mut data: *mut u8 = std::ptr::null_mut();
        let mut frames: u32 = 0;
        let mut flags: u32 = 0;
        match capture.GetBuffer(&mut data, &mut frames, &mut flags, None, None) {
            Ok(()) if !data.is_null() && frames > 0 => {
                PACKETS.fetch_add(1, Ordering::Relaxed);
                let bytes = frames as usize * block;
                owned.clear();
                owned.extend_from_slice(std::slice::from_raw_parts(data, bytes));
                let _ = capture.ReleaseBuffer(frames);
                let silent = flags & 1 != 0;
                let rms = if silent {
                    0.0
                } else {
                    rms_from_bytes(&owned, channels, bits, is_float, tag)
                };
                if !silent {
                    decode_mono(&owned, channels, bits, is_float, &mut sample_buf);
                }
                // Time-constant envelope: dt-based, so packet timing jitter
                // can't change the feel (old code stepped per-packet → choppy).
                let now = Instant::now();
                let dt = now
                    .duration_since(env_t)
                    .as_secs_f32()
                    .clamp(0.001, 0.1);
                env_t = now;
                let p = current_preset();
                let attack = (-dt / (p.attack_ms / 1000.0).max(0.001)).exp();
                let release = (-dt / (p.release_ms / 1000.0).max(0.001)).exp();
                if rms > env {
                    env = env * attack + rms * (1.0 - attack);
                } else {
                    env = env * release;
                }
                let (gains, master) = autotune_apply(&p);
                let amp = soft_sat(env * master).clamp(0.0, 1.0);
                LEVEL_BITS.store(amp.to_bits(), Ordering::Relaxed);

                if last_send.elapsed() >= Duration::from_millis(16) {
                    last_send = Instant::now();
                    // Fresh window: if a backlog built up, keep only the most
                    // recent FFT_N samples (old code analyzed stale audio).
                    if sample_buf.len() > FFT_N {
                        let excess = sample_buf.len() - FFT_N;
                        sample_buf.drain(..excess);
                    }
                    let (raw, mags) = if sample_buf.len() >= FFT_N {
                        let buf: Vec<f32> = sample_buf.drain(..FFT_N).collect();
                        analyze_bands(&buf, sample_rate)
                    } else {
                        ([amp, amp * 0.7, amp * 0.5, amp * 0.35], [0.0f32; SPEC_BINS])
                    };
                    publish_spectrum(&mags);

                    // ── Auto Tune: learn the material, adapt gains ──────
                    // Target: with music playing, each band's drive should sit
                    // near ~0.7. A band consistently low → ease its gain up;
                    // pinning at the top → ease down. Locks when converged.
                    if AUTOTUNE_ON.load(Ordering::Relaxed)
                        && !AUTOTUNE_LOCKED.load(Ordering::Relaxed)
                    {
                        let (mut atg, mut atm) = autotune_values();
                        let step = 1.0 - (-0.5 * dt).exp(); // ~0.5 s time constant
                        let mut moved = 0.0f32;
                        for b in 0..4 {
                            // Only adapt on real signal in this band.
                            if band_env[b] < 0.05 {
                                continue;
                            }
                            let target = 0.70;
                            let err = target - (band_env[b] * atg[b]).min(1.0);
                            let adj = err * step * 0.5;
                            atg[b] = (atg[b] + adj).clamp(0.3, 3.0);
                            moved += adj.abs();
                        }
                        // Master: pull overall drive toward 0.75.
                        if amp > 0.02 {
                            let err = 0.75 - amp;
                            let adj = err * step * 0.3;
                            atm = (atm + adj).clamp(0.5, 4.0);
                            moved += adj.abs();
                        }
                        if let Ok(mut g) = AUTOTUNE_GAIN.lock() {
                            *g = atg;
                        }
                        if let Ok(mut m) = AUTOTUNE_MASTER.lock() {
                            *m = atm;
                        }
                        // Converged when adjustments stay tiny for a while.
                        if moved < 0.001 {
                            AT_STILL.fetch_add(1, Ordering::Relaxed);
                            if AT_STILL.load(Ordering::Relaxed) > 600 {
                                AUTOTUNE_LOCKED.store(true, Ordering::SeqCst);
                            }
                        } else {
                            AT_STILL.store(0, Ordering::Relaxed);
                        }
                    }
                    // Per-band envelope with the same attack/release feel,
                    // then gains (preset × autotune), then soft saturation.
                    for b in 0..4 {
                        let g = if raw[b] > band_env[b] { attack } else { release };
                        band_env[b] = band_env[b] * g + raw[b] * (1.0 - g);
                    }
                    let bands = [
                        soft_sat(band_env[0] * gains[0]).clamp(0.0, 1.0),
                        soft_sat(band_env[1] * gains[1]).clamp(0.0, 1.0),
                        soft_sat(band_env[2] * gains[2]).clamp(0.0, 1.0),
                        soft_sat(band_env[3] * gains[3]).clamp(0.0, 1.0),
                    ];
                    if let Ok(mut bo) = BAND_OUT.lock() {
                        *bo = bands;
                    }
                    // Visualizer-only capture must not drive the avatar.
                    if ENABLED.load(Ordering::Relaxed) {
                        if let Some(ref sock) = socket {
                            send_all(sock, amp, rms.max(amp * 0.5), bands);
                        }
                    }
                }
            }
            Ok(()) => {
                let _ = capture.ReleaseBuffer(0);
                std::thread::sleep(Duration::from_millis(8));
            }
            Err(_) => {
                std::thread::sleep(Duration::from_millis(8));
            }
        }
    }

    let _ = client.Stop();
    CoTaskMemFree(Some(mix as *const _ as *const std::ffi::c_void));
    LEVEL_BITS.store(0, Ordering::Relaxed);
    if let Ok(mut sp) = SPECTRUM.lock() {
        *sp = [0.0; 32];
    }
    if let Some(ref sock) = socket {
        send_amp(sock, 0.0);
    }
    println!("[ShaderAudio] Loopback stopped.");
    Ok(())
}

fn is_float_format(mix: *const WAVEFORMATEX) -> bool {
    unsafe {
        let fmt = *mix;
        if fmt.wFormatTag == WAVE_FORMAT_IEEE_FLOAT {
            return true;
        }
        if fmt.wFormatTag == WAVE_FORMAT_EXTENSIBLE && fmt.cbSize >= 22 {
            let ext = mix as *const WAVEFORMATEXTENSIBLE;
            let sub = (*ext).SubFormat;
            return sub == SUBTYPE_IEEE_FLOAT;
        }
        false
    }
}

fn rms_from_bytes(bytes: &[u8], channels: usize, bits: u16, is_float: bool, tag: u16) -> f32 {
    let _ = tag;
    let frame_bytes = ((bits as usize + 7) / 8) * channels;
    if frame_bytes == 0 || bytes.len() < frame_bytes {
        return 0.0;
    }
    let frames = bytes.len() / frame_bytes;
    let mut sum = 0.0f64;
    let mut n = 0u32;
    for i in 0..frames {
        let off = i * frame_bytes;
        let mut acc = 0.0f32;
        for ch in 0..channels {
            let s = sample_at(&bytes[off..], ch, bits, is_float);
            acc += s;
        }
        let m = acc / channels as f32;
        sum += (m as f64) * (m as f64);
        n += 1;
    }
    if n == 0 {
        0.0
    } else {
        (sum / n as f64).sqrt() as f32
    }
}

fn sample_at(frame: &[u8], ch: usize, bits: u16, is_float: bool) -> f32 {
    match (is_float, bits) {
        (true, 32) => {
            let o = ch * 4;
            if o + 4 > frame.len() {
                return 0.0;
            }
            f32::from_le_bytes(frame[o..o + 4].try_into().unwrap_or([0; 4]))
        }
        (false, 24) => {
            let o = ch * 3;
            if o + 3 > frame.len() {
                return 0.0;
            }
            let v = frame[o] as i32
                | ((frame[o + 1] as i32) << 8)
                | ((frame[o + 2] as i32) << 16);
            let v = if v & 0x800000 != 0 { v | !0xFFFFFF } else { v };
            v as f32 / 8388608.0
        }
        (false, 16) => {
            let o = ch * 2;
            if o + 2 > frame.len() {
                return 0.0;
            }
            i16::from_le_bytes(frame[o..o + 2].try_into().unwrap_or([0; 2])) as f32 / 32768.0
        }
        (false, 32) => {
            let o = ch * 4;
            if o + 4 > frame.len() {
                return 0.0;
            }
            i32::from_le_bytes(frame[o..o + 4].try_into().unwrap_or([0; 4])) as f32 / 2147483648.0
        }
        _ => 0.0,
    }
}

fn send_amp(sock: &UdpSocket, amp: f32) {
    send_all(sock, amp, amp, [0.0; 4]);
}

/// Send every param AudioLink-OSC-style avatars and Poiyomi/LilToon
/// equalizer avatars listen for. Loose datagrams (proven with VRChat),
/// one tick = 7 tiny packets on loopback — negligible at 60 Hz.
fn send_all(sock: &UdpSocket, amp: f32, rms: f32, bands: [f32; 4]) {
    let mk = |addr: String, val: f32| OscMessage {
        addr,
        args: vec![OscType::Float(val)],
    };
    let msgs = vec![
        mk("/avatar/parameters/ChocolaAmp".to_string(), amp),
        // AudioLink's standard OSC params (amplitude/volume carry the master level).
        mk("/avatar/parameters/audioLink_amplitude".to_string(), amp),
        mk("/avatar/parameters/audioLink_volume".to_string(), rms),
        // Band params used by OSC-AL (KiwiFemboy) and SelfAudiolink (JuzoVR)
        // reference implementations for Poiyomi/LilToon + AudioLink avatars.
        mk("/avatar/parameters/Bass".to_string(), bands[0]),
        mk("/avatar/parameters/LowMid".to_string(), bands[1]),
        mk("/avatar/parameters/HighMid".to_string(), bands[2]),
        mk("/avatar/parameters/Treble".to_string(), bands[3]),
    ];
    for msg in msgs {
        if let Ok(buf) = encoder::encode(&OscPacket::Message(msg)) {
            let _ = sock.send_to(&buf, "127.0.0.1:9000");
        }
    }
}

// ── Decode + FFT band analysis ──────────────────────────────────────────

const FFT_N: usize = 512;

fn decode_mono(bytes: &[u8], channels: usize, bits: u16, is_float: bool, out: &mut Vec<f32>) {
    let frame_bytes = ((bits as usize + 7) / 8) * channels;
    if frame_bytes == 0 || bytes.len() < frame_bytes {
        return;
    }
    let frames = bytes.len() / frame_bytes;
    // Skip a few frames so the loopback position never lingers mid-packet.
    for i in (0..frames).step_by(1) {
        let off = i * frame_bytes;
        let frame = &bytes[off..];
        let mut acc = 0.0f32;
        for ch in 0..channels {
            acc += sample_at(frame, ch, bits, is_float);
        }
        out.push(acc / channels as f32);
    }
}

/// Simple radix-2 iterative FFT (in-place, bit-reversed order).
fn fft(re: &mut [f32], im: &mut [f32]) {
    let n = re.len();
    debug_assert!(n.is_power_of_two());
    // Bit-reversal permutation.
    let mut j = 0usize;
    for i in 1..n {
        let mut bit = n >> 1;
        while j & bit != 0 {
            j ^= bit;
            bit >>= 1;
        }
        j ^= bit;
        if i < j {
            re.swap(i, j);
            im.swap(i, j);
        }
    }
    // Butterfly stages.
    let mut len = 2usize;
    while len <= n {
        let ang = -2.0 * std::f32::consts::PI / len as f32;
        let (wr, wi) = (ang.cos(), ang.sin());
        let half = len / 2;
        let mut i = 0usize;
        while i < n {
            let mut cur = (1.0f32, 0.0f32);
            for k in 0..half {
                let a = i + k;
                let b = i + k + half;
                let (u_re, u_im) = (re[a], im[a]);
                let (v_re, v_im) = (
                    re[b] * cur.0 - im[b] * cur.1,
                    re[b] * cur.1 + im[b] * cur.0,
                );
                re[a] = u_re + v_re;
                im[a] = u_im + v_im;
                re[b] = u_re - v_re;
                im[b] = u_im - v_im;
                let (n_re, n_im) = (cur.0 * wr - cur.1 * wi, cur.0 * wi + cur.1 * wr);
                cur = (n_re, n_im);
            }
            i += len;
        }
        len <<= 1;
    }
}

/// Number of linear magnitude bins kept for the visualizer / Auto Tune.
pub const SPEC_BINS: usize = 128;

/// FFT the window and return (bands, linear magnitudes).
/// `bands` = Bass / LowMid / HighMid / Treble normalized 0..1;
/// `mags`  = SPEC_BINS linear magnitudes (log-folded for the visualizer).
fn analyze_bands(samples: &[f32], sample_rate: u32) -> ([f32; 4], [f32; SPEC_BINS]) {
    let n = samples.len();
    let mut mags = [0.0f32; SPEC_BINS];
    if n < 64 {
        return ([0.0; 4], mags);
    }
    let mut re = vec![0.0f32; n];
    let mut im = vec![0.0f32; n];
    // Hann window.
    for (i, s) in samples.iter().enumerate() {
        let w = 0.5 - 0.5 * (2.0 * std::f32::consts::PI * i as f32 / (n - 1) as f32).cos();
        re[i] = s * w;
    }
    fft(&mut re, &mut im);

    // Linear magnitude bins for the visualizer (0 .. Nyquist, capped 0..1).
    let half = n / 2;
    let step = (half.max(1) as f32 / SPEC_BINS as f32).max(1.0);
    for i in 0..SPEC_BINS {
        let k0 = (i as f32 * step) as usize;
        let k1 = ((i + 1) as f32 * step) as usize;
        let k1 = k1.min(half);
        if k1 <= k0 {
            continue;
        }
        let mut sum = 0.0f64;
        for k in k0..k1 {
            sum += ((re[k] * re[k] + im[k] * im[k]) as f64).sqrt();
        }
        let m = (sum / (k1 - k0) as f64) as f32;
        mags[i] = (m / (n as f32 * 0.25) * 6.0).clamp(0.0, 1.0);
    }

    let nyquist = sample_rate as f32 / 2.0;
    let bin_hz = sample_rate as f32 / n as f32;
    let freqs = [
        (20.0f32, 150.0f32),    // Bass
        (150.0, 400.0),         // LowMid
        (400.0, 1200.0),        // HighMid
        (1200.0, nyquist.min(8000.0)), // Treble
    ];
    let mut out = [0.0f32; 4];
    for (b, (lo, hi)) in freqs.iter().enumerate() {
        let i0 = ((lo / bin_hz) as usize).max(1);
        let i1 = ((hi / bin_hz) as usize).min(n / 2);
        if i1 <= i0 {
            continue;
        }
        let mut sum = 0.0f64;
        for k in i0..i1 {
            sum += ((re[k] * re[k] + im[k] * im[k]) as f64).sqrt();
        }
        let mag = (sum / (i1 - i0) as f64) as f32;
        // Normalize against the window's DC-ish scale (~n/4 for Hann).
        out[b] = (mag / (n as f32 * 0.25) * 6.0).clamp(0.0, 1.0);
    }
    (out, mags)
}

/// Peak loopback level on every active output device over ~0.7 s each, to
/// see where audio actually plays: `cargo test probe_outputs -- --ignored --nocapture`.
#[cfg(test)]
mod probe {
    use super::*;

    #[test]
    #[ignore]
    fn probe_outputs() {
        unsafe {
            let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
            crate::player::hub_set_media(crate::media::get_current_media());
            println!("media session: {:?}", crate::media::get_current_media());
            let en: IMMDeviceEnumerator = CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL).unwrap();
            let def = default_render_id(&en).unwrap_or_default();
            println!("visualizer target: {:?} (default {def})", vis_target(&en));
            {
                use windows::core::Interface;
                use windows::Win32::Media::Audio::{IAudioSessionControl2, IAudioSessionManager2};
                let col = en.EnumAudioEndpoints(eRender, DEVICE_STATE_ACTIVE).unwrap();
                for i in 0..col.GetCount().unwrap() {
                    let d = col.Item(i).unwrap();
                    let name = get_device_friendly_name(&d);
                    let Ok(mgr) = d.Activate::<IAudioSessionManager2>(CLSCTX_ALL, None) else { continue };
                    let Ok(se) = mgr.GetSessionEnumerator() else { continue };
                    for j in 0..se.GetCount().unwrap_or(0) {
                        let c = se.GetSession(j).unwrap();
                        let c2: IAudioSessionControl2 = c.cast().unwrap();
                        let pid = c2.GetProcessId().unwrap_or(0);
                        println!("  session on {name}: pid {pid} {:?} state {:?}", crate::win_util::exe_name(pid).map(|p| p.rsplit('\\').next().unwrap_or("").to_string()), c.GetState().map(|s| s.0));
                    }
                }
            }
            for flow in [eRender, eCapture] {
            println!("--- {} ---", if flow == eRender { "outputs (loopback)" } else { "recording devices" });
            let col = en.EnumAudioEndpoints(flow, DEVICE_STATE_ACTIVE).unwrap();
            for i in 0..col.GetCount().unwrap() {
                let d = col.Item(i).unwrap();
                let id = pwstr_to_string(d.GetId().unwrap().0).unwrap_or_default();
                let name = get_device_friendly_name(&d);
                let r = (|| -> windows::core::Result<(f32, u64, u64)> {
                    let client: IAudioClient = d.Activate(CLSCTX_ALL, None)?;
                    let mix = client.GetMixFormat()?;
                    let fmt = *mix;
                    let float = is_float_format(mix);
                    let fl = if flow == eRender { AUDCLNT_STREAMFLAGS_LOOPBACK } else { 0 };
                    client.Initialize(AUDCLNT_SHAREMODE_SHARED, fl, 1_000_000, 0, mix, None)?;
                    let cap: IAudioCaptureClient = client.GetService()?;
                    client.Start()?;
                    let t = Instant::now();
                    let (mut peak, mut packets, mut silent) = (0f32, 0u64, 0u64);
                    let mut buf = Vec::new();
                    while t.elapsed() < Duration::from_millis(700) {
                        let mut data: *mut u8 = std::ptr::null_mut();
                        let (mut frames, mut flags) = (0u32, 0u32);
                        if cap.GetBuffer(&mut data, &mut frames, &mut flags, None, None).is_ok() && frames > 0 && !data.is_null() {
                            packets += 1;
                            if flags & 1 != 0 { silent += 1; }
                            let bytes = std::slice::from_raw_parts(data, frames as usize * fmt.nBlockAlign as usize).to_vec();
                            let _ = cap.ReleaseBuffer(frames);
                            buf.clear();
                            decode_mono(&bytes, fmt.nChannels as usize, fmt.wBitsPerSample, float, &mut buf);
                            peak = buf.iter().fold(peak, |m, v| m.max(v.abs()));
                        } else {
                            std::thread::sleep(Duration::from_millis(5));
                        }
                    }
                    let _ = client.Stop();
                    Ok((peak, packets, silent))
                })();
                println!("{} {name}: {r:?}", if id == def { "*" } else { " " });
            }
            }
        }
    }

    /// `CHOCOLA_PROBE_PID=<pid> cargo test probe_process -- --ignored --nocapture`
    #[test]
    #[ignore]
    fn probe_process() {
        unsafe {
            let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
            let pid: u32 = std::env::var("CHOCOLA_PROBE_PID").unwrap().parse().unwrap();
            let client = process_loopback_client(pid).unwrap();
            let fmt = WAVEFORMATEX { wFormatTag: 3, nChannels: 2, nSamplesPerSec: 48_000, nAvgBytesPerSec: 384_000, nBlockAlign: 8, wBitsPerSample: 32, cbSize: 0 };
            use windows::Win32::Media::Audio::{AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM, AUDCLNT_STREAMFLAGS_EVENTCALLBACK};
            client.Initialize(AUDCLNT_SHAREMODE_SHARED, AUDCLNT_STREAMFLAGS_LOOPBACK | AUDCLNT_STREAMFLAGS_EVENTCALLBACK | AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM, 200_000, 0, &fmt, None).unwrap();
            let ev = windows::Win32::System::Threading::CreateEventW(None, false, false, None).unwrap();
            client.SetEventHandle(ev).unwrap();
            let cap: IAudioCaptureClient = client.GetService().unwrap();
            client.Start().unwrap();
            let t = Instant::now();
            let (mut peak, mut frames_total) = (0f32, 0u64);
            let mut buf = Vec::new();
            while t.elapsed() < Duration::from_secs(3) {
                windows::Win32::System::Threading::WaitForSingleObject(ev, 50);
                loop {
                    let mut data: *mut u8 = std::ptr::null_mut();
                    let (mut frames, mut flags) = (0u32, 0u32);
                    if cap.GetBuffer(&mut data, &mut frames, &mut flags, None, None).is_err() || frames == 0 { let _ = cap.ReleaseBuffer(0); break; }
                    frames_total += frames as u64;
                    let bytes = std::slice::from_raw_parts(data, frames as usize * 8).to_vec();
                    let _ = cap.ReleaseBuffer(frames);
                    buf.clear();
                    decode_mono(&bytes, 2, 32, true, &mut buf);
                    peak = buf.iter().fold(peak, |m, v| m.max(v.abs()));
                }
            }
            println!("process {pid}: frames {frames_total}, peak {peak}");
        }
    }
}
