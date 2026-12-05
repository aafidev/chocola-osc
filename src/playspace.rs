// src/playspace.rs
//
// Playspace height mover (OVR Advanced Settings style): shifts the SteamVR
// standing origin up/down so you (and your VRChat avatar) move vertically.
//
// Ownership: the GUI (desktop page / SteamVR dashboard tab) only writes the
// TARGET offset. The VR session thread in `vr_overlay` owns a `Mover`, which is
// the only code that touches IVRChaperoneSetup. Offsets are always applied as
// `origin - offset` from the pose captured before the first change, never
// incrementally, so repeated nudges can't drift.
//
// Safety: committing the chaperone "Live" config persists to SteamVR's
// chaperone file. Before the first change the original pose is written to
// %APPDATA%\Chocola\playspace_origin.json, and the floor is restored when the
// VR session ends, when Chocola exits, or on the next connect after a crash.

use std::ffi::CString;
use std::fs;
use std::sync::atomic::{AtomicBool, AtomicI32, Ordering};
use std::sync::Mutex;
use std::time::{Duration, Instant};

use once_cell::sync::Lazy;
use openvr_sys as sys;

/// Offset range in millimetres (positive = you go up): 2 m down to 50 m up.
pub const MIN_MM: i32 = -2000;
pub const MAX_MM: i32 = 50_000;

/// Hold-to-move: starts slow for fine control, speeds up the longer you hold.
const HOLD_START_MM_S: f32 = 150.0;
const HOLD_ACCEL_MM_S2: f32 = 600.0;
const HOLD_MAX_MM_S: f32 = 3000.0;
/// A hold that never gets its release event (laser left the panel) stops itself.
const HOLD_TIMEOUT: Duration = Duration::from_secs(20);

/// Direction (+1 up / -1 down), when the hold began, last applied step, and
/// the sub-millimetre remainder carried between steps.
struct Hold {
    dir: i32,
    since: Instant,
    last: Instant,
    carry: f32,
}
static HOLD: Mutex<Option<Hold>> = Mutex::new(None);

static TARGET_MM: AtomicI32 = AtomicI32::new(0);
static APPLIED_MM: AtomicI32 = AtomicI32::new(0);
static CONNECTED: AtomicBool = AtomicBool::new(false);
static STATUS: Lazy<Mutex<String>> = Lazy::new(|| Mutex::new(String::new()));

pub fn target_mm() -> i32 {
    TARGET_MM.load(Ordering::Relaxed)
}
pub fn applied_mm() -> i32 {
    APPLIED_MM.load(Ordering::Relaxed)
}
pub fn set_target_mm(mm: i32) {
    TARGET_MM.store(mm.clamp(MIN_MM, MAX_MM), Ordering::Relaxed);
}
pub fn nudge_mm(delta: i32) {
    set_target_mm(target_mm() + delta);
}
pub fn reset() {
    stop_hold();
    set_target_mm(0);
}

/// Start moving continuously (+1 up, -1 down) until `stop_hold`.
pub fn start_hold(dir: i32) {
    let now = Instant::now();
    *HOLD.lock().unwrap_or_else(|e| e.into_inner()) = Some(Hold { dir: dir.signum(), since: now, last: now, carry: 0.0 });
}

pub fn stop_hold() {
    *HOLD.lock().unwrap_or_else(|e| e.into_inner()) = None;
}

pub fn holding() -> Option<i32> {
    HOLD.lock().unwrap_or_else(|e| e.into_inner()).as_ref().map(|h| h.dir)
}

/// Hold speed after holding for `secs`.
fn hold_speed(secs: f32) -> f32 {
    (HOLD_START_MM_S + HOLD_ACCEL_MM_S2 * secs).min(HOLD_MAX_MM_S)
}

/// Advance an active hold to `now` (called by the VR thread every tick).
fn advance_hold(now: Instant) {
    let mut guard = HOLD.lock().unwrap_or_else(|e| e.into_inner());
    let Some(h) = guard.as_mut() else { return };
    if now.duration_since(h.since) > HOLD_TIMEOUT {
        *guard = None;
        return;
    }
    let dt = now.duration_since(h.last).as_secs_f32().min(0.2);
    h.last = now;
    let mm = hold_speed(now.duration_since(h.since).as_secs_f32()) * dt + h.carry;
    let whole = mm.floor();
    h.carry = mm - whole;
    nudge_mm(h.dir * whole as i32);
    let t = target_mm();
    if t == MIN_MM || t == MAX_MM {
        *guard = None;
    }
}
/// True while the VR session thread holds a Mover (SteamVR connected).
pub fn connected() -> bool {
    CONNECTED.load(Ordering::Relaxed)
}
pub fn status() -> String {
    STATUS.lock().unwrap().clone()
}
fn set_status(s: impl Into<String>) {
    *STATUS.lock().unwrap() = s.into();
}

/// Called on app exit: request the original floor and give the VR thread a
/// moment to commit it.
pub fn reset_and_wait(timeout: Duration) {
    reset();
    let start = Instant::now();
    while connected() && applied_mm() != 0 && start.elapsed() < timeout {
        std::thread::sleep(Duration::from_millis(20));
    }
}

fn origin_path() -> std::path::PathBuf {
    crate::secrets::app_dir().join("playspace_origin.json")
}

fn save_origin(m: &sys::HmdMatrix34_t) -> std::io::Result<()> {
    let json = serde_json::to_string(&m.m).map_err(std::io::Error::other)?;
    fs::write(origin_path(), json)
}

fn load_origin() -> Option<sys::HmdMatrix34_t> {
    let s = fs::read_to_string(origin_path()).ok()?;
    let m: [[f32; 4]; 3] = serde_json::from_str(&s).ok()?;
    Some(sys::HmdMatrix34_t { m })
}

/// Lives on the VR session thread. Must be created after `openvr::init` and
/// dropped before the context is (declare it after `_ctx`).
pub struct Mover {
    table: &'static sys::VR_IVRChaperoneSetup_FnTable,
    origin: Option<sys::HmdMatrix34_t>,
    applied: i32,
}

impl Mover {
    pub fn new() -> Option<Self> {
        let table = unsafe {
            let name = CString::new("FnTable:IVRChaperoneSetup_006").unwrap();
            let mut err: sys::EVRInitError = sys::EVRInitError_VRInitError_None;
            let ptr = sys::VR_GetGenericInterface(name.as_ptr(), &mut err);
            if ptr == 0 || err != sys::EVRInitError_VRInitError_None {
                set_status("Playspace unavailable (IVRChaperoneSetup missing)");
                return None;
            }
            &*(ptr as *const sys::VR_IVRChaperoneSetup_FnTable)
        };
        let mut mover = Mover { table, origin: None, applied: 0 };
        TARGET_MM.store(0, Ordering::Relaxed);
        APPLIED_MM.store(0, Ordering::Relaxed);

        // A leftover origin means Chocola exited while you were raised: put the
        // floor back before anything else.
        if let Some(saved) = load_origin() {
            if mover.commit(saved) {
                let _ = fs::remove_file(origin_path());
                set_status("Restored your floor from the last session");
            }
        } else {
            set_status("Ready");
        }
        CONNECTED.store(true, Ordering::Relaxed);
        Some(mover)
    }

    fn commit(&self, mut pose: sys::HmdMatrix34_t) -> bool {
        unsafe {
            self.table.RevertWorkingCopy.unwrap()();
            self.table.SetWorkingStandingZeroPoseToRawTrackingPose.unwrap()(&mut pose);
            self.table.CommitWorkingCopy.unwrap()(sys::EChaperoneConfigFile_Live)
        }
    }

    /// Apply TARGET if it changed. Cheap no-op otherwise; call every loop tick.
    pub fn tick(&mut self) {
        advance_hold(Instant::now());
        let target = target_mm();
        if target == self.applied {
            return;
        }
        let origin = match self.origin {
            Some(o) => o,
            None => {
                let mut o = sys::HmdMatrix34_t { m: [[0.0; 4]; 3] };
                let ok = unsafe {
                    self.table.RevertWorkingCopy.unwrap()();
                    self.table.GetWorkingStandingZeroPoseToRawTrackingPose.unwrap()(&mut o)
                };
                if !ok {
                    set_status("Couldn't read your playspace. Run SteamVR Room Setup once.");
                    reset();
                    return;
                }
                if let Err(e) = save_origin(&o) {
                    // Never move the floor without a way back.
                    set_status(format!("Not moved: couldn't save original floor ({e})"));
                    reset();
                    return;
                }
                self.origin = Some(o);
                o
            }
        };

        // Lowering the standing origin in raw space raises you relative to it.
        let mut pose = origin;
        pose.m[1][3] -= target as f32 / 1000.0;
        if !self.commit(pose) {
            set_status("SteamVR rejected the playspace change");
            set_target_mm(self.applied);
            return;
        }
        self.applied = target;
        APPLIED_MM.store(target, Ordering::Relaxed);
        if target == 0 {
            self.origin = None;
            let _ = fs::remove_file(origin_path());
            set_status("Floor at original height");
        } else {
            set_status(format!("{} {}", if target > 0 { "Raised" } else { "Lowered" }, format_offset(target.abs())));
        }
    }
}

impl Drop for Mover {
    /// Session ending (overlay turned off, SteamVR quitting): restore the floor.
    fn drop(&mut self) {
        reset();
        self.tick();
        CONNECTED.store(false, Ordering::Relaxed);
        APPLIED_MM.store(0, Ordering::Relaxed);
    }
}

/// "35 cm", "1.25 m" — for the UI and status line.
pub fn format_offset(mm: i32) -> String {
    let a = mm.abs();
    let sign = if mm < 0 { "−" } else if mm > 0 { "+" } else { "" };
    if a >= 1000 {
        format!("{sign}{:.2} m", a as f32 / 1000.0)
    } else {
        format!("{sign}{:.1} cm", a as f32 / 10.0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hold_speeds_up_and_caps() {
        assert_eq!(hold_speed(0.0), HOLD_START_MM_S);
        assert!(hold_speed(1.0) > hold_speed(0.5));
        assert_eq!(hold_speed(60.0), HOLD_MAX_MM_S);
    }

    #[test]
    fn offsets_read_well() {
        assert_eq!(format_offset(0), "0.0 cm");
        assert_eq!(format_offset(-55), "−5.5 cm");
        assert_eq!(format_offset(12_340), "+12.34 m");
    }
}
