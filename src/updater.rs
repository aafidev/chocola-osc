//! Auto-update: checks GitHub for a newer Chocola release on launch and every
//! few hours, downloads the MSI in the background, and installs it when the
//! user clicks "Restart and update".
//!
//! The installer runs with the user's rights (and UAC for Program Files), so
//! the signature is the trust boundary, as with shader packages: the MSI must
//! carry a `.minisig` made with the Chocola release key compiled into the app
//! (`shader-signing.pub`), whose trusted comment names the exact MSI file.
//! HTTPS and the GitHub account are not trusted on their own. An unsigned
//! release is reported and never installed. `build-installer.sh` signs it.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Mutex;
use std::time::Duration;

use serde::Deserialize;

use crate::shader_package::{download, safe_file_name, verify, write_file, PUBLIC_KEY};

const LATEST_RELEASE_API: &str = "https://api.github.com/repos/aafidev/chocola-osc/releases/latest";
const MAX_MSI_BYTES: u64 = 256 * 1024 * 1024;
const MAX_SIGNATURE_BYTES: u64 = 4 * 1024;
const CHECK_EVERY: Duration = Duration::from_secs(6 * 60 * 60);

#[derive(Clone, PartialEq)]
pub enum Status {
    Idle,
    Checking,
    UpToDate,
    Downloading(String),
    /// Verified installer for `version` waiting at `path`, with the
    /// release's changelog (GitHub release body, Markdown).
    Ready { version: String, path: PathBuf, notes: String },
    Failed(String),
}

static STATUS: Mutex<Status> = Mutex::new(Status::Idle);
/// One check/download at a time (startup, timer and button share it).
static RUNNING: AtomicBool = AtomicBool::new(false);

pub fn status() -> Status {
    STATUS.lock().map(|s| s.clone()).unwrap_or(Status::Idle)
}

fn set(s: Status) {
    if let Ok(mut cur) = STATUS.lock() {
        *cur = s;
    }
}

/// Background checker: once at launch, then every few hours.
pub fn spawn() {
    std::thread::Builder::new()
        .name("updater".into())
        .spawn(|| loop {
            check();
            std::thread::sleep(CHECK_EVERY);
        })
        .expect("updater thread");
}

/// "Check now" button. No-op while a check is already running.
pub fn check_now() {
    std::thread::spawn(check);
}

fn check() {
    if RUNNING.swap(true, Ordering::SeqCst) {
        return;
    }
    // A ready update stays offered while re-checking, and if the re-check
    // fails (offline): the saved installer is re-verified before it runs.
    let prev = status();
    let was_ready = matches!(prev, Status::Ready { .. });
    if !was_ready {
        set(Status::Checking);
    }
    set(match fetch_update() {
        Ok(None) => Status::UpToDate,
        Ok(Some(ready)) => ready,
        Err(_) if was_ready => prev,
        Err(e) => Status::Failed(e),
    });
    RUNNING.store(false, Ordering::SeqCst);
}

#[derive(Deserialize)]
struct Release {
    tag_name: String,
    #[serde(default)]
    body: Option<String>,
    assets: Vec<Asset>,
}

#[derive(Deserialize)]
struct Asset {
    name: String,
    browser_download_url: String,
}

/// `v1.2.3` / `1.2.3` → (1, 2, 3). Pre-release or odd tags are ignored.
fn parse_version(s: &str) -> Option<(u32, u32, u32)> {
    let mut it = s.strip_prefix('v').unwrap_or(s).split('.').map(|p| p.parse::<u32>().ok());
    let v = (it.next()??, it.next()??, it.next()??);
    it.next().is_none().then_some(v)
}

/// `Status::Ready` for a newer, verified release, or None when up to date.
fn fetch_update() -> Result<Option<Status>, String> {
    let current = parse_version(env!("CARGO_PKG_VERSION")).ok_or("This build has no release version.")?;
    let client = reqwest::blocking::Client::builder()
        .user_agent(concat!("Chocola/", env!("CARGO_PKG_VERSION")))
        .timeout(Duration::from_secs(300))
        .build()
        .map_err(|e| format!("Couldn't check for updates: {e}"))?;
    let release: Release = client
        .get(LATEST_RELEASE_API)
        .send()
        .and_then(|r| r.error_for_status())
        .and_then(|r| r.json())
        .map_err(|e| format!("Couldn't reach GitHub: {}", e.without_url()))?;
    let Some(latest) = parse_version(&release.tag_name) else {
        return Ok(None);
    };
    if latest <= current {
        return Ok(None);
    }
    let version = format!("{}.{}.{}", latest.0, latest.1, latest.2);
    let msi_name = format!("Chocola-{version}-x86_64.msi");
    let sig_name = format!("{msi_name}.minisig");
    let find = |n: &str| release.assets.iter().find(|a| a.name == n);
    let msi = find(&msi_name).ok_or_else(|| format!("Chocola {version} has no installer yet."))?;
    let sig = find(&sig_name).ok_or_else(|| format!("Chocola {version} isn't signed, so it won't be installed."))?;

    let notes = release.body.clone().unwrap_or_default();
    let dir = updates_dir();
    let path = dir.join(&msi_name);
    // Already downloaded on an earlier run: just re-check the signature.
    if verify_file(&path).is_ok() {
        return Ok(Some(Status::Ready { version, path, notes }));
    }
    set(Status::Downloading(version.clone()));
    let sig_bytes = download(&client, &sig.browser_download_url, MAX_SIGNATURE_BYTES)?;
    let msi_bytes = download(&client, &msi.browser_download_url, MAX_MSI_BYTES)?;
    let sig_text = String::from_utf8(sig_bytes).map_err(|_| "The signature file is damaged.".to_string())?;
    verify(PUBLIC_KEY, &msi_bytes, &sig_text, &msi_name)?;

    // Only the newest installer is kept.
    if let Ok(old) = std::fs::read_dir(&dir) {
        for e in old.flatten() {
            let _ = std::fs::remove_file(e.path());
        }
    }
    std::fs::create_dir_all(&dir).map_err(|e| format!("Couldn't save the update: {e}"))?;
    write_file(&dir.join(&sig_name), sig_text.as_bytes()).map_err(|e| format!("Couldn't save the update: {e}"))?;
    write_file(&path, &msi_bytes).map_err(|e| format!("Couldn't save the update: {e}"))?;
    Ok(Some(Status::Ready { version, path, notes }))
}

fn updates_dir() -> PathBuf {
    dirs::cache_dir().unwrap_or_else(std::env::temp_dir).join("Chocola").join("updates")
}

/// Checks a saved MSI against the `.minisig` saved next to it.
fn verify_file(msi: &Path) -> Result<(), String> {
    let name = msi.file_name().and_then(|n| n.to_str()).filter(|n| safe_file_name(n)).ok_or("Bad installer name.")?;
    let bytes = std::fs::read(msi).map_err(|_| "The update is missing.".to_string())?;
    let sig = std::fs::read_to_string(msi.with_file_name(format!("{name}.minisig")))
        .map_err(|_| "The update's signature is missing.".to_string())?;
    verify(PUBLIC_KEY, &bytes, &sig, name)
}

/// Re-verifies the ready installer, then starts a hidden helper that waits
/// for this process to exit, runs the MSI and starts Chocola again. On true
/// the caller must close the app; on false the status shows why.
pub fn install_and_restart() -> bool {
    match start_install() {
        Ok(()) => true,
        Err(e) => {
            set(Status::Failed(e));
            false
        }
    }
}

fn start_install() -> Result<(), String> {
    let Status::Ready { path, .. } = status() else {
        return Err("No update is ready.".into());
    };
    verify_file(&path)?;
    let exe = std::env::current_exe().map_err(|e| format!("Couldn't find Chocola's own path: {e}"))?;
    let script = restart_script(std::process::id(), &path, &exe);
    use std::os::windows::process::CommandExt;
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    std::process::Command::new("powershell.exe")
        .args(["-NoProfile", "-NonInteractive", "-WindowStyle", "Hidden", "-EncodedCommand"])
        .arg(encode_utf16_base64(&script))
        .creation_flags(CREATE_NO_WINDOW)
        .spawn()
        .map_err(|e| format!("Couldn't start the installer: {e}"))?;
    Ok(())
}

/// Paths go into single-quoted PowerShell strings ('' escapes a quote;
/// nothing else is special there), and Windows paths can't contain `"`.
fn restart_script(pid: u32, msi: &Path, exe: &Path) -> String {
    let q = |p: &Path| p.display().to_string().replace('\'', "''");
    format!(
        "Wait-Process -Id {pid} -Timeout 60 -ErrorAction SilentlyContinue\n\
         Start-Process msiexec.exe -ArgumentList '/i','\"{msi}\"','/passive','/norestart' -Wait\n\
         Start-Process -FilePath '{exe}'\n",
        msi = q(msi),
        exe = q(exe),
    )
}

/// `-EncodedCommand` takes base64 of UTF-16LE, which sidesteps command-line
/// quoting entirely.
fn encode_utf16_base64(s: &str) -> String {
    const T: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let bytes: Vec<u8> = s.encode_utf16().flat_map(|u| u.to_le_bytes()).collect();
    let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for c in bytes.chunks(3) {
        let n = (c[0] as u32) << 16 | (*c.get(1).unwrap_or(&0) as u32) << 8 | *c.get(2).unwrap_or(&0) as u32;
        for i in 0..4 {
            if i <= c.len() {
                out.push(T[(n >> (18 - 6 * i) & 63) as usize] as char);
            } else {
                out.push('=');
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn versions_parse_and_order() {
        assert_eq!(parse_version("v0.4.10"), Some((0, 4, 10)));
        assert_eq!(parse_version("0.4.9"), Some((0, 4, 9)));
        assert!(parse_version("v0.4.10") > parse_version("v0.4.9"));
        for bad in ["v1.2", "v1.2.3-beta", "v1.2.3.4", "latest", ""] {
            assert_eq!(parse_version(bad), None, "{bad}");
        }
        assert!(parse_version(env!("CARGO_PKG_VERSION")).is_some());
    }

    #[test]
    fn base64_matches_known_values() {
        // UTF-16LE: "a" is 61 00, as PowerShell's -EncodedCommand expects.
        assert_eq!(encode_utf16_base64("a"), "YQA=");
        assert_eq!(encode_utf16_base64("ab"), "YQBiAA==");
        assert_eq!(encode_utf16_base64("abc"), "YQBiAGMA");
    }

    #[test]
    fn restart_script_escapes_quotes() {
        let s = restart_script(42, Path::new("C:/Users/O'Neil/x.msi"), Path::new("C:/P F/Chocola.exe"));
        assert!(s.contains("Wait-Process -Id 42"));
        assert!(s.contains("'\"C:/Users/O''Neil/x.msi\"'"));
        assert!(s.contains("-FilePath 'C:/P F/Chocola.exe'"));
    }
}
