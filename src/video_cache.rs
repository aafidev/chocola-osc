//! Saves a copy of every video VRChat's world players load (USharpVideo,
//! VideoTXL, ProTV, PyPyDance, …) through yt-dlp. VRChat itself still streams
//! them; this is a personal archive of what you watched. VRChat's video
//! player logs every URL it resolves to its output log; this tails the newest
//! log for that one line and queues a background download the first time
//! each URL is seen this run (skipping anything already on disk).
//!
//! Works with one switch: it saves to `Videos\VRChat Video Cache` unless the
//! user picks another folder, and uses VRChat's own yt-dlp when there isn't
//! one on PATH. Off by default; the watcher idles until enabled.

use std::collections::HashSet;
use std::hash::{Hash, Hasher};
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::Sender;
use std::time::Duration;

use serde::{Deserialize, Serialize};

/// Shared with the UI: flips the watcher on/off without restarting it.
pub fn enabled_flag() -> &'static AtomicBool {
    static FLAG: AtomicBool = AtomicBool::new(false);
    &FLAG
}

/// Persisted like the downloader's settings, in `%APPDATA%\Chocola\video_cache.json`.
#[derive(Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    pub enabled: bool,
    pub cache_dir: String,
}

impl Default for Settings {
    fn default() -> Self {
        Settings { enabled: false, cache_dir: String::new() }
    }
}

impl Settings {
    /// The folder the user picked (same "must be absolute" rule as the
    /// downloader's), else `%USERPROFILE%\Videos\VRChat Video Cache`.
    pub fn folder(&self) -> Option<PathBuf> {
        let p = PathBuf::from(self.cache_dir.trim());
        if p.is_absolute() {
            return Some(p);
        }
        let home = PathBuf::from(std::env::var_os("USERPROFILE")?);
        Some(home.join("Videos").join("VRChat Video Cache"))
    }

    fn path() -> PathBuf {
        crate::secrets::app_dir().join("video_cache.json")
    }

    pub fn load() -> Self {
        let s = std::fs::read_to_string(Self::path())
            .ok()
            .and_then(|s| serde_json::from_str::<Settings>(&s).ok())
            .unwrap_or_default();
        enabled_flag().store(s.enabled, Ordering::Relaxed);
        s
    }

    pub fn save(&self) {
        enabled_flag().store(self.enabled, Ordering::Relaxed);
        if let Ok(json) = serde_json::to_string_pretty(self) {
            if let Err(e) = std::fs::write(Self::path(), json) {
                eprintln!("[VideoCache] Failed to save settings: {e}");
            }
        }
    }
}

/// Live state of the cache, streamed to the UI thread for a short feed.
#[derive(Clone, Debug)]
pub enum Event {
    Queued { url: String },
    Cached { url: String, path: PathBuf },
    Failed { url: String, reason: String },
}

/// Starts the watcher thread. Call once at startup; it idles until
/// `Settings.enabled` (read fresh from disk each tick) is true.
pub fn spawn(event_tx: Sender<Event>) {
    std::thread::Builder::new()
        .name("chocola-video-cache".into())
        .spawn(move || {
            let mut seen_this_run: HashSet<String> = HashSet::new();
            let mut cur_log: Option<PathBuf> = None;
            let mut pos: u64 = 0;
            loop {
                std::thread::sleep(Duration::from_secs(2));
                if !enabled_flag().load(Ordering::Relaxed) {
                    continue;
                }
                let Some(dir) = vrchat_dir() else { continue };
                let Some(log) = latest_log(&dir) else { continue };
                if cur_log.as_deref() != Some(log.as_path()) {
                    // New session's log: start from its current end so a
                    // long-running world doesn't get re-downloaded in bulk
                    // the moment caching is switched on.
                    cur_log = Some(log.clone());
                    pos = std::fs::metadata(&log).map(|m| m.len()).unwrap_or(0);
                }
                let Ok(mut file) = std::fs::File::open(&log) else { continue };
                let len = file.metadata().map(|m| m.len()).unwrap_or(0);
                if len < pos {
                    pos = 0; // log rotated/truncated under us
                }
                if file.seek(SeekFrom::Start(pos)).is_err() {
                    continue;
                }
                let mut buf = Vec::new();
                if file.read_to_end(&mut buf).is_err() {
                    continue;
                }
                pos = len;
                for line in String::from_utf8_lossy(&buf).lines() {
                    if let Some(url) = extract_video_url(line) {
                        if seen_this_run.insert(url.clone()) {
                            queue_download(url, event_tx.clone());
                        }
                    }
                }
            }
        })
        .ok();
}

/// `%USERPROFILE%\AppData\LocalLow\VRChat\VRChat`, where every build of
/// VRChat writes its session logs (and keeps its `Tools\yt-dlp.exe`).
pub fn vrchat_dir() -> Option<PathBuf> {
    let appdata = std::env::var_os("APPDATA")?; // …\AppData\Roaming
    let appdata_root = Path::new(&appdata).parent()?.to_path_buf(); // …\AppData
    Some(appdata_root.join("LocalLow").join("VRChat").join("VRChat"))
}

/// Most recently modified `output_log_*.txt` — the current session's.
fn latest_log(dir: &Path) -> Option<PathBuf> {
    std::fs::read_dir(dir)
        .ok()?
        .filter_map(|e| e.ok())
        .map(|e| e.path())
        .filter(|p| {
            p.file_name()
                .and_then(|n| n.to_str())
                .map(|n| n.starts_with("output_log_") && n.ends_with(".txt"))
                .unwrap_or(false)
        })
        .max_by_key(|p| std::fs::metadata(p).and_then(|m| m.modified()).ok())
}

/// VRChat's own video player logs every URL it resolves as:
/// `… Log        -  [Video Playback] Attempting to resolve URL 'https://…'`
/// — the same line VRCX and other companion tools key off.
const URL_MARKER: &str = "[Video Playback] Attempting to resolve URL '";

fn extract_video_url(line: &str) -> Option<String> {
    let i = line.find(URL_MARKER)? + URL_MARKER.len();
    let rest = &line[i..];
    let end = rest.find('\'')?;
    Some(rest[..end].to_string())
}

/// Deterministic short key for a URL, used as the cached file's stem so the
/// same video is never downloaded twice (even across restarts).
fn cache_key(url: &str) -> String {
    let mut h = std::collections::hash_map::DefaultHasher::new();
    url.hash(&mut h);
    format!("{:016x}", h.finish())
}

/// Any file already on disk whose stem is this key.
fn find_cached(dir: &Path, key: &str) -> Option<PathBuf> {
    std::fs::read_dir(dir).ok()?.filter_map(|e| e.ok()).map(|e| e.path()).find(|p| {
        p.file_stem().and_then(|s| s.to_str()).map(|s| s == key).unwrap_or(false)
    })
}

fn queue_download(url: String, tx: Sender<Event>) {
    std::thread::Builder::new()
        .name("chocola-video-cache-dl".into())
        .spawn(move || {
            if let Err(e) = crate::ytdl::check_url(&url) {
                let _ = tx.send(Event::Failed { url, reason: e });
                return;
            }
            let settings = Settings::load();
            let Some(dir) = settings.folder() else { return }; // no user profile: nowhere to save
            if let Err(e) = std::fs::create_dir_all(&dir) {
                let _ = tx.send(Event::Failed { url, reason: e.to_string() });
                return;
            }
            let key = cache_key(&url);
            if find_cached(&dir, &key).is_some() {
                return; // already cached from this or a previous session
            }
            let _ = tx.send(Event::Queued { url: url.clone() });

            let out_template = dir.join(format!("{key}.%(ext)s"));
            let mut cmd = crate::ytdl::yt_dlp();
            // Best quality needs ffmpeg to merge video + audio; without it,
            // take the best single file that already has both.
            if crate::ytdl::has_ffmpeg() {
                cmd.arg("-f").arg("bv*+ba/b").arg("--merge-output-format").arg("mp4");
            } else {
                cmd.arg("-f").arg("b[ext=mp4]/b");
            }
            cmd.arg("--no-playlist")
                .arg("-o").arg(&out_template);
            if Path::new("cookies.txt").exists() {
                cmd.arg("--cookies").arg("cookies.txt");
            }
            cmd.arg("--").arg(&url);

            match cmd.output() {
                Ok(o) if o.status.success() => {
                    let path = find_cached(&dir, &key).unwrap_or(out_template);
                    let _ = tx.send(Event::Cached { url, path });
                }
                Ok(o) => {
                    let _ = tx.send(Event::Failed { url, reason: crate::ytdl::first_line(&o.stderr) });
                }
                Err(e) => {
                    let _ = tx.send(Event::Failed { url, reason: e.to_string() });
                }
            }
        })
        .ok();
}

/// (file count, total bytes) of the cache folder, for the UI.
pub fn usage(dir: &Path) -> (usize, u64) {
    std::fs::read_dir(dir)
        .map(|rd| {
            rd.flatten()
                .filter_map(|e| e.metadata().ok().filter(|m| m.is_file()))
                .fold((0, 0), |(n, b), m| (n + 1, b + m.len()))
        })
        .unwrap_or((0, 0))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn video_urls_are_extracted_from_the_log_line() {
        let line = "2024.01.01 12:00:00 Log        -  [Video Playback] Attempting to resolve URL 'https://youtu.be/dQw4w9WgXcQ'";
        assert_eq!(extract_video_url(line), Some("https://youtu.be/dQw4w9WgXcQ".to_string()));
        assert_eq!(extract_video_url("2024.01.01 12:00:00 Log  -  unrelated line"), None);
    }

    #[test]
    fn cache_keys_are_stable_and_distinct() {
        let a = cache_key("https://youtu.be/one");
        let b = cache_key("https://youtu.be/one");
        let c = cache_key("https://youtu.be/two");
        assert_eq!(a, b);
        assert_ne!(a, c);
    }

    #[test]
    fn relative_or_empty_folders_use_the_default() {
        let mut s = Settings::default();
        let default = s.folder().expect("default folder");
        assert!(default.ends_with(r"Videos\VRChat Video Cache"));
        s.cache_dir = "cache".into();
        assert_eq!(s.folder(), Some(default));
        s.cache_dir = r"C:\Users\me\VideoCache".into();
        assert_eq!(s.folder(), Some(PathBuf::from(r"C:\Users\me\VideoCache")));
    }
}
