// src/chatbox.rs
//
// VRChat chatbox "now playing" templates. One renderer used by the Chatbox
// page, the Media tab "Send now" button, and the SteamVR overlay, so every
// path sends the same user-customized text.
//
// VRChat limits: 144 characters, 9 lines. Anything longer is cut by VRChat
// mid-word, so we trim here and the editor shows the counts.

use serde::{Deserialize, Serialize};
use std::fs;

pub const MAX_CHARS: usize = 144;
pub const MAX_LINES: usize = 9;
/// VRChat rate-limits chatbox input; faster than this gets dropped.
pub const MIN_INTERVAL_S: f32 = 2.0;

/// Placeholders shown as insert chips in the editor: (token, description).
pub const PLACEHOLDERS: &[(&str, &str)] = &[
    ("{song}", "Song title"),
    ("{artist}", "Artist"),
    ("{bar}", "Progress bar"),
    ("{time}", "Elapsed, e.g. 1:23"),
    ("{length}", "Track length"),
    ("{status}", "▶ or ‖"),
    ("{clock}", "Local time"),
];

/// Built-in starting points: (name, template).
pub const PRESETS: &[(&str, &str)] = &[
    ("Minimal", "♪ {song} — {artist}"),
    ("Progress", "♪ {song} — {artist}\n{time} {bar} {length}"),
    ("Stacked", "{status} {song}\n{artist}\n{bar}"),
    ("Card", "╭ now playing\n│ {song}\n│ {artist}\n╰ {time} / {length}"),
    ("Clock", "{clock}\n♫ {song} — {artist}"),
    ("Vibing", "♫ vibing to {song}\nby {artist}  {time}/{length}"),
];

/// What is playing, normalized from the Spotify API or the Windows media session.
#[derive(Clone, Debug, PartialEq)]
pub struct Track {
    pub title: String,
    pub artist: String,
    pub position_s: f64,
    pub duration_s: f64,
    pub playing: bool,
}

impl Track {
    /// Used for the editor preview when nothing is playing.
    pub fn sample() -> Self {
        Track {
            title: "Bubble Gum".into(),
            artist: "NewJeans".into(),
            position_s: 83.0,
            duration_s: 200.0,
            playing: true,
        }
    }
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    pub template: String,
    /// Keep the chatbox updated while music plays.
    pub live: bool,
    pub interval_s: f32,
}

impl Default for Settings {
    fn default() -> Self {
        Settings {
            template: PRESETS[1].1.to_string(),
            live: false,
            interval_s: 3.0,
        }
    }
}

impl Settings {
    fn path() -> std::path::PathBuf {
        crate::secrets::app_dir().join("chatbox.json")
    }

    pub fn load() -> Self {
        fs::read_to_string(Self::path())
            .ok()
            .and_then(|s| serde_json::from_str::<Settings>(&s).ok())
            .map(|mut s| {
                s.interval_s = s.interval_s.max(MIN_INTERVAL_S);
                s
            })
            .unwrap_or_default()
    }

    pub fn save(&self) {
        if let Ok(json) = serde_json::to_string_pretty(self) {
            if let Err(e) = fs::write(Self::path(), json) {
                eprintln!("[Chatbox] Failed to save settings: {e}");
            }
        }
    }
}

/// Longest title/artist/album kept: far more than a 144-char message can show.
const MAX_FIELD: usize = 300;

/// Titles, artists and names come from whatever app, web page or service is
/// playing. Makes one a single bounded line: control characters, line breaks
/// and runs of whitespace become one space, text-direction overrides are
/// dropped. Apply where such text enters the app; [`clamp`] only limits size.
pub fn clean_line(s: &str) -> String {
    let mut out = String::new();
    let (mut len, mut gap) = (0, false);
    // The input is bounded too, so megabytes of spaces cost nothing.
    for c in s.chars().take(MAX_FIELD * 8) {
        if c.is_control() || c.is_whitespace() {
            gap = len > 0;
            continue;
        }
        if matches!(c, '\u{202A}'..='\u{202E}' | '\u{2066}'..='\u{2069}') {
            continue;
        }
        if len + usize::from(gap) >= MAX_FIELD {
            break;
        }
        if std::mem::take(&mut gap) {
            out.push(' ');
            len += 1;
        }
        out.push(c);
        len += 1;
    }
    out
}

fn fmt_time(secs: f64) -> String {
    let s = secs.max(0.0) as u64;
    format!("{}:{:02}", s / 60, s % 60)
}

/// `━━━━●──────` style bar, `width` cells wide.
pub fn bar(frac: f64, width: usize) -> String {
    let frac = if frac.is_finite() { frac.clamp(0.0, 1.0) } else { 0.0 };
    let knob = ((frac * (width - 1) as f64).round() as usize).min(width - 1);
    let mut s = String::with_capacity(width * 3);
    for i in 0..width {
        s.push(if i < knob { '━' } else if i == knob { '●' } else { '─' });
    }
    s
}

/// Fill a template and clamp it to VRChat's line/character limits.
pub fn render(template: &str, t: &Track) -> String {
    clamp(&fill(template, t))
}

/// Fill placeholders without clamping (the editor uses this to show overflow).
pub fn fill(template: &str, t: &Track) -> String {
    let frac = if t.duration_s > 0.0 { t.position_s / t.duration_s } else { 0.0 };
    let length = if t.duration_s > 0.0 { fmt_time(t.duration_s) } else { "--:--".into() };
    template
        .replace("{song}", &t.title)
        .replace("{artist}", &t.artist)
        .replace("{bar}", &bar(frac, 10))
        .replace("{time}", &fmt_time(t.position_s))
        .replace("{length}", &length)
        .replace("{status}", if t.playing { "▶" } else { "‖" })
        .replace("{clock}", &chrono::Local::now().format("%H:%M").to_string())
}

/// Enforce VRChat's 9-line / 144-char limits (counted in chars, not bytes).
pub fn clamp(text: &str) -> String {
    let lines: Vec<&str> = text.lines().map(str::trim_end).take(MAX_LINES).collect();
    let joined = lines.join("\n");
    if joined.chars().count() <= MAX_CHARS {
        joined
    } else {
        let mut cut: String = joined.chars().take(MAX_CHARS - 1).collect();
        cut.push('…');
        cut
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fills_placeholders() {
        let t = Track { title: "A".into(), artist: "B".into(), position_s: 65.0, duration_s: 130.0, playing: false };
        assert_eq!(render("{status} {song} — {artist} {time}/{length}", &t), "‖ A — B 1:05/2:10");
    }

    #[test]
    fn bar_ends_and_middle() {
        assert_eq!(bar(0.0, 5), "●────");
        assert_eq!(bar(1.0, 5), "━━━━●");
        assert_eq!(bar(0.5, 5), "━━●──");
        assert_eq!(bar(f64::NAN, 3), "●──");
    }

    #[test]
    fn clamps_to_vrchat_limits() {
        let long = "x".repeat(300);
        let out = clamp(&long);
        assert_eq!(out.chars().count(), MAX_CHARS);
        assert!(out.ends_with('…'));
        let many = (0..20).map(|i| i.to_string()).collect::<Vec<_>>().join("\n");
        assert_eq!(clamp(&many).lines().count(), MAX_LINES);
    }

    #[test]
    fn untrusted_titles_stay_on_one_short_line() {
        let hostile = "Now playing\nhttp://evil.example\r\n\u{2028}\u{1}bell\u{7}\0\0hidden\u{202E}x";
        assert_eq!(clean_line(hostile), "Now playing http://evil.example bell hiddenx");
        assert_eq!(clean_line("  \u{0}\n "), "");
        assert_eq!(clean_line("夜に駆ける — YOASOBI 👩‍🎤 (100%)"), "夜に駆ける — YOASOBI 👩‍🎤 (100%)");
        assert_eq!(clean_line(&"é".repeat(5_000_000)).chars().count(), MAX_FIELD);
        assert!(clean_line(&"a ".repeat(5_000)).chars().count() <= MAX_FIELD);
    }

    #[test]
    fn unknown_duration() {
        let t = Track { title: "S".into(), artist: "".into(), position_s: 5.0, duration_s: 0.0, playing: true };
        assert_eq!(render("{time}/{length} {bar}", &t), "0:05/--:-- ●─────────");
    }

    #[test]
    fn presets_fit_limits_with_sample() {
        for (name, tpl) in PRESETS {
            let out = render(tpl, &Track::sample());
            assert!(out.chars().count() <= MAX_CHARS, "{name}");
            assert!(!out.contains('{'), "{name} left a placeholder: {out}");
        }
    }
}
