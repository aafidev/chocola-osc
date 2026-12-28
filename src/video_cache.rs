//! VRChat video cache. With it on, VRChat plays videos you've watched before
//! straight from your PC, and every new one is saved in the background the
//! first time it plays.
//!
//! How (the VRCVideoCacher approach): VRChat resolves every world video by
//! running `LocalLow\VRChat\VRChat\Tools\yt-dlp.exe --get-url <url>` and
//! playing whatever URL it prints. Chocola keeps VRChat's real yt-dlp as
//! `yt-dlp.real.exe` and puts a copy of itself in its place. Started under that
//! name, Chocola runs [`run_stub`] instead of the app: it asks the running
//! Chocola (a localhost-only server on [`PORT`]) whether the video is cached.
//! If so it prints a `http://localhost:PORT/v/<file>` URL that the same server
//! streams (with byte ranges, so seeking works). Otherwise, or when Chocola
//! isn't running, it hands the exact same arguments to the real yt-dlp, so
//! videos keep working with or without Chocola. A miss also queues a
//! background download into the cache folder.
//!
//! VRChat sometimes replaces yt-dlp.exe with a newer one; the patch loop
//! notices within seconds, keeps the new one as the real copy, and puts the
//! stub back. Turning the cache off puts VRChat's yt-dlp back.

use std::collections::HashMap;
use std::hash::{Hash, Hasher};
use std::io::{Read, Seek, SeekFrom, Write};
use std::net::{TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::Sender;
use std::sync::Mutex;
use std::time::{Duration, Instant, SystemTime};

use serde::{Deserialize, Serialize};

/// Local server for the stub and for VRChat's player. Bound to 127.0.0.1.
pub const PORT: u16 = 9697;
/// VRChat's own yt-dlp, kept next to the stub.
const REAL_YTDLP: &str = "yt-dlp.real.exe";
/// Present in every Chocola build, never in yt-dlp: tells our stub apart from
/// VRChat's real tool. A `#[used]` static read through `black_box`, so the
/// optimizer can neither drop it nor fold the comparison into immediates
/// (which would leave the bytes out of the release exe).
#[used]
static STUB_MARKER: [u8; 27] = *b"chocola-vrchat-ytdlp-stub/1";
/// Only our stub sends this. Browsers can't add custom headers to a
/// cross-site request without a CORS preflight, which this server never
/// answers, so web pages can't drive `/resolve`.
const STUB_HEADER: &str = "x-chocola-stub";

/// Shared with the UI: flips caching on/off without restarting anything.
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
    /// Videos not played for this many days are deleted; 0 keeps them forever.
    pub keep_days: u32,
}

impl Default for Settings {
    fn default() -> Self {
        Settings { enabled: false, cache_dir: String::new(), keep_days: 30 }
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

/// Live activity, streamed to the UI thread for a short feed.
#[derive(Clone, Debug)]
pub enum Event {
    Queued { url: String },
    Cached { url: String, path: PathBuf },
    /// VRChat was handed the cached copy.
    Served { url: String, path: PathBuf },
    Failed { url: String, reason: String },
}

/// Whether VRChat is hooked up, for the UI.
#[derive(Clone, PartialEq, Debug)]
pub enum State {
    Off,
    /// No `Tools\yt-dlp.exe` yet: VRChat creates it the first time it runs.
    WaitingForVrchat,
    Active,
    Error(String),
}

static STATE: Mutex<State> = Mutex::new(State::Off);

pub fn state() -> State {
    STATE.lock().map(|s| s.clone()).unwrap_or(State::Off)
}

fn set_state(s: State) {
    if let Ok(mut cur) = STATE.lock() {
        *cur = s;
    }
}

/// Starts the patch loop (and, once caching is on, the local server). Call
/// once at startup.
pub fn spawn(event_tx: Sender<Event>) {
    std::thread::Builder::new()
        .name("chocola-video-cache".into())
        .spawn(move || {
            crate::vrchat_log::spawn();
            let mut server_up = false;
            let mut last_purge: Option<Instant> = None;
            loop {
                if enabled_flag().load(Ordering::Relaxed) {
                    if last_purge.map_or(true, |t| t.elapsed() > PURGE_EVERY) {
                        last_purge = Some(Instant::now());
                        let s = Settings::load();
                        if let (Some(dir), true) = (s.folder(), s.keep_days > 0) {
                            let (n, bytes) = purge(&dir, s.keep_days);
                            if n > 0 {
                                println!("[VideoCache] Removed {n} video(s) unplayed for {} days ({} MB)", s.keep_days, bytes >> 20);
                            }
                        }
                        if let (Some(dir), true) = (s.folder(), crate::ytdl::yt_dlp_path().is_some()) {
                            std::thread::spawn(move || backfill_titles(&dir));
                        }
                    }
                    if !server_up {
                        match TcpListener::bind(("127.0.0.1", PORT)) {
                            Ok(listener) => {
                                let tx = event_tx.clone();
                                std::thread::spawn(move || serve(listener, tx));
                                server_up = true;
                            }
                            Err(e) => set_state(State::Error(format!("Port {PORT} is busy ({e}). Is another video cacher running?"))),
                        }
                    }
                    if server_up {
                        set_state(match patch() {
                            Ok(true) => State::Active,
                            Ok(false) => State::WaitingForVrchat,
                            Err(e) => State::Error(e),
                        });
                    }
                } else {
                    // Also covers a hook left from an earlier run (cheap
                    // once restored: there's no real copy to move back).
                    if let Err(e) = restore() {
                        eprintln!("[VideoCache] Couldn't restore VRChat's yt-dlp yet: {e}");
                    }
                    set_state(State::Off);
                }
                std::thread::sleep(Duration::from_secs(3));
            }
        })
        .ok();
}

/// `%USERPROFILE%\AppData\LocalLow\VRChat\VRChat`, where VRChat keeps its
/// logs and `Tools\yt-dlp.exe`.
pub fn vrchat_dir() -> Option<PathBuf> {
    let appdata = std::env::var_os("APPDATA")?; // …\AppData\Roaming
    Some(Path::new(&appdata).parent()?.join("LocalLow").join("VRChat").join("VRChat"))
}

fn tools_dir() -> Option<PathBuf> {
    Some(vrchat_dir()?.join("Tools"))
}

fn is_chocola(bytes: &[u8]) -> bool {
    let marker: &[u8] = std::hint::black_box(&STUB_MARKER[..]);
    bytes.windows(marker.len()).any(|w| w == marker)
}

fn content_hash(bytes: &[u8]) -> u64 {
    let mut h = std::collections::hash_map::DefaultHasher::new();
    bytes.hash(&mut h);
    h.finish()
}

/// (len, mtime) of the stub last confirmed current, so the 3-second loop
/// only re-reads `yt-dlp.exe` when something replaced it.
static VERIFIED: Mutex<Option<(u64, SystemTime)>> = Mutex::new(None);

fn stamp(path: &Path) -> Option<(u64, SystemTime)> {
    let m = std::fs::metadata(path).ok()?;
    Some((m.len(), m.modified().ok()?))
}

/// Makes `Tools\yt-dlp.exe` this Chocola, keeping VRChat's own as
/// `yt-dlp.real.exe`. Ok(false) when VRChat hasn't set up its tools yet.
fn patch() -> Result<bool, String> {
    let Some(tools) = tools_dir() else { return Ok(false) };
    let target = tools.join("yt-dlp.exe");
    let real = tools.join(REAL_YTDLP);
    if stamp(&target).is_some() && stamp(&target) == *VERIFIED.lock().map_err(|_| "lock")? {
        return Ok(true);
    }
    let me = std::env::current_exe().map_err(|e| format!("Couldn't find Chocola's own path: {e}"))?;
    let mine = std::fs::read(&me).map_err(|e| format!("Couldn't read Chocola.exe: {e}"))?;
    if target.is_file() {
        let current = std::fs::read(&target).map_err(|e| format!("Couldn't read VRChat's yt-dlp: {e}"))?;
        if content_hash(&current) == content_hash(&mine) {
            *VERIFIED.lock().map_err(|_| "lock")? = stamp(&target);
            return Ok(true);
        }
        if is_chocola(&current) {
            // An older Chocola: replaced below.
        } else {
            // VRChat's yt-dlp, new or just updated by VRChat: it becomes the real one.
            std::fs::rename(&target, &real).map_err(|e| format!("Couldn't set VRChat's yt-dlp aside: {e}"))?;
        }
    }
    if !real.is_file() {
        return Ok(false);
    }
    let tmp = tools.join("yt-dlp.chocola.tmp");
    std::fs::write(&tmp, &mine).map_err(|e| format!("Couldn't write the video hook: {e}"))?;
    // Fails while VRChat is running the old file; the next tick retries.
    std::fs::rename(&tmp, &target).map_err(|e| {
        let _ = std::fs::remove_file(&tmp);
        format!("VRChat is using its video tool; retrying ({e})")
    })?;
    *VERIFIED.lock().map_err(|_| "lock")? = stamp(&target);
    Ok(true)
}

/// Puts VRChat's real yt-dlp back as `yt-dlp.exe`.
fn restore() -> Result<(), String> {
    let Some(tools) = tools_dir() else { return Ok(()) };
    let target = tools.join("yt-dlp.exe");
    let real = tools.join(REAL_YTDLP);
    if !real.is_file() {
        return Ok(());
    }
    let ours = match std::fs::read(&target) {
        Ok(b) => is_chocola(&b),
        Err(_) => true, // missing: just move the real one back
    };
    if ours {
        std::fs::rename(&real, &target).map_err(|e| e.to_string())?;
    }
    *VERIFIED.lock().map_err(|_| "lock")? = None;
    Ok(())
}

// ── Stub side (this exe started as VRChat's yt-dlp.exe) ─────────────────────

/// True when this process is the stub VRChat started as `yt-dlp.exe`.
pub fn is_stub() -> bool {
    std::env::current_exe()
        .ok()
        .and_then(|p| p.file_name().map(|n| n.eq_ignore_ascii_case("yt-dlp.exe")))
        .unwrap_or(false)
}

/// The whole stub: serve from the cache if Chocola has the video, else run
/// VRChat's real yt-dlp with the same arguments. Returns the exit code.
pub fn run_stub() -> i32 {
    let args: Vec<std::ffi::OsString> = std::env::args_os().skip(1).collect();
    let url = args.iter().filter_map(|a| a.to_str()).find(|a| {
        let l = a.to_ascii_lowercase();
        l.starts_with("http://") || l.starts_with("https://")
    });
    // Only URL lookups (what VRChat does); anything that writes files goes
    // straight to the real tool.
    let lookup = !args.iter().filter_map(|a| a.to_str()).any(|a| a == "-o" || a.starts_with("--output"));
    if let (Some(url), true) = (url, lookup) {
        if let Some(local) = ask_chocola(url) {
            println!("{local}");
            return 0;
        }
    }
    let Some(real) = std::env::current_exe().ok().and_then(|p| Some(p.parent()?.join(REAL_YTDLP))) else { return 1 };
    // VRChat's arguments go through untouched: its yt-dlp build rejects any
    // option it doesn't expect (cookies included) with exit code 2.
    match std::process::Command::new(&real).args(&args).status() {
        Ok(s) => s.code().unwrap_or(1),
        Err(e) => {
            eprintln!("ERROR: [Chocola] couldn't start VRChat's yt-dlp ({}): {e}", real.display());
            1
        }
    }
}

/// The cached URL from the running Chocola, or None (not cached, caching
/// off, or Chocola not running).
fn ask_chocola(url: &str) -> Option<String> {
    let addr = std::net::SocketAddr::from(([127, 0, 0, 1], PORT));
    let mut s = TcpStream::connect_timeout(&addr, Duration::from_millis(300)).ok()?;
    s.set_read_timeout(Some(Duration::from_secs(3))).ok()?;
    let req = format!(
        "POST /resolve HTTP/1.1\r\nHost: 127.0.0.1\r\n{STUB_HEADER}: 1\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{url}",
        url.len()
    );
    s.write_all(req.as_bytes()).ok()?;
    let mut resp = Vec::new();
    s.take(64 * 1024).read_to_end(&mut resp).ok()?;
    let resp = String::from_utf8(resp).ok()?;
    let (head, body) = resp.split_once("\r\n\r\n")?;
    let body = body.trim();
    (head.starts_with("HTTP/1.1 200") && body.starts_with(&format!("http://localhost:{PORT}/v/"))).then(|| body.to_string())
}

// ── Server side (the running app) ───────────────────────────────────────────

fn serve(listener: TcpListener, tx: Sender<Event>) {
    for stream in listener.incoming().flatten() {
        let tx = tx.clone();
        std::thread::spawn(move || {
            let _ = handle(stream, &tx);
        });
    }
}

struct Request {
    method: String,
    path: String,
    headers: Vec<(String, String)>,
    body: String,
}

impl Request {
    fn header(&self, name: &str) -> Option<&str> {
        self.headers.iter().find(|(k, _)| k == name).map(|(_, v)| v.as_str())
    }
}

fn read_request(s: &mut TcpStream) -> Option<Request> {
    s.set_read_timeout(Some(Duration::from_secs(10))).ok()?;
    let mut buf = Vec::new();
    let mut byte = [0u8; 1];
    while !buf.ends_with(b"\r\n\r\n") {
        if buf.len() > 16 * 1024 || s.read(&mut byte).ok()? == 0 {
            return None;
        }
        buf.push(byte[0]);
    }
    let head = String::from_utf8(buf).ok()?;
    let mut lines = head.split("\r\n");
    let mut first = lines.next()?.split(' ');
    let (method, path) = (first.next()?.to_string(), first.next()?.to_string());
    let headers: Vec<(String, String)> = lines
        .filter_map(|l| l.split_once(':'))
        .map(|(k, v)| (k.trim().to_ascii_lowercase(), v.trim().to_string()))
        .collect();
    let len: usize = headers.iter().find(|(k, _)| k == "content-length").and_then(|(_, v)| v.parse().ok()).unwrap_or(0);
    if len > 8 * 1024 {
        return None;
    }
    let mut body = vec![0u8; len];
    s.read_exact(&mut body).ok()?;
    Some(Request { method, path, headers, body: String::from_utf8(body).ok()? })
}

fn respond(s: &mut TcpStream, status: &str, body: &str) -> std::io::Result<()> {
    write!(s, "HTTP/1.1 {status}\r\nContent-Type: text/plain\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len())
}

fn handle(mut s: TcpStream, tx: &Sender<Event>) -> std::io::Result<()> {
    let Some(req) = read_request(&mut s) else { return respond(&mut s, "400 Bad Request", "") };
    let dir = Settings::load().folder();
    match (req.method.as_str(), req.path.as_str()) {
        ("POST", "/resolve") if req.header(STUB_HEADER).is_some() => {
            let url = req.body.trim().to_string();
            let (Some(dir), true) = (dir, enabled_flag().load(Ordering::Relaxed)) else {
                return respond(&mut s, "204 No Content", "");
            };
            if crate::ytdl::check_url(&url).is_err() {
                return respond(&mut s, "204 No Content", "");
            }
            let key = cache_key(&url);
            if let Some(path) = find_cached(&dir, &key) {
                let name = path.file_name().and_then(|n| n.to_str()).unwrap_or_default().to_string();
                update_index(&dir, |index| {
                    let meta = index.entry(key).or_default();
                    if meta.url.is_empty() {
                        meta.url = url.clone();
                    }
                    meta.last_played = now();
                    meta.plays += 1;
                });
                let _ = tx.send(Event::Served { url, path });
                return respond(&mut s, "200 OK", &format!("http://localhost:{PORT}/v/{name}"));
            }
            queue_download(url, dir, tx.clone());
            respond(&mut s, "204 No Content", "")
        }
        ("GET" | "HEAD", path) if path.starts_with("/v/") => {
            let name = &path[3..];
            match dir.filter(|_| safe_name(name)).map(|d| d.join(name)).filter(|p| p.is_file()) {
                Some(file) => send_file(&mut s, &file, req.method == "HEAD", req.header("range")),
                None => respond(&mut s, "404 Not Found", ""),
            }
        }
        _ => respond(&mut s, "404 Not Found", ""),
    }
}

/// `<key>.<mp4|webm|mkv>` with a key made of [A-Za-z0-9_-]: nothing that
/// can leave the cache folder.
fn safe_name(name: &str) -> bool {
    let Some((stem, ext)) = name.rsplit_once('.') else { return false };
    !stem.is_empty()
        && stem.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
        && matches!(ext, "mp4" | "webm" | "mkv")
}

/// Inclusive byte range for a `Range` header, or Err for an unsatisfiable one.
fn parse_range(header: Option<&str>, len: u64) -> Result<Option<(u64, u64)>, ()> {
    let Some(spec) = header.and_then(|h| h.trim().strip_prefix("bytes=")) else { return Ok(None) };
    let spec = spec.split(',').next().unwrap_or("").trim(); // first range only
    let (a, b) = spec.split_once('-').ok_or(())?;
    let range = match (a.trim(), b.trim()) {
        ("", n) => {
            let n: u64 = n.parse().map_err(|_| ())?;
            (len.saturating_sub(n), len.checked_sub(1).ok_or(())?)
        }
        (a, "") => (a.parse().map_err(|_| ())?, len.checked_sub(1).ok_or(())?),
        (a, b) => (a.parse().map_err(|_| ())?, b.parse::<u64>().map_err(|_| ())?.min(len.saturating_sub(1))),
    };
    if range.0 > range.1 || range.0 >= len {
        return Err(());
    }
    Ok(Some(range))
}

fn send_file(s: &mut TcpStream, path: &Path, head_only: bool, range: Option<&str>) -> std::io::Result<()> {
    let mut file = std::fs::File::open(path)?;
    let len = file.metadata()?.len();
    let mime = match path.extension().and_then(|e| e.to_str()) {
        Some("webm") => "video/webm",
        Some("mkv") => "video/x-matroska",
        _ => "video/mp4",
    };
    let (status, start, end) = match parse_range(range, len) {
        Ok(Some((a, b))) => ("206 Partial Content", a, b),
        Ok(None) => ("200 OK", 0, len.saturating_sub(1)),
        Err(()) => {
            return write!(s, "HTTP/1.1 416 Range Not Satisfiable\r\nContent-Range: bytes */{len}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n");
        }
    };
    let count = if len == 0 { 0 } else { end - start + 1 };
    write!(s, "HTTP/1.1 {status}\r\nContent-Type: {mime}\r\nContent-Length: {count}\r\nAccept-Ranges: bytes\r\n")?;
    if status.starts_with("206") {
        write!(s, "Content-Range: bytes {start}-{end}/{len}\r\n")?;
    }
    write!(s, "Connection: close\r\n\r\n")?;
    if !head_only {
        file.seek(SeekFrom::Start(start))?;
        std::io::copy(&mut file.take(count), s)?;
    }
    Ok(())
}

/// The 11-character id of a YouTube watch/short/live/embed/youtu.be link,
/// so the same video shares one cache file whatever the link looks like.
fn youtube_id(url: &str) -> Option<String> {
    let rest = url.split_once("://")?.1;
    let (host, path) = rest.split_once('/').unwrap_or((rest, ""));
    let host = host.to_ascii_lowercase();
    let host = host.strip_prefix("www.").or_else(|| host.strip_prefix("m.")).or_else(|| host.strip_prefix("music.")).unwrap_or(&host);
    let (path, query) = path.split_once('?').unwrap_or((path, ""));
    let id = match host {
        "youtu.be" => path.split('/').next()?.to_string(),
        "youtube.com" => match path.split('/').collect::<Vec<_>>().as_slice() {
            ["watch", ..] => query.split('&').find_map(|kv| kv.strip_prefix("v="))?.to_string(),
            ["shorts" | "live" | "embed", id, ..] => id.to_string(),
            _ => return None,
        },
        _ => return None,
    };
    let id: String = id.split(['#', '&']).next()?.to_string();
    (id.len() == 11 && id.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')).then_some(id)
}

/// Stable file stem for a URL: `yt-<id>` for YouTube, else a URL hash.
pub fn cache_key(url: &str) -> String {
    if let Some(id) = youtube_id(url) {
        return format!("yt-{id}");
    }
    let mut h = std::collections::hash_map::DefaultHasher::new();
    url.hash(&mut h);
    format!("{:016x}", h.finish())
}

/// A finished cache file for this key (yt-dlp's `.part`/`.f137.mp4`/`.temp`
/// working files have other stems, so they never match).
fn find_cached(dir: &Path, key: &str) -> Option<PathBuf> {
    ["mp4", "webm", "mkv"].iter().map(|ext| dir.join(format!("{key}.{ext}"))).find(|p| p.is_file())
}

/// A failed video is retried after this long (or sooner, see
/// [`retry_failed`]), so a world looping one video doesn't hammer YouTube.
const RETRY_AFTER: Duration = Duration::from_secs(10 * 60);

/// Per key: `None` = downloading now (repeat plays don't start a second
/// copy), `Some(t)` = failed at `t`.
static JOBS: Mutex<Option<HashMap<String, Option<Instant>>>> = Mutex::new(None);

/// Lets every failed video try again on its next play (e.g. after signing in).
pub fn retry_failed() {
    if let Ok(mut jobs) = JOBS.lock() {
        jobs.get_or_insert_with(HashMap::new).retain(|_, failed| failed.is_none());
    }
}

fn queue_download(url: String, dir: PathBuf, tx: Sender<Event>) {
    let key = cache_key(&url);
    {
        let Ok(mut jobs) = JOBS.lock() else { return };
        let jobs = jobs.get_or_insert_with(HashMap::new);
        match jobs.get(&key) {
            Some(None) => return,
            Some(Some(at)) if at.elapsed() < RETRY_AFTER => return,
            _ => {}
        }
        jobs.insert(key.clone(), None);
    }
    std::thread::Builder::new()
        .name("chocola-video-cache-dl".into())
        .spawn(move || {
            let _ = tx.send(Event::Queued { url: url.clone() });
            let result = download(&url, &dir, &key);
            if let Ok(mut jobs) = JOBS.lock() {
                let jobs = jobs.get_or_insert_with(HashMap::new);
                match result {
                    Ok(_) => jobs.remove(&key),
                    Err(_) => jobs.insert(key.clone(), Some(Instant::now())),
                };
            }
            let _ = tx.send(match result {
                Ok(path) => Event::Cached { url, path },
                Err(reason) => Event::Failed { url, reason },
            });
        })
        .ok();
}

/// Longest video worth caching.
const MAX_SECS: u32 = 3 * 3600;
/// Marks the metadata line among yt-dlp's other output.
const META_TAG: &str = "CHOCOLA-META";
/// What that line carries; [`fill_meta`] reads it back. Title last, so a
/// tab in a title can't shift the other fields.
const META_FIELDS: &str = "%(duration|0)s\t%(channel,uploader|)s\t%(title)s";

/// Copies the tagged metadata line from yt-dlp's stdout into `meta`.
fn fill_meta(meta: &mut Meta, stdout: &str) {
    let Some(line) = stdout.lines().find_map(|l| l.trim_end().strip_prefix(META_TAG)?.strip_prefix('\t')) else { return };
    let mut fields = line.splitn(3, '\t');
    meta.duration_secs = fields.next().and_then(|d| d.parse::<f64>().ok()).unwrap_or(0.0) as u64;
    meta.channel = fields.next().unwrap_or("").chars().take(100).collect();
    meta.title = fields.next().unwrap_or("").chars().take(200).collect();
}

/// Looks up titles for saved videos the index has none for (saved by older
/// versions, or a site that gave none). A few per pass, one at a time;
/// YouTube links can be rebuilt from the key, others need the saved URL.
fn backfill_titles(dir: &Path) {
    let missing: Vec<(String, String)> = library(dir)
        .into_iter()
        .filter(|v| v.meta.title.is_empty())
        .filter_map(|v| {
            let url = match v.key.strip_prefix("yt-") {
                Some(id) => format!("https://www.youtube.com/watch?v={id}"),
                None => v.meta.url.clone(),
            };
            crate::ytdl::check_url(&url).is_ok().then_some((v.key, url))
        })
        .take(10)
        .collect();
    for (key, url) in missing {
        let (mut cmd, _jar) = crate::ytdl::yt_dlp();
        cmd.arg("--skip-download").arg("--no-playlist").arg("--print").arg(format!("{META_TAG}\t{META_FIELDS}")).arg("--").arg(&url);
        {
            use std::os::windows::process::CommandExt;
            cmd.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
        }
        let Ok(out) = cmd.output() else { return };
        let stdout = String::from_utf8_lossy(&out.stdout);
        let asked = requester(&url);
        update_index(dir, |index| {
            let meta = index.entry(key).or_default();
            if meta.url.is_empty() {
                meta.url = url;
            }
            fill_meta(meta, &stdout);
            if let (true, Some(r)) = (meta.requested_by.is_empty(), asked) {
                meta.requested_by = r.user;
                meta.world = r.world;
            }
        });
    }
}

fn download(url: &str, dir: &Path, key: &str) -> Result<PathBuf, String> {
    std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    let (mut cmd, _jar) = crate::ytdl::yt_dlp();
    // H.264 MP4 plays in both of VRChat's players (AVPro and Unity's).
    // Merging separate video + audio needs ffmpeg; without it, take the best
    // single MP4 that already has both.
    if crate::ytdl::has_ffmpeg() {
        cmd.arg("-f").arg("bv*[height<=1080][vcodec^=avc1]+ba[ext=m4a]/b[ext=mp4]").arg("--merge-output-format").arg("mp4");
    } else {
        cmd.arg("-f").arg("b[ext=mp4]/b");
    }
    // Live streams never end, and multi-hour loops would fill the disk.
    cmd.arg("--match-filter").arg(format!("!is_live & duration <? {MAX_SECS}"));
    // One tagged line with what the library shows; --no-quiet keeps the
    // "does not pass filter" note that --print would otherwise silence.
    cmd.arg("--no-quiet").arg("--no-progress").arg("--print").arg(format!("after_move:{META_TAG}\t{META_FIELDS}"));
    cmd.arg("--no-playlist").arg("-o").arg(dir.join(format!("{key}.%(ext)s")));
    cmd.arg("--").arg(url);
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
    }
    let out = cmd.output().map_err(|e| format!("Couldn't start yt-dlp: {e}"))?;
    if !out.status.success() {
        return Err(crate::ytdl::first_line(&out.stderr));
    }
    let stdout = String::from_utf8_lossy(&out.stdout);
    let found = find_cached(dir, key);
    if found.is_some() {
        let asked = requester(url);
        update_index(dir, |index| {
            let meta = index.entry(key.to_string()).or_default();
            meta.url = url.to_string();
            meta.added = now();
            fill_meta(meta, &stdout);
            if let Some(r) = asked {
                meta.requested_by = r.user;
                meta.world = r.world;
            }
        });
    }
    found.ok_or_else(|| {
        if stdout.contains("does not pass filter") {
            format!("Live streams and videos over {} hours aren't cached.", MAX_SECS / 3600)
        } else {
            "yt-dlp finished but saved no playable file.".to_string()
        }
    })
}

fn now() -> u64 {
    SystemTime::now().duration_since(SystemTime::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0)
}

/// Who queued this video in VRChat, newest first (None if the world's
/// player doesn't log names).
pub fn requester(url: &str) -> Option<crate::vrchat_log::Request> {
    let key = cache_key(url);
    crate::vrchat_log::recent().into_iter().find(|r| cache_key(&r.url) == key)
}

// ── Library: what's saved, with details for the UI ──────────────────────────

/// What Chocola knows about a cached video, kept in the cache folder's
/// [`INDEX_FILE`] so it moves with the folder.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Meta {
    pub url: String,
    pub title: String,
    pub channel: String,
    pub duration_secs: u64,
    /// VRChat display name of whoever first queued it ("" if unknown).
    pub requested_by: String,
    pub world: String,
    /// Unix seconds.
    pub added: u64,
    pub last_played: u64,
    pub plays: u32,
}

const INDEX_FILE: &str = "chocola-index.json";

/// The loaded index and the folder it belongs to.
static INDEX: Mutex<Option<(PathBuf, HashMap<String, Meta>)>> = Mutex::new(None);

fn with_index<R>(dir: &Path, f: impl FnOnce(&mut HashMap<String, Meta>) -> R) -> Option<R> {
    let mut guard = INDEX.lock().ok()?;
    if guard.as_ref().map_or(true, |(d, _)| d != dir) {
        let index = std::fs::read(dir.join(INDEX_FILE)).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default();
        *guard = Some((dir.to_path_buf(), index));
    }
    guard.as_mut().map(|(_, index)| f(index))
}

/// Changes the index and writes it (temp file + rename, so a crash can't
/// leave half a file).
fn update_index(dir: &Path, f: impl FnOnce(&mut HashMap<String, Meta>)) {
    with_index(dir, |index| {
        f(index);
        let Ok(json) = serde_json::to_vec_pretty(index) else { return };
        let tmp = dir.join(format!("{INDEX_FILE}.tmp"));
        if std::fs::write(&tmp, json).and_then(|()| std::fs::rename(&tmp, dir.join(INDEX_FILE))).is_err() {
            eprintln!("[VideoCache] Couldn't save the cache index");
        }
    });
}

/// One saved video.
#[derive(Clone, Debug)]
pub struct Video {
    pub key: String,
    pub path: PathBuf,
    pub bytes: u64,
    pub meta: Meta,
    /// Last played, else saved, else the file's own time (unix seconds).
    pub last_used: u64,
}

/// Keys Chocola makes ([`cache_key`]): only these files are ever listed or
/// deleted, so a folder shared with other files is safe.
fn is_cache_key(stem: &str) -> bool {
    let yt = stem.strip_prefix("yt-").is_some_and(|id| id.len() == 11 && id.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_'));
    yt || (stem.len() == 16 && stem.chars().all(|c| c.is_ascii_hexdigit()))
}

/// Every saved video, most recently used first.
pub fn library(dir: &Path) -> Vec<Video> {
    let index = with_index(dir, |i| i.clone()).unwrap_or_default();
    let mut videos: Vec<Video> = std::fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|e| {
            let name = e.file_name().to_str()?.to_string();
            let (stem, _) = name.rsplit_once('.')?;
            if !safe_name(&name) || !is_cache_key(stem) {
                return None;
            }
            let m = e.metadata().ok().filter(|m| m.is_file())?;
            let meta = index.get(stem).cloned().unwrap_or_default();
            let file_time = m.modified().ok()?.duration_since(SystemTime::UNIX_EPOCH).ok()?.as_secs();
            let last_used = meta.last_played.max(meta.added).max(if meta.added == 0 { file_time } else { 0 });
            Some(Video { key: stem.to_string(), path: e.path(), bytes: m.len(), meta, last_used })
        })
        .collect();
    videos.sort_by(|a, b| b.last_used.cmp(&a.last_used));
    videos
}

/// Deletes one saved video and its details.
pub fn remove(dir: &Path, key: &str) -> std::io::Result<()> {
    if !is_cache_key(key) {
        return Ok(());
    }
    if let Some(path) = find_cached(dir, key) {
        std::fs::remove_file(path)?;
    }
    update_index(dir, |index| {
        index.remove(key);
    });
    Ok(())
}

/// Deletes videos unused for `keep_days` (every video when 0 — "clear all"),
/// plus yt-dlp leftovers of downloads that died over a day ago. Never
/// touches a download in progress or files Chocola didn't make. Returns
/// (videos removed, bytes freed).
pub fn purge(dir: &Path, keep_days: u32) -> (usize, u64) {
    let cutoff = now().saturating_sub(u64::from(keep_days) * 86_400);
    let busy: Vec<String> = JOBS
        .lock()
        .map(|j| j.as_ref().map(|m| m.iter().filter(|(_, f)| f.is_none()).map(|(k, _)| k.clone()).collect()).unwrap_or_default())
        .unwrap_or_default();
    let (mut n, mut bytes) = (0, 0);
    for v in library(dir) {
        if (keep_days == 0 || v.last_used < cutoff) && !busy.contains(&v.key) && remove(dir, &v.key).is_ok() {
            n += 1;
            bytes += v.bytes;
        }
    }
    // `<key>.f137.mp4.part`, `<key>.temp.mp4`, `<key>.ytdl`, …
    let day_ago = SystemTime::now() - Duration::from_secs(86_400);
    for e in std::fs::read_dir(dir).into_iter().flatten().flatten() {
        let name = e.file_name().to_string_lossy().to_string();
        let Some((stem, _)) = name.split_once('.') else { continue };
        let stale = e.metadata().ok().and_then(|m| m.modified().ok()).is_some_and(|t| t < day_ago);
        if is_cache_key(stem) && !safe_name(&name) && name != INDEX_FILE && stale && !busy.iter().any(|k| k == stem) {
            let _ = std::fs::remove_file(e.path());
        }
    }
    (n, bytes)
}

/// How often the age limit is applied while the cache is on.
const PURGE_EVERY: Duration = Duration::from_secs(3600);

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn youtube_links_share_one_key() {
        let k = cache_key("https://www.youtube.com/watch?v=dQw4w9WgXcQ");
        assert_eq!(k, "yt-dQw4w9WgXcQ");
        for u in [
            "https://youtu.be/dQw4w9WgXcQ?t=42",
            "https://youtube.com/watch?feature=share&v=dQw4w9WgXcQ&t=1",
            "https://m.youtube.com/shorts/dQw4w9WgXcQ",
            "https://www.youtube.com/embed/dQw4w9WgXcQ#x",
        ] {
            assert_eq!(cache_key(u), k, "{u}");
        }
        assert_ne!(cache_key("https://example.com/a.mp4"), cache_key("https://example.com/b.mp4"));
        assert_eq!(youtube_id("https://youtube.com/watch?v=short"), None);
        assert_eq!(youtube_id("https://evil.com/watch?v=dQw4w9WgXcQ"), None);
    }

    #[test]
    fn served_names_cannot_escape_the_folder() {
        assert!(safe_name("yt-dQw4w9WgXcQ.mp4"));
        assert!(safe_name("74e162c4771d9cd4.webm"));
        for bad in ["../x.mp4", "a/b.mp4", "..\\x.mp4", "x.exe", ".mp4", "x.mp4.part", "%2e%2e.mp4"] {
            assert!(!safe_name(bad), "{bad}");
        }
    }

    #[test]
    fn failures_wait_before_retrying() {
        let (tx, _rx) = std::sync::mpsc::channel();
        let key = cache_key("https://example.com/failed.mp4");
        let failed_at = Instant::now();
        let entry = || JOBS.lock().unwrap().get_or_insert_with(HashMap::new).get(&key).cloned();
        JOBS.lock().unwrap().get_or_insert_with(HashMap::new).insert(key.clone(), Some(failed_at));
        queue_download("https://example.com/failed.mp4".into(), std::env::temp_dir(), tx);
        assert_eq!(entry(), Some(Some(failed_at)), "still cooling down: no new download");
        retry_failed();
        assert_eq!(entry(), None);
    }

    #[test]
    fn purge_removes_only_old_chocola_files() {
        let dir = std::env::temp_dir().join(format!("chocola-purge-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        for f in ["yt-dQw4w9WgXcQ.mp4", "yt-aaaaaaaaaaa.mp4", "74e162c4771d9cd4.webm", "my holiday.mp4", "notes.txt"] {
            std::fs::write(dir.join(f), b"12345").unwrap();
        }
        update_index(&dir, |i| {
            i.insert("yt-dQw4w9WgXcQ".into(), Meta { title: "Old".into(), added: 1, last_played: now() - 40 * 86_400, ..Default::default() });
            i.insert("yt-aaaaaaaaaaa".into(), Meta { title: "Fresh".into(), added: now() - 2 * 86_400, ..Default::default() });
        });
        let lib = library(&dir);
        assert_eq!(lib.len(), 3, "only Chocola's files are listed");
        assert_eq!(purge(&dir, 30), (1, 5), "only the video unplayed for 40 days goes");
        assert!(!dir.join("yt-dQw4w9WgXcQ.mp4").exists() && dir.join("yt-aaaaaaaaaaa.mp4").exists());
        assert!(with_index(&dir, |i| !i.contains_key("yt-dQw4w9WgXcQ")).unwrap());
        assert_eq!(purge(&dir, 0).0, 2, "clear all");
        assert!(dir.join("my holiday.mp4").exists() && dir.join("notes.txt").exists(), "other files are never touched");
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn ranges_parse() {
        assert_eq!(parse_range(None, 100), Ok(None));
        assert_eq!(parse_range(Some("bytes=0-"), 100), Ok(Some((0, 99))));
        assert_eq!(parse_range(Some("bytes=10-19"), 100), Ok(Some((10, 19))));
        assert_eq!(parse_range(Some("bytes=90-500"), 100), Ok(Some((90, 99))));
        assert_eq!(parse_range(Some("bytes=-10"), 100), Ok(Some((90, 99))));
        assert_eq!(parse_range(Some("bytes=100-"), 100), Err(()));
        assert_eq!(parse_range(Some("bytes=5-2"), 100), Err(()));
        assert_eq!(parse_range(Some("bytes=x-"), 100), Err(()));
    }

    #[test]
    fn stub_marker_is_in_this_binary() {
        let me = std::fs::read(std::env::current_exe().unwrap()).unwrap();
        assert!(is_chocola(&me));
        assert!(!is_chocola(b"yt-dlp PyInstaller bootloader"));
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
