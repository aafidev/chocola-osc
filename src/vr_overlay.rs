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
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::Duration;

use ab_glyph::{point, Font, FontRef, PxScale, ScaleFont};
use eframe::egui::Color32;
use image::RgbaImage;
use once_cell::sync::Lazy;
use openvr_sys as sys;

use crate::theme::ThemeId;

const PANEL_W: u32 = 1024;
const PANEL_H: u32 = 640;
const RAIL_W: f32 = 220.0;
const DASH_W: u32 = 560;
const DASH_H: u32 = 440;

/// The shared fallback chain (Inter, Nerd icons, system CJK/symbol fonts).
static FONTS: Lazy<Vec<FontRef<'static>>> = Lazy::new(|| {
    crate::fonts::CHAIN
        .iter()
        .filter_map(|f| FontRef::try_from_slice_and_index(f.data, f.index).ok())
        .collect()
});

static ICON: Lazy<RgbaImage> = Lazy::new(load_icon);

#[derive(Copy, Clone, PartialEq)]
enum Section {
    Home,
    Music,
    Height,
    Apps,
}

const NAV: [(Section, &str, &str); 4] = [
    (Section::Home, "\u{F02DC}", "Home"),
    (Section::Music, "\u{F075A}", "Music"),
    (Section::Height, "\u{F0E79}", "Height"),
    (Section::Apps, "\u{F003B}", "Apps"),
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
    PlayspaceSet(i32),   // millimetres
    PlayspaceReset,
    /// Move continuously while the trigger is held (+1 up, -1 down).
    PlayspaceHold(i32),
}

#[derive(Copy, Clone, Debug)]
struct R {
    x: f32,
    y: f32,
    w: f32,
    h: f32,
}
impl R {
    fn new(x: f32, y: f32, w: f32, h: f32) -> Self {
        R { x, y, w, h }
    }
    fn contains(&self, x: f32, y: f32) -> bool {
        x >= self.x && x < self.x + self.w && y >= self.y && y < self.y + self.h
    }
    fn cx(&self) -> f32 {
        self.x + self.w / 2.0
    }
    fn cy(&self) -> f32 {
        self.y + self.h / 2.0
    }
}

struct Hit {
    r: R,
    action: Action,
}
impl Hit {
    fn contains(&self, x: f32, y: f32) -> bool {
        self.r.contains(x, y)
    }
}

/// Snapshot of data drawn on the menu. Written by the GUI thread each frame.
#[derive(Default, Clone)]
pub struct Overview {
    /// Desktop theme, so the VR panels match the app.
    pub theme: ThemeId,
    pub clock: String,
    pub date: String,
    pub weather_temp: String,
    pub weather_place: String,
    pub weather_desc: String,
    pub track: Option<crate::chatbox::Track>,
    /// Where transport buttons go (the source being shown).
    pub source: crate::player::Source,
    /// Cover of the playing track (key changes per track).
    pub art: Option<(String, std::sync::Arc<RgbaImage>)>,
    pub world: String,
    pub user: String,
    pub friends_online: usize,
    pub apps: Vec<String>,
    /// Rendered chatbox template for the "Send to chatbox" button (not hashed:
    /// it ticks every second and must not force redraws).
    pub chatbox_text: String,
}

impl Overview {
    fn hash_u64(&self) -> u64 {
        let mut h = DefaultHasher::new();
        self.theme.hash(&mut h);
        self.clock.hash(&mut h);
        self.date.hash(&mut h);
        self.weather_temp.hash(&mut h);
        self.weather_place.hash(&mut h);
        self.weather_desc.hash(&mut h);
        if let Some(t) = &self.track {
            t.title.hash(&mut h);
            t.artist.hash(&mut h);
            t.playing.hash(&mut h);
            (t.position_s as u64).hash(&mut h);
            (t.duration_s as u64).hash(&mut h);
        }
        self.art.as_ref().map(|a| &a.0).hash(&mut h);
        self.world.hash(&mut h);
        self.user.hash(&mut h);
        self.friends_online.hash(&mut h);
        self.apps.hash(&mut h);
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
    let mut last_sig: Option<(u8, i32, u64, i32, bool, u64, Option<i32>)> = None;
    let mut last_anchor: Option<(u8, u32)> = None;
    let mut last_main_vis = false;
    let mut dash_hover: Option<(f32, f32)> = None;
    let mut dash_hits: Vec<Hit> = Vec::new();
    let mut last_dash_sig: Option<(bool, bool, u8, i32, i32, ThemeId, Option<i32>)> = None;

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
        if let Some(s) = &system {
            crate::ha_bridge::sample(s);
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
            let ptr = unsafe { poll(ov, dash, DASH_H as f32) };
            if ptr.moved.is_some() { dash_hover = ptr.moved; }
            if ptr.left { dash_hover = None; }
            track_hold(&ptr, &dash_hits);
            if let Some((cx, cy)) = ptr.pressed {
                if let Some(h) = dash_hits.iter().find(|h| h.contains(cx, cy)) {
                    match h.action {
                        Action::OpenOn(m) => { set_attach(m); set_panel_shown(true); }
                        Action::ClosePanel => set_panel_shown(false),
                        Action::ToggleWatch => WATCH.store(!watch(), Ordering::Relaxed),
                        ref a => playspace_click(a),
                    }
                    last_dash_sig = None;
                }
            }
            let dhi = dash_hover
                .and_then(|(x, y)| dash_hits.iter().position(|h| h.contains(x, y)))
                .map(|i| i as i32).unwrap_or(-1);
            let dsig = (panel_shown(), watch(), attach(), dhi, crate::playspace::applied_mm(), data.theme, crate::playspace::holding());
            if last_dash_sig != Some(dsig) {
                let (img, dh) = render_dash(dash_hover, data.theme);
                dash_hits = dh;
                let (w, h) = (img.width(), img.height());
                let mut raw = img.into_raw();
                unsafe { ov.SetOverlayRaw.unwrap()(dash, raw.as_mut_ptr() as *mut c_void, w, h, 4); }
                last_dash_sig = Some(dsig);
            }
        }

        // --- main menu interaction (only while shown) ---
        if want_main {
            let ptr = unsafe { poll(ov, main, PANEL_H as f32) };
            if ptr.moved.is_some() { hover = ptr.moved; }
            if ptr.left { hover = None; }
            track_hold(&ptr, &hits);
            if let Some((cx, cy)) = ptr.pressed {
                if let Some(h) = hits.iter().find(|h| h.contains(cx, cy)) {
                    match h.action {
                        Action::Switch(s) => section = s,
                        Action::SpotifyPrev | Action::SpotifyNext | Action::SpotifyToggle => {
                            use crate::player::Cmd;
                            let playing = data.track.as_ref().map_or(false, |t| t.playing);
                            let cmd = match h.action {
                                Action::SpotifyPrev => Cmd::Prev,
                                Action::SpotifyNext => Cmd::Next,
                                _ => Cmd::TogglePlay,
                            };
                            crate::player::send(data.source, cmd, playing);
                        }
                        Action::SendTrackChatbox => {
                            if !data.chatbox_text.is_empty() {
                                crate::osc::send_message_to_chat(&data.chatbox_text);
                            }
                        }
                        Action::ClosePanel => set_panel_shown(false),
                        ref a => playspace_click(a),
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
            // Live visualizer only while the Music page shows a playing track.
            let vis = (section == Section::Music && data.track.as_ref().map_or(false, |t| t.playing))
                .then(crate::loopback::visualizer_spectrum);
            let vis_sig = vis.map_or(0, |b| {
                let mut h = DefaultHasher::new();
                b.iter().for_each(|v| ((v * 40.0) as u8).hash(&mut h));
                h.finish()
            });
            let sig = (
                section as u8,
                hovered_idx,
                data.hash_u64(),
                crate::playspace::applied_mm(),
                crate::playspace::connected(),
                vis_sig,
                crate::playspace::holding(),
            );
            if last_sig != Some(sig) {
                let (img, new_hits) = render(section, hover, &data, vis.as_ref());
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
    crate::ha_bridge::session_end();
    set_status("Overlay off".to_string());
}

/// Drain pending overlay mouse events for one handle. Returns the latest move
/// and the latest button-down, both in top-left pixel coords (`ph` = panel height).
/// Laser input on an overlay since the last call (panel pixel coordinates).
#[derive(Default)]
struct Pointer {
    moved: Option<(f32, f32)>,
    pressed: Option<(f32, f32)>,
    released: bool,
    /// The laser left the overlay.
    left: bool,
}

unsafe fn poll(ov: &sys::VR_IVROverlay_FnTable, handle: sys::VROverlayHandle_t, ph: f32) -> Pointer {
    let mut p = Pointer::default();
    let mut ev: sys::VREvent_t = std::mem::zeroed();
    let sz = std::mem::size_of::<sys::VREvent_t>() as u32;
    while ov.PollNextOverlayEvent.unwrap()(handle, &mut ev, sz) {
        let m = ev.data.mouse;
        match ev.eventType {
            t if t == sys::EVREventType_VREvent_MouseMove as u32 => p.moved = Some((m.x, ph - m.y)),
            t if t == sys::EVREventType_VREvent_MouseButtonDown as u32 => p.pressed = Some((m.x, ph - m.y)),
            t if t == sys::EVREventType_VREvent_MouseButtonUp as u32 => p.released = true,
            t if t == sys::EVREventType_VREvent_FocusLeave as u32 => p.left = true,
            _ => {}
        }
    }
    p
}

/// Hold-to-move bookkeeping shared by the panel and the dashboard tab:
/// pressing a hold button starts moving; releasing, leaving the overlay, or
/// sliding off the button stops.
fn track_hold(p: &Pointer, hits: &[Hit]) {
    let on_hold = |x: f32, y: f32| hits.iter().any(|h| matches!(h.action, Action::PlayspaceHold(_)) && h.contains(x, y));
    if let Some((x, y)) = p.pressed {
        if let Some(Action::PlayspaceHold(d)) = hits.iter().find(|h| h.contains(x, y)).map(|h| h.action.clone()) {
            crate::playspace::start_hold(d);
        }
    }
    let slid_off = p.moved.map_or(false, |(x, y)| !on_hold(x, y));
    if crate::playspace::holding().is_some() && (p.released || p.left || slid_off) {
        crate::playspace::stop_hold();
    }
}

/// Click actions shared by the panel and the dashboard tab.
fn playspace_click(a: &Action) {
    match a {
        Action::PlayspaceNudge(d) => crate::playspace::nudge_mm(*d),
        Action::PlayspaceSet(mm) => crate::playspace::set_target_mm(*mm),
        Action::PlayspaceReset => crate::playspace::reset(),
        _ => {}
    }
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

/// `chocola_icon.png` (working dir, next to the exe, else the embedded copy)
/// at 256x256. Used as the dashboard thumbnail and the panel logo.
fn load_icon() -> RgbaImage {
    let files = [
        Some(std::path::PathBuf::from("chocola_icon.png")),
        std::env::current_exe().ok().and_then(|p| p.parent().map(|d| d.join("chocola_icon.png"))),
    ];
    let decoded = files
        .iter()
        .flatten()
        .find_map(|p| image::open(p).ok())
        .or_else(|| image::load_from_memory(crate::assets::ICON_PNG).ok());
    match decoded {
        Some(img) => image::imageops::resize(&img.to_rgba8(), 256, 256, image::imageops::FilterType::Lanczos3),
        None => {
            println!("❌ Chocola icon unavailable");
            RgbaImage::from_pixel(256, 256, image::Rgba([232, 140, 160, 255]))
        }
    }
}

// ── palette ────────────────────────────────────────────────────────────────

type Rgb = [u8; 3];

fn rgb(c: Color32) -> Rgb {
    [c.r(), c.g(), c.b()]
}
fn mix(a: Rgb, b: Rgb, t: f32) -> Rgb {
    let m = |i: usize| (a[i] as f32 + (b[i] as f32 - a[i] as f32) * t).round() as u8;
    [m(0), m(1), m(2)]
}
fn luma(c: Rgb) -> f32 {
    0.299 * c[0] as f32 + 0.587 * c[1] as f32 + 0.114 * c[2] as f32
}

/// The desktop theme mapped onto the VR panels.
struct Pal {
    bg: Rgb,
    rail: Rgb,
    card: Rgb,
    hover: Rgb,
    accent: Rgb,
    accent_hover: Rgb,
    on_accent: Rgb,
    text: Rgb,
    dim: Rgb,
    muted: Rgb,
    track: Rgb,
    danger: Rgb,
}

impl Pal {
    fn of(id: ThemeId) -> Self {
        let t = id.colors();
        let (card, text, accent) = (rgb(t.card), rgb(t.text), rgb(t.accent));
        Pal {
            bg: rgb(t.bg),
            rail: rgb(t.chrome),
            card,
            hover: mix(card, text, 0.12),
            accent,
            accent_hover: mix(accent, [255, 255, 255], 0.15),
            on_accent: if luma(accent) > 150.0 { [24, 20, 24] } else { [255, 255, 255] },
            text,
            dim: rgb(t.text_dim),
            muted: rgb(t.text_muted),
            track: mix(card, text, 0.18),
            danger: [214, 72, 96],
        }
    }
}

#[derive(Copy, Clone, PartialEq)]
enum Kind {
    Plain,
    Accent,
    Danger,
}

// ── canvas: anti-aliased shapes + text on RGBA ─────────────────────────────

struct Canvas {
    img: RgbaImage,
    hits: Vec<Hit>,
    hover: Option<(f32, f32)>,
    p: Pal,
}

fn font_for(c: char) -> &'static FontRef<'static> {
    FONTS.iter().find(|f| f.glyph_id(c).0 != 0).unwrap_or(&FONTS[0])
}

fn text_width(size: f32, s: &str) -> f32 {
    s.chars().map(|c| font_for(c).as_scaled(PxScale::from(size)).h_advance(font_for(c).glyph_id(c))).sum()
}

/// `s` shortened with "…" so it fits in `max_w` pixels.
fn fit(size: f32, s: &str, max_w: f32) -> String {
    if text_width(size, s) <= max_w {
        return s.to_string();
    }
    let mut out: String = s.to_string();
    while !out.is_empty() && text_width(size, &format!("{out}…")) > max_w {
        out.pop();
    }
    format!("{}…", out.trim_end())
}

impl Canvas {
    fn new(w: u32, h: u32, hover: Option<(f32, f32)>, theme: ThemeId) -> Self {
        Canvas { img: RgbaImage::new(w, h), hits: Vec::new(), hover, p: Pal::of(theme) }
    }

    fn finish(self) -> (RgbaImage, Vec<Hit>) {
        (self.img, self.hits)
    }

    /// Source-over blend of `c` at coverage `a` (output is straight alpha).
    fn blend(&mut self, x: i32, y: i32, c: Rgb, a: f32) {
        if a <= 0.0 || x < 0 || y < 0 || x >= self.img.width() as i32 || y >= self.img.height() as i32 {
            return;
        }
        let px = self.img.get_pixel_mut(x as u32, y as u32);
        if a >= 0.999 {
            *px = image::Rgba([c[0], c[1], c[2], 255]);
            return;
        }
        let da = px[3] as f32 / 255.0;
        let oa = a + da * (1.0 - a);
        for i in 0..3 {
            px[i] = ((c[i] as f32 * a + px[i] as f32 * da * (1.0 - a)) / oa).round() as u8;
        }
        px[3] = (oa * 255.0).round() as u8;
    }

    /// Anti-aliased rounded rectangle via signed distance.
    fn rect(&mut self, r: R, radius: f32, c: Rgb) {
        let rad = radius.min(r.w.min(r.h) / 2.0);
        let (hx, hy) = (r.w / 2.0 - rad, r.h / 2.0 - rad);
        for y in r.y.floor() as i32..(r.y + r.h).ceil() as i32 {
            for x in r.x.floor() as i32..(r.x + r.w).ceil() as i32 {
                let qx = (x as f32 + 0.5 - r.cx()).abs() - hx;
                let qy = (y as f32 + 0.5 - r.cy()).abs() - hy;
                let d = qx.max(0.0).hypot(qy.max(0.0)) + qx.max(qy).min(0.0) - rad;
                self.blend(x, y, c, (0.5 - d).clamp(0.0, 1.0));
            }
        }
    }

    fn circle(&mut self, cx: f32, cy: f32, rad: f32, c: Rgb) {
        self.rect(R::new(cx - rad, cy - rad, rad * 2.0, rad * 2.0), rad, c);
    }

    /// The Chocola icon clipped to a circle.
    fn logo(&mut self, x: f32, y: f32, size: u32) {
        let small = image::imageops::resize(&*ICON, size, size, image::imageops::FilterType::Triangle);
        let rad = size as f32 / 2.0;
        for (ix, iy, px) in small.enumerate_pixels() {
            let d = (ix as f32 + 0.5 - rad).hypot(iy as f32 + 0.5 - rad) - rad;
            let a = (0.5 - d).clamp(0.0, 1.0) * px[3] as f32 / 255.0;
            self.blend(x as i32 + ix as i32, y as i32 + iy as i32, [px[0], px[1], px[2]], a);
        }
    }

    /// `img` scaled into `r` with rounded corners (resized copies are cached
    /// per key, since the panel redraws often while music plays).
    fn image(&mut self, key: &str, img: &RgbaImage, r: R, radius: f32) {
        static CACHE: Mutex<Vec<(String, u32, Arc<RgbaImage>)>> = Mutex::new(Vec::new());
        let size = r.w.round() as u32;
        let scaled = {
            let mut cache = CACHE.lock().unwrap_or_else(|e| e.into_inner());
            match cache.iter().find(|(k, s, _)| k == key && *s == size) {
                Some((_, _, i)) => i.clone(),
                None => {
                    // Centre square crop, so video thumbnails aren't squashed.
                    let side = img.width().min(img.height());
                    let crop = image::imageops::crop_imm(img, (img.width() - side) / 2, (img.height() - side) / 2, side, side);
                    let i = Arc::new(image::imageops::resize(&*crop, size, size, image::imageops::FilterType::Triangle));
                    cache.push((key.to_string(), size, i.clone()));
                    if cache.len() > 4 {
                        cache.remove(0);
                    }
                    i
                }
            }
        };
        let rad = radius.min(r.w / 2.0);
        let (hx, hy) = (r.w / 2.0 - rad, r.h / 2.0 - rad);
        for (ix, iy, px) in scaled.enumerate_pixels() {
            let (x, y) = (r.x + ix as f32 + 0.5, r.y + iy as f32 + 0.5);
            let qx = (x - r.cx()).abs() - hx;
            let qy = (y - r.cy()).abs() - hy;
            let d = qx.max(0.0).hypot(qy.max(0.0)) + qx.max(qy).min(0.0) - rad;
            let a = (0.5 - d).clamp(0.0, 1.0) * px[3] as f32 / 255.0;
            self.blend(r.x as i32 + ix as i32, r.y as i32 + iy as i32, [px[0], px[1], px[2]], a);
        }
    }

    /// Cover art, or a note on a tile when there is none.
    fn cover(&mut self, o: &Overview, r: R, radius: f32) {
        match &o.art {
            Some((key, img)) => self.image(key, img, r, radius),
            None => {
                let (c, m) = (self.p.hover, self.p.muted);
                self.rect(r, radius, c);
                self.text_center(r.cx(), r.cy(), r.h * 0.38, m, "\u{F075A}");
            }
        }
    }

    /// Spectrum bars filling `r`.
    fn bars(&mut self, r: R, bins: &[f32; 32]) {
        let n = bins.len() as f32;
        let gap = 5.0;
        let bw = (r.w - gap * (n - 1.0)) / n;
        let (a, b) = (self.p.accent, mix(self.p.accent, self.p.text, 0.55));
        for (i, v) in bins.iter().enumerate() {
            let h = (v.clamp(0.0, 1.0).sqrt() * r.h).max(4.0);
            let c = mix(a, b, i as f32 / (n - 1.0));
            self.rect(R::new(r.x + i as f32 * (bw + gap), r.y + r.h - h, bw, h), bw / 2.0, c);
        }
    }

    /// Text with its baseline at `base`; returns the advance width.
    fn text_base(&mut self, x: f32, base: f32, size: f32, c: Rgb, s: &str) -> f32 {
        let scale = PxScale::from(size);
        let mut caret = x;
        for ch in s.chars() {
            let font = font_for(ch);
            let mut glyph = font.glyph_id(ch).with_scale(scale);
            glyph.position = point(caret, base);
            caret += font.as_scaled(scale).h_advance(glyph.id);
            if let Some(outline) = font.outline_glyph(glyph) {
                let b = outline.px_bounds();
                let mut cov_px = Vec::new();
                outline.draw(|gx, gy, cov| cov_px.push((b.min.x as i32 + gx as i32, b.min.y as i32 + gy as i32, cov)));
                for (px, py, cov) in cov_px {
                    self.blend(px, py, c, cov.min(1.0));
                }
            }
        }
        caret - x
    }

    /// Text whose capitals are vertically centred on `cy`.
    fn text(&mut self, x: f32, cy: f32, size: f32, c: Rgb, s: &str) -> f32 {
        self.text_base(x, cy + size * 0.30, size, c, s)
    }

    fn text_center(&mut self, cx: f32, cy: f32, size: f32, c: Rgb, s: &str) {
        let w = text_width(size, s);
        self.text(cx - w / 2.0, cy, size, c, s);
    }

    fn text_right(&mut self, right: f32, cy: f32, size: f32, c: Rgb, s: &str) {
        let w = text_width(size, s);
        self.text(right - w, cy, size, c, s);
    }

    /// Text shortened with "…" to fit `max_w`.
    fn text_fit(&mut self, x: f32, cy: f32, size: f32, c: Rgb, s: &str, max_w: f32) {
        let s = fit(size, s, max_w);
        self.text(x, cy, size, c, &s);
    }

    fn overline(&mut self, x: f32, cy: f32, c: Rgb, s: &str) {
        self.text(x, cy, 15.0, c, s);
    }

    fn progress(&mut self, r: R, frac: f32) {
        let t = self.p.track;
        let a = self.p.accent;
        self.rect(r, r.h / 2.0, t);
        let w = (r.w * frac.clamp(0.0, 1.0)).max(r.h);
        self.rect(R::new(r.x, r.y, w, r.h), r.h / 2.0, a);
    }

    /// Registers a click target; true when the laser is over it.
    fn hit(&mut self, r: R, action: Action) -> bool {
        let hovered = self.hover.map_or(false, |(x, y)| r.contains(x, y));
        self.hits.push(Hit { r, action });
        hovered
    }

    fn button_bg(&mut self, r: R, radius: f32, action: Action, kind: Kind) -> Rgb {
        let hovered = self.hit(r, action);
        let p = &self.p;
        let (bg, fg) = match (kind, hovered) {
            (Kind::Accent, false) => (p.accent, p.on_accent),
            (Kind::Accent, true) => (p.accent_hover, p.on_accent),
            (Kind::Danger, true) => (p.danger, [255, 255, 255]),
            (_, true) => (p.hover, p.text),
            (_, false) => (p.card, p.text),
        };
        self.rect(r, radius, bg);
        fg
    }

    fn button(&mut self, r: R, action: Action, kind: Kind, size: f32, label: &str) {
        let fg = self.button_bg(r, 18.0, action, kind);
        self.text_center(r.cx(), r.cy(), size, fg, label);
    }

    fn icon_button(&mut self, cx: f32, cy: f32, rad: f32, action: Action, kind: Kind, icon: &str) {
        let r = R::new(cx - rad, cy - rad, rad * 2.0, rad * 2.0);
        let fg = self.button_bg(r, rad, action, kind);
        self.text_center(cx, cy, rad * 0.9, fg, icon);
    }

    /// Pill switch (track + knob), drawn at `x`, centred on `cy`.
    fn switch(&mut self, x: f32, cy: f32, on: bool) {
        let (w, h) = (60.0, 32.0);
        let track = if on { self.p.accent } else { self.p.track };
        self.rect(R::new(x, cy - h / 2.0, w, h), h / 2.0, track);
        let kx = if on { x + w - h / 2.0 } else { x + h / 2.0 };
        let knob = if on { self.p.on_accent } else { self.p.dim };
        self.circle(kx, cy, h / 2.0 - 4.0, knob);
    }
}

fn fmt_s(s: f64) -> String {
    let s = s.max(0.0) as u64;
    format!("{}:{:02}", s / 60, s % 60)
}

fn fmt_cm(mm: i32) -> String {
    crate::playspace::format_offset(mm)
}

// ── dashboard control tab ────────────────────────────────────────────────────

/// The Chocola tab in the SteamVR dashboard: where the in-game panel opens,
/// watch mode, playspace height, and hiding the panel.
fn render_dash(hover: Option<(f32, f32)>, theme: ThemeId) -> (RgbaImage, Vec<Hit>) {
    let mut cv = Canvas::new(DASH_W, DASH_H, hover, theme);
    let (w, h) = (DASH_W as f32, DASH_H as f32);
    let (x, iw) = (24.0, w - 48.0);
    let bg = cv.p.bg;
    cv.rect(R::new(0.0, 0.0, w, h), 24.0, bg);

    let shown = panel_shown();
    let (text, dim, muted, accent) = (cv.p.text, cv.p.dim, cv.p.muted, cv.p.accent);
    cv.logo(x, 18.0, 40);
    cv.text(x + 54.0, 38.0, 26.0, text, "Chocola");
    let (dot, state) = if shown { (accent, "Panel open") } else { (muted, "Panel hidden") };
    let sw = text_width(16.0, state);
    cv.circle(w - x - sw - 14.0, 38.0, 5.0, dot);
    cv.text_right(w - x, 38.0, 16.0, dim, state);

    // Where the panel opens. Clicking shows it there.
    cv.overline(x, 88.0, muted, "SHOW PANEL ON");
    let mode = attach();
    let bw = (iw - 24.0) / 3.0;
    let opts = [(0u8, "\u{F0A79}  Left hand"), (1, "Right hand  \u{F0A79}"), (2, "\u{F01E7}  World")];
    for (i, (m, label)) in opts.into_iter().enumerate() {
        let kind = if shown && mode == m { Kind::Accent } else { Kind::Plain };
        cv.button(R::new(x + i as f32 * (bw + 12.0), 106.0, bw, 60.0), Action::OpenOn(m), kind, 19.0, label);
    }

    // Watch mode row (whole row toggles).
    let row = R::new(x, 182.0, iw, 66.0);
    let fg = cv.button_bg(row, 18.0, Action::ToggleWatch, Kind::Plain);
    cv.text(x + 20.0, row.y + 23.0, 20.0, fg, "Watch mode");
    cv.text(x + 20.0, row.y + 47.0, 15.0, dim, "Hand panel appears when you look at your wrist");
    cv.switch(row.x + row.w - 80.0, row.cy(), watch());

    // Playspace height.
    let row = R::new(x, 264.0, iw, 76.0);
    let card = cv.p.card;
    cv.rect(row, 18.0, card);
    cv.overline(x + 20.0, row.y + 24.0, muted, "HEIGHT  ·  HOLD TO MOVE");
    let mm = crate::playspace::applied_mm();
    cv.text(x + 20.0, row.y + 52.0, 24.0, text, &fmt_cm(mm));
    // Hold ▼ / ▲ to move, tap reset to go back to the floor.
    let holding = crate::playspace::holding();
    let btns = [
        (Action::PlayspaceHold(-1), "\u{F0140}", holding == Some(-1)),
        (Action::PlayspaceHold(1), "\u{F0143}", holding == Some(1)),
        (Action::PlayspaceReset, "\u{F0450}", false),
    ];
    let mut bx = row.x + row.w - 10.0 - 3.0 * 76.0 - 2.0 * 8.0;
    for (action, label, active) in btns {
        let kind = if active { Kind::Accent } else { Kind::Plain };
        cv.button(R::new(bx, row.y + 10.0, 76.0, 56.0), action, kind, 30.0, label);
        bx += 84.0;
    }

    // Hide the panel (only when there is something to hide).
    let r = R::new(x, 356.0, iw, 60.0);
    if shown {
        cv.button(r, Action::ClosePanel, Kind::Danger, 19.0, "\u{F0156}  Hide panel");
    } else {
        cv.rect(r, 18.0, card);
        cv.text_center(r.cx(), r.cy(), 17.0, muted, "Pick a hand or World to open the panel");
    }
    cv.finish()
}

// ── in-game panel ────────────────────────────────────────────────────────────

const TOP: f32 = 124.0; // content starts below the page header
const BOTTOM: f32 = PANEL_H as f32 - 28.0;

fn render(section: Section, hover: Option<(f32, f32)>, o: &Overview, vis: Option<&[f32; 32]>) -> (RgbaImage, Vec<Hit>) {
    let mut cv = Canvas::new(PANEL_W, PANEL_H, hover, o.theme);
    let (w, h) = (PANEL_W as f32, PANEL_H as f32);
    let (bg, rail, text, dim) = (cv.p.bg, cv.p.rail, cv.p.text, cv.p.dim);
    cv.rect(R::new(0.0, 0.0, w, h), 32.0, bg);

    // --- rail: logo, nav, close ---
    cv.rect(R::new(14.0, 14.0, RAIL_W - 14.0, h - 28.0), 24.0, rail);
    cv.logo(30.0, 32.0, 52);
    cv.text(94.0, 50.0, 25.0, text, "Chocola");
    cv.text(95.0, 76.0, 16.0, dim, &o.clock);
    let (nx, nw) = (26.0, RAIL_W - 38.0);
    let mut y = 120.0;
    for (sec, icon, label) in NAV {
        let r = R::new(nx, y, nw, 64.0);
        let hovered = cv.hit(r, Action::Switch(sec));
        let fg = if sec == section {
            let a = cv.p.accent;
            cv.rect(r, 16.0, a);
            cv.p.on_accent
        } else {
            if hovered {
                let hv = cv.p.hover;
                cv.rect(r, 16.0, hv);
            }
            if hovered { text } else { dim }
        };
        cv.text(r.x + 20.0, r.cy(), 26.0, fg, icon);
        cv.text(r.x + 60.0, r.cy(), 22.0, fg, label);
        y += 72.0;
    }
    cv.button(R::new(nx, h - 26.0 - 64.0, nw, 64.0), Action::ClosePanel, Kind::Danger, 21.0, "\u{F0156}  Close");

    // --- page ---
    let x0 = RAIL_W + 24.0;
    let cw = w - x0 - 28.0;
    let (title, sub) = match section {
        Section::Home => ("Home", if o.date.is_empty() { "" } else { o.date.as_str() }),
        Section::Music => ("Music", "Spotify or any app on your PC"),
        Section::Height => ("Height", "Move yourself and your avatar up or down"),
        Section::Apps => ("Apps", "Running on your PC"),
    };
    cv.text(x0, 50.0, 34.0, text, title);
    cv.text(x0, 90.0, 18.0, dim, sub);

    match section {
        Section::Home => home(&mut cv, o, x0, cw),
        Section::Music => music(&mut cv, o, x0, cw, vis),
        Section::Height => height(&mut cv, x0, cw, crate::playspace::connected(), crate::playspace::applied_mm(), crate::playspace::holding()),
        Section::Apps => apps(&mut cv, o, x0, cw),
    }
    cv.finish()
}

fn home(cv: &mut Canvas, o: &Overview, x0: f32, cw: f32) {
    let (card, text, dim, muted, accent) = (cv.p.card, cv.p.text, cv.p.dim, cv.p.muted, cv.p.accent);
    let half = (cw - 16.0) / 2.0;

    // Clock + weather.
    let r = R::new(x0, TOP, half, 150.0);
    cv.rect(r, 20.0, card);
    cv.overline(r.x + 24.0, r.y + 30.0, muted, "TIME");
    cv.text(r.x + 22.0, r.y + 92.0, 60.0, text, if o.clock.is_empty() { "—" } else { &o.clock });

    let r = R::new(x0 + half + 16.0, TOP, half, 150.0);
    cv.rect(r, 20.0, card);
    cv.overline(r.x + 24.0, r.y + 30.0, muted, "WEATHER");
    let temp = if o.weather_temp.is_empty() { "—" } else { &o.weather_temp };
    let tw = cv.text(r.x + 22.0, r.y + 92.0, 60.0, text, temp);
    let tx = r.x + 22.0 + tw + 18.0;
    let room = r.x + r.w - 20.0 - tx;
    cv.text_fit(tx, r.y + 78.0, 20.0, text, &o.weather_place, room);
    cv.text_fit(tx, r.y + 106.0, 17.0, dim, &o.weather_desc, room);

    // Now playing (opens Music).
    let r = R::new(x0, TOP + 166.0, cw, 136.0);
    let hovered = cv.hit(r, Action::Switch(Section::Music));
    let bg = if hovered { cv.p.hover } else { card };
    cv.rect(r, 20.0, bg);
    match &o.track {
        Some(t) => {
            cv.cover(o, R::new(r.x + 18.0, r.y + 18.0, 100.0, 100.0), 12.0);
            let x = r.x + 136.0;
            let w = r.x + r.w - 24.0 - x;
            let (c, label) = if t.playing { (accent, "NOW PLAYING") } else { (muted, "PAUSED") };
            cv.overline(x, r.y + 30.0, c, label);
            cv.text_fit(x, r.y + 62.0, 25.0, text, &t.title, w);
            cv.text_fit(x, r.y + 92.0, 18.0, dim, &t.artist, w);
            let frac = if t.duration_s > 0.0 { (t.position_s / t.duration_s) as f32 } else { 0.0 };
            cv.progress(R::new(x, r.y + 114.0, w, 6.0), frac);
        }
        None => {
            cv.overline(r.x + 24.0, r.y + 30.0, muted, "MUSIC");
            cv.text(r.x + 24.0, r.y + 72.0, 22.0, dim, "Nothing playing");
        }
    }

    // VRChat.
    let r = R::new(x0, TOP + 318.0, cw, BOTTOM - TOP - 318.0);
    cv.rect(r, 20.0, card);
    cv.overline(r.x + 24.0, r.y + 30.0, muted, "VRCHAT");
    let user = if o.user.is_empty() { "Not signed in" } else { &o.user };
    let world = if o.world.is_empty() { "Not in a world" } else { &o.world };
    cv.text_fit(r.x + 24.0, r.y + 66.0, 25.0, text, user, r.w - 220.0);
    cv.text_fit(r.x + 24.0, r.y + 100.0, 18.0, dim, world, r.w - 220.0);
    if !o.user.is_empty() {
        cv.text_right(r.x + r.w - 24.0, r.y + 66.0, 40.0, text, &o.friends_online.to_string());
        cv.text_right(r.x + r.w - 24.0, r.y + 102.0, 16.0, muted, "friends online");
    }
}

fn music(cv: &mut Canvas, o: &Overview, x0: f32, cw: f32, vis: Option<&[f32; 32]>) {
    let (text, dim, muted, accent) = (cv.p.text, cv.p.dim, cv.p.muted, cv.p.accent);
    // Card tinted with the cover's colour.
    let card = match &o.art {
        Some((_, img)) => mix(cv.p.card, crate::player::average_color(img), 0.22),
        None => cv.p.card,
    };
    let r = R::new(x0, TOP, cw, 268.0);
    cv.rect(r, 24.0, card);
    let art = R::new(r.x + 19.0, r.y + 19.0, 230.0, 230.0);
    cv.cover(o, art, 16.0);
    let tx = art.x + art.w + 26.0;
    let tw = r.x + r.w - 26.0 - tx;
    let playing = o.track.as_ref().map_or(false, |t| t.playing);
    match &o.track {
        Some(t) => {
            let (c, label) = if t.playing { (accent, "NOW PLAYING") } else { (muted, "PAUSED") };
            cv.overline(tx, r.y + 40.0, c, label);
            cv.text_fit(tx, r.y + 82.0, 32.0, text, &t.title, tw);
            cv.text_fit(tx, r.y + 118.0, 20.0, dim, &t.artist, tw);
            cv.bars(R::new(tx, r.y + 140.0, tw, 56.0), vis.unwrap_or(&[0.0; 32]));
            let frac = if t.duration_s > 0.0 { (t.position_s / t.duration_s) as f32 } else { 0.0 };
            cv.progress(R::new(tx, r.y + 212.0, tw, 8.0), frac);
            cv.text(tx, r.y + 242.0, 16.0, muted, &fmt_s(t.position_s));
            cv.text_right(tx + tw, r.y + 242.0, 16.0, muted, &fmt_s(t.duration_s));
        }
        None => {
            cv.overline(tx, r.y + 40.0, muted, "MUSIC");
            cv.text(tx, r.y + 90.0, 30.0, dim, "Nothing playing");
            cv.text_fit(tx, r.y + 128.0, 18.0, muted, "Play something in Spotify or any app.", tw);
        }
    }

    // Transport.
    let (cx, cy) = (x0 + cw / 2.0, TOP + 268.0 + 20.0 + 44.0);
    cv.icon_button(cx - 132.0, cy, 38.0, Action::SpotifyPrev, Kind::Plain, "\u{F04AE}");
    cv.icon_button(cx, cy, 46.0, Action::SpotifyToggle, Kind::Accent, if playing { "\u{F03E4}" } else { "\u{F040A}" });
    cv.icon_button(cx + 132.0, cy, 38.0, Action::SpotifyNext, Kind::Plain, "\u{F04AD}");

    // Chatbox.
    let r = R::new(x0, BOTTOM - 70.0, cw, 64.0);
    let preview = o.chatbox_text.lines().next().unwrap_or("");
    if preview.is_empty() {
        cv.button(r, Action::SendTrackChatbox, Kind::Plain, 20.0, "\u{F0B79}  Send to VRChat chatbox");
    } else {
        let fg = cv.button_bg(r, 18.0, Action::SendTrackChatbox, Kind::Plain);
        let w = cv.text(r.x + 22.0, r.cy(), 20.0, fg, "\u{F0B79}  Send to chatbox");
        let x = r.x + 22.0 + w + 18.0;
        cv.text_fit(x, r.cy(), 17.0, muted, preview, r.x + r.w - 22.0 - x);
    }
}

fn height(cv: &mut Canvas, x0: f32, cw: f32, connected: bool, mm: i32, holding: Option<i32>) {
    let (card, text, dim, muted, accent) = (cv.p.card, cv.p.text, cv.p.dim, cv.p.muted, cv.p.accent);
    if !connected {
        let r = R::new(x0, TOP, cw, 176.0);
        cv.rect(r, 20.0, card);
        cv.text_center(r.cx(), r.y + 76.0, 28.0, dim, "Playspace unavailable");
        let st = crate::playspace::status();
        cv.text_center(r.cx(), r.y + 120.0, 17.0, muted, &fit(17.0, &st, r.w - 48.0));
        return;
    }
    let gap = 16.0;
    let left_w = 300.0;
    let rx = x0 + left_w + gap;
    let rw = cw - left_w - gap;

    // Left: current height + presets.
    let r = R::new(x0, TOP, left_w, 190.0);
    cv.rect(r, 22.0, card);
    cv.overline(r.x + 24.0, r.y + 32.0, muted, "HEIGHT");
    cv.text_fit(r.x + 22.0, r.y + 98.0, 60.0, if mm == 0 { text } else { accent }, &fmt_cm(mm), r.w - 40.0);
    let sub = match mm {
        0 => "At your real floor",
        m if m > 0 => "Above your real floor",
        _ => "Below your real floor",
    };
    cv.text(r.x + 24.0, r.y + 158.0, 18.0, dim, sub);

    let presets = [(Action::PlayspaceReset, "Floor"), (Action::PlayspaceSet(500), "+50 cm"), (Action::PlayspaceSet(1000), "+1 m"), (Action::PlayspaceSet(3000), "+3 m")];
    let pw = (left_w - gap) / 2.0;
    for (i, (action, label)) in presets.into_iter().enumerate() {
        let (col, row) = (i % 2, i / 2);
        let target = match action { Action::PlayspaceSet(t) => t, _ => 0 };
        let kind = if mm == target { Kind::Accent } else { Kind::Plain };
        let pr = R::new(x0 + col as f32 * (pw + gap), TOP + 206.0 + row as f32 * (80.0 + gap), pw, 80.0);
        cv.button(pr, action, kind, 22.0, label);
    }

    // Right: big hold buttons, then fine steps.
    let hold_h = 140.0;
    for (i, (dir, icon, label)) in [(1, "\u{F0143}", "Hold to rise"), (-1, "\u{F0140}", "Hold to sink")].into_iter().enumerate() {
        let hr = R::new(rx, TOP + i as f32 * (hold_h + gap), rw, hold_h);
        let kind = if holding == Some(dir) { Kind::Accent } else { Kind::Plain };
        let fg = cv.button_bg(hr, 24.0, Action::PlayspaceHold(dir), kind);
        let lw = text_width(26.0, label) + 76.0;
        let lx = hr.cx() - lw / 2.0;
        cv.text(lx, hr.cy(), 52.0, fg, icon);
        cv.text(lx + 76.0, hr.cy(), 26.0, fg, label);
    }
    let steps = [(-100, "−10 cm"), (-10, "−1 cm"), (10, "+1 cm"), (100, "+10 cm")];
    let sw = (rw - 3.0 * 10.0) / 4.0;
    for (i, (d, label)) in steps.into_iter().enumerate() {
        let sr = R::new(rx + i as f32 * (sw + 10.0), TOP + 2.0 * (hold_h + gap), sw, 80.0);
        cv.button(sr, Action::PlayspaceNudge(d), Kind::Plain, 20.0, label);
    }
    cv.text(x0 + 4.0, BOTTOM - 4.0, 15.0, muted, "Hold speeds up the longer you hold. Your floor is restored when Chocola or SteamVR closes.");
}

fn apps(cv: &mut Canvas, o: &Overview, x0: f32, cw: f32) {
    let (card, text, dim) = (cv.p.card, cv.p.text, cv.p.dim);
    if o.apps.is_empty() {
        let r = R::new(x0, TOP, cw, 72.0);
        cv.rect(r, 18.0, card);
        cv.text(r.x + 24.0, r.cy(), 20.0, dim, "No apps reported");
        return;
    }
    let (row_h, gap) = (54.0, 10.0);
    let per_col = ((BOTTOM - TOP + gap) / (row_h + gap)) as usize;
    let cap = per_col * 2;
    let colw = (cw - 14.0) / 2.0;
    let more = o.apps.len().saturating_sub(cap);
    let shown = if more > 0 { cap - 1 } else { o.apps.len() };
    let mut items: Vec<(String, Rgb)> = o.apps.iter().take(shown).map(|a| (a.clone(), text)).collect();
    if more > 0 {
        items.push((format!("+{} more", o.apps.len() - shown), dim));
    }
    for (i, (name, c)) in items.iter().enumerate() {
        let (col, row) = (i / per_col, i % per_col);
        let r = R::new(x0 + col as f32 * (colw + 14.0), TOP + row as f32 * (row_h + gap), colw, row_h);
        cv.rect(r, 16.0, card);
        cv.text_fit(r.x + 20.0, r.cy(), 19.0, *c, name, r.w - 40.0);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::chatbox::Track;

    fn sample() -> Overview {
        Overview {
            theme: ThemeId::Ink,
            clock: "21:05".into(),
            date: "Friday 4 December".into(),
            weather_temp: "29°".into(),
            weather_place: "Annandale".into(),
            weather_desc: "Overcast clouds".into(),
            track: Some(Track {
                title: "A very long song title that will definitely not fit on one line".into(),
                artist: "Some Artist".into(),
                position_s: 83.0,
                duration_s: 214.0,
                playing: true,
            }),
            world: "The Black Cat · Group Public".into(),
            user: "Aayuri".into(),
            friends_online: 12,
            source: Default::default(),
            art: Some(("k".into(), std::sync::Arc::new(image::RgbaImage::from_fn(300, 300, |x, y| {
                image::Rgba([(x * 255 / 300) as u8, 90, (y * 255 / 300) as u8, 255])
            })))),
            apps: (1..=20).map(|i| format!("App number {i}.exe")).collect(),
            chatbox_text: "♪ Song — Artist".into(),
        }
    }

    /// Music page redraws ~25×/s while the visualizer runs; keep it cheap.
    /// Run with `cargo test --release -- --ignored render_speed --nocapture`.
    #[test]
    #[ignore]
    fn render_speed() {
        let o = sample();
        let vis = [0.5f32; 32];
        let t0 = std::time::Instant::now();
        for _ in 0..20 {
            let _ = render(Section::Music, None, &o, Some(&vis));
        }
        eprintln!("music page: {:.1} ms/frame", t0.elapsed().as_secs_f64() * 1000.0 / 20.0);
    }

    /// Every click target lies inside the panel and none overlap, so a laser
    /// click always resolves to exactly one action. Also writes previews.
    #[test]
    fn panels_have_disjoint_in_bounds_targets() {
        let o = sample();
        let vis: [f32; 32] = std::array::from_fn(|i| ((i as f32 * 0.7).sin() * 0.5 + 0.5) * (1.0 - i as f32 / 40.0));
        let dir = std::env::temp_dir();
        let mut pages: Vec<(String, (RgbaImage, Vec<Hit>), (f32, f32))> = NAV
            .iter()
            .map(|(s, _, l)| (format!("vr_{l}"), render(*s, Some((120.0, 200.0)), &o, Some(&vis)), (PANEL_W as f32, PANEL_H as f32)))
            .collect();
        pages.push(("vr_dash".into(), render_dash(Some((300.0, 200.0)), o.theme), (DASH_W as f32, DASH_H as f32)));
        // Height page as it looks connected to SteamVR, while holding "rise".
        let mut cv = Canvas::new(PANEL_W, PANEL_H, None, ThemeId::Ink);
        let bg = cv.p.bg;
        cv.rect(R::new(0.0, 0.0, PANEL_W as f32, PANEL_H as f32), 32.0, bg);
        height(&mut cv, RAIL_W + 24.0, PANEL_W as f32 - RAIL_W - 52.0, true, 1250, Some(1));
        pages.push(("vr_height_live".into(), cv.finish(), (PANEL_W as f32, PANEL_H as f32)));
        for theme in [ThemeId::Paper, ThemeId::Chocola] {
            let mut o2 = sample();
            o2.theme = theme;
            pages.push((format!("vr_home_{theme:?}"), render(Section::Home, None, &o2, None), (PANEL_W as f32, PANEL_H as f32)));
        }
        for (name, (img, hits), (w, h)) in &pages {
            img.save(dir.join(format!("{name}.png"))).unwrap();
            for (i, a) in hits.iter().enumerate() {
                assert!(a.r.x >= 0.0 && a.r.y >= 0.0 && a.r.x + a.r.w <= *w && a.r.y + a.r.h <= *h, "{name}: {:?} out of bounds", a.r);
                for b in &hits[i + 1..] {
                    let overlap = a.r.x < b.r.x + b.r.w && b.r.x < a.r.x + a.r.w && a.r.y < b.r.y + b.r.h && b.r.y < a.r.y + a.r.h;
                    assert!(!overlap, "{name}: {:?} overlaps {:?}", a.r, b.r);
                }
            }
        }
    }
}
