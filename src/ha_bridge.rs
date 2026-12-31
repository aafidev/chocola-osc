//! VR battery → Home Assistant bridge (opt-in, Settings → Home Assistant).
//!
//! While Chocola's SteamVR session runs, `vr_overlay` calls [`sample`] every
//! few seconds. That reads the battery % and charging flag of every connected
//! controller and tracker. When SteamVR closes (or the overlay is turned off),
//! [`session_end`] marks the session over. A worker thread pushes the values to
//! Home Assistant's REST API as:
//!
//! - `sensor.chocola_vr_<device>_battery` (one per controller/tracker)
//! - `sensor.chocola_vr_lowest_battery`
//! - `binary_sensor.chocola_vr_session` (`on` while SteamVR runs)
//!
//! An HA automation can then switch the charging plug on after a session only
//! when something is actually low. These are REST-created states: they vanish
//! when HA restarts, until Chocola pushes again.
//!
//! Battery % only exists while the devices are on and SteamVR is running.
//! Powered-off gear on a charger reports nothing.
//!
//! [`install_blueprints`] saves Chocola's automation blueprints (embedded from
//! `home-assistant/blueprints/`) into HA over its websocket API, so users can
//! build the charging automations from the Blueprints page.

use std::fs;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Mutex;
use std::thread;
use std::time::{Duration, Instant};

use openvr::{property, TrackedControllerRole, TrackedDeviceClass, TrackedDeviceIndex};

pub const HA_URL: &str = "ha_url";
pub const HA_TOKEN: &str = "ha_token";
/// Keys used while this was a dev-only tool; migrated on first start.
const LEGACY_KEYS: [(&str, &str); 2] = [("dev_ha_url", HA_URL), ("dev_ha_token", HA_TOKEN)];

/// (path inside HA's blueprints/automation/, YAML)
pub const BLUEPRINTS: [(&str, &str); 2] = [
    (
        "chocola/vr_stop_when_full.yaml",
        include_str!("../home-assistant/blueprints/chocola_vr_stop_when_full.yaml"),
    ),
    (
        "chocola/vr_charge_after_session.yaml",
        include_str!("../home-assistant/blueprints/chocola_vr_charge_after_session.yaml"),
    ),
];

const SAMPLE_EVERY: Duration = Duration::from_secs(10);
const KEEPALIVE: Duration = Duration::from_secs(120);

#[derive(Clone, Debug, PartialEq)]
pub struct Device {
    /// Entity-id slug, e.g. `controller_left`, `tracker_lhr_1a2b3c4d`.
    pub key: String,
    pub name: String,
    pub model: String,
    pub is_tracker: bool,
    pub pct: u8,
    pub charging: bool,
}

#[derive(Default)]
struct State {
    devices: Vec<Device>,
    session: bool,
    /// Session ended and HA hasn't been told yet.
    end_pending: bool,
    last_sample: Option<Instant>,
    status: String,
    last_push: Option<Instant>,
    pushed_sig: Option<String>,
}

static STATE: Mutex<Option<State>> = Mutex::new(None);
static ENABLED: AtomicBool = AtomicBool::new(false);
static TEST_REQUESTED: AtomicBool = AtomicBool::new(false);
static INSTALL_REQUESTED: AtomicBool = AtomicBool::new(false);

fn with<R>(f: impl FnOnce(&mut State) -> R) -> R {
    let mut g = STATE.lock().unwrap_or_else(|e| e.into_inner());
    f(g.get_or_insert_with(State::default))
}

fn enabled_path() -> std::path::PathBuf {
    crate::secrets::app_dir().join("ha_battery.txt")
}

fn legacy_enabled_path() -> std::path::PathBuf {
    crate::secrets::app_dir().join("dev_ha_battery.txt")
}

pub fn enabled() -> bool {
    ENABLED.load(Ordering::Relaxed)
}

pub fn set_enabled(on: bool) {
    ENABLED.store(on, Ordering::Relaxed);
    let _ = fs::write(enabled_path(), if on { "1" } else { "0" });
    if on {
        // Push the current picture straight away.
        with(|s| s.pushed_sig = None);
    }
}

pub fn request_test() {
    TEST_REQUESTED.store(true, Ordering::Relaxed);
}

pub fn request_install_blueprints() {
    INSTALL_REQUESTED.store(true, Ordering::Relaxed);
}

/// Base URL for links into Home Assistant (blueprint page etc.).
pub fn base_url() -> Option<String> {
    config().ok().map(|(u, _)| u)
}

pub fn devices() -> Vec<Device> {
    with(|s| s.devices.clone())
}

pub fn session_active() -> bool {
    with(|s| s.session)
}

pub fn status() -> String {
    with(|s| s.status.clone())
}

pub fn last_push_ago() -> Option<Duration> {
    with(|s| s.last_push.map(|t| t.elapsed()))
}

fn set_status(msg: impl Into<String>) {
    let msg = msg.into();
    with(|s| s.status = msg);
}

fn slug(s: &str) -> String {
    let mut out = String::new();
    for c in s.chars() {
        if c.is_ascii_alphanumeric() {
            out.push(c.to_ascii_lowercase());
        } else if !out.ends_with('_') {
            out.push('_');
        }
    }
    out.trim_matches('_').to_string()
}

/// Called from the overlay loop on every tick; samples at most every 10 s.
pub fn sample(system: &openvr::System) {
    let due = with(|s| {
        s.session = true;
        s.end_pending = false;
        s.last_sample.map_or(true, |t| t.elapsed() >= SAMPLE_EVERY)
    });
    if !due {
        return;
    }
    let mut found = Vec::new();
    for i in 0..openvr::MAX_TRACKED_DEVICE_COUNT as u32 {
        let idx = TrackedDeviceIndex(i);
        if !system.is_tracked_device_connected(idx) {
            continue;
        }
        let class = system.tracked_device_class(idx);
        let is_tracker = match class {
            TrackedDeviceClass::Controller => false,
            TrackedDeviceClass::GenericTracker => true,
            _ => continue,
        };
        // Devices without a battery (or not reporting yet) are skipped.
        let Ok(frac) = system.float_tracked_device_property(idx, property::DeviceBatteryPercentage_Float) else {
            continue;
        };
        let charging = system
            .bool_tracked_device_property(idx, property::DeviceIsCharging_Bool)
            .unwrap_or(false);
        let text = |p| {
            system
                .string_tracked_device_property(idx, p)
                .map(|c| c.to_string_lossy().into_owned())
                .unwrap_or_default()
        };
        let serial = text(property::SerialNumber_String);
        let model = text(property::ModelNumber_String);
        let role = if is_tracker { None } else { system.get_controller_role_for_tracked_device_index(idx) };
        let (key, name) = match role {
            Some(TrackedControllerRole::LeftHand) => ("controller_left".to_string(), "Controller (Left)".to_string()),
            Some(TrackedControllerRole::RightHand) => ("controller_right".to_string(), "Controller (Right)".to_string()),
            _ => {
                let kind = if is_tracker { "tracker" } else { "controller" };
                let short: String = serial.chars().rev().take(4).collect::<Vec<_>>().into_iter().rev().collect();
                (
                    format!("{kind}_{}", slug(&serial)),
                    format!("{} {}", if is_tracker { "Tracker" } else { "Controller" }, short),
                )
            }
        };
        found.push(Device {
            key,
            name,
            model,
            is_tracker,
            pct: (frac.clamp(0.0, 1.0) * 100.0).round() as u8,
            charging,
        });
    }
    found.sort_by(|a, b| a.is_tracker.cmp(&b.is_tracker).then(a.key.cmp(&b.key)));
    with(|s| {
        s.devices = found;
        s.last_sample = Some(Instant::now());
    });
}

/// SteamVR closed or the overlay was turned off.
pub fn session_end() {
    with(|s| {
        if s.session {
            s.session = false;
            s.end_pending = true;
            s.last_sample = None;
        }
    });
}

fn signature(devs: &[Device], session: bool) -> String {
    let mut sig = format!("{session}");
    for d in devs {
        sig.push_str(&format!("|{}:{}:{}", d.key, d.pct, d.charging));
    }
    sig
}

fn config() -> Result<(String, String), String> {
    let url = crate::secrets::get(HA_URL).ok_or("Add your Home Assistant URL.")?;
    let token = crate::secrets::get(HA_TOKEN).ok_or("Add a long-lived access token.")?;
    let url = url.trim_end_matches('/').to_string();
    if !(url.starts_with("http://") || url.starts_with("https://")) {
        return Err("The URL must start with http:// or https://".into());
    }
    Ok((url, token))
}

fn post(client: &reqwest::blocking::Client, url: &str, token: &str, entity: &str, body: serde_json::Value) -> Result<(), String> {
    let resp = client
        .post(format!("{url}/api/states/{entity}"))
        .bearer_auth(token)
        .json(&body)
        .send()
        .map_err(|e| e.without_url().to_string())?;
    match resp.status().as_u16() {
        200 | 201 => Ok(()),
        401 => Err("Home Assistant rejected the token (401).".into()),
        code => Err(format!("Home Assistant answered HTTP {code}.")),
    }
}

fn push(client: &reqwest::blocking::Client, devs: &[Device], session: bool) -> Result<(), String> {
    let (url, token) = config()?;
    for d in devs {
        post(client, &url, &token, &format!("sensor.chocola_vr_{}_battery", d.key), serde_json::json!({
            "state": d.pct,
            "attributes": {
                "friendly_name": format!("VR {} battery", d.name),
                "unit_of_measurement": "%",
                "device_class": "battery",
                "state_class": "measurement",
                "charging": d.charging,
                "model": d.model,
                "kind": if d.is_tracker { "tracker" } else { "controller" },
                "source": "Chocola",
            }
        }))?;
    }
    if let Some(low) = devs.iter().min_by_key(|d| d.pct) {
        post(client, &url, &token, "sensor.chocola_vr_lowest_battery", serde_json::json!({
            "state": low.pct,
            "attributes": {
                "friendly_name": "VR lowest battery",
                "unit_of_measurement": "%",
                "device_class": "battery",
                "device": low.name,
                "devices": devs.len(),
                "source": "Chocola",
            }
        }))?;
    }
    post(client, &url, &token, "binary_sensor.chocola_vr_session", serde_json::json!({
        "state": if session { "on" } else { "off" },
        "attributes": {
            "friendly_name": "VR session (Chocola)",
            "device_class": "running",
            "devices": devs.len(),
            "source": "Chocola",
        }
    }))
}

fn test(client: &reqwest::blocking::Client) -> Result<String, String> {
    let (url, token) = config()?;
    let resp = client
        .get(format!("{url}/api/"))
        .bearer_auth(&token)
        .send()
        .map_err(|e| e.without_url().to_string())?;
    match resp.status().as_u16() {
        200 | 201 => Ok("Connected to Home Assistant.".into()),
        401 => Err("Home Assistant rejected the token (401).".into()),
        code => Err(format!("Home Assistant answered HTTP {code}.")),
    }
}

const MAX_WS_MESSAGE: usize = 256 * 1024;

/// Save every embedded blueprint into HA (websocket `blueprint/save`,
/// overwriting older Chocola copies). Blocking; runs on the worker thread.
pub fn install_blueprints() -> Result<String, String> {
    use tungstenite::Message;
    let (url, token) = config()?;
    let ws_url = format!("{}/api/websocket", url.replacen("http", "ws", 1));
    // Home Assistant's answers here are tiny; the default limit is 64 MB.
    let limits = tungstenite::protocol::WebSocketConfig {
        max_message_size: Some(MAX_WS_MESSAGE),
        max_frame_size: Some(MAX_WS_MESSAGE),
        ..Default::default()
    };
    let (mut ws, _) = tungstenite::client::connect_with_config(ws_url.as_str(), Some(limits), 3)
        .map_err(|e| format!("Couldn't open Home Assistant's websocket: {e}"))?;
    fn read_json<S: std::io::Read + std::io::Write>(
        ws: &mut tungstenite::WebSocket<S>,
    ) -> Result<serde_json::Value, String> {
        loop {
            match ws.read().map_err(|e| format!("Websocket error: {e}"))? {
                Message::Text(t) => return serde_json::from_str(&t).map_err(|e| e.to_string()),
                Message::Close(_) => return Err("Home Assistant closed the connection.".into()),
                _ => continue,
            }
        }
    }
    // The token is only sent to something that greets like Home Assistant.
    if read_json(&mut ws)?["type"] != "auth_required" {
        return Err("That address didn't answer like Home Assistant.".into());
    }
    ws.send(Message::Text(serde_json::json!({"type": "auth", "access_token": token}).to_string()))
        .map_err(|e| e.to_string())?;
    let auth = read_json(&mut ws)?;
    if auth["type"] != "auth_ok" {
        return Err("Home Assistant rejected the token.".into());
    }
    for (i, (path, yaml)) in BLUEPRINTS.iter().enumerate() {
        let id = i as u64 + 1;
        ws.send(Message::Text(
            serde_json::json!({
                "id": id,
                "type": "blueprint/save",
                "domain": "automation",
                "path": path,
                "yaml": yaml,
                "allow_override": true,
            })
            .to_string(),
        ))
        .map_err(|e| e.to_string())?;
        loop {
            let r = read_json(&mut ws)?;
            if r["id"].as_u64() != Some(id) {
                continue;
            }
            if r["success"] != true {
                let msg = r["error"]["message"].as_str().unwrap_or("unknown error");
                return Err(format!("Home Assistant refused {path}: {msg}"));
            }
            break;
        }
    }
    let _ = ws.close(None);
    Ok(format!("Installed {} blueprints in Home Assistant.", BLUEPRINTS.len()))
}

/// Copy settings saved by the dev-only version. The old keys are left alone
/// so an older install keeps working until it's updated.
fn migrate_legacy() {
    for (old, new) in LEGACY_KEYS {
        if crate::secrets::get(new).is_none() {
            if let Some(v) = crate::secrets::get(old) {
                crate::secrets::set(new, &v);
            }
        }
    }
    if !enabled_path().exists() {
        if let Ok(s) = fs::read_to_string(legacy_enabled_path()) {
            let _ = fs::write(enabled_path(), s.trim());
        }
    }
}

pub fn spawn() {
    migrate_legacy();
    let on = fs::read_to_string(enabled_path()).map(|s| s.trim() == "1").unwrap_or(false);
    ENABLED.store(on, Ordering::Relaxed);
    set_status(if on { "Waiting for SteamVR…" } else { "Off" });
    thread::Builder::new()
        .name("chocola-ha-battery".into())
        .spawn(|| {
            let client = match reqwest::blocking::Client::builder().timeout(Duration::from_secs(6)).build() {
                Ok(c) => c,
                Err(_) => return,
            };
            loop {
                thread::sleep(Duration::from_secs(2));
                if INSTALL_REQUESTED.swap(false, Ordering::Relaxed) {
                    set_status(match install_blueprints() {
                        Ok(m) => m,
                        Err(e) => e,
                    });
                    continue;
                }
                if TEST_REQUESTED.swap(false, Ordering::Relaxed) {
                    set_status(match test(&client) {
                        Ok(m) => m,
                        Err(e) => e,
                    });
                    continue;
                }
                if !enabled() {
                    continue;
                }
                let (devs, session, end_pending, pushed_sig, last_push) =
                    with(|s| (s.devices.clone(), s.session, s.end_pending, s.pushed_sig.clone(), s.last_push));
                if !session && !end_pending && pushed_sig.is_none() {
                    set_status("Waiting for SteamVR…");
                    continue;
                }
                let sig = signature(&devs, session);
                let stale = last_push.map_or(true, |t| t.elapsed() >= KEEPALIVE);
                if pushed_sig.as_deref() == Some(sig.as_str()) && !(session && stale) && !end_pending {
                    continue;
                }
                match push(&client, &devs, session) {
                    Ok(()) => with(|s| {
                        s.pushed_sig = Some(sig);
                        s.last_push = Some(Instant::now());
                        if end_pending {
                            s.end_pending = false;
                        }
                        s.status = if session {
                            format!("Sending {} device(s) to Home Assistant", devs.len())
                        } else {
                            "Session ended. Last levels sent.".into()
                        };
                    }),
                    Err(e) => set_status(e),
                }
            }
        })
        .ok();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn blueprints_are_embedded() {
        for (path, yaml) in BLUEPRINTS {
            assert!(path.starts_with("chocola/") && path.ends_with(".yaml"));
            assert!(yaml.starts_with("blueprint:"));
            assert!(yaml.contains("domain: automation"));
        }
    }

    /// Installs the blueprints into the HA saved in this user's Chocola store.
    /// `cargo test -- --ignored install_blueprints_live --nocapture`
    #[test]
    #[ignore]
    fn install_blueprints_live() {
        migrate_legacy();
        println!("{:?}", install_blueprints());
    }

    /// RUSTSEC-2026-0650: nesting hidden in serde_json's private RawValue key
    /// got past its depth limit, and a deep one overflowed the stack.
    #[test]
    fn hidden_json_nesting_is_rejected() {
        let mut nested = "1".to_string();
        for _ in 0..2 {
            let text = format!("{}{nested}{}", "[".repeat(120), "]".repeat(120)).replace('\\', "\\u005c").replace('"', "\\u0022");
            nested = format!(r#"{{"$serde_json::private::RawValue":"{text}"}}"#);
        }
        assert!(serde_json::from_str::<serde_json::Value>(&nested).is_err());
    }

    #[test]
    fn slugs() {
        assert_eq!(slug("LHR-1A2B3C4D"), "lhr_1a2b3c4d");
        assert_eq!(slug("  Tundra Tracker #3 "), "tundra_tracker_3");
    }

    #[test]
    fn signature_changes_with_level() {
        let d = |pct| vec![Device { key: "controller_left".into(), name: "L".into(), model: "".into(), is_tracker: false, pct, charging: false }];
        assert_ne!(signature(&d(50), true), signature(&d(49), true));
        assert_ne!(signature(&d(50), true), signature(&d(50), false));
    }
}
