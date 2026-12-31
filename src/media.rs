//! Windows System Media Transport Controls (SMTC): whatever app is playing
//! (Spotify desktop, browsers, YouTube Music, foobar…), with its cover art and
//! play/pause/skip/seek.

use std::sync::{Arc, Mutex};
use std::time::Instant;

use windows::Media::Control::{
    GlobalSystemMediaTransportControlsSession as Session,
    GlobalSystemMediaTransportControlsSessionManager as Manager,
    GlobalSystemMediaTransportControlsSessionMediaProperties as Props,
    GlobalSystemMediaTransportControlsSessionPlaybackStatus as Status,
};
use windows::Storage::Streams::DataReader;

#[derive(Clone)]
pub struct MediaInfo {
    pub title: String,
    pub artist: String,
    pub album: String,
    pub is_playing: bool,
    pub source_app: String,
    /// Playback position in seconds when this was read (advanced past the
    /// session's last report, which apps only send on seek / track change).
    pub position_secs: f64,
    /// Total track duration in seconds. 0.0 if unknown.
    pub duration_secs: f64,
    /// The session's own timeline belongs to this track. Browsers often send
    /// none, or keep the previous video's; then `position_secs` is counted
    /// locally from when the track started and `duration_secs` is 0.
    pub timeline_ok: bool,
    /// Encoded cover image (JPEG/PNG) from the session, if the app has one.
    pub thumbnail: Option<Arc<Vec<u8>>>,
}

impl std::fmt::Debug for MediaInfo {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("MediaInfo")
            .field("title", &self.title)
            .field("artist", &self.artist)
            .field("source_app", &self.source_app)
            .field("is_playing", &self.is_playing)
            .finish_non_exhaustive()
    }
}

impl MediaInfo {
    /// Readable app name from the session's AppUserModelId
    /// ("Spotify.exe" → "Spotify", "308046B0AF4A39CB" → "Firefox").
    pub fn app_name(&self) -> String {
        let id = self.source_app.to_lowercase();
        const KNOWN: [(&str, &str); 15] = [
            ("spotify", "Spotify"),
            ("chrome", "Chrome"),
            ("msedge", "Edge"),
            ("firefox", "Firefox"),
            ("308046b0af4a39cb", "Firefox"),
            ("opera", "Opera"),
            ("brave", "Brave"),
            ("youtube", "YouTube Music"),
            ("zunemusic", "Media Player"),
            ("foobar", "foobar2000"),
            ("musicbee", "MusicBee"),
            ("applemusic", "Apple Music"),
            ("tidal", "TIDAL"),
            ("deezer", "Deezer"),
            ("vlc", "VLC"),
        ];
        if let Some((_, name)) = KNOWN.iter().find(|(k, _)| id.contains(k)) {
            return name.to_string();
        }
        let tail = self.source_app.rsplit(['\\', '!']).next().unwrap_or(&self.source_app);
        tail.trim_end_matches(".exe").to_string()
    }
}

/// Blocking poll of the current media session. `None` when nothing is playing.
pub fn get_current_media() -> Option<MediaInfo> {
    try_get().ok().flatten()
}

fn current_session() -> windows::core::Result<Session> {
    Manager::RequestAsync()?.get()?.GetCurrentSession()
}

/// Cover bytes for the last track, so the image is read once per track
/// rather than on every 2 s poll.
static THUMB: Mutex<Option<(String, Option<Arc<Vec<u8>>>)>> = Mutex::new(None);

/// Local play clock for the current track (see `MediaInfo::timeline_ok`).
struct Clock {
    key: String,
    played: f64,
    last: Instant,
    playing: bool,
    /// When this track was first seen, as a WinRT DateTime (100 ns ticks).
    changed_ticks: i64,
    /// First track since Chocola started: its timeline can predate us.
    first: bool,
}
static CLOCK: Mutex<Option<Clock>> = Mutex::new(None);

fn now_ticks() -> i64 {
    // DateTime is 100 ns ticks since 1601-01-01 (UTC).
    (chrono::Utc::now().timestamp_micros() + 11_644_473_600_000_000) * 10
}

/// Seeks don't always come back through the session; move the local clock too.
pub fn note_seek(secs: f64) {
    if let Some(c) = CLOCK.lock().unwrap_or_else(|e| e.into_inner()).as_mut() {
        c.played = secs.max(0.0);
        c.last = Instant::now();
    }
}

/// Is the session timeline about this track? `updated` = its LastUpdatedTime.
fn timeline_fresh(end: f64, pos: f64, updated: i64, changed: i64, first: bool) -> bool {
    const SLACK: i64 = 3 * 10_000_000;
    end > 0.0 && pos <= end + 2.0 && (first || updated >= changed - SLACK)
}

fn try_get() -> windows::core::Result<Option<MediaInfo>> {
    let session = match current_session() {
        Ok(s) => s,
        Err(_) => return Ok(None),
    };
    let props = session.TryGetMediaPropertiesAsync()?.get()?;
    // Set by the playing app or web page, so untrusted.
    let clean = |h: windows::core::Result<windows::core::HSTRING>| h.map(|h| crate::chatbox::clean_line(&h.to_string())).unwrap_or_default();
    let title = clean(props.Title());
    let artist = clean(props.Artist());
    let album = clean(props.AlbumTitle());
    if title.is_empty() && artist.is_empty() {
        return Ok(None);
    }

    let is_playing = session
        .GetPlaybackInfo()
        .and_then(|p| p.PlaybackStatus())
        .map(|s| s == Status::Playing)
        .unwrap_or(false);

    let source_app = session
        .SourceAppUserModelId()
        .map(|h| h.to_string())
        .unwrap_or_else(|_| "Unknown".to_string());
    let key = format!("{source_app}\u{1}{title}\u{1}{artist}\u{1}{album}");

    let now = now_ticks();
    let secs = |ticks: i64| ticks.max(0) as f64 / 10_000_000.0;
    // (position advanced to now, end, last updated)
    let (raw_pos, end, updated) = session
        .GetTimelineProperties()
        .map(|tl| {
            let mut pos = tl.Position().map(|t| secs(t.Duration)).unwrap_or(0.0);
            let end = tl.EndTime().map(|t| secs(t.Duration)).unwrap_or(0.0);
            let updated = tl.LastUpdatedTime().map(|u| u.UniversalTime).unwrap_or(0);
            if is_playing && updated > 0 {
                let since = secs(now - updated);
                if since < 24.0 * 3600.0 {
                    pos += since;
                }
            }
            (pos, end, updated)
        })
        .unwrap_or((0.0, 0.0, 0));

    let (position_secs, duration_secs, timeline_ok) = {
        let mut guard = CLOCK.lock().unwrap_or_else(|e| e.into_inner());
        let first = guard.is_none();
        let c = guard.get_or_insert_with(|| Clock {
            key: String::new(),
            played: 0.0,
            last: Instant::now(),
            playing: false,
            changed_ticks: now,
            first: true,
        });
        if c.key != key {
            *c = Clock { key: key.clone(), played: 0.0, last: Instant::now(), playing: is_playing, changed_ticks: now, first };
        } else {
            if c.playing {
                c.played += c.last.elapsed().as_secs_f64();
            }
            c.last = Instant::now();
            c.playing = is_playing;
        }
        if timeline_fresh(end, raw_pos, updated, c.changed_ticks, c.first) {
            let pos = raw_pos.min(end);
            c.played = pos;
            (pos, end, true)
        } else {
            (c.played, 0.0, false)
        }
    };

    let thumbnail = {
        let mut cache = THUMB.lock().unwrap_or_else(|e| e.into_inner());
        match cache.as_ref() {
            // Apps often publish the cover a moment after the title, so keep
            // retrying while it's missing.
            Some((k, Some(t))) if *k == key => Some(t.clone()),
            _ => {
                let t = read_thumbnail(&props).ok().flatten();
                *cache = Some((key, t.clone()));
                t
            }
        }
    };

    Ok(Some(MediaInfo {
        title,
        artist,
        album,
        is_playing,
        source_app,
        position_secs,
        duration_secs,
        timeline_ok,
        thumbnail,
    }))
}

fn read_thumbnail(props: &Props) -> windows::core::Result<Option<Arc<Vec<u8>>>> {
    let Ok(reference) = props.Thumbnail() else { return Ok(None) };
    let stream = reference.OpenReadAsync()?.get()?;
    let size = stream.Size()?;
    if size == 0 || size > 16 * 1024 * 1024 {
        return Ok(None);
    }
    let reader = DataReader::CreateDataReader(&stream)?;
    let read = reader.LoadAsync(size as u32)?.get()?;
    let mut buf = vec![0u8; read as usize];
    reader.ReadBytes(&mut buf)?;
    Ok(Some(Arc::new(buf)))
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Cmd {
    TogglePlay,
    Next,
    Prev,
    /// Seek to this many seconds.
    Seek(f64),
}

/// Blocking: send a transport command to the current session.
pub fn control(cmd: Cmd) {
    let run = || -> windows::core::Result<bool> {
        let s = current_session()?;
        match cmd {
            Cmd::TogglePlay => s.TryTogglePlayPauseAsync()?.get(),
            Cmd::Next => s.TrySkipNextAsync()?.get(),
            Cmd::Prev => s.TrySkipPreviousAsync()?.get(),
            Cmd::Seek(secs) => s.TryChangePlaybackPositionAsync((secs.max(0.0) * 10_000_000.0) as i64)?.get(),
        }
    };
    if let Err(e) = run() {
        eprintln!("[media] {cmd:?} failed: {e}");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const S: i64 = 10_000_000;

    #[test]
    fn stale_timelines_are_ignored() {
        let changed = 1_000 * S;
        // Updated after the track changed: trusted.
        assert!(timeline_fresh(200.0, 10.0, changed + 5 * S, changed, false));
        // Last updated for the previous video: not trusted.
        assert!(!timeline_fresh(200.0, 10.0, changed - 60 * S, changed, false));
        // No length at all (Firefox): not trusted.
        assert!(!timeline_fresh(0.0, 10.0, changed + S, changed, false));
        // Position past the end: the end belongs to something else.
        assert!(!timeline_fresh(100.0, 150.0, changed + S, changed, false));
        // The track that was already playing when Chocola started.
        assert!(timeline_fresh(200.0, 10.0, changed - 600 * S, changed, true));
    }
}
