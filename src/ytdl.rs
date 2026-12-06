// src/ytdl.rs
//
// Audio downloads through yt-dlp: anything yt-dlp supports (YouTube,
// SoundCloud, Bandcamp, Twitch, …), with live progress events for the UI and
// optional VRChat chatbox announcements ("⬇ … 50% … ✓").
//
// Security shape (kept from the audit): every URL is checked to be http(s),
// `--` terminates yt-dlp's option parsing, release-asset file names are
// validated, and raw downloader errors never reach the public chatbox.

use serde::{Deserialize, Serialize};
use std::io::{BufRead, BufReader};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::Mutex;
use std::time::Instant;

/// Live state of a download, streamed to the UI thread.
#[derive(Clone, Debug)]
pub enum Event {
    /// Title resolved; yt-dlp is starting.
    Starting { title: String },
    Progress { percent: f32, speed: String, eta: String },
    Done { filename: String },
    /// `reason` is shown in the app only, never in VRChat.
    Failed { reason: String },
}

/// Where the downloader saves files and whether it announces in VRChat.
/// Persisted like chatbox settings, in `%APPDATA%\Chocola\downloader.json`.
#[derive(Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    pub output_dir: String,
    pub announce_chatbox: bool,
}

impl Default for Settings {
    fn default() -> Self {
        Settings { output_dir: "output".into(), announce_chatbox: true }
    }
}

impl Settings {
    fn path() -> PathBuf {
        crate::secrets::app_dir().join("downloader.json")
    }

    pub fn load() -> Self {
        std::fs::read_to_string(Self::path())
            .ok()
            .and_then(|s| serde_json::from_str::<Settings>(&s).ok())
            .unwrap_or_default()
    }

    pub fn save(&self) {
        if let Ok(json) = serde_json::to_string_pretty(self) {
            if let Err(e) = std::fs::write(Self::path(), json) {
                eprintln!("[Downloader] Failed to save settings: {e}");
            }
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum SearchEngine {
    YouTube,
    SoundCloud,
}

impl SearchEngine {
    pub fn name(self) -> &'static str {
        match self {
            SearchEngine::YouTube => "YouTube",
            SearchEngine::SoundCloud => "SoundCloud",
        }
    }

    fn prefix(self) -> &'static str {
        match self {
            SearchEngine::YouTube => "ytsearch",
            SearchEngine::SoundCloud => "scsearch",
        }
    }
}

/// Only http(s) URLs go to yt-dlp; anything else (e.g. a value starting with
/// `-`) could be read as an option.
fn check_url(url: &str) -> Result<(), String> {
    let lower = url.trim().to_ascii_lowercase();
    if lower.starts_with("https://") || lower.starts_with("http://") {
        Ok(())
    } else {
        Err("Only http(s) links can be downloaded.".to_string())
    }
}

/// Hostname of a URL, lowercased, without the `www.`.
fn host(url: &str) -> String {
    let rest = url
        .trim()
        .trim_start_matches("https://")
        .trim_start_matches("http://");
    let host = rest.split('/').next().unwrap_or(rest);
    let host = host.trim_start_matches("www.");
    host.to_ascii_lowercase()
}

/// Site name for display. yt-dlp handles the actual extraction; this only
/// picks the label (and the pill icon) shown in the UI.
pub fn platform(url: &str) -> &'static str {
    let h = host(url);
    if h == "youtu.be" || h == "youtube.com" || h.starts_with("m.youtube.") {
        "YouTube"
    } else if h == "music.youtube.com" {
        "YT Music"
    } else if h == "soundcloud.com" || h == "on.soundcloud.com" || h.starts_with("m.soundcloud.") || h.starts_with("snd.tc") {
        "SoundCloud"
    } else if h.ends_with("bandcamp.com") {
        "Bandcamp"
    } else if h == "twitch.tv" || h.starts_with("clips.twitch.") {
        "Twitch"
    } else if h == "x.com" || h == "twitter.com" {
        "X"
    } else if h == "bilibili.com" || h.ends_with(".bilibili.com") {
        "Bilibili"
    } else if h.ends_with(".nicovideo.jp") {
        "Niconico"
    } else {
        "Web"
    }
}

/// Video title as a filesystem-safe file stem.
pub fn get_title(url: &str) -> Result<String, String> {
    check_url(url)?;
    let output = Command::new("yt-dlp")
        .arg("--get-title")
        .arg("--")
        .arg(url)
        .output()
        .map_err(|e| format!("Failed to start yt-dlp for title: {e}"))?;
    if !output.status.success() {
        return Err(first_line(&output.stderr));
    }
    let forbidden = ['/', '\\', ':', '*', '?', '"', '<', '>', '|'];
    Ok(String::from_utf8_lossy(&output.stdout)
        .trim()
        .chars()
        .map(|c| if forbidden.contains(&c) { '_' } else { c })
        .collect())
}

/// First non-empty stderr line, trimmed — that's yt-dlp's actual error.
fn first_line(stderr: &[u8]) -> String {
    let text = String::from_utf8_lossy(stderr);
    text.lines()
        .rev()
        .find(|l| l.contains("ERROR:"))
        .or_else(|| text.lines().find(|l| !l.trim().is_empty()))
        .unwrap_or("yt-dlp failed.")
        .trim()
        .to_string()
}

/// Runs a download and streams progress through `send`. Blocks, so call it
/// on a worker thread. Announcements to the VRChat chatbox are sent here,
/// throttled to VRChat's rate limit.
pub fn run_job(url: &str, preset_title: Option<String>, settings: &Settings, send: &dyn Fn(Event)) {
    if let Err(e) = check_url(url) {
        send(Event::Failed { reason: e });
        return;
    }
    let title = match preset_title {
        Some(t) => t,
        None => match get_title(url) {
            Ok(t) => t,
            Err(e) => {
                send(Event::Failed { reason: e });
                return;
            }
        },
    };
    let platform = platform(url);
    send(Event::Starting { title: title.clone() });
    if settings.announce_chatbox {
        announce(&format!("⬇ Downloading from {platform}\n{title}"), true);
    }

    let output_dir = PathBuf::from(&settings.output_dir);
    if let Err(e) = std::fs::create_dir_all(&output_dir) {
        send(Event::Failed { reason: format!("Couldn't create {}: {e}", output_dir.display()) });
        return;
    }
    let stem = title.trim();
    let safe_stem: String = stem
        .chars()
        .take(120)
        .map(|c| if c.is_control() { ' ' } else { c })
        .collect();
    let out_template = output_dir.join(format!("{safe_stem}.%(ext)s"));

    let mut cmd = Command::new("yt-dlp");
    cmd.arg("-x") // extract audio
        .arg("--audio-format").arg("mp3")
        .arg("--newline") // one progress line per update instead of \r spam
        .arg("-o").arg(out_template.as_os_str());
    if Path::new("cookies.txt").exists() {
        cmd.arg("--cookies").arg("cookies.txt");
    }
    cmd.arg("--").arg(url);
    cmd.stdout(Stdio::piped()).stderr(Stdio::piped());
    let cmd = match cmd.spawn() {
        Ok(c) => c,
        Err(e) => {
            send(Event::Failed { reason: format!("Failed to start yt-dlp: {e}") });
            return;
        }
    };

    let mut child = cmd;
    let stderr_handle = child.stderr.take();
    // Drain stderr on its own thread so the pipe never blocks yt-dlp.
    let stderr_thread = std::thread::spawn(move || {
        let mut buf = Vec::new();
        if let Some(mut e) = stderr_handle {
            let _ = std::io::Read::read_to_end(&mut e, &mut buf);
        }
        buf
    });

    let mut half_announced = false;
    if let Some(stdout) = child.stdout.take() {
        for line in BufReader::new(stdout).lines().map_while(Result::ok) {
            if let Some((percent, speed, eta)) = parse_progress(&line) {
                if settings.announce_chatbox && !half_announced && percent >= 50.0 {
                    half_announced = true;
                    announce(&format!("⬇ {title}… 50%"), false);
                }
                send(Event::Progress { percent, speed, eta });
            }
        }
    }

    let status = child.wait();
    let stderr = stderr_thread.join().unwrap_or_default();
    match status {
        Ok(s) if s.success() => {
            let filename = format!("{safe_stem}.mp3");
            if settings.announce_chatbox {
                announce(&format!("✓ Saved: {title}"), true);
            }
            send(Event::Done { filename });
        }
        Ok(_) => {
            if settings.announce_chatbox {
                announce("✗ A download failed — check Chocola", false);
            }
            send(Event::Failed { reason: first_line(&stderr) });
        }
        Err(e) => send(Event::Failed { reason: format!("{e}") }),
    }
}

/// `[download]  45.6% of  3.42MiB at    1.50MiB/s ETA 00:12` →
/// `(45.6, "1.50MiB/s", "00:12")`.
fn parse_progress(line: &str) -> Option<(f32, String, String)> {
    let rest = line.strip_prefix("[download]")?;
    let pct_at = rest.find('%')?;
    let pct: f32 = rest[..pct_at].trim().rsplit(' ').next()?.parse().ok()?;
    let after_of = &rest[rest.find(" of ")? + 4..];
    let speed = after_of
        .find(" at ")
        .map(|i| after_of[i + 4..].split_whitespace().next().unwrap_or("").to_string())
        .unwrap_or_default();
    let eta = after_of
        .find("ETA ")
        .map(|i| after_of[i + 4..].split_whitespace().next().unwrap_or("").to_string())
        .unwrap_or_default();
    // yt-dlp prints "Unknown" before the first size estimate arrives.
    let speed = if speed == "Unknown" { String::new() } else { speed };
    let eta = if eta == "Unknown" { "--".to_string() } else { eta };
    Some((pct, speed, eta))
}

/// Search results are `webpage_url|title` lines. The first field is the only
/// thing we act on, and it must still be a plain http(s) URL at download
/// time, so a title containing `|` can only mangle its own display text.
fn parse_search_output(stdout: &str) -> Vec<(String, String)> {
    stdout
        .lines()
        .filter_map(|line| {
            let (url, title) = line.split_once('|')?;
            let url = url.trim();
            check_url(url).ok()?;
            Some((title.trim().to_string(), url.to_string()))
        })
        .collect()
}

/// Searches a platform for the query and returns (title, url) pairs.
pub fn search(query: &str, engine: SearchEngine, max_results: usize) -> Result<Vec<(String, String)>, String> {
    let search_arg = format!("{}{}:{}", engine.prefix(), max_results, query);
    let output = Command::new("yt-dlp")
        .arg("--flat-playlist")
        .arg("--print")
        .arg("%(webpage_url)s|%(title)s")
        .arg("--")
        .arg(&search_arg)
        .output()
        .map_err(|e| format!("Failed to start yt-dlp for search: {e}"))?;
    if !output.status.success() {
        return Err(first_line(&output.stderr));
    }
    Ok(parse_search_output(&String::from_utf8_lossy(&output.stdout)))
}

// ── VRChat chatbox announcements ─────────────────────────────────────────────

static LAST_ANNOUNCE: Mutex<Option<Instant>> = Mutex::new(None);

/// Send a download note to the VRChat chatbox, clamped to VRChat's limits and
/// throttled so we stay well inside its rate limiting (drops under 2 s).
pub fn announce(text: &str, notify: bool) {
    const MIN_GAP: std::time::Duration = std::time::Duration::from_secs(3);
    {
        let mut last = LAST_ANNOUNCE.lock().unwrap();
        if last.map(|t| t.elapsed() < MIN_GAP).unwrap_or(false) {
            return;
        }
        *last = Some(Instant::now());
    }
    crate::osc::send_chatbox(&crate::chatbox::clamp(text), notify);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn non_http_urls_are_rejected() {
        assert!(check_url("--config-locations=x").is_err());
        assert!(check_url("file:///C:/x").is_err());
        assert!(check_url("https://youtu.be/dQw4w9WgXcQ").is_ok());
    }

    #[test]
    fn title_with_pipe_cannot_change_the_link() {
        let out = "https://www.youtube.com/watch?v=dQw4w9WgXcQ|Song | https://evil.example/#\nnot-a-url|x\n";
        let r = parse_search_output(out);
        assert_eq!(r.len(), 1);
        assert_eq!(r[0].0, "Song | https://evil.example/#");
        assert_eq!(r[0].1, "https://www.youtube.com/watch?v=dQw4w9WgXcQ");
    }

    #[test]
    fn progress_line_parses() {
        let (p, s, e) = parse_progress("[download]  45.6% of  3.42MiB at    1.50MiB/s ETA 00:12").unwrap();
        assert_eq!(p, 45.6);
        assert_eq!(s, "1.50MiB/s");
        assert_eq!(e, "00:12");
        // Fragmented downloads report "Unknown" until the first estimate.
        let (p, s, e) = parse_progress("[download]   0.0% of ~   4.65MiB at  Unknown B/s ETA Unknown (frag 25/25)").unwrap();
        assert_eq!(p, 0.0);
        assert_eq!(s, "");
        assert_eq!(e, "--");
        // No percentage yet ("has already been downloaded") → ignored.
        assert!(parse_progress("[download] Destination: x.mp3").is_none());
    }

    #[test]
    fn platforms_are_labeled() {
        assert_eq!(platform("https://www.YouTube.com/watch?v=x"), "YouTube");
        assert_eq!(platform("https://on.soundcloud.com/abc"), "SoundCloud");
        assert_eq!(platform("https://aayuri.bandcamp.com/track/x"), "Bandcamp");
        assert_eq!(platform("https://example.com/a"), "Web");
    }
}
