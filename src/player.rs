//! One "now playing" for the whole app (Music page, Home, chatbox, SteamVR
//! overlay): the Spotify Web API when connected (any Spotify device, exact
//! progress), otherwise whatever Windows media session is playing. Transport
//! commands go back to the same source, and covers load off the UI thread.

use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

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

/// The one "now playing": Spotify (Web API) or the Windows media session,
/// with positions advanced from when each was polled.
pub fn compose(
spotify_np: Option<&crate::rspotify::NowPlayingInfo>,
spotify_at: Instant,
media: Option<&crate::media::MediaInfo>,
media_at: Instant,
) -> Option<NowPlaying> {
    // Polls arrive every 2 s; advance positions locally so bars move smoothly.
    let advance = |pos: f64, dur: f64, playing: bool, since: Instant| {
        let p = if playing { pos + since.elapsed().as_secs_f64() } else { pos };
        if dur > 0.0 { p.min(dur) } else { p }
    };
    let spotify = spotify_np.filter(|np| !np.song_name.is_empty()).map(|np| {
        let dur = np.duration_ms as f64 / 1000.0;
        NowPlaying {
            track: crate::chatbox::Track {
                title: np.song_name.clone(),
                artist: np.artist.clone(),
                position_s: advance(np.progress_ms as f64 / 1000.0, dur, np.is_playing, spotify_at),
                duration_s: dur,
                playing: np.is_playing,
            },
            album: np.album.clone(),
            source: Source::Spotify,
            app: "Spotify".into(),
            uri: np.track_uri.clone(),
            art: np.album_art_url.clone().map(|u| (format!("np:{u}"), CoverSrc::Url(u))),
            art_url: np.album_art_url.clone().filter(|u| u.starts_with("https://")),
            link: np
                .track_uri
                .as_deref()
                .and_then(|u| u.strip_prefix("spotify:track:"))
                .map(|id| ("Spotify".to_string(), format!("https://open.spotify.com/track/{id}"))),
        }
    });
    let session = media.filter(|m| !m.title.is_empty()).map(|m| {
        let app = m.app_name();
        // The real length / public cover / link, looked up once per song.
        let found = crate::track_info::get(&app, &m.title, &m.artist, if m.timeline_ok { m.duration_secs } else { 0.0 });
        let looked_up = found.as_ref().map_or(0.0, |f| f.duration_s);
        let dur = if !m.timeline_ok {
            looked_up
        } else if crate::track_info::is_browser(&app) && looked_up > 0.0 && (looked_up - m.duration_secs).abs() > 3.0 {
            // Browsers sometimes keep the previous video's length.
            looked_up
        } else {
            m.duration_secs
        };
        let link_ok = link_is_trustworthy(&app, &m.album);
        NowPlaying {
            track: crate::chatbox::Track {
                title: m.title.clone(),
                artist: m.artist.clone(),
                position_s: advance(m.position_secs, dur, m.is_playing, media_at),
                duration_s: dur,
                playing: m.is_playing,
            },
            album: m.album.clone(),
            source: Source::Session,
            app,
            uri: None,
            art: match (&m.thumbnail, found.as_ref().and_then(|f| f.art_url.clone())) {
                (Some(b), _) => Some((
                    format!("np:{}\u{1}{}\u{1}{}\u{1}{}", m.source_app, m.title, m.artist, b.len()),
                    CoverSrc::Bytes(b.clone()),
                )),
                (None, Some(u)) => Some((format!("np:{u}"), CoverSrc::Url(u))),
                (None, None) => None,
            },
            art_url: found.as_ref().and_then(|f| f.art_url.clone()),
            link: found
                .as_ref()
                .filter(|_| link_ok)
                .and_then(|f| f.page_url.clone().map(|u| (f.service.to_string(), u))),
        }
    });
    pick(spotify, session)
}


/// The looked-up link is a search guess, not where the song is playing. It's
/// only worth showing for a video site in a browser (YouTube/SoundCloud tabs
/// report no album). Music apps — Spotify desktop, Spotify's web player and
/// other streaming sites report an album — would get a link to some other
/// service's copy, e.g. "Open on SoundCloud" while Spotify plays.
fn link_is_trustworthy(app: &str, album: &str) -> bool {
    crate::track_info::is_browser(app) && album.trim().is_empty()
}

#[cfg(test)]
mod link_tests {
    use super::link_is_trustworthy;

    #[test]
    fn music_apps_never_get_a_guessed_link() {
        assert!(!link_is_trustworthy("Spotify", ""));
        assert!(!link_is_trustworthy("Spotify", "Some Album"));
        assert!(!link_is_trustworthy("TIDAL", ""));
        // Spotify's web player in a browser reports the album.
        assert!(!link_is_trustworthy("Chrome", "Some Album"));
        // A YouTube/SoundCloud tab does not.
        assert!(link_is_trustworthy("Chrome", ""));
    }
}

// ── Hub: latest polls, readable without the UI ────────────────────────────
//
// The main window stops updating while it's minimised (eframe skips redraws),
// so the mini player and the background ticker read the polls from here.

struct Hub {
    spotify: Option<crate::rspotify::NowPlayingInfo>,
    spotify_at: Instant,
    media: Option<crate::media::MediaInfo>,
    media_at: Instant,
}

static HUB: Mutex<Option<Hub>> = Mutex::new(None);

fn with_hub<R>(f: impl FnOnce(&mut Hub) -> R) -> R {
    let mut g = HUB.lock().unwrap_or_else(|e| e.into_inner());
    let h = g.get_or_insert_with(|| Hub { spotify: None, spotify_at: Instant::now(), media: None, media_at: Instant::now() });
    f(h)
}

pub fn hub_set_spotify(np: Option<crate::rspotify::NowPlayingInfo>) {
    with_hub(|h| {
        h.spotify = np;
        h.spotify_at = Instant::now();
    });
}

pub fn hub_set_media(m: Option<crate::media::MediaInfo>) {
    with_hub(|h| {
        h.media = m;
        h.media_at = Instant::now();
    });
}

/// Now playing from the latest polls (no UI needed).
pub fn current() -> Option<NowPlaying> {
    with_hub(|h| compose(h.spotify.as_ref(), h.spotify_at, h.media.as_ref(), h.media_at))
}

/// Seek, and show the new position right away in the hub.
pub fn seek(n: &NowPlaying, secs: f64) {
    send(n.source, Cmd::Seek(secs), n.track.playing);
    with_hub(|h| match n.source {
        Source::Spotify => {
            if let Some(sp) = h.spotify.as_mut() {
                sp.progress_ms = (secs * 1000.0) as u64;
                h.spotify_at = Instant::now();
            }
        }
        Source::Session => {
            if let Some(m) = h.media.as_mut() {
                m.position_secs = secs;
                h.media_at = Instant::now();
            }
        }
    });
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
