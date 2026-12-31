//! "Install in Unity" on the Shader Audio page: fetches the latest Perplexity
//! shader release (shader + Chocola Audio Bridge setup script) from GitHub,
//! checks it was signed with the Chocola shader key, and gets Unity's own
//! import window to open for it in the user's avatar project.
//!
//! Handing a .unitypackage to a running editor (`Unity.exe -openfile`, or the
//! file association) has been broken since Unity 2018: it starts a second
//! process that quits without importing. Instead Chocola drops a small fixed
//! editor script into the project; when Unity next refreshes it opens the
//! import window for the verified file and deletes itself. If the project
//! isn't open, Chocola launches the Unity version the project asks for.
//!
//! A .unitypackage carries editor scripts that run inside Unity, so the
//! signature is the trust boundary: nothing touches Unity unless it verifies
//! against the public key compiled into Chocola. HTTPS and the hosting account
//! are not trusted on their own. Releases are signed by `publish-shader.ps1`.

use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::Duration;

use minisign_verify::{PublicKey, Signature};
use serde::Deserialize;

const LATEST_RELEASE_API: &str =
    "https://api.github.com/repos/aafidev/PerplexityShader/releases/latest";
pub(crate) const PUBLIC_KEY: &str = include_str!("../shader-signing.pub");
const MAX_PACKAGE_BYTES: u64 = 64 * 1024 * 1024;
const MAX_SIGNATURE_BYTES: u64 = 4 * 1024;
/// Written into the project; Unity runs it on the next refresh. Its path is
/// fixed so it can find and delete itself.
const IMPORT_SCRIPT_PATH: &str = "Assets/Editor/ChocolaImport.cs";
const IMPORT_SCRIPT: &str = r#"// Written by Chocola to open Unity's import window for a verified shader
// package. It deletes itself when it runs; safe to delete by hand.
#if UNITY_EDITOR
using System.IO;
using UnityEditor;

[InitializeOnLoad]
static class ChocolaImport
{
    const string Package = @"__PACKAGE__";

    static ChocolaImport()
    {
        EditorApplication.delayCall += () =>
        {
            const string self = "Assets/Editor/ChocolaImport.cs";
            File.Delete(self);
            File.Delete(self + ".meta");
            if (File.Exists(Package))
                AssetDatabase.ImportPackage(Package, true);
            else
                AssetDatabase.Refresh();
        };
    }
}
#endif
"#;

#[derive(Clone, PartialEq)]
pub enum Status {
    Idle,
    Busy(String),
    Done(String),
    Failed(String),
}

static STATUS: Mutex<Status> = Mutex::new(Status::Idle);

pub fn status() -> Status {
    STATUS.lock().map(|s| s.clone()).unwrap_or(Status::Idle)
}

/// Sets the status line shown next to the install button. Also used by the
/// UI to report project-picker errors.
pub fn set_status(s: Status) {
    if let Ok(mut cur) = STATUS.lock() {
        *cur = s;
    }
}

/// Starts the download/verify/import on a background thread. No-op while one
/// is already running.
pub fn start() {
    {
        let Ok(mut cur) = STATUS.lock() else { return };
        if matches!(*cur, Status::Busy(_)) {
            return;
        }
        *cur = Status::Busy("Checking for the latest version…".into());
    }
    std::thread::spawn(|| {
        set_status(match install_latest() {
            Ok(msg) => Status::Done(msg),
            Err(msg) => Status::Failed(msg),
        });
    });
}

#[derive(Deserialize)]
struct Release {
    tag_name: String,
    assets: Vec<Asset>,
}

#[derive(Deserialize)]
struct Asset {
    name: String,
    browser_download_url: String,
}

fn install_latest() -> Result<String, String> {
    let project = project().ok_or("Choose your Unity avatar project first.")?;
    check_project(&project)?;

    let client = release_client(Duration::from_secs(120)).map_err(|e| format!("Couldn't start the download: {e}"))?;
    let release: Release = client
        .get(LATEST_RELEASE_API)
        .send()
        .and_then(|r| r.error_for_status())
        .and_then(|r| r.json())
        .map_err(|e| format!("Couldn't reach GitHub: {}", e.without_url()))?;

    let package = release
        .assets
        .iter()
        .find(|a| a.name.ends_with(".unitypackage"))
        .ok_or("The latest release has no Unity package.")?;
    let sig_name = format!("{}.minisig", package.name);
    let signature = release
        .assets
        .iter()
        .find(|a| a.name == sig_name)
        .ok_or("The latest release isn't signed, so Chocola won't install it.")?;

    set_status(Status::Busy(format!("Downloading Perplexity {}…", release.tag_name)));
    let sig_bytes = download(&client, &signature.browser_download_url, MAX_SIGNATURE_BYTES, &mut |_| {})?;
    let pkg_bytes = download(&client, &package.browser_download_url, MAX_PACKAGE_BYTES, &mut |_| {})?;
    let sig_text = String::from_utf8(sig_bytes).map_err(|_| "The signature file is damaged.".to_string())?;
    verify(PUBLIC_KEY, &pkg_bytes, &sig_text, &package.name)?;

    let path = save(&package.name, &pkg_bytes)?;
    queue_import(&project, &path)?;
    let tag = &release.tag_name;
    if project_is_open(&project) {
        return Ok(format!("Perplexity {tag} is verified. Switch to Unity and its import window opens."));
    }
    let version = editor_version(&project)?;
    match find_editor(&version) {
        Some(editor) => {
            std::process::Command::new(editor)
                .arg("-projectPath")
                .arg(&project)
                .spawn()
                .map_err(|e| format!("Couldn't start Unity: {e}"))?;
            Ok(format!("Perplexity {tag} is verified. Opening Unity; the import window appears once the project loads."))
        }
        None => Ok(format!(
            "Perplexity {tag} is verified. Open the project in Unity {version} and the import window appears."
        )),
    }
}

// ── Project ──────────────────────────────────────────────────────────────────

fn project_file() -> PathBuf {
    crate::secrets::app_dir().join("unity_project.txt")
}

/// The avatar project chosen in Chocola, if any.
pub fn project() -> Option<PathBuf> {
    let p = std::fs::read_to_string(project_file()).ok()?;
    let p = p.trim();
    (!p.is_empty()).then(|| PathBuf::from(p))
}

/// Remembers `path` as the avatar project if it is a Unity project.
pub fn set_project(path: &Path) -> Result<(), String> {
    check_project(path)?;
    std::fs::write(project_file(), path.to_string_lossy().as_bytes())
        .map_err(|e| format!("Couldn't save the project choice: {e}"))
}

fn check_project(path: &Path) -> Result<(), String> {
    if path.join("Assets").is_dir() && path.join("ProjectSettings/ProjectVersion.txt").is_file() {
        Ok(())
    } else {
        Err("That folder isn't a Unity project (it needs Assets and ProjectSettings).".into())
    }
}

/// A running editor holds `Temp/UnityLockfile` open exclusively; a leftover
/// file from a crash can be opened, so it doesn't count.
fn project_is_open(project: &Path) -> bool {
    let lock = project.join("Temp").join("UnityLockfile");
    lock.exists() && std::fs::OpenOptions::new().write(true).open(&lock).is_err()
}

/// `m_EditorVersion` from ProjectSettings/ProjectVersion.txt.
fn editor_version(project: &Path) -> Result<String, String> {
    let text = std::fs::read_to_string(project.join("ProjectSettings/ProjectVersion.txt"))
        .map_err(|e| format!("Couldn't read the project's Unity version: {e}"))?;
    text.lines()
        .find_map(|l| l.strip_prefix("m_EditorVersion:"))
        .map(|v| v.trim().to_string())
        .filter(|v| !v.is_empty() && v.chars().all(|c| c.is_ascii_alphanumeric() || c == '.'))
        .ok_or_else(|| "Couldn't read the project's Unity version.".to_string())
}

/// That exact editor version in Unity Hub's default or custom install folder.
fn find_editor(version: &str) -> Option<PathBuf> {
    let mut roots = Vec::new();
    if let Ok(pf) = std::env::var("ProgramFiles") {
        roots.push(PathBuf::from(pf).join("Unity").join("Hub").join("Editor"));
    }
    // Hub stores a custom install folder as a JSON string.
    if let Some(custom) = dirs::config_dir()
        .and_then(|d| std::fs::read_to_string(d.join("UnityHub").join("secondaryInstallPath.json")).ok())
        .and_then(|j| serde_json::from_str::<String>(&j).ok())
        .filter(|s| !s.is_empty())
    {
        roots.push(PathBuf::from(custom));
    }
    roots
        .into_iter()
        .map(|r| r.join(version).join("Editor").join("Unity.exe"))
        .find(|p| p.is_file())
}

/// Puts the one-shot import script into the project, pointing at `package`.
fn queue_import(project: &Path, package: &Path) -> Result<(), String> {
    let package = package.to_string_lossy();
    // Verbatim C# string: only `"` needs escaping (and can't occur in a Windows path).
    let script = IMPORT_SCRIPT.replace("__PACKAGE__", &package.replace('"', "\"\""));
    let path = project.join(IMPORT_SCRIPT_PATH);
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir).map_err(|e| format!("Couldn't write to the project: {e}"))?;
    }
    write_file(&path, script.as_bytes()).map_err(|e| format!("Couldn't write to the project: {e}"))
}

/// HTTPS on GitHub or its download hosts: the only place releases come from.
fn is_github(url: &reqwest::Url) -> bool {
    let host = url.host_str().unwrap_or("");
    url.scheme() == "https" && (host == "github.com" || host == "api.github.com" || host.ends_with(".githubusercontent.com"))
}

/// The client for every release request. Redirects are held to [`is_github`]
/// too, so release metadata can't steer Chocola to plain HTTP or to an
/// address on the user's own network.
pub(crate) fn release_client(timeout: Duration) -> reqwest::Result<reqwest::blocking::Client> {
    reqwest::blocking::Client::builder()
        .user_agent(concat!("Chocola/", env!("CARGO_PKG_VERSION")))
        .timeout(timeout)
        .https_only(true)
        .redirect(reqwest::redirect::Policy::custom(|hop| {
            if hop.previous().len() > 5 {
                hop.error("too many redirects")
            } else if is_github(hop.url()) {
                hop.follow()
            } else {
                hop.error("redirected away from GitHub")
            }
        }))
        .build()
}

/// GET with a size cap, so a hostile or broken server can't fill memory.
/// `progress` gets 0..=1 as bytes arrive (only when the size is known).
pub(crate) fn download(
    client: &reqwest::blocking::Client,
    url: &str,
    max: u64,
    progress: &mut dyn FnMut(f32),
) -> Result<Vec<u8>, String> {
    if !reqwest::Url::parse(url).is_ok_and(|u| is_github(&u)) {
        return Err("Refusing a download that isn't from GitHub over HTTPS.".into());
    }
    let resp = client
        .get(url)
        .send()
        .and_then(|r| r.error_for_status())
        .map_err(|e| format!("Download failed: {}", e.without_url()))?;
    if resp.content_length().is_some_and(|n| n > max) {
        return Err("The download is larger than expected; stopped.".into());
    }
    let total = resp.content_length();
    let mut body = resp.take(max + 1);
    let mut bytes = Vec::new();
    let mut chunk = [0u8; 64 * 1024];
    loop {
        let n = body.read(&mut chunk).map_err(|e| format!("Download failed: {e}"))?;
        if n == 0 {
            break;
        }
        bytes.extend_from_slice(&chunk[..n]);
        if let Some(total) = total.filter(|&t| t > 0) {
            progress((bytes.len() as f32 / total as f32).min(1.0));
        }
    }
    if bytes.len() as u64 > max {
        return Err("The download is larger than expected; stopped.".into());
    }
    Ok(bytes)
}

/// The file must be signed by the Chocola release key (shader packages and
/// app updates share it), and the signed trusted comment must name this
/// exact file, so a validly signed file can't be passed off under another name.
pub(crate) fn verify(public_key: &str, package: &[u8], signature: &str, expected_name: &str) -> Result<(), String> {
    let key = PublicKey::decode(public_key).map_err(|_| "Chocola's signing key is damaged.".to_string())?;
    let sig = Signature::decode(signature).map_err(|_| "The signature file is damaged.".to_string())?;
    key.verify(package, &sig, false)
        .map_err(|_| "The download's signature doesn't match. It was not installed.".to_string())?;
    if sig.trusted_comment() != expected_name {
        return Err("The signature is for a different file. It was not installed.".into());
    }
    Ok(())
}

/// Release asset names become file names, so only allow a plain name.
pub(crate) fn safe_file_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 128
        && !name.starts_with('.')
        && name.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_'))
}

fn save(name: &str, bytes: &[u8]) -> Result<PathBuf, String> {
    if !safe_file_name(name) {
        return Err("The package has an unexpected file name.".into());
    }
    let dir = dirs::cache_dir()
        .unwrap_or_else(std::env::temp_dir)
        .join("Chocola")
        .join("shaders");
    std::fs::create_dir_all(&dir).map_err(|e| format!("Couldn't save the package: {e}"))?;
    let path = dir.join(name);
    write_file(&path, bytes).map_err(|e| format!("Couldn't save the package: {e}"))?;
    Ok(path)
}

/// Write via a temp file + rename so a reader never sees half a file.
pub(crate) fn write_file(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    let tmp = path.with_extension("part");
    std::fs::write(&tmp, bytes)?;
    std::fs::rename(&tmp, path)
}

#[cfg(test)]
mod tests {
    use super::*;

    // Fixture signed with a throwaway test key (not the release key):
    // minisign -G -E -W ; minisign -S -t "Test-v1.unitypackage" -m Test-v1.unitypackage
    const TEST_PUB: &str = include_str!("../tests/fixtures/test-key.pub");
    const TEST_PKG: &[u8] = include_bytes!("../tests/fixtures/Test-v1.unitypackage");
    const TEST_SIG: &str = include_str!("../tests/fixtures/Test-v1.unitypackage.minisig");

    #[test]
    fn release_key_parses() {
        assert!(PublicKey::decode(PUBLIC_KEY).is_ok());
    }

    #[test]
    fn signed_package_verifies() {
        assert!(verify(TEST_PUB, TEST_PKG, TEST_SIG, "Test-v1.unitypackage").is_ok());
    }

    #[test]
    fn tampered_package_is_rejected() {
        let mut pkg = TEST_PKG.to_vec();
        pkg[0] ^= 1;
        assert!(verify(TEST_PUB, &pkg, TEST_SIG, "Test-v1.unitypackage").is_err());
    }

    #[test]
    fn signature_for_another_name_is_rejected() {
        assert!(verify(TEST_PUB, TEST_PKG, TEST_SIG, "Other-v2.unitypackage").is_err());
    }

    #[test]
    fn release_key_rejects_test_signature() {
        assert!(verify(PUBLIC_KEY, TEST_PKG, TEST_SIG, "Test-v1.unitypackage").is_err());
    }

    #[test]
    fn downloads_stay_on_github_over_https() {
        let ok = |u: &str| is_github(&reqwest::Url::parse(u).unwrap());
        assert!(ok("https://github.com/aafidev/chocola-osc/releases/download/v1/x.msi"));
        assert!(ok("https://release-assets.githubusercontent.com/x?sig=1"));
        for bad in [
            "http://github.com/x",
            "https://127.0.0.1:9697/x",
            "https://192.168.1.1/x",
            "https://github.com.evil.example/x",
            "https://github.com@evil.example/x",
            "https://evilgithubusercontent.com/x",
        ] {
            assert!(!ok(bad), "{bad}");
        }
    }

    /// `cargo test -- --ignored live_release_download --nocapture`
    #[test]
    #[ignore]
    fn live_release_download_follows_githubs_redirect() {
        let client = release_client(Duration::from_secs(60)).unwrap();
        let release: Release = client.get(LATEST_RELEASE_API).send().unwrap().error_for_status().unwrap().json().unwrap();
        let sig = release.assets.iter().find(|a| a.name.ends_with(".minisig")).unwrap();
        let bytes = download(&client, &sig.browser_download_url, MAX_SIGNATURE_BYTES, &mut |_| {}).unwrap();
        assert!(Signature::decode(std::str::from_utf8(&bytes).unwrap()).is_ok());
        // github.com redirecting off the allowed hosts (its own docs site) is refused.
        assert!(client.get("https://github.com/docs").send().map_or(true, |r| is_github(r.url())));
    }

    #[test]
    fn unsafe_names_are_rejected() {
        assert!(safe_file_name("PerplexityShader-Aayuri-v1.2.0.unitypackage"));
        for bad in ["../x.unitypackage", "a\\b.unitypackage", "C:x.unitypackage", ".hidden", ""] {
            assert!(!safe_file_name(bad), "{bad}");
        }
    }

    #[test]
    fn import_script_points_at_package() {
        let dir = std::env::temp_dir().join(format!("chocola-test-{}", std::process::id()));
        let pkg = dir.join("Perplexity.unitypackage");
        queue_import(&dir, &pkg).unwrap();
        let script = std::fs::read_to_string(dir.join(IMPORT_SCRIPT_PATH)).unwrap();
        let _ = std::fs::remove_dir_all(&dir);
        assert!(script.contains(&format!("@\"{}\"", pkg.display())));
        assert!(script.contains(&format!("\"{IMPORT_SCRIPT_PATH}\"")));
        assert!(!script.contains("__PACKAGE__"));
    }

    #[test]
    fn editor_version_is_read_and_checked() {
        let dir = std::env::temp_dir().join(format!("chocola-ver-{}", std::process::id()));
        std::fs::create_dir_all(dir.join("ProjectSettings")).unwrap();
        let file = dir.join("ProjectSettings/ProjectVersion.txt");
        std::fs::write(&file, "m_EditorVersion: 2022.3.22f1\nm_EditorVersionWithRevision: x\n").unwrap();
        assert_eq!(editor_version(&dir).unwrap(), "2022.3.22f1");
        std::fs::write(&file, "m_EditorVersion: ../../evil\n").unwrap();
        assert!(editor_version(&dir).is_err());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
