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

/// First `name` found on `PATH`.
fn on_path(name: &str) -> Option<PathBuf> {
    std::env::split_paths(&std::env::var_os("PATH")?)
        .map(|d| d.join(name))
        .find(|p| p.is_file())
}

/// The yt-dlp to run: the user's own on `PATH`. VRChat's copy is no
/// substitute: its build has most options removed (`-o`, `--print`,
/// `--cookies`, …) and exits with "no such option".
pub fn yt_dlp_path() -> Option<PathBuf> {
    on_path("yt-dlp.exe")
}

/// Whether ffmpeg is available (lets yt-dlp merge separate video + audio).
pub fn has_ffmpeg() -> bool {
    on_path("ffmpeg.exe").is_some()
}

/// A yt-dlp command with the user's YouTube sign-in attached (falls back to
/// the bare name so a missing binary still fails with a clear "couldn't
/// start" error). Keep the jar alive until the command has finished.
pub fn yt_dlp() -> (Command, Option<CookieJar>) {
    let mut cmd = Command::new(yt_dlp_path().unwrap_or_else(|| PathBuf::from("yt-dlp")));
    // Piped output is otherwise in the Windows codepage, which drops
    // Japanese/Korean/… titles (PYTHONIOENCODING doesn't reach yt-dlp.exe).
    cmd.arg("--encoding").arg("utf-8");
    let jar = add_cookies(&mut cmd);
    (cmd, jar)
}

// ── YouTube sign-in (cookies) ───────────────────────────────────────────────
//
// YouTube answers yt-dlp with "Sign in to confirm you're not a bot" once it
// distrusts an IP. A signed-in session gets past that. Firefox's cookie store
// can be read directly; Chromium browsers encrypt theirs per app, so those
// users import a cookies.txt instead. Imported cookies live in the DPAPI
// store and only exist as a plain file for the length of one yt-dlp run.

/// Where yt-dlp gets YouTube cookies from.
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Cookies {
    #[default]
    None,
    /// `--cookies-from-browser firefox`: always fresh, nothing stored.
    Firefox,
    /// An imported cookies.txt, kept encrypted under [`COOKIES_SECRET`].
    File,
}

const COOKIES_SECRET: &str = "youtube_cookies";

/// Whether a Firefox profile exists for `--cookies-from-browser firefox`.
pub fn has_firefox() -> bool {
    std::env::var_os("APPDATA").is_some_and(|a| Path::new(&a).join("Mozilla").join("Firefox").join("Profiles").is_dir())
}

/// Keeps only the YouTube/Google lines of a Netscape cookies.txt, so an
/// export of a whole browser never stores bank or mail cookies. Err when it
/// isn't a cookies.txt or has no YouTube cookies.
pub fn filter_cookies(text: &str) -> Result<String, String> {
    let mut out = String::from("# Netscape HTTP Cookie File\n");
    let mut youtube = 0;
    for line in text.lines() {
        let cookie = line.strip_prefix("#HttpOnly_").unwrap_or(line);
        if cookie.starts_with('#') || cookie.trim().is_empty() {
            continue;
        }
        let fields: Vec<&str> = cookie.split('\t').collect();
        if fields.len() != 7 {
            continue;
        }
        let domain = fields[0].trim_start_matches('.').to_ascii_lowercase();
        let is = |d: &str| domain == d || domain.ends_with(&format!(".{d}"));
        if is("youtube.com") || is("google.com") {
            youtube += is("youtube.com") as usize;
            out.push_str(line.trim_end_matches('\r'));
            out.push('\n');
        }
    }
    if youtube == 0 {
        return Err("No YouTube cookies in that file. Export cookies.txt while signed in on youtube.com.".into());
    }
    Ok(out)
}

/// Saves an imported cookies.txt (encrypted) and switches to it.
pub fn import_cookies(path: &Path, settings: &mut Settings) -> Result<(), String> {
    let meta = std::fs::metadata(path).map_err(|e| e.to_string())?;
    if meta.len() > 8 << 20 {
        return Err("That file is too big to be a cookies.txt.".into());
    }
    let text = std::fs::read_to_string(path).map_err(|e| format!("Couldn't read it: {e}"))?;
    crate::secrets::set(COOKIES_SECRET, &filter_cookies(&text)?);
    settings.cookies = Cookies::File;
    settings.save();
    Ok(())
}

/// Picks Firefox or none, and drops any imported cookies.
pub fn set_cookie_source(source: Cookies, settings: &mut Settings) {
    if source != Cookies::File {
        crate::secrets::remove(COOKIES_SECRET);
    }
    settings.cookies = source;
    settings.save();
}

/// One run's cookies.txt. Deleted on drop; the cookies YouTube rotated during
/// the run are kept, so the session stays valid longer.
pub struct CookieJar {
    path: PathBuf,
}

impl Drop for CookieJar {
    fn drop(&mut self) {
        if let Some(text) = std::fs::read_to_string(&self.path).ok().and_then(|t| filter_cookies(&t).ok()) {
            if crate::secrets::get(COOKIES_SECRET).as_deref() != Some(text.trim()) {
                crate::secrets::set(COOKIES_SECRET, &text);
            }
        }
        let _ = std::fs::remove_file(&self.path);
    }
}

/// Adds the chosen YouTube cookies to a yt-dlp command.
fn add_cookies(cmd: &mut Command) -> Option<CookieJar> {
    match Settings::load().cookies {
        Cookies::None => None,
        Cookies::Firefox => {
            cmd.arg("--cookies-from-browser").arg("firefox");
            None
        }
        Cookies::File => {
            let text = crate::secrets::get(COOKIES_SECRET)?;
            static N: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
            let n = N.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            let path = std::env::temp_dir().join(format!("chocola-cookies-{}-{n}.txt", std::process::id()));
            let mut f = std::fs::OpenOptions::new().write(true).create_new(true).open(&path).ok()?;
            std::io::Write::write_all(&mut f, text.as_bytes()).ok()?;
            cmd.arg("--cookies").arg(&path);
            Some(CookieJar { path })
        }
    }
}

/// Live state of a download, streamed to the UI thread.
#[derive(Clone, Debug)]
pub enum Event {
    /// Title resolved; yt-dlp is starting.
    Starting { title: String },
    Progress { percent: f32, speed: String, eta: String },
    /// Full path of the saved file.
    Done { path: PathBuf },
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
    pub cookies: Cookies,
}

impl Default for Settings {
    fn default() -> Self {
        Settings { output_dir: String::new(), announce_chatbox: true, cookies: Cookies::None }
    }
}

impl Settings {
    /// The folder the user picked. `None` until they've picked one — older
    /// builds stored a relative "output", which lands in whatever the working
    /// directory is (Program Files after install), so that counts as unset.
    pub fn folder(&self) -> Option<PathBuf> {
        let p = PathBuf::from(self.output_dir.trim());
        p.is_absolute().then_some(p)
    }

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
pub(crate) fn check_url(url: &str) -> Result<(), String> {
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

/// File name (without extension) for a remote title. The result is used in
/// yt-dlp's `-o` template, so nothing in it may act as a path (separators,
/// drive, `..`), as template syntax (`%(…)s`) or as a variable (`%X%`, `$X`),
/// both of which yt-dlp expands.
fn file_stem(title: &str) -> String {
    let safe: String = title
        .chars()
        .take(120)
        .map(|c| match c {
            '/' | '\\' | ':' | '*' | '?' | '"' | '<' | '>' | '|' => '_',
            '%' => '％',
            '$' => '＄',
            c if c.is_control() => ' ',
            c => c,
        })
        .collect();
    // Windows drops trailing dots and spaces; this also removes "." and "..".
    let safe = safe.trim().trim_end_matches(['.', ' ']);
    if safe.is_empty() {
        return "download".to_string();
    }
    // CON, NUL, COM1… are devices whatever the extension.
    let base = safe.split('.').next().unwrap_or(safe).trim_end().to_ascii_uppercase();
    let numbered = |p: &str| base.strip_prefix(p).is_some_and(|n| n.chars().count() == 1 && "123456789¹²³".contains(n));
    if matches!(base.as_str(), "CON" | "PRN" | "AUX" | "NUL" | "CONIN＄" | "CONOUT＄") || numbered("COM") || numbered("LPT") {
        return format!("_{safe}");
    }
    safe.to_string()
}

/// Video title, as the site gives it.
pub fn get_title(url: &str) -> Result<String, String> {
    check_url(url)?;
    let (mut cmd, _jar) = yt_dlp();
    let output = cmd
        .arg("--get-title")
        .arg("--")
        .arg(url)
        .output()
        .map_err(|e| format!("Failed to start yt-dlp for title: {e}"))?;
    if !output.status.success() {
        return Err(first_line(&output.stderr));
    }
    Ok(String::from_utf8_lossy(&output.stdout).trim().to_string())
}

/// Shown instead of YouTube's bot check, which only a sign-in gets past.
pub const BOT_CHECK: &str = "YouTube wants a sign-in for this (\"confirm you're not a bot\"). Add or refresh YouTube sign-in in Chocola under Downloader → Settings → YouTube sign-in.";

/// yt-dlp's actual error: the last ERROR line, else the first non-empty one.
pub(crate) fn first_line(stderr: &[u8]) -> String {
    let text = String::from_utf8_lossy(stderr);
    if text.contains("Sign in to confirm") {
        return BOT_CHECK.to_string();
    }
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
    // Shown in the app and announced in VRChat.
    let title = crate::chatbox::clean_line(&title);
    let platform = platform(url);
    send(Event::Starting { title: title.clone() });
    let Some(output_dir) = settings.folder() else {
        send(Event::Failed { reason: "Choose a download folder first.".into() });
        return;
    };
    if settings.announce_chatbox {
        announce(&chat_note(Stage::Progress(0.0), platform, &title), true, true);
    }

    if let Err(e) = std::fs::create_dir_all(&output_dir) {
        send(Event::Failed { reason: format!("Couldn't create {}: {e}", output_dir.display()) });
        return;
    }
    let safe_stem = file_stem(&title);
    let out_template = output_dir.join(format!("{safe_stem}.%(ext)s"));

    let (mut cmd, _jar) = yt_dlp();
    cmd.arg("-x") // extract audio
        .arg("--audio-format").arg("mp3")
        .arg("--newline") // one progress line per update instead of \r spam
        .arg("-o").arg(out_template.as_os_str());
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

    if let Some(stdout) = child.stdout.take() {
        for line in BufReader::new(stdout).lines().map_while(Result::ok) {
            if let Some((percent, speed, eta)) = parse_progress(&line) {
                if settings.announce_chatbox && percent < 100.0 {
                    // Skipped when the last note was under 3 s ago.
                    announce(&chat_note(Stage::Progress(percent), platform, &title), false, false);
                }
                send(Event::Progress { percent, speed, eta });
            }
        }
    }

    let status = child.wait();
    let stderr = stderr_thread.join().unwrap_or_default();
    match status {
        Ok(s) if s.success() => {
            if settings.announce_chatbox {
                announce(&chat_note(Stage::Done, platform, &title), true, true);
            }
            send(Event::Done { path: output_dir.join(format!("{safe_stem}.mp3")) });
        }
        Ok(_) => {
            if settings.announce_chatbox {
                announce(&chat_note(Stage::Failed, platform, &title), false, true);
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
    let (mut cmd, _jar) = yt_dlp();
    let output = cmd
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

#[derive(Clone, Copy)]
enum Stage {
    Progress(f32),
    Done,
    Failed,
}

/// What the chatbox shows for a download. Three short lines, so the bar is
/// never cut off by VRChat's 144-char limit:
///
/// ```text
/// ⬇ YouTube · 42%
/// Song title
/// ▰▰▰▰▱▱▱▱▱▱
/// ```
/// Failures stay generic: raw errors never go public.
fn chat_note(stage: Stage, platform: &str, title: &str) -> String {
    let mut name: String = title.trim().chars().take(60).collect();
    if title.trim().chars().count() > 60 {
        name.push('…');
    }
    match stage {
        Stage::Progress(p) => {
            let p = p.clamp(0.0, 100.0);
            let filled = (p / 10.0).floor() as usize;
            let bar = format!("{}{}", "▰".repeat(filled), "▱".repeat(10 - filled));
            format!("⬇ {platform} · {}%\n{name}\n{bar}", p as u32)
        }
        Stage::Done => format!("✓ Downloaded from {platform}\n{name}"),
        Stage::Failed => "✗ Download failed".to_string(),
    }
}

/// Send a download note to the VRChat chatbox, clamped to VRChat's limits and
/// at most every 3 s (VRChat drops faster sends). `wait` holds a note that
/// must land (start / done / failed) until the gap has passed instead of
/// dropping it; only call it with `wait` from a worker thread.
fn announce(text: &str, notify: bool, wait: bool) {
    const MIN_GAP: std::time::Duration = std::time::Duration::from_secs(3);
    loop {
        let mut last = LAST_ANNOUNCE.lock().unwrap_or_else(|e| e.into_inner());
        let since = last.map(|t| t.elapsed()).unwrap_or(MIN_GAP);
        if since >= MIN_GAP {
            *last = Some(Instant::now());
            break;
        }
        if !wait {
            return;
        }
        drop(last);
        std::thread::sleep(MIN_GAP - since);
    }
    crate::osc::send_chatbox(&crate::chatbox::clamp(text), notify);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cookies_keep_only_youtube_and_google() {
        let txt = "# Netscape HTTP Cookie File\r\n\
.youtube.com\tTRUE\t/\tTRUE\t0\tSID\tabc\r\n\
#HttpOnly_.youtube.com\tTRUE\t/\tTRUE\t0\t__Secure-3PSID\tdef\r\n\
.google.com\tTRUE\t/\tTRUE\t0\tNID\tghi\r\n\
.mybank.com\tTRUE\t/\tTRUE\t0\tsession\tsecret\r\n\
.notyoutube.com\tTRUE\t/\tTRUE\t0\tx\ty\r\n";
        let kept = filter_cookies(txt).unwrap();
        assert!(kept.contains("SID\tabc") && kept.contains("#HttpOnly_.youtube.com") && kept.contains("NID\tghi"));
        assert!(!kept.contains("mybank") && !kept.contains("notyoutube") && !kept.contains('\r'));
        assert!(filter_cookies(".google.com\tTRUE\t/\tTRUE\t0\tNID\tx").is_err(), "needs a YouTube cookie");
        assert!(filter_cookies("not a cookie file").is_err());
    }

    #[test]
    fn bot_check_gets_a_plain_explanation() {
        let err = b"ERROR: [youtube] 87rkKuWNRQ4: Sign in to confirm you\xe2\x80\x99re not a bot. This helps protect our community.";
        assert_eq!(first_line(err), BOT_CHECK);
        assert_eq!(first_line(b"ERROR: Unsupported URL"), "ERROR: Unsupported URL");
    }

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
    fn remote_titles_cannot_leave_the_download_folder() {
        let dir = Path::new(r"C:\Users\me\Music");
        for title in [
            r"..\..\Public\dropped",
            "../escaped-out/dropped",
            r"C:\Users\Public\x",
            r"\\attacker.example\share\x",
            r"\rooted",
            "C:x",
            "file.txt:stream",
            "..",
            ". .",
            "",
            "%(uploader)s",
            "%APPDATA%",
            "$USERPROFILE",
            "NUL",
            "com1.live",
        ] {
            let stem = file_stem(title);
            let out = dir.join(format!("{stem}.mp3"));
            assert_eq!(out.parent(), Some(dir), "{title:?} -> {out:?}");
            assert!(!stem.contains(['/', '\\', ':', '%', '$', '"']) && !stem.is_empty(), "{title:?} -> {stem:?}");
        }
        assert_eq!(file_stem("NUL"), "_NUL");
        assert_eq!(file_stem("com1.live"), "_com1.live");
        // Ordinary titles keep their name.
        assert_eq!(file_stem("夜に駆ける - YOASOBI (Live) feat. X"), "夜に駆ける - YOASOBI (Live) feat. X");
        assert_eq!(file_stem("Console Love"), "Console Love");
        assert_eq!(file_stem("AC/DC: T.N.T."), "AC_DC_ T.N.T");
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
    fn chat_notes_fit_vrchat_and_keep_the_bar() {
        let long = "x".repeat(300);
        let n = chat_note(Stage::Progress(42.7), "SoundCloud", &long);
        assert!(n.chars().count() <= crate::chatbox::MAX_CHARS, "{n}");
        assert_eq!(crate::chatbox::clamp(&n), n, "clamp must not cut the bar");
        assert!(n.starts_with("⬇ SoundCloud · 42%\n"));
        assert!(n.ends_with("▰▰▰▰▱▱▱▱▱▱"));
        assert!(chat_note(Stage::Progress(100.0), "YouTube", "a").ends_with(&"▰".repeat(10)));
        assert_eq!(chat_note(Stage::Done, "YouTube", "Song"), "✓ Downloaded from YouTube\nSong");
        assert_eq!(chat_note(Stage::Failed, "YouTube", "secret error"), "✗ Download failed");
    }

    #[test]
    fn relative_or_empty_folders_count_as_unset() {
        let mut s = Settings::default();
        assert!(s.folder().is_none());
        s.output_dir = "output".into();
        assert!(s.folder().is_none());
        s.output_dir = r"C:\Users\me\Music".into();
        assert!(s.folder().is_some());
    }

    #[test]
    fn platforms_are_labeled() {
        assert_eq!(platform("https://www.YouTube.com/watch?v=x"), "YouTube");
        assert_eq!(platform("https://on.soundcloud.com/abc"), "SoundCloud");
        assert_eq!(platform("https://aayuri.bandcamp.com/track/x"), "Bandcamp");
        assert_eq!(platform("https://example.com/a"), "Web");
    }
}
