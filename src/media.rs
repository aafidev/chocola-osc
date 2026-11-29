use windows::Media::Control::{
    GlobalSystemMediaTransportControlsSessionManager,
    GlobalSystemMediaTransportControlsSessionPlaybackStatus,
};

#[derive(Debug, Clone)]
pub struct MediaInfo {
    pub title: String,
    pub artist: String,
    pub album: String,
    pub is_playing: bool,
    pub source_app: String,
    /// Current playback position in seconds.
    pub position_secs: f64,
    /// Total track duration in seconds. 0.0 if unknown.
    pub duration_secs: f64,
}

impl MediaInfo {
    /// Progress ratio 0.0–1.0. Returns 0.0 when duration unknown.
    pub fn progress(&self) -> f32 {
        if self.duration_secs > 0.0 {
            (self.position_secs / self.duration_secs).clamp(0.0, 1.0) as f32
        } else {
            0.0
        }
    }

    pub fn position_str(&self) -> String {
        fmt_secs(self.position_secs as u64)
    }

    pub fn duration_str(&self) -> String {
        fmt_secs(self.duration_secs as u64)
    }
}

fn fmt_secs(s: u64) -> String {
    format!("{:02}:{:02}", s / 60, s % 60)
}

/// Blocking poll of the Windows System Media Transport Controls.
/// Returns `None` when nothing is playing or no session exists.
pub fn get_current_media() -> Option<MediaInfo> {
    try_get().ok().flatten()
}

fn try_get() -> windows::core::Result<Option<MediaInfo>> {
    let manager =
        GlobalSystemMediaTransportControlsSessionManager::RequestAsync()?.get()?;

    let session = match manager.GetCurrentSession() {
        Ok(s) => s,
        Err(_) => return Ok(None),
    };

    let props = session.TryGetMediaPropertiesAsync()?.get()?;

    let title  = props.Title().map(|h| h.to_string()).unwrap_or_default();
    let artist = props.Artist().map(|h| h.to_string()).unwrap_or_default();
    let album  = props.AlbumTitle().map(|h| h.to_string()).unwrap_or_default();

    if title.is_empty() && artist.is_empty() {
        return Ok(None);
    }

    let playback = session.GetPlaybackInfo()?;
    let is_playing = playback
        .PlaybackStatus()
        .map(|s| s == GlobalSystemMediaTransportControlsSessionPlaybackStatus::Playing)
        .unwrap_or(false);

    // Timeline — synchronous, no .get() needed
    let (position_secs, duration_secs) = session
        .GetTimelineProperties()
        .map(|tl| {
            let pos = tl.Position()
                .map(|ts| ts.Duration.max(0) as f64 / 10_000_000.0)
                .unwrap_or(0.0);
            let end = tl.EndTime()
                .map(|ts| ts.Duration.max(0) as f64 / 10_000_000.0)
                .unwrap_or(0.0);
            (pos, end)
        })
        .unwrap_or((0.0, 0.0));

    let source_app = session
        .SourceAppUserModelId()
        .map(|h| h.to_string())
        .unwrap_or_else(|_| "Unknown".to_string());

    Ok(Some(MediaInfo {
        title,
        artist,
        album,
        is_playing,
        source_app,
        position_secs,
        duration_secs,
    }))
}
