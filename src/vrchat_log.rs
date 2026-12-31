//! Reads VRChat's live log for who queued which video, and in which world.
//!
//! VRChat itself never logs who asked for a video; world video players do,
//! each in its own words. Known shapes (Unity colour tags stripped first):
//!
//! ```text
//! ProTV:       … [AVProHQ] loading URL by user 'Name': https://…
//! ProTV:       … [AVProHQ] (Name) Now Playing: https://…
//! USharpVideo: … [USharpVideo] Started video load for URL: https://…, requested by Name
//! VRChat:      … [Behaviour] Entering Room: World Name
//! ```
//!
//! Players that don't log a name simply leave the requester unknown.

use std::collections::VecDeque;
use std::io::{Read, Seek, SeekFrom};
use std::path::PathBuf;
use std::sync::Mutex;
use std::time::Duration;

/// One "someone queued this URL" line.
#[derive(Clone, Debug, PartialEq)]
pub struct Request {
    pub url: String,
    pub user: String,
    /// World the request happened in ("" if not seen yet).
    pub world: String,
    /// Unix seconds, from the log line's local timestamp.
    pub at: u64,
}

struct Tail {
    path: Option<PathBuf>,
    pos: u64,
    partial: String,
    world: String,
    recent: VecDeque<Request>,
}

static TAIL: Mutex<Tail> = Mutex::new(Tail { path: None, pos: 0, partial: String::new(), world: String::new(), recent: VecDeque::new() });

/// How many requests are remembered (plenty for one session's playlist).
const KEEP: usize = 200;
/// On (re)opening a log, read back this far to catch the current world and
/// recent requests from before Chocola started.
const BACKFILL: u64 = 2 << 20;
/// Worlds can write anything into the log. Lines longer than this are skipped,
/// so one that never ends can't pile up in memory.
const MAX_LINE: usize = 64 * 1024;
/// Longest video link kept (same order as browsers allow).
const MAX_URL: usize = 4096;
/// Longest rich-text tag, including the closing `>`.
const MAX_TAG: usize = 41;

/// Starts polling the newest log once a second. Call once.
pub fn spawn() {
    std::thread::Builder::new()
        .name("chocola-vrchat-log".into())
        .spawn(|| loop {
            poll();
            std::thread::sleep(Duration::from_secs(1));
        })
        .ok();
}

/// Newest request for each URL first.
pub fn recent() -> Vec<Request> {
    TAIL.lock().map(|t| t.recent.iter().rev().cloned().collect()).unwrap_or_default()
}

fn newest_log() -> Option<PathBuf> {
    std::fs::read_dir(crate::video_cache::vrchat_dir()?)
        .ok()?
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.file_name().and_then(|n| n.to_str()).is_some_and(|n| n.starts_with("output_log_") && n.ends_with(".txt")))
        .max() // names are timestamps, so the largest is the newest
}

fn poll() {
    let Some(path) = newest_log() else { return };
    let Ok(mut t) = TAIL.lock() else { return };
    let Ok(mut file) = std::fs::File::open(&path) else { return };
    let len = file.metadata().map(|m| m.len()).unwrap_or(0);
    if t.path.as_ref() != Some(&path) || len < t.pos {
        // New session (or a truncated file): start a little way back.
        t.path = Some(path);
        t.pos = len.saturating_sub(BACKFILL);
        t.partial.clear();
        t.world.clear();
        if t.pos > 0 {
            t.partial.push('\u{0}'); // first line is cut mid-way; drop it
        }
    }
    if len == t.pos || file.seek(SeekFrom::Start(t.pos)).is_err() {
        return;
    }
    let mut buf = Vec::new();
    let Ok(n) = file.take(8 << 20).read_to_end(&mut buf) else { return };
    t.pos += n as u64;
    let text = std::mem::take(&mut t.partial) + &String::from_utf8_lossy(&buf);
    let mut lines: Vec<&str> = text.split('\n').collect();
    t.partial = match lines.pop().unwrap_or_default() {
        // Too long: drop it, and the rest of it once it ends.
        l if l.len() > MAX_LINE => "\u{0}".to_string(),
        l => l.to_string(),
    };
    for line in lines {
        if line.starts_with('\u{0}') || line.len() > MAX_LINE {
            continue;
        }
        match parse(line) {
            Some(Line::Room(world)) => t.world = world,
            Some(Line::Request { user, url, at }) => {
                let world = t.world.clone();
                // ProTV logs "loading" then "Now Playing" for the same pick.
                let repeat = t.recent.iter().rev().take(8).any(|r| r.url == url && r.user == user && at.abs_diff(r.at) < 300);
                if !repeat {
                    t.recent.push_back(Request { url, user, world, at });
                    if t.recent.len() > KEEP {
                        t.recent.pop_front();
                    }
                }
            }
            None => {}
        }
    }
}

#[derive(Debug, PartialEq)]
enum Line {
    Room(String),
    Request { user: String, url: String, at: u64 },
}

/// Drops Unity rich-text tags like `<color=#1F84A9>`.
fn strip_tags(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut rest = s;
    while let Some(i) = rest.find('<') {
        out.push_str(&rest[..i]);
        // Looks only as far as a tag can reach, so a run of '<' stays linear.
        match rest.as_bytes()[i..].iter().take(MAX_TAG).position(|&b| b == b'>') {
            // A tag starts with a letter or '/', e.g. <color=#fff> / </b>.
            Some(j) if rest[i + 1..].starts_with(|c: char| c.is_ascii_alphabetic() || c == '/') && !rest[i + 1..i + j].contains('<') => {
                rest = &rest[i + j + 1..]
            }
            _ => {
                out.push('<');
                rest = &rest[i + 1..];
            }
        }
    }
    out.push_str(rest);
    out
}

/// `2026.12.28 22:38:24` (local time) at the start of a line → unix seconds.
fn timestamp(line: &str) -> Option<u64> {
    use chrono::TimeZone;
    let naive = chrono::NaiveDateTime::parse_from_str(line.get(..19)?, "%Y.%m.%d %H:%M:%S").ok()?;
    let local = chrono::Local.from_local_datetime(&naive).earliest()?;
    u64::try_from(local.timestamp()).ok()
}

fn parse(raw: &str) -> Option<Line> {
    let line = strip_tags(raw.trim_end_matches('\r'));
    if let Some((_, world)) = line.split_once("[Behaviour] Entering Room: ") {
        let world = world.trim();
        return (!world.is_empty()).then(|| Line::Room(world.chars().take(100).collect()));
    }
    let (user, url) = if let Some((_, rest)) = line.split_once("loading URL by user '") {
        let (user, url) = rest.split_once("': ")?;
        (user, url)
    } else if let Some((before, url)) = line.split_once(") Now Playing: ") {
        // "[AVProHQ] (Name) Now Playing": the name may hold brackets itself.
        (before.rsplit_once("] (").or_else(|| before.rsplit_once('('))?.1, url)
    } else if let Some((_, rest)) = line.split_once("Started video load for URL: ") {
        let (url, user) = rest.rsplit_once(", requested by ")?;
        (user, url)
    } else {
        return None;
    };
    let url = url.split_whitespace().next()?;
    let user = user.trim();
    let lower = url.to_ascii_lowercase();
    if user.is_empty() || user.chars().count() > 64 || url.len() > MAX_URL || !(lower.starts_with("https://") || lower.starts_with("http://")) {
        return None;
    }
    Some(Line::Request { user: user.to_string(), url: url.to_string(), at: timestamp(&line).unwrap_or(0) })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn req(line: &str) -> Option<(String, String)> {
        match parse(line)? {
            Line::Request { user, url, .. } => Some((user, url)),
            Line::Room(_) => None,
        }
    }

    #[test]
    fn reads_player_lines() {
        // Real lines from the user's log.
        let protv = "2026.12.28 22:38:24 Debug      -  [<color=#1F84A9>A</color><color=#A3A3A3>T</color> <color=#c0c0c0>INFO</color>    \t<color=#00ff00>TVManager (Home Theater (ProTV))</color>] [AVProHQ] loading URL by user 'NotAayuri': https://youtu.be/hB5T9nkcnc0?si=56BB4CocJC_chx3R\r";
        assert_eq!(req(protv), Some(("NotAayuri".into(), "https://youtu.be/hB5T9nkcnc0?si=56BB4CocJC_chx3R".into())));
        let now = "2026.12.28 22:46:52 Debug      -  [<color=#1F84A9>A</color>\t<color=#00ff00>TVManager (Home Theater (ProTV))</color>] [AVProHQ] (Some (Body)) Now Playing: https://youtu.be/r2uHqfvWJlw";
        assert_eq!(req(now), Some(("Some (Body)".into(), "https://youtu.be/r2uHqfvWJlw".into())));
        let usharp = "2026.12.28 22:00:00 Log        -  [USharpVideo] Started video load for URL: https://www.youtube.com/watch?v=dQw4w9WgXcQ, requested by Mochi, the cat";
        assert_eq!(req(usharp), Some(("Mochi, the cat".into(), "https://www.youtube.com/watch?v=dQw4w9WgXcQ".into())));
        assert_eq!(parse("2026.12.28 20:59:58 Debug      -  [Behaviour] Entering Room: Home Theater\r"), Some(Line::Room("Home Theater".into())));
        for bad in [
            "[Video Playback] Attempting to resolve URL 'https://youtu.be/x'",
            "loading URL by user '': https://youtu.be/x",
            "loading URL by user 'Eve': javascript:alert(1)",
        ] {
            assert_eq!(req(bad), None, "{bad}");
        }
    }

    #[test]
    fn timestamps_are_local_time() {
        let t = timestamp("2026.12.28 22:38:24 Debug").unwrap();
        let back = chrono::DateTime::from_timestamp(t as i64, 0).unwrap().with_timezone(&chrono::Local);
        assert_eq!(back.format("%Y.%m.%d %H:%M:%S").to_string(), "2026.12.28 22:38:24");
    }

    #[test]
    fn tags_strip_but_text_survives() {
        assert_eq!(strip_tags("<color=#fff>A</color> 1 < 2 > 0"), "A 1 < 2 > 0");
        assert_eq!(strip_tags("<é><b>日本</b><"), "<é>日本<");
        let longest = format!("<{}>", "a".repeat(MAX_TAG - 2));
        assert_eq!(strip_tags(&longest), "");
        let too_long = format!("<{}>", "a".repeat(MAX_TAG - 1));
        assert_eq!(strip_tags(&too_long), too_long);
    }

    #[test]
    fn unclosed_tags_are_linear() {
        // The old forward scan needed minutes for this.
        let s = "<".repeat(2_000_000);
        let t = std::time::Instant::now();
        assert_eq!(strip_tags(&s).len(), s.len());
        assert!(t.elapsed() < Duration::from_secs(5), "{:?}", t.elapsed());
    }
}
