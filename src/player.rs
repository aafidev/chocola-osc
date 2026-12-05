//! One "now playing" for the whole app (Music page, Home, chatbox, SteamVR
//! overlay): the Spotify Web API when connected (any Spotify device, exact
//! progress), otherwise whatever Windows media session is playing. Transport
//! commands go back to the same source, and covers load off the UI thread.

use std::sync::Arc;
use std::time::Duration;

use crossbeam_channel::{unbounded, Receiver, Sender};
use image::RgbaImage;

pub use crate::media::Cmd;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum Source {
    /// Windows media session (any app, incl. the Spotify desktop app).
    #[default]
    Session,
    /// Spotify Web API (requires the account to be connected).
    Spotify,
}

#[derive(Clone)]
pub enum CoverSrc {
    Url(String),
    Bytes(Arc<Vec<u8>>),
}

#[derive(Clone)]
pub struct NowPlaying {
    pub track: crate::chatbox::Track,
    pub album: String,
    pub source: Source,
    /// "Spotify", "Chrome", "YouTube Music"…
    pub app: String,
    /// Spotify track URI (highlights the playing row in lists).
    pub uri: Option<String>,
    /// Stable per-track key + where to load the cover from.
    pub art: Option<(String, CoverSrc)>,
    /// Public https cover (Discord can only show URLs).
    pub art_url: Option<String>,
    /// ("YouTube", url) — where the song lives.
    pub link: Option<(String, String)>,
}

/// Prefer whichever source is actually playing; Spotify first on ties since
/// it has exact progress and works for phones/other devices too.
pub fn pick(spotify: Option<NowPlaying>, session: Option<NowPlaying>) -> Option<NowPlaying> {
    let playing = |n: &Option<NowPlaying>| n.as_ref().map_or(false, |n| n.track.playing);
    if playing(&spotify) || !playing(&session) && spotify.is_some() {
        spotify
    } else {
        session
    }
}

/// Sends `cmd` to `source` on a background thread (network / COM calls
/// block). `playing` is the state shown to the user (Spotify needs it to
/// choose pause vs resume).
pub fn send(source: Source, cmd: Cmd, playing: bool) {
    if let (Source::Session, Cmd::Seek(s)) = (source, cmd) {
        crate::media::note_seek(s);
    }
    std::thread::spawn(move || match source {
        Source::Session => crate::media::control(cmd),
        Source::Spotify => {
            let Ok(rt) = tokio::runtime::Runtime::new() else { return };
            rt.block_on(async {
                match cmd {
                    Cmd::TogglePlay => crate::rspotify::toggle_playback(playing).await,
                    Cmd::Next => crate::rspotify::next_track().await,
                    Cmd::Prev => crate::rspotify::prev_track().await,
                    Cmd::Seek(s) => crate::rspotify::seek((s.max(0.0) * 1000.0) as u64).await,
                }
            });
        }
    });
}

/// Play a Spotify track, continuing through `context` (playlist/album) after.
pub fn play_spotify(track_uri: String, context: Option<String>) {
    std::thread::spawn(move || {
        if let Ok(rt) = tokio::runtime::Runtime::new() {
            rt.block_on(crate::rspotify::play(&track_uri, context.as_deref()));
        }
    });
}

// ── Covers ────────────────────────────────────────────────────────────────

/// Downloads/decodes covers on a few worker threads. Results come back keyed
/// by the caller's key, resized to fit `size`×`size`.
pub struct Covers {
    jobs: Sender<(String, CoverSrc, u32)>,
    pub done: Receiver<(String, Option<RgbaImage>)>,
}

impl Covers {
    pub fn new() -> Self {
        let (jobs, job_rx) = unbounded::<(String, CoverSrc, u32)>();
        let (done_tx, done) = unbounded();
        let client = reqwest::blocking::Client::builder()
            .timeout(Duration::from_secs(10))
            .build()
            .unwrap_or_default();
        for i in 0..3 {
            let (job_rx, done_tx, client) = (job_rx.clone(), done_tx.clone(), client.clone());
            std::thread::Builder::new()
                .name(format!("chocola-covers-{i}"))
                .spawn(move || {
                    for (key, src, size) in job_rx {
                        let bytes = match src {
                            CoverSrc::Bytes(b) => Some(b),
                            CoverSrc::Url(url) => client
                                .get(&url)
                                .send()
                                .and_then(|r| r.error_for_status())
                                .and_then(|r| r.bytes())
                                .ok()
                                .map(|b| Arc::new(b.to_vec())),
                        };
                        let img = bytes.and_then(|b| image::load_from_memory(&b).ok()).map(|img| {
                            img.resize(size, size, image::imageops::FilterType::Triangle).to_rgba8()
                        });
                        if done_tx.send((key, img)).is_err() {
                            break;
                        }
                    }
                })
                .expect("cover worker");
        }
        Covers { jobs, done }
    }

    pub fn request(&self, key: String, src: CoverSrc, size: u32) {
        let _ = self.jobs.send((key, src, size));
    }
}

/// Average colour of an image, used to tint the player background.
pub fn average_color(img: &RgbaImage) -> [u8; 3] {
    let (mut r, mut g, mut b, mut n) = (0u64, 0u64, 0u64, 0u64);
    for p in img.pixels().step_by(7) {
        r += p[0] as u64;
        g += p[1] as u64;
        b += p[2] as u64;
        n += 1;
    }
    let n = n.max(1);
    [(r / n) as u8, (g / n) as u8, (b / n) as u8]
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::chatbox::Track;

    fn np(source: Source, playing: bool) -> Option<NowPlaying> {
        Some(NowPlaying {
            track: Track { title: "t".into(), artist: "a".into(), position_s: 0.0, duration_s: 1.0, playing },
            album: String::new(),
            source,
            app: String::new(),
            uri: None,
            art: None,
            art_url: None,
            link: None,
        })
    }

    #[test]
    fn pick_prefers_the_playing_source() {
        let src = |n: Option<NowPlaying>| n.map(|n| n.source);
        // Spotify paused on the phone, YouTube playing in the browser.
        assert_eq!(src(pick(np(Source::Spotify, false), np(Source::Session, true))), Some(Source::Session));
        assert_eq!(src(pick(np(Source::Spotify, true), np(Source::Session, true))), Some(Source::Spotify));
        assert_eq!(src(pick(np(Source::Spotify, false), np(Source::Session, false))), Some(Source::Spotify));
        assert_eq!(src(pick(None, np(Source::Session, false))), Some(Source::Session));
        assert_eq!(src(pick(np(Source::Spotify, false), None)), Some(Source::Spotify));
        assert!(pick(None, None).is_none());
    }
}
