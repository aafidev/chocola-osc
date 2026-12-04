// src/vr_overlay.rs
//
// Interactive SteamVR dashboard tab for Chocola, VR-styled after the desktop app.
//
// rust-openvr's safe wrapper only exposes display (no input), so the overlay is
// driven through the raw `openvr_sys` IVROverlay function table: CreateDashboardOverlay
// makes a tab in the SteamVR dashboard, mouse input method + mouse scale make the
// laser click it, and PollNextOverlayEvent feeds mouse move / button-down back for
// hit-testing. The panel is rendered as a raw RGBA image (no GL).
//
// To avoid flicker, frames are only pushed when something actually changed
// (section / hovered button / underlying data).
//
// `openvr::init` only owns the VR session token; all overlay calls go through the
// raw table. Requires SteamVR running.

use std::collections::hash_map::DefaultHasher;
use std::ffi::CString;
use std::hash::{Hash, Hasher};
use std::os::raw::{c_char, c_void};
use std::sync::atomic::{AtomicBool, AtomicU8, Ordering};
use std::sync::Mutex;
use std::thread;
use std::time::Duration;

use ab_glyph::{point, Font, FontRef, PxScale, ScaleFont};
use image::{Rgba, RgbaImage};
use once_cell::sync::Lazy;
use openvr_sys as sys;

const PANEL_W: u32 = 1024;
const PANEL_H: u32 = 640;
const RAIL_W: f32 = 200.0;
const DASH_W: u32 = 560;
const DASH_H: u32 = 440;

static FONT_DATA: Lazy<Vec<u8>> = Lazy::new(|| {
    crate::assets::read_asset(
        "fonts/extras/ttf/Inter-Regular.ttf",
        crate::assets::INTER_TTF,
    )
});

static FONT: Lazy<FontRef<'static>> = Lazy::new(|| {
    FontRef::try_from_slice(FONT_DATA.as_slice()).expect("Failed to load font")
});

#[derive(Copy, Clone, PartialEq)]
enum Section {
    Home,
    Apps,
    Spotify,
    VRChat,
}

const NAV: [(Section, &str); 4] = [
    (Section::Home, "Home"),
    (Section::Apps, "Apps"),
    (Section::Spotify, "Spotify"),
    (Section::VRChat, "VRChat"),
];

#[derive(Clone)]
enum Action {
    Switch(Section),
    SpotifyPrev,
    SpotifyToggle,
    SpotifyNext,
    SendTrackChatbox,
    ClosePanel,
    // Dashboard control-tab actions:
    OpenOn(u8), // 0 left, 1 right, 2 world
    ToggleWatch,
    PlayspaceNudge(i32), // millimetres
    PlayspaceReset,
}

struct Hit {
    x0: f32,
    y0: f32,
    x1: f32,
    y1: f32,
    action: Action,
}
impl Hit {
    fn contains(&self, x: f32, y: f32) -> bool {
        x >= self.x0 && x < self.x1 && y >= self.y0 && y < self.y1
    }
}

/// Snapshot of data drawn on the menu. Written by the GUI thread each frame.
#[derive(Default, Clone)]
pub struct Overview {
    pub time: String,
    pub weather: String,
    pub track: String,
    pub vrchat: String,
    pub user: String,
    pub apps: Vec<String>,
    pub spotify_playing: bool,
    pub spotify_progress: String,
    /// Rendered chatbox template for the "Send to chatbox" button (not hashed:
    /// it ticks every second and must not force redraws).
    pub chatbox_text: String,
}

impl Overview {
    fn hash_u64(&self) -> u64 {
        let mut h = DefaultHasher::new();
        self.time.hash(&mut h);
        self.weather.hash(&mut h);
        self.track.hash(&mut h);
        self.vrchat.hash(&mut h);
        self.user.hash(&mut h);
        self.apps.hash(&mut h);
        self.spotify_playing.hash(&mut h);
        self.spotify_progress.hash(&mut h);
        h.finish()
    }
}

static STATE: Lazy<Mutex<Overview>> = Lazy::new(|| Mutex::new(Overview::default()));
static STATUS: Lazy<Mutex<String>> = Lazy::new(|| Mutex::new("Overlay off".to_string()));
static ENABLED: AtomicBool = AtomicBool::new(false);
static RUNNING: AtomicBool = AtomicBool::new(false);
/// Where the panel is anchored: 0 = left hand, 1 = right hand, 2 = world (in front).
static ATTACH: AtomicU8 = AtomicU8::new(0);
/// Whether the hand/world panel is currently open (toggled from the dashboard
/// control tab or the panel's own close button).
static PANEL_SHOWN: AtomicBool = AtomicBool::new(false);
/// Watch mode: when hand-attached, only reveal the panel when you look at it.
static WATCH: AtomicBool = AtomicBool::new(true);

/// 0 = left hand, 1 = right hand, 2 = world.
pub fn set_attach(mode: u8) {
    ATTACH.store(mode, Ordering::Relaxed);
}
pub fn attach() -> u8 {
    ATTACH.load(Ordering::Relaxed)
}
pub fn set_panel_shown(b: bool) {
    PANEL_SHOWN.store(b, Ordering::Relaxed);
}
pub fn panel_shown() -> bool {
    PANEL_SHOWN.load(Ordering::Relaxed)
}
pub fn watch() -> bool {
    WATCH.load(Ordering::Relaxed)
}

pub fn set_overview(o: Overview) {
    *STATE.lock().unwrap() = o;
}
pub fn set_enabled(b: bool) {
    ENABLED.store(b, Ordering::Relaxed);
}
pub fn enabled() -> bool {
    ENABLED.load(Ordering::Relaxed)
}
pub fn status() -> String {
    STATUS.lock().unwrap().clone()
}
fn set_status(s: String) {
    *STATUS.lock().unwrap() = s;
}

/// Run a Spotify control async fn on a throwaway tokio runtime (matches app.rs).
fn spawn_async<F>(fut_fn: F)
where
    F: FnOnce() -> std::pin::Pin<Box<dyn std::future::Future<Output = ()>>> + Send + 'static,
{
    thread::spawn(move || {
        let rt = tokio::runtime::Runtime::new().unwrap();
        rt.block_on(fut_fn());
    });
}

/// Grab the raw IVROverlay function table. Must be called after `openvr::init`.
unsafe fn overlay_fntable() -> Option<&'static sys::VR_IVROverlay_FnTable> {
    let name = CString::new("FnTable:IVROverlay_028").unwrap();
    let mut err: sys::EVRInitError = sys::EVRInitError_VRInitError_None;
    let ptr = sys::VR_GetGenericInterface(name.as_ptr(), &mut err);
    if ptr == 0 || err != sys::EVRInitError_VRInitError_None {
        return None;
    }
    Some(&*(ptr as *const sys::VR_IVROverlay_FnTable))
}

/// Start the overlay worker thread once. Idles until `set_enabled(true)`.
pub fn spawn() {
    if RUNNING.swap(true, Ordering::SeqCst) {
        return;
    }
    thread::spawn(|| loop {
        if !enabled() {
            thread::sleep(Duration::from_millis(400));
            continue;
        }
        run_session();
    });
}

fn run_session() {
    let _ctx = match unsafe { openvr::init(openvr::ApplicationType::Overlay) } {
        Ok(c) => c,
        Err(e) => {
            set_status(format!("OpenVR init failed ({e:?}). Is SteamVR running?"));
            set_enabled(false);
            thread::sleep(Duration::from_secs(1));
            return;
        }
    };
    let ov = match unsafe { overlay_fntable() } {
        Some(t) => t,
        None => {
            set_status("IVROverlay interface unavailable".to_string());
            set_enabled(false);
            return;
        }
    };
    println!("🔧 Got VR_IVROverlay_FnTable");
    let system = _ctx.system().ok();
    // Declared after `_ctx` so it drops (restoring the floor) before shutdown.
    let mut mover = crate::playspace::Mover::new();

    // --- dashboard control tab (always available in the SteamVR dashboard) ---
    let dkey = CString::new("chocola.control").unwrap();
    let dname = CString::new("Chocola").unwrap();
    let mut dash: sys::VROverlayHandle_t = 0;
    let mut thumb: sys::VROverlayHandle_t = 0;
    // --- main hand/world menu (interactive, shown in-game) ---
    let mkey = CString::new("chocola.menu").unwrap();
    let mname = CString::new("Chocola Menu").unwrap();
    let mut main: sys::VROverlayHandle_t = 0;
    unsafe {
        if ov.CreateDashboardOverlay.unwrap()(
            dkey.as_ptr() as *mut c_char,
            dname.as_ptr() as *mut c_char,
            &mut dash,
            &mut thumb,
        ) != sys::EVROverlayError_VROverlayError_None
        {
            set_status("CreateDashboardOverlay failed".to_string());
            set_enabled(false);
            return;
        }
        ov.SetOverlayInputMethod.unwrap()(dash, sys::VROverlayInputMethod_Mouse);
        let mut ds = sys::HmdVector2_t { v: [DASH_W as f32, DASH_H as f32] };
        ov.SetOverlayMouseScale.unwrap()(dash, &mut ds);
        let icon = load_icon();
        let (iw, ih) = (icon.width(), icon.height());
        let mut ic = icon.into_raw();
        ov.SetOverlayRaw.unwrap()(thumb, ic.as_mut_ptr() as *mut c_void, iw, ih, 4);

        if ov.CreateOverlay.unwrap()(
            mkey.as_ptr() as *mut c_char,
            mname.as_ptr() as *mut c_char,
            &mut main,
        ) != sys::EVROverlayError_VROverlayError_None
        {
            set_status("CreateOverlay failed".to_string());
            set_enabled(false);
            return;
        }
        ov.SetOverlayInputMethod.unwrap()(main, sys::VROverlayInputMethod_Mouse);
        let mut ms = sys::HmdVector2_t { v: [PANEL_W as f32, PANEL_H as f32] };
        ov.SetOverlayMouseScale.unwrap()(main, &mut ms);
        ov.SetOverlayFlag.unwrap()(main, sys::VROverlayFlags_MakeOverlaysInteractiveIfVisible, true);
    }
    set_status("Ready — open SteamVR dashboard, Chocola tab".to_string());

    let mut section = Section::Home;
    let mut hover: Option<(f32, f32)> = None;
    let mut hits: Vec<Hit> = Vec::new();
    let mut last_sig: Option<(u8, i32, u64)> = None;
    let mut last_anchor: Option<(u8, u32)> = None;
    let mut last_main_vis = false;
    let mut dash_hover: Option<(f32, f32)> = None;
    let mut dash_hits: Vec<Hit> = Vec::new();
    let mut last_dash_sig: Option<(bool, bool, u8, i32, i32)> = None;

    while enabled() {
        // SteamVR shutting down: vrserver kills overlay apps that don't
        // acknowledge Quit. Restore the floor first, then exit cleanly.
        let quitting = system.as_ref().map_or(false, |s| {
            let mut quit = false;
            while let Some(ev) = s.poll_next_event() {
                if matches!(ev.event, openvr::system::Event::Quit(_)) {
                    quit = true;
                }
            }
            quit
        });
        if quitting {
            drop(mover.take());
            if let Some(s) = &system {
                s.acknowledge_quit_exiting();
            }
            set_enabled(false);
            break;
        }
        if let Some(m) = mover.as_mut() {
            m.tick();
        }
        let data = STATE.lock().unwrap().clone();
        let mode = attach();
        let dev_idx = match mode {
            0 => system.as_ref()
                .and_then(|s| s.tracked_device_index_for_controller_role(openvr::TrackedControllerRole::LeftHand))
                .map(|i| i.0).unwrap_or(u32::MAX),
            1 => system.as_ref()
                .and_then(|s| s.tracked_device_index_for_controller_role(openvr::TrackedControllerRole::RightHand))
                .map(|i| i.0).unwrap_or(u32::MAX),
            _ => u32::MAX,
        };

        // (re)anchor main overlay when hand/world target changes
        if last_anchor != Some((mode, dev_idx)) {
            unsafe {
                if mode == 2 {
                    ov.SetOverlayWidthInMeters.unwrap()(main, 0.9);
                    let mut tf = world_matrix();
                    ov.SetOverlayTransformAbsolute.unwrap()(
                        main,
                        sys::ETrackingUniverseOrigin_TrackingUniverseStanding,
                        &mut tf,
                    );
                } else if dev_idx != u32::MAX {
                    ov.SetOverlayWidthInMeters.unwrap()(main, 0.32);
                    let mut tf = hand_matrix(mode == 1);
                    ov.SetOverlayTransformTrackedDeviceRelative.unwrap()(main, dev_idx, &mut tf);
                }
            }
            last_anchor = Some((mode, dev_idx));
        }

        // --- compute main visibility (watch-gaze when hand-attached) ---
        let anchored = mode == 2 || dev_idx != u32::MAX;
        let looking = if mode != 2 && watch() && dev_idx != u32::MAX {
            match &system {
                Some(s) => {
                    let poses = s.device_to_absolute_tracking_pose(
                        openvr::TrackingUniverseOrigin::Standing, 0.0);
                    looking_at_hand(&poses, dev_idx)
                }
                None => true,
            }
        } else {
            true
        };
        let want_main = panel_shown() && anchored && looking;
        if want_main != last_main_vis {
            unsafe {
                if want_main { ov.ShowOverlay.unwrap()(main); } else { ov.HideOverlay.unwrap()(main); }
            }
            last_main_vis = want_main;
            if want_main { last_sig = None; }
        }

        // --- dashboard control tab interaction ---
        if unsafe { ov.IsDashboardVisible.unwrap()() } {
            let (mv, cl) = unsafe { poll(ov, dash, DASH_H as f32) };
            if mv.is_some() { dash_hover = mv; }
            if let Some((cx, cy)) = cl {
                if let Some(h) = dash_hits.iter().find(|h| h.contains(cx, cy)) {
                    match h.action {
                        Action::OpenOn(m) => { set_attach(m); set_panel_shown(true); }
                        Action::ClosePanel => set_panel_shown(false),
                        Action::ToggleWatch => WATCH.store(!watch(), Ordering::Relaxed),
                        Action::PlayspaceNudge(d) => crate::playspace::nudge_mm(d),
                        Action::PlayspaceReset => crate::playspace::reset(),
                        _ => {}
                    }
                    last_dash_sig = None;
                }
            }
            let dhi = dash_hover
                .and_then(|(x, y)| dash_hits.iter().position(|h| h.contains(x, y)))
                .map(|i| i as i32).unwrap_or(-1);
            let dsig = (panel_shown(), watch(), attach(), dhi, crate::playspace::applied_mm());
            if last_dash_sig != Some(dsig) {
                let (img, dh) = render_dash(dash_hover);
                dash_hits = dh;
                let (w, h) = (img.width(), img.height());
                let mut raw = img.into_raw();
                unsafe { ov.SetOverlayRaw.unwrap()(dash, raw.as_mut_ptr() as *mut c_void, w, h, 4); }
                last_dash_sig = Some(dsig);
            }
        }

        // --- main menu interaction (only while shown) ---
        if want_main {
            let (mv, cl) = unsafe { poll(ov, main, PANEL_H as f32) };
            if mv.is_some() { hover = mv; }
            if let Some((cx, cy)) = cl {
                if let Some(h) = hits.iter().find(|h| h.contains(cx, cy)) {
                    match h.action {
                        Action::Switch(s) => section = s,
                        Action::SpotifyPrev => spawn_async(|| Box::pin(crate::rspotify::prev_track())),
                        Action::SpotifyNext => spawn_async(|| Box::pin(crate::rspotify::next_track())),
                        Action::SpotifyToggle => {
                            let playing = data.spotify_playing;
                            spawn_async(move || Box::pin(crate::rspotify::toggle_playback(playing)));
                        }
                        Action::SendTrackChatbox => {
                            if !data.chatbox_text.is_empty() {
                                crate::osc::send_message_to_chat(&data.chatbox_text);
                            }
                        }
                        Action::ClosePanel => set_panel_shown(false),
                        _ => {}
                    }
                    last_sig = None;
                }
            }
            
            // --- Gesture Detection ---
            if let Some(system) = &system {
                let poses = system.device_to_absolute_tracking_pose(
                    openvr::TrackingUniverseOrigin::Standing,
                    0.0,
                );
                if let Some(gesture_value) = detect_gesture(&poses, dev_idx) {
                    // Send gesture as OSC parameter (e.g., for VRChat avatar)
                    crate::osc::send_osc_control("/avatar/parameters/HandPinch", rosc::OscType::Float(gesture_value));
                }
            }
            
            let hovered_idx = hover
                .and_then(|(x, y)| hits.iter().position(|h| h.contains(x, y)))
                .map(|i| i as i32).unwrap_or(-1);
            let sig = (section as u8, hovered_idx, data.hash_u64());
            if last_sig != Some(sig) {
                let (img, new_hits) = render(section, hover, &data);
                hits = new_hits;
                let (w, h) = (img.width(), img.height());
                let mut raw = img.into_raw();
                unsafe { ov.SetOverlayRaw.unwrap()(main, raw.as_mut_ptr() as *mut c_void, w, h, 4); }
                last_sig = Some(sig);
            }
        }

        thread::sleep(Duration::from_millis(40));
    }

    unsafe {
        ov.HideOverlay.unwrap()(main);
        ov.DestroyOverlay.unwrap()(main);
        ov.DestroyOverlay.unwrap()(thumb);
        ov.DestroyOverlay.unwrap()(dash);
    }
    set_status("Overlay off".to_string());
}

/// Drain pending overlay mouse events for one handle. Returns the latest move
/// and the latest button-down, both in top-left pixel coords (`ph` = panel height).
unsafe fn poll(
    ov: &sys::VR_IVROverlay_FnTable,
    handle: sys::VROverlayHandle_t,
    ph: f32,
) -> (Option<(f32, f32)>, Option<(f32, f32)>) {
    let mut mv = None;
    let mut cl = None;
    let mut ev: sys::VREvent_t = std::mem::zeroed();
    let sz = std::mem::size_of::<sys::VREvent_t>() as u32;
    while ov.PollNextOverlayEvent.unwrap()(handle, &mut ev, sz) {
        match ev.eventType {
            t if t == sys::EVREventType_VREvent_MouseMove as u32 => {
                let m = ev.data.mouse;
                mv = Some((m.x, ph - m.y));
            }
            t if t == sys::EVREventType_VREvent_MouseButtonDown as u32 => {
                let m = ev.data.mouse;
                cl = Some((m.x, ph - m.y));
            }
            _ => {}
        }
    }
    (mv, cl)
}

/// Watch-gaze test: true when the HMD is looking toward the hand and the hand is
/// rotated so its top faces the head (like checking a wristwatch). Fails open.
/// Also supports gaze-based selection for VR menus.
fn looking_at_hand(poses: &openvr::TrackedDevicePoses, dev_idx: u32) -> bool {
    let idx = dev_idx as usize;
    if idx >= poses.len() || !poses[0].pose_is_valid() || !poses[idx].pose_is_valid() {
        return true;
    }
    let mh = poses[0].device_to_absolute_tracking();
    let mc = poses[idx].device_to_absolute_tracking();
    let ph = [mh[0][3], mh[1][3], mh[2][3]];
    let pc = [mc[0][3], mc[1][3], mc[2][3]];
    let fwd = norm([-mh[0][2], -mh[1][2], -mh[2][2]]); // HMD forward (-Z)
    let hand_up = [mc[0][1], mc[1][1], mc[2][1]]; // controller +Y
    let head_to_hand = norm([pc[0] - ph[0], pc[1] - ph[1], pc[2] - ph[2]]);
    let hand_to_head = norm([ph[0] - pc[0], ph[1] - pc[1], ph[2] - pc[2]]);
    let gaze = dot(fwd, head_to_hand);
    let face = dot(norm(hand_up), hand_to_head);
    
    // Gaze-based selection threshold (adjustable)
    if gaze > 0.7 && face > 0.3 {
        return true; // User is looking at the hand
    }
    
    false
}

/// Gesture recognition: detect simple hand gestures (e.g., thumbs-up, pinch).
/// Returns an OSC parameter value if a gesture is detected.
fn detect_gesture(poses: &openvr::TrackedDevicePoses, dev_idx: u32) -> Option<f32> {
    let idx = dev_idx as usize;
    if idx >= poses.len() || !poses[idx].pose_is_valid() {
        return None;
    }
    
    let mc = poses[idx].device_to_absolute_tracking();
    let thumb_pos = [mc[0][3], mc[1][3], mc[2][3]];
    let index_pos = [mc[0][3] + mc[0][0], mc[1][3] + mc[1][0], mc[2][3] + mc[2][0]]; // Approximate index finger
    
    // Calculate distance between thumb and index finger (pinch gesture)
    let dx = thumb_pos[0] - index_pos[0];
    let dy = thumb_pos[1] - index_pos[1];
    let dz = thumb_pos[2] - index_pos[2];
    let distance = (dx * dx + dy * dy + dz * dz).sqrt();
    
    // Threshold for pinch gesture (adjustable)
    if distance < 0.05 {
        return Some(1.0); // Pinch detected (send OSC value 1.0)
    }
    
    None
}

fn dot(a: [f32; 3], b: [f32; 3]) -> f32 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}
fn norm(v: [f32; 3]) -> [f32; 3] {
    let l = (v[0] * v[0] + v[1] * v[1] + v[2] * v[2]).sqrt();
    if l > 1e-6 { [v[0] / l, v[1] / l, v[2] / l] } else { v }
}

// ── anchoring transforms ─────────────────────────────────────────────────────

/// World-fixed panel ~1.3 m up, 1.5 m in front of the standing origin.
fn world_matrix() -> sys::HmdMatrix34_t {
    sys::HmdMatrix34_t {
        m: [
            [1.0, 0.0, 0.0, 0.0],
            [0.0, 1.0, 0.0, 1.3],
            [0.0, 0.0, 1.0, -1.5],
        ],
    }
}

/// Wrist-style panel attached above the controller, tilted to face the user.
/// `right` mirrors the horizontal offset for the right hand.
fn hand_matrix(right: bool) -> sys::HmdMatrix34_t {
    // Pitch the panel back ~55° so it faces up toward the face when looking at
    // the back of the hand; lift it above and slightly behind the controller.
    let theta: f32 = -55f32.to_radians();
    let (s, c) = (theta.sin(), theta.cos());
    let tx = if right { -0.02 } else { 0.02 };
    sys::HmdMatrix34_t {
        m: [
            [1.0, 0.0, 0.0, tx],
            [0.0, c, -s, 0.06],
            [0.0, s, c, 0.10],
        ],
    }
}

// ── icon ──────────────────────────────────────────────────────────────────

/// Load `chocola_icon.png` (working dir or next to the exe), resize to 256x256.
/// Falls back to a drawn "C". Used as the dashboard tab thumbnail.
fn load_icon() -> RgbaImage {
    let candidates = vec![
        std::path::PathBuf::from("chocola_icon.png"),
        std::env::current_exe()
            .ok()
            .and_then(|p| p.parent().map(|d| d.join("chocola_icon.png")))
            .unwrap_or_else(|| std::path::PathBuf::from("chocola_icon.png")),
    ];

    for p in candidates {
        println!("🔍 Trying icon path: {}", p.display());
        match image::open(&p) {
            Ok(img) => {
                println!("✅ Icon loaded from: {}", p.display());
                return image::imageops::resize(
                    &img.to_rgba8(),
                    256,
                    256,
                    image::imageops::FilterType::Lanczos3,
                );
            }
            Err(e) => {
                println!("❌ Failed to load icon from {}: {}", p.display(), e);
            }
        }
    }

    // Fallback: Draw a default icon
    println!("❌ No icon found. Using fallback.");
    let mut img = RgbaImage::from_pixel(256, 256, Rgba([60, 110, 220, 255]));
    draw_text(&mut img, 60.0, 110.0, 40.0, WHITE, "C");
    img
}

// ── dashboard control tab ────────────────────────────────────────────────────

/// The control panel shown in the SteamVR dashboard: open the menu on a hand or
/// in the world, toggle watch mode, or close it — without touching the PC.
fn render_dash(hover: Option<(f32, f32)>) -> (RgbaImage, Vec<Hit>) {
    let mut img = RgbaImage::from_pixel(DASH_W, DASH_H, Rgba([BG[0], BG[1], BG[2], 255]));
    let mut hits: Vec<Hit> = Vec::new();
    let hovered = |h: &Hit| hover.map_or(false, |(x, y)| h.contains(x, y));

    draw_text(&mut img, 24.0, 18.0, 30.0, ACCENT2, "Chocola");
    draw_text(&mut img, 26.0, 54.0, 14.0, DIM, "Open menu on:");

    let mode = attach();
    let shown = panel_shown();
    // open-on buttons
    let bw = (DASH_W as f32 - 48.0 - 24.0) / 3.0;
    let opts = [(0u8, "Left hand"), (1, "Right hand"), (2, "World")];
    let mut bx = 24.0;
    for (m, label) in opts {
        let h = Hit { x0: bx, y0: 80.0, x1: bx + bw, y1: 144.0, action: Action::OpenOn(m) };
        let active = shown && mode == m;
        let bg = if active { ACCENT } else if hovered(&h) { ACCENT } else { CARD };
        fill_hit(&mut img, &h, bg);
        let est = label.chars().count() as f32 * 8.5;
        draw_text(&mut img, h.x0 + ((bw - est) / 2.0).max(8.0), 102.0, 18.0, WHITE, label);
        hits.push(h);
        bx += bw + 12.0;
    }

    // watch toggle
    let wt = Hit { x0: 24.0, y0: 168.0, x1: DASH_W as f32 - 24.0, y1: 224.0, action: Action::ToggleWatch };
    fill_hit(&mut img, &wt, if hovered(&wt) { HOVER } else { CARD });
    let ws = if watch() { "Watch mode: ON  (appears when you look)" } else { "Watch mode: OFF (always visible)" };
    draw_text(&mut img, wt.x0 + 16.0, 184.0, 18.0, if watch() { ACCENT2 } else { DIM }, ws);
    hits.push(wt);

    // playspace height: [▼ 5 cm] [▲ 5 cm] [Reset]   offset label
    let mm = crate::playspace::applied_mm();
    draw_text(&mut img, 26.0, 236.0, 14.0, DIM,
        &format!("Playspace height: {:+.1} cm", mm as f32 / 10.0));
    let pw = 110.0;
    let ps = [
        (Action::PlayspaceNudge(-50), "▼ 5 cm"),
        (Action::PlayspaceNudge(50), "▲ 5 cm"),
        (Action::PlayspaceReset, "Reset"),
    ];
    let mut px = 24.0;
    for (action, label) in ps {
        let h = Hit { x0: px, y0: 258.0, x1: px + pw, y1: 306.0, action };
        fill_hit(&mut img, &h, if hovered(&h) { HOVER } else { CARD });
        let est = label.chars().count() as f32 * 8.5;
        draw_text(&mut img, h.x0 + ((pw - est) / 2.0).max(8.0), 272.0, 17.0, WHITE, label);
        hits.push(h);
        px += pw + 12.0;
    }

    // close
    let cl = Hit { x0: 24.0, y0: 326.0, x1: DASH_W as f32 - 24.0, y1: 390.0, action: Action::ClosePanel };
    fill_hit(&mut img, &cl, if hovered(&cl) { [200, 70, 90] } else { CARD });
    draw_text(&mut img, cl.x0 + 16.0, 344.0, 19.0, WHITE, "✕  Close menu");
    hits.push(cl);

    let st = if shown { "Status: menu open" } else { "Status: menu closed" };
    draw_text(&mut img, 26.0, 406.0, 14.0, DIM, st);

    (img, hits)
}

// ── rendering ───────────────────────────────────────────────────────────────

const BG: [u8; 3] = [18, 18, 32];
const RAIL_BG: [u8; 3] = [14, 14, 26];
const CARD: [u8; 3] = [28, 28, 50];
const ACCENT: [u8; 3] = [60, 110, 220];
const ACCENT2: [u8; 3] = [150, 120, 240];
const HOVER: [u8; 3] = [44, 44, 78];
const WHITE: [u8; 3] = [225, 228, 255];
const DIM: [u8; 3] = [140, 148, 195];

fn render(section: Section, hover: Option<(f32, f32)>, o: &Overview) -> (RgbaImage, Vec<Hit>) {
    let mut img = RgbaImage::from_pixel(PANEL_W, PANEL_H, Rgba([BG[0], BG[1], BG[2], 255]));
    let mut hits: Vec<Hit> = Vec::new();
    let hovered = |h: &Hit| hover.map_or(false, |(x, y)| h.contains(x, y));

    // --- nav rail ---
    fill(&mut img, 0.0, 0.0, RAIL_W, PANEL_H as f32, RAIL_BG);
    draw_text(&mut img, 22.0, 22.0, 34.0, ACCENT2, "Chocola");
    draw_text(&mut img, 24.0, 60.0, 14.0, DIM, "OSC TOOLKIT");

    let mut y = 110.0;
    for (sec, label) in NAV {
        let h = Hit { x0: 14.0, y0: y, x1: RAIL_W - 10.0, y1: y + 56.0, action: Action::Switch(sec) };
        let active = sec == section;
        let bg = if active { ACCENT } else if hovered(&h) { HOVER } else { RAIL_BG };
        if active || hovered(&h) {
            fill_hit(&mut img, &h, bg);
        }
        if active {
            // accent bar on the left
            fill(&mut img, 14.0, y, 19.0, y + 56.0, ACCENT2);
        }
        draw_text(&mut img, h.x0 + 22.0, y + 17.0, 21.0, if active { WHITE } else { DIM }, label);
        hits.push(h);
        y += 64.0;
    }

    // --- content area ---
    let cx = RAIL_W + 30.0;
    let cw = PANEL_W as f32 - cx - 30.0;

    // header
    let title = match section {
        Section::Home => "Overview",
        Section::Apps => "Running Apps",
        Section::Spotify => "Spotify",
        Section::VRChat => "VRChat",
    };
    draw_text(&mut img, cx, 36.0, 30.0, WHITE, title);
    fill(&mut img, cx, 78.0, cx + 54.0, 82.0, ACCENT); // accent underline

    // Close button (hides the panel; reopen from the dashboard tab)
    let close = Hit { x0: PANEL_W as f32 - 60.0, y0: 22.0, x1: PANEL_W as f32 - 24.0, y1: 58.0, action: Action::ClosePanel };
    fill_hit(&mut img, &close, if hovered(&close) { [200, 70, 90] } else { CARD });
    draw_text(&mut img, close.x0 + 9.0, close.y0 + 4.0, 24.0, WHITE, "✕");
    hits.push(close);

    match section {
        Section::Home => {
            let rows = [
                ("Time", o.time.as_str()),
                ("Weather", o.weather.as_str()),
                ("Now Playing", o.track.as_str()),
                ("VRChat", o.vrchat.as_str()),
                ("User", o.user.as_str()),
            ];
            let mut yy = 104.0;
            for (label, value) in rows {
                card(&mut img, cx, yy, cw, 64.0);
                draw_text(&mut img, cx + 16.0, yy + 10.0, 14.0, DIM, label);
                let v = if value.is_empty() { "—" } else { value };
                draw_text(&mut img, cx + 16.0, yy + 30.0, 21.0, WHITE, v);
                yy += 74.0;
            }
        }
        Section::Apps => {
            if o.apps.is_empty() {
                card(&mut img, cx, 104.0, cw, 50.0);
                draw_text(&mut img, cx + 16.0, 118.0, 18.0, DIM, "No apps reported");
            } else {
                let mut yy = 104.0;
                for app in o.apps.iter().take(11) {
                    card(&mut img, cx, yy, cw, 40.0);
                    draw_text(&mut img, cx + 16.0, yy + 9.0, 18.0, WHITE, app);
                    yy += 46.0;
                }
            }
        }
        Section::Spotify => {
            // now-playing card
            card(&mut img, cx, 104.0, cw, 130.0);
            let state = if o.spotify_playing { "▶  Playing" } else { "⏸  Paused" };
            draw_text(&mut img, cx + 18.0, 118.0, 18.0, ACCENT2, state);
            let t = if o.track.is_empty() { "Nothing playing" } else { o.track.as_str() };
            draw_text(&mut img, cx + 18.0, 150.0, 23.0, WHITE, t);
            if !o.spotify_progress.is_empty() {
                draw_text(&mut img, cx + 18.0, 192.0, 17.0, DIM, &o.spotify_progress);
            }

            // transport buttons
            let by = 264.0;
            let bw = (cw - 24.0) / 3.0;
            let labels = [("Prev", Action::SpotifyPrev),
                          (if o.spotify_playing { "Pause" } else { "Play" }, Action::SpotifyToggle),
                          ("Next", Action::SpotifyNext)];
            let mut bx = cx;
            for (label, action) in labels {
                let h = Hit { x0: bx, y0: by, x1: bx + bw, y1: by + 58.0, action };
                button(&mut img, &h, label, hovered(&h));
                hits.push(h);
                bx += bw + 12.0;
            }

            // send-to-chatbox button
            let sh = Hit { x0: cx, y0: by + 74.0, x1: cx + cw, y1: by + 128.0, action: Action::SendTrackChatbox };
            button(&mut img, &sh, "Send track to VRChat chatbox", hovered(&sh));
            hits.push(sh);
        }
        Section::VRChat => {
            card(&mut img, cx, 104.0, cw, 70.0);
            draw_text(&mut img, cx + 16.0, 114.0, 14.0, DIM, "World");
            let w = if o.vrchat.is_empty() { "Not in world" } else { o.vrchat.as_str() };
            draw_text(&mut img, cx + 16.0, 136.0, 21.0, WHITE, w);

            card(&mut img, cx, 188.0, cw, 70.0);
            draw_text(&mut img, cx + 16.0, 198.0, 14.0, DIM, "User");
            let u = if o.user.is_empty() { "Not logged in" } else { o.user.as_str() };
            draw_text(&mut img, cx + 16.0, 220.0, 21.0, WHITE, u);
        }
    }

    (img, hits)
}

fn card(img: &mut RgbaImage, x: f32, y: f32, w: f32, h: f32) {
    fill(img, x, y, x + w, y + h, CARD);
}

fn button(img: &mut RgbaImage, h: &Hit, label: &str, hovered: bool) {
    fill_hit(img, h, if hovered { ACCENT } else { CARD });
    let cw = h.x1 - h.x0;
    // rough centering
    let est = label.chars().count() as f32 * 9.5;
    let tx = h.x0 + ((cw - est) / 2.0).max(10.0);
    draw_text(img, tx, h.y0 + (h.y1 - h.y0) / 2.0 - 11.0, 19.0, WHITE, label);
}

fn fill_hit(img: &mut RgbaImage, h: &Hit, color: [u8; 3]) {
    fill(img, h.x0, h.y0, h.x1, h.y1, color);
}

fn fill(img: &mut RgbaImage, x0: f32, y0: f32, x1: f32, y1: f32, color: [u8; 3]) {
    let x0 = x0.max(0.0) as u32;
    let y0 = y0.max(0.0) as u32;
    let x1 = (x1 as u32).min(PANEL_W);
    let y1 = (y1 as u32).min(PANEL_H);
    for y in y0..y1 {
        for x in x0..x1 {
            img.put_pixel(x, y, Rgba([color[0], color[1], color[2], 255]));
        }
    }
}

/// Left-to-right text rasterizer; alpha-blends glyphs onto `img`. `y` is the top.
fn draw_text(img: &mut RgbaImage, x: f32, y: f32, size: f32, color: [u8; 3], text: &str) {
    let scale = PxScale::from(size);
    let scaled = FONT.as_scaled(scale);
    let (w, h) = (img.width() as i32, img.height() as i32);
    let mut caret = x;
    let baseline = y + size * 0.8;

    for c in text.chars() {
        let mut glyph = FONT.glyph_id(c).with_scale(scale);
        glyph.position = point(caret, baseline);
        let advance = scaled.h_advance(glyph.id);

        if let Some(outline) = FONT.outline_glyph(glyph) {
            let bounds = outline.px_bounds();
            outline.draw(|gx, gy, cov| {
                let px = bounds.min.x as i32 + gx as i32;
                let py = bounds.min.y as i32 + gy as i32;
                if px < 0 || py < 0 || px >= w || py >= h {
                    return;
                }
                let p = img.get_pixel_mut(px as u32, py as u32);
                for i in 0..3 {
                    p[i] = (color[i] as f32 * cov + p[i] as f32 * (1.0 - cov)) as u8;
                }
                p[3] = 255;
            });
        }
        caret += advance;
    }
}
