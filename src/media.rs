//! Windows System Media Transport Controls (SMTC): whatever app is playing
//! (Spotify desktop, browsers, YouTube Music, foobar…), with its cover art and
//! play/pause/skip/seek.

use std::sync::{Arc, Mutex};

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

fn try_get() -> windows::core::Result<Option<MediaInfo>> {
    let session = match current_session() {
        Ok(s) => s,
        Err(_) => return Ok(None),
    };
    let props = session.TryGetMediaPropertiesAsync()?.get()?;
    let title = props.Title().map(|h| h.to_string()).unwrap_or_default();
    let artist = props.Artist().map(|h| h.to_string()).unwrap_or_default();
    let album = props.AlbumTitle().map(|h| h.to_string()).unwrap_or_default();
    if title.is_empty() && artist.is_empty() {
        return Ok(None);
    }

    let is_playing = session
        .GetPlaybackInfo()
        .and_then(|p| p.PlaybackStatus())
        .map(|s| s == Status::Playing)
        .unwrap_or(false);

    let (position_secs, duration_secs) = session
        .GetTimelineProperties()
        .map(|tl| {
            let secs = |ticks: i64| ticks.max(0) as f64 / 10_000_000.0;
            let mut pos = tl.Position().map(|t| secs(t.Duration)).unwrap_or(0.0);
            let end = tl.EndTime().map(|t| secs(t.Duration)).unwrap_or(0.0);
            if is_playing {
                if let Ok(updated) = tl.LastUpdatedTime() {
                    // DateTime is 100 ns ticks since 1601-01-01 (UTC).
                    let now = (chrono::Utc::now().timestamp_micros() + 11_644_473_600_000_000) * 10;
                    let since = secs(now - updated.UniversalTime);
                    if since < 24.0 * 3600.0 {
                        pos += since;
                    }
                }
            }
            if end > 0.0 {
                pos = pos.min(end);
            }
            (pos, end)
        })
        .unwrap_or((0.0, 0.0));

    let source_app = session
        .SourceAppUserModelId()
        .map(|h| h.to_string())
        .unwrap_or_else(|_| "Unknown".to_string());

    let key = format!("{source_app}\u{1}{title}\u{1}{artist}\u{1}{album}");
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
