//! Auto-update: checks GitHub for a newer Chocola release on launch and every
//! few hours, downloads the MSI in the background, and installs it silently
//! (no installer window; one UAC prompt for Program Files) when the user
//! clicks "Restart and update". Chocola then starts again on the new version
//! and shows that release's notes once.
//!
//! The installer runs with the user's rights (and UAC for Program Files), so
//! the signature is the trust boundary, as with shader packages: the MSI must
//! carry a `.minisig` made with the Chocola release key compiled into the app
//! (`shader-signing.pub`), whose trusted comment names the exact MSI file.
//! HTTPS and the GitHub account are not trusted on their own. An unsigned
//! release is reported and never installed. `build-installer.sh` signs it.
//!
//! The download folder is writable by anything running as the user, so the
//! elevated step doesn't trust the file there: it gets the SHA-256 of the
//! bytes whose signature was checked, and installs its own copy of exactly
//! those bytes from a folder only administrators can write to.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Mutex;
use std::time::Duration;

use serde::Deserialize;
use sha2::{Digest, Sha256};

use crate::shader_package::{download, release_client, safe_file_name, verify, write_file, PUBLIC_KEY};

const LATEST_RELEASE_API: &str = "https://api.github.com/repos/aafidev/chocola-osc/releases/latest";
const MAX_MSI_BYTES: u64 = 256 * 1024 * 1024;
const MAX_SIGNATURE_BYTES: u64 = 4 * 1024;
const CHECK_EVERY: Duration = Duration::from_secs(6 * 60 * 60);
const NOTES_FILE: &str = "notes.md";
/// Written by the (unelevated) helper once the user approved UAC.
const APPROVED_FILE: &str = "approved";

#[derive(Clone, PartialEq)]
pub enum Status {
    Idle,
    Checking,
    UpToDate,
    /// `progress` is 0..=1 for the installer download.
    Downloading { version: String, progress: f32 },
    /// Verified installer for `version` waiting at `path`, with the
    /// release's changelog (GitHub release body, Markdown).
    Ready { version: String, path: PathBuf, notes: String },
    /// Waiting for the user to approve the Windows (UAC) prompt.
    Installing { version: String },
    /// Approved: the installer runs as soon as this process exits, so the UI
    /// must close the window now. Chocola is started again afterwards.
    Restarting,
    Failed(String),
}

static STATUS: Mutex<Status> = Mutex::new(Status::Idle);
/// Set at launch when this run is the version an update just installed:
/// (version, release notes).
static UPDATED: Mutex<Option<(String, String)>> = Mutex::new(None);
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

pub fn just_updated() -> Option<(String, String)> {
    UPDATED.lock().ok().and_then(|u| u.clone())
}

/// Background checker: once at launch, then every few hours.
pub fn spawn() {
    std::thread::Builder::new()
        .name("updater".into())
        .spawn(|| {
            note_finished_update();
            loop {
                check();
                std::thread::sleep(CHECK_EVERY);
            }
        })
        .expect("updater thread");
}

/// If the saved installer is for the version now running, the update went
/// through: remember its notes for the "Updated" bar and clear the folder.
fn note_finished_update() {
    let dir = updates_dir();
    let version = env!("CARGO_PKG_VERSION");
    if !dir.join(format!("Chocola-{version}-x86_64.msi")).exists() {
        return;
    }
    let notes = std::fs::read_to_string(dir.join(NOTES_FILE)).unwrap_or_default();
    let _ = std::fs::remove_dir_all(&dir);
    if let Ok(mut u) = UPDATED.lock() {
        *u = Some((version.to_string(), notes));
    }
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
    // Never interrupt an install the user already started.
    if matches!(prev, Status::Installing { .. } | Status::Restarting) {
        RUNNING.store(false, Ordering::SeqCst);
        return;
    }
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
    let client = release_client(Duration::from_secs(300)).map_err(|e| format!("Couldn't check for updates: {e}"))?;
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
    set(Status::Downloading { version: version.clone(), progress: 0.0 });
    let sig_bytes = download(&client, &sig.browser_download_url, MAX_SIGNATURE_BYTES, &mut |_| {})?;
    let msi_bytes = download(&client, &msi.browser_download_url, MAX_MSI_BYTES, &mut |progress| {
        set(Status::Downloading { version: version.clone(), progress })
    })?;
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
    write_file(&dir.join(NOTES_FILE), notes.as_bytes()).map_err(|e| format!("Couldn't save the update: {e}"))?;
    write_file(&path, &msi_bytes).map_err(|e| format!("Couldn't save the update: {e}"))?;
    Ok(Some(Status::Ready { version, path, notes }))
}

fn updates_dir() -> PathBuf {
    dirs::cache_dir().unwrap_or_else(std::env::temp_dir).join("Chocola").join("updates")
}

/// Checks a saved MSI against the `.minisig` saved next to it. Returns the
/// SHA-256 (hex) of the bytes that were checked.
fn verify_file(msi: &Path) -> Result<String, String> {
    let name = msi.file_name().and_then(|n| n.to_str()).filter(|n| safe_file_name(n)).ok_or("Bad installer name.")?;
    let bytes = std::fs::read(msi).map_err(|_| "The update is missing.".to_string())?;
    let sig = std::fs::read_to_string(msi.with_file_name(format!("{name}.minisig")))
        .map_err(|_| "The update's signature is missing.".to_string())?;
    verify(PUBLIC_KEY, &bytes, &sig, name)?;
    Ok(Sha256::digest(&bytes).iter().map(|b| format!("{b:02x}")).collect())
}

/// Re-verifies the ready installer and starts the silent install: a hidden
/// helper asks Windows for admin rights (UAC) and, once approved, the status
/// turns `Restarting` and the UI must close the app. The installer runs after
/// this process exits, then Chocola starts again. If the user declines UAC,
/// the update goes back to `Ready`. Errors end up in the status.
pub fn install_and_restart() {
    let Status::Ready { version, path, notes } = status() else { return };
    if let Err(e) = start_install(&path) {
        set(Status::Failed(e));
        return;
    }
    set(Status::Installing { version: version.clone() });
    let approved = path.with_file_name(APPROVED_FILE);
    std::thread::spawn(move || loop {
        if approved.exists() {
            set(Status::Restarting);
            return;
        }
        // Helper gone without approval: UAC was declined (or failed).
        if HELPER.lock().ok().and_then(|mut h| h.as_mut()?.try_wait().ok().flatten()).is_some() {
            set(if approved.exists() { Status::Restarting } else { Status::Ready { version, path, notes } });
            return;
        }
        std::thread::sleep(Duration::from_millis(100));
    });
}

static HELPER: Mutex<Option<std::process::Child>> = Mutex::new(None);

fn start_install(msi: &Path) -> Result<(), String> {
    let sha256 = verify_file(msi)?;
    let exe = std::env::current_exe().map_err(|e| format!("Couldn't find Chocola's own path: {e}"))?;
    let approved = msi.with_file_name(APPROVED_FILE);
    let _ = std::fs::remove_file(&approved);
    let script = helper_script(&elevated_script(std::process::id(), msi, &sha256), &exe, &approved);
    use std::os::windows::process::CommandExt;
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    let child = std::process::Command::new("powershell.exe")
        .args(["-NoProfile", "-NonInteractive", "-WindowStyle", "Hidden", "-EncodedCommand"])
        .arg(encode_utf16_base64(&script))
        .creation_flags(CREATE_NO_WINDOW)
        .spawn()
        .map_err(|e| format!("Couldn't start the installer: {e}"))?;
    if let Ok(mut h) = HELPER.lock() {
        *h = Some(child);
    }
    Ok(())
}

/// A path or name inside a single-quoted PowerShell string ('' escapes a
/// quote; nothing else is special there).
fn ps_quote(p: &Path) -> String {
    p.display().to_string().replace('\'', "''")
}

/// The step behind the UAC prompt: waits for Chocola to exit, reads the MSI
/// once, and stops (exit 3) unless those bytes are the ones whose signature
/// Chocola verified. They're installed from a new folder under Program Files,
/// which only administrators can write to, so the file can't be swapped after
/// the check. System tools are started by full path and modules come only from
/// PowerShell's own folder, since the user's settings could redirect both.
fn elevated_script(pid: u32, msi: &Path, sha256: &str) -> String {
    let name = ps_quote(Path::new(msi.file_name().unwrap_or_default()));
    format!(
        r#"$ErrorActionPreference = 'Stop'
$env:PSModulePath = "$PSHOME\Modules"
Wait-Process -Id {pid} -Timeout 60 -ErrorAction SilentlyContinue
$bytes = [IO.File]::ReadAllBytes('{msi}')
$hash = [BitConverter]::ToString([Security.Cryptography.SHA256]::Create().ComputeHash($bytes)).Replace('-', '')
if ($hash -ne '{sha256}') {{ exit 3 }}
$root = [Environment]::GetFolderPath('ProgramFiles')
$dir = [IO.Path]::Combine($root, 'Chocola-update-' + [Guid]::NewGuid().ToString('N'))
$code = 1
try {{
    [void][IO.Directory]::CreateDirectory($dir)
    $file = [IO.Path]::Combine($dir, '{name}')
    [IO.File]::WriteAllBytes($file, $bytes)
    $m = Start-Process -FilePath "$([Environment]::SystemDirectory)\msiexec.exe" -ArgumentList '/i',"`"$file`"",'/qn','/norestart' -Wait -PassThru
    $code = $m.ExitCode
}} finally {{
    Remove-Item -LiteralPath $dir -Recurse -Force -ErrorAction SilentlyContinue
}}
exit $code
"#,
        msi = ps_quote(msi),
    )
}

/// The unelevated helper. Start-Process returns once UAC is answered (and
/// throws if it was declined), so approval is marked here and the elevated
/// step never writes to a folder the user controls. Chocola is restarted from
/// here so it runs as the user, not as admin, and also when the install
/// failed, so the old version comes back.
fn helper_script(elevated: &str, exe: &Path, approved: &Path) -> String {
    format!(
        r#"try {{ $p = Start-Process -FilePath "$PSHOME\powershell.exe" -Verb RunAs -WindowStyle Hidden -PassThru -ErrorAction Stop -ArgumentList '-NoProfile','-NonInteractive','-WindowStyle','Hidden','-EncodedCommand','{inner}' }} catch {{ exit 1223 }}
[IO.File]::WriteAllText('{approved}', '')
$p.WaitForExit()
Start-Process -FilePath '{exe}'
"#,
        inner = encode_utf16_base64(elevated),
        approved = ps_quote(approved),
        exe = ps_quote(exe),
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

    /// Runs both real scripts, with only the UAC prompt, the staging root and
    /// msiexec swapped out. Returns (what "msiexec" was given, stage left over).
    fn run_install(tag: &str, on_disk: &[u8], verified: &[u8]) -> (Option<Vec<u8>>, bool) {
        let dir = std::env::temp_dir().join(format!("chocola O'Neil {tag} {}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("stage")).unwrap();
        let msi = dir.join("Chocola-9.9.9-x86_64.msi");
        std::fs::write(&msi, on_disk).unwrap();
        let sha: String = Sha256::digest(verified).iter().map(|b| format!("{b:02x}")).collect();
        let swap = |s: String, from: &str, to: &str| {
            assert_eq!(s.matches(from).count(), 1, "{from}");
            s.replace(from, to)
        };
        // A process that has already exited.
        let mut done = std::process::Command::new("cmd").args(["/c", "exit"]).spawn().unwrap();
        done.wait().unwrap();

        let inner = elevated_script(done.id(), &msi, &sha);
        let inner = swap(inner, "[Environment]::GetFolderPath('ProgramFiles')", &format!("'{}'", ps_quote(&dir.join("stage"))));
        let line = inner.lines().find(|l| l.contains("msiexec.exe")).unwrap().to_string();
        let inner = swap(inner, &line, &format!("[IO.File]::Copy($file, '{}'); $m = @{{ ExitCode = 0 }}", ps_quote(&dir.join("installed"))));

        let app = dir.join("app.cmd");
        std::fs::write(&app, "@echo x> \"%~dp0restarted\"\r\n").unwrap();
        let approved = dir.join(APPROVED_FILE);
        let outer = swap(helper_script(&inner, &app, &approved), "-Verb RunAs ", "");
        let status = std::process::Command::new("powershell.exe")
            .args(["-NoProfile", "-NonInteractive", "-EncodedCommand"])
            .arg(encode_utf16_base64(&outer))
            .status()
            .unwrap();
        assert!(status.success());
        assert!(approved.exists(), "approval is marked");
        for _ in 0..100 {
            if dir.join("restarted").exists() {
                break;
            }
            std::thread::sleep(Duration::from_millis(100));
        }
        assert!(dir.join("restarted").exists(), "Chocola comes back either way");
        let left = std::fs::read_dir(dir.join("stage")).unwrap().count() > 0;
        let installed = std::fs::read(dir.join("installed")).ok();
        std::thread::sleep(Duration::from_millis(300)); // app.cmd closing
        let _ = std::fs::remove_dir_all(&dir);
        (installed, left)
    }

    #[test]
    fn verified_installer_is_staged_and_run() {
        assert_eq!(run_install("good", b"signed msi", b"signed msi"), (Some(b"signed msi".to_vec()), false));
    }

    #[test]
    fn installer_swapped_after_the_check_is_refused() {
        assert_eq!(run_install("swapped", b"attacker msi", b"signed msi"), (None, false));
    }

    #[test]
    fn helper_elevates_and_carries_the_checked_hash() {
        let inner = elevated_script(42, Path::new("C:/Users/O'Neil/x.msi"), "abc123");
        assert!(inner.contains("Wait-Process -Id 42") && inner.contains("-ne 'abc123'") && inner.contains("ReadAllBytes('C:/Users/O''Neil/x.msi')"));
        let s = helper_script(&inner, Path::new("C:/P F/Chocola.exe"), Path::new("C:/Users/O'Neil/approved"));
        assert!(s.contains("-Verb RunAs") && s.contains("'C:/Users/O''Neil/approved'") && s.contains("-FilePath 'C:/P F/Chocola.exe'"));
        let b64 = s.split("'-EncodedCommand','").nth(1).unwrap().split('\'').next().unwrap();
        assert_eq!(decode_utf16_base64(b64), inner);
        assert!(!inner.contains("approved"), "the elevated step writes nothing to the user's folder");
        // CreateProcess allows 32767 characters.
        assert!(encode_utf16_base64(&s).len() < 30_000);
    }

    fn decode_utf16_base64(s: &str) -> String {
        const T: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
        let mut bits = Vec::new();
        for c in s.bytes().filter(|&c| c != b'=') {
            let v = T.iter().position(|&t| t == c).unwrap() as u32;
            for i in (0..6).rev() { bits.push((v >> i) & 1); }
        }
        let bytes: Vec<u8> = bits.chunks(8).filter(|c| c.len() == 8).map(|c| c.iter().fold(0u8, |a, &b| a << 1 | b as u8)).collect();
        let units: Vec<u16> = bytes.chunks(2).filter(|c| c.len() == 2).map(|c| u16::from_le_bytes([c[0], c[1]])).collect();
        String::from_utf16(&units).unwrap()
    }
}
