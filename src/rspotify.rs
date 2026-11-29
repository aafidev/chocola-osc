use rspotify::{
    prelude::*,
    AuthCodeSpotify, Credentials, OAuth, scopes, Config,
    model::{
        PlayableItem, PlayableId, TrackId, PlaylistId,
        SearchType, SearchResult,
    },
};
use once_cell::sync::OnceCell;
use std::sync::Arc;
use std::sync::atomic::{AtomicU8, Ordering};
use std::time::Duration;
use webbrowser;
use crate::osc;
use crossbeam_channel::{unbounded, Sender, Receiver};
use lazy_static::lazy_static;

// ── Public data types ────────────────────────────────────────────────────────

pub struct NowPlayingInfo {
    pub info: String,
    pub song_name: String,
    pub artist: String,
    pub progress_ms: u64,
    pub duration_ms: u64,
    pub album_art_url: Option<String>,
    #[allow(dead_code)]
    pub track_uri: Option<String>,
    pub is_playing: bool,
}

pub struct TrackResult {
    pub name: String,
    pub artist: String,
    pub uri: String,
    pub duration_ms: u64,
}

pub struct PlaylistInfo {
    pub name: String,
    pub id: String,
    pub track_count: u32,
}

// ── Spotify client singleton ─────────────────────────────────────────────────

static SPOTIFY: OnceCell<Arc<AuthCodeSpotify>> = OnceCell::new();

fn spotify_scopes() -> std::collections::HashSet<String> {
    scopes!(
        "user-read-currently-playing",
        "user-read-playback-state",
        "user-modify-playback-state",
        "playlist-read-private",
        "playlist-read-collaborative"
    )
}

fn spotify_credentials() -> Option<Credentials> {
    let id = crate::secrets::get(crate::secrets::SPOTIFY_CLIENT_ID)
        .or_else(|| std::env::var("RSPOTIFY_CLIENT_ID").ok())?;
    let secret = crate::secrets::get(crate::secrets::SPOTIFY_CLIENT_SECRET)
        .or_else(|| std::env::var("RSPOTIFY_CLIENT_SECRET").ok())?;
    if id.trim().is_empty() || secret.trim().is_empty() {
        return None;
    }
    Some(Credentials::new(id.trim(), secret.trim()))
}

fn spotify_oauth() -> OAuth {
    let redirect = crate::secrets::get(crate::secrets::SPOTIFY_REDIRECT_URI)
        .or_else(|| std::env::var("RSPOTIFY_REDIRECT_URI").ok())
        .unwrap_or_else(|| "http://127.0.0.1:8000/callback".to_string());
    OAuth {
        redirect_uri: redirect,
        scopes: spotify_scopes(),
        ..Default::default()
    }
}

fn spotify_config() -> Config {
    Config {
        token_cached: true,
        token_refreshing: false,
        cache_path: crate::secrets::spotify_token_path(),
        ..Default::default()
    }
}

/// Internal async restore logic used by both `init_spotify` and the startup
/// wrapper. Installs the cached token into the client (rspotify's
/// `read_token_cache` validates but does NOT do this), refreshes if expired,
/// and stores the client in `SPOTIFY`.
async fn try_restore_spotify_from_cache_inner() -> Option<Arc<AuthCodeSpotify>> {
    let spotify = build_spotify_client()?;

    let token = match spotify.read_token_cache(true).await {
        Ok(Some(t)) => t,
        Ok(None) => return None,
        Err(e) => {
            eprintln!("[Spotify] Failed to read token cache: {e}");
            return None;
        }
    };

    // read_token_cache validates the token but does NOT install it into the
    // client's internal mutex. Without this step every API call panics with
    // "RSpotify not authenticated".
    *spotify.token.lock().await.ok()? = Some(token);

    if spotify
        .get_token()
        .lock()
        .await
        .ok()?
        .as_ref()
        .map_or(false, |t| t.is_expired())
    {
        if let Err(e) = spotify.refresh_token().await {
            eprintln!("[Spotify] Cached token expired and refresh failed: {e}");
            return None;
        }
    }

    // Make sure the refreshed token is persisted.
    let _ = spotify.write_token_cache().await;

    SPOTIFY_AUTH_STATE.store(1, Ordering::SeqCst);
    let arc = Arc::new(spotify);
    let _ = SPOTIFY.set(arc.clone());
    println!("[Spotify] Restored session from cached token.");
    Some(arc)
}

/// Restores a previously cached token into the Spotify client from a
/// synchronous context (used on app startup). Returns `None` if no valid token
/// could be restored.
pub fn try_restore_spotify_from_cache_blocking() -> Option<Arc<AuthCodeSpotify>> {
    use tokio::runtime::Runtime;
    std::thread::spawn(|| {
        let rt = Runtime::new().ok()?;
        rt.block_on(try_restore_spotify_from_cache_inner())
    })
    .join()
    .ok()
    .flatten()
}

pub async fn init_spotify() -> Arc<AuthCodeSpotify> {
    // If we're already authenticated (e.g. startup restore beat us), nothing to do.
    if SPOTIFY_AUTH_STATE.load(Ordering::Relaxed) == 1 {
        if let Some(arc) = SPOTIFY.get() {
            let _ = SPOTIFY_AUTH_NEEDED_SENDER_RECEIVER.0.send(false);
            return arc.clone();
        }
    }

    // Try to restore from the cached token first so the user doesn't have to
    // click "Authenticate" on every launch.
    if let Some(arc) = try_restore_spotify_from_cache_inner().await {
        let _ = SPOTIFY_AUTH_NEEDED_SENDER_RECEIVER.0.send(false);
        return arc;
    }

    let Some(creds) = spotify_credentials() else {
        eprintln!("[Spotify] No client id/secret saved. Enter them on the Spotify tab.");
        SPOTIFY_AUTH_STATE.store(2, Ordering::SeqCst);
        return Arc::new(AuthCodeSpotify::with_config(
            Credentials::new("", ""),
            spotify_oauth(),
            spotify_config(),
        ));
    };
    let oauth = spotify_oauth();
    let config = spotify_config();
    let spotify = AuthCodeSpotify::with_config(creds, oauth, config);

    SPOTIFY_AUTH_STATE.store(0, Ordering::SeqCst);

    let url = spotify.get_authorize_url(false).unwrap();
    println!("Opening Spotify auth URL in browser…");
    let _ = webbrowser::open(&url);

    // Auto-capture the auth code: Spotify redirects the browser to
    // http://127.0.0.1:8000/callback?code=… and a tiny local server grabs it.
    let shutdown = start_callback_server().await;
    let code = if shutdown.is_some() {
        SPOTIFY_AUTH_CODE_SENDER_RECEIVER
            .1
            .recv_timeout(Duration::from_secs(300))
            .unwrap_or_default()
    } else {
        // Fallback: ask the UI to show the manual code-entry modal.
        let _ = SPOTIFY_AUTH_NEEDED_SENDER_RECEIVER.0.send(true);
        SPOTIFY_AUTH_CODE_SENDER_RECEIVER.1.recv().unwrap_or_default()
    };
    if let Some(s) = shutdown {
        let _ = s.send(());
    }

    if code.trim().is_empty() {
        eprintln!("[Spotify] No auth code received — authentication cancelled.");
        SPOTIFY_AUTH_STATE.store(2, Ordering::SeqCst);
        return Arc::new(spotify);
    }
    if let Err(e) = spotify.request_token(code.trim()).await {
        eprintln!("[Spotify] Authentication failed: {e}");
        SPOTIFY_AUTH_STATE.store(2, Ordering::SeqCst);
        return Arc::new(spotify);
    }
    SPOTIFY_AUTH_STATE.store(1, Ordering::SeqCst);

    let arc = Arc::new(spotify);
    let _ = SPOTIFY.set(arc.clone());
    arc
}

/// Builds a Spotify client from the environment config without performing auth.
fn build_spotify_client() -> Option<AuthCodeSpotify> {
    let creds = spotify_credentials()?;
    Some(AuthCodeSpotify::with_config(
        creds,
        spotify_oauth(),
        spotify_config(),
    ))
}

// ── Playback info ────────────────────────────────────────────────────────────

/// Refreshes the Spotify token if it has expired. Returns `false` if no valid
/// token is available after the attempt.
async fn ensure_spotify_token_valid(spotify: &AuthCodeSpotify) -> bool {
    let expired = match spotify.get_token().lock().await {
        Ok(guard) => guard.as_ref().map_or(false, |t| t.is_expired()),
        Err(_) => return false,
    };
    if expired {
        if let Err(e) = spotify.refresh_token().await {
            eprintln!("[Spotify] Token refresh failed: {e}");
            return false;
        }
    }
    true
}

pub async fn get_current_spotify_song() -> Option<NowPlayingInfo> {
    // Avoid calling the API unless we're fully authenticated; otherwise rspotify
    // panics with "RSpotify not authenticated".
    if SPOTIFY_AUTH_STATE.load(Ordering::Relaxed) != 1 {
        return None;
    }
    let spotify = SPOTIFY.get()?;
    if !ensure_spotify_token_valid(spotify).await {
        return None;
    }
    let playback = spotify.current_playback(None, None::<&[_]>).await.ok()??;
    let is_playing = playback.is_playing;

    if let Some(PlayableItem::Track(track)) = playback.item {
        let artist = track
            .artists
            .iter()
            .map(|a| a.name.as_str())
            .collect::<Vec<_>>()
            .join(", ");
        let title = track.name.clone();

        let progress_ms = playback
            .progress
            .map(|d| d.num_milliseconds().max(0) as u64)
            .unwrap_or(0);
        let duration_ms = track.duration.num_milliseconds().max(0) as u64;

        // ASCII progress bar for the OSC info string
        let bar_width = 20usize;
        let ratio = if duration_ms > 0 {
            progress_ms as f64 / duration_ms as f64
        } else {
            0.0
        };
        let filled = (ratio * bar_width as f64).round() as usize;
        let bar = format!("[{}{}]", "■".repeat(filled), "─".repeat(bar_width - filled));
        let fmt_ms = |ms: u64| {
            let s = ms / 1000;
            format!("{:02}:{:02}", s / 60, s % 60)
        };
        let status = if is_playing { "▶ Playing" } else { "⏸ Paused" };
        let info = format!(
            "{} — {}\n{} {}/{}\n{}",
            artist,
            title,
            bar,
            fmt_ms(progress_ms),
            fmt_ms(duration_ms),
            status
        );

        // Pick the smallest image ≥100px for the album art thumbnail
        let album_art_url = track
            .album
            .images
            .iter()
            .filter(|i| i.width.map(|w| w >= 100).unwrap_or(true))
            .min_by_key(|i| i.width.unwrap_or(u32::MAX))
            .or_else(|| track.album.images.first())
            .map(|i| i.url.clone());

        let track_uri = track.id.as_ref().map(|id| id.uri());

        return Some(NowPlayingInfo {
            info,
            song_name: title,
            artist,
            progress_ms,
            duration_ms,
            album_art_url,
            track_uri,
            is_playing,
        });
    }
    None
}

// ── Search ───────────────────────────────────────────────────────────────────

/// Search Spotify tracks. Returns empty vec if not authenticated.
pub async fn search_tracks(query: &str, limit: u32) -> Vec<TrackResult> {
    if SPOTIFY_AUTH_STATE.load(Ordering::Relaxed) != 1 {
        return vec![];
    }
    let spotify = match SPOTIFY.get() {
        Some(s) => s,
        None => return vec![],
    };
    if !ensure_spotify_token_valid(spotify).await {
        return vec![];
    }
    match spotify
        .search(query, SearchType::Track, None, None, Some(limit), None)
        .await
    {
        Ok(SearchResult::Tracks(page)) => page
            .items
            .into_iter()
            .map(|t| {
                let artist = t
                    .artists
                    .iter()
                    .map(|a| a.name.as_str())
                    .collect::<Vec<_>>()
                    .join(", ");
                let uri = t.id.as_ref().map(|id| id.uri()).unwrap_or_default();
                let duration_ms = t.duration.num_milliseconds().max(0) as u64;
                TrackResult { name: t.name, artist, uri, duration_ms }
            })
            .collect(),
        _ => vec![],
    }
}

// ── Playlists ─────────────────────────────────────────────────────────────────

/// Get ALL of the current user's playlists, paginating automatically.
pub async fn get_user_playlists() -> Vec<PlaylistInfo> {
    if SPOTIFY_AUTH_STATE.load(Ordering::Relaxed) != 1 {
        return vec![];
    }
    let spotify = match SPOTIFY.get() {
        Some(s) => s,
        None => return vec![],
    };
    if !ensure_spotify_token_valid(spotify).await {
        return vec![];
    }
    let mut all = Vec::new();
    let mut offset = 0u32;
    loop {
        match spotify.current_user_playlists_manual(Some(50), Some(offset)).await {
            Ok(page) => {
                let fetched = page.items.len() as u32;
                for p in page.items {
                    all.push(PlaylistInfo {
                        name: p.name,
                        id: p.id.id().to_string(),
                        track_count: p.tracks.total,
                    });
                }
                if page.next.is_none() || fetched < 50 {
                    break;
                }
                offset += 50;
            }
            Err(_) => break,
        }
    }
    all
}

/// Get ALL tracks from a playlist, paginating automatically.
pub async fn get_playlist_tracks(playlist_id: &str) -> Vec<TrackResult> {
    if SPOTIFY_AUTH_STATE.load(Ordering::Relaxed) != 1 {
        return vec![];
    }
    let spotify = match SPOTIFY.get() {
        Some(s) => s,
        None => return vec![],
    };
    if !ensure_spotify_token_valid(spotify).await {
        return vec![];
    }
    let mut all = Vec::new();
    let mut offset = 0u32;
    loop {
        let pid_iter = match PlaylistId::from_id(playlist_id) {
            Ok(p) => p,
            Err(_) => break,
        };
        match spotify
            .playlist_items_manual(pid_iter, None, None, Some(50), Some(offset))
            .await
        {
            Ok(page) => {
                let fetched = page.items.len() as u32;
                for item in page.items {
                    if let Some(PlayableItem::Track(t)) = item.track {
                        let artist = t
                            .artists
                            .iter()
                            .map(|a| a.name.as_str())
                            .collect::<Vec<_>>()
                            .join(", ");
                        let uri = t.id.as_ref().map(|id| id.uri()).unwrap_or_default();
                        let duration_ms = t.duration.num_milliseconds().max(0) as u64;
                        all.push(TrackResult { name: t.name, artist, uri, duration_ms });
                    }
                }
                if page.next.is_none() || fetched < 50 {
                    break;
                }
                offset += 50;
            }
            Err(_) => break,
        }
    }
    all
}

// ── Playback control ─────────────────────────────────────────────────────────

pub async fn next_track() {
    if SPOTIFY_AUTH_STATE.load(Ordering::Relaxed) != 1 {
        return;
    }
    if let Some(s) = SPOTIFY.get() {
        if !ensure_spotify_token_valid(s).await {
            return;
        }
        let _ = s.next_track(None).await;
    }
}

pub async fn prev_track() {
    if SPOTIFY_AUTH_STATE.load(Ordering::Relaxed) != 1 {
        return;
    }
    if let Some(s) = SPOTIFY.get() {
        if !ensure_spotify_token_valid(s).await {
            return;
        }
        let _ = s.previous_track(None).await;
    }
}

/// Pass `true` when currently playing (will pause); `false` to resume.
pub async fn toggle_playback(is_currently_playing: bool) {
    if SPOTIFY_AUTH_STATE.load(Ordering::Relaxed) != 1 {
        return;
    }
    if let Some(s) = SPOTIFY.get() {
        if !ensure_spotify_token_valid(s).await {
            return;
        }
        if is_currently_playing {
            let _ = s.pause_playback(None).await;
        } else {
            let _ = s.resume_playback(None, None).await;
        }
    }
}

/// Play a specific track by Spotify URI (e.g. "spotify:track:xxx").
pub async fn play_uri(uri: &str) {
    if SPOTIFY_AUTH_STATE.load(Ordering::Relaxed) != 1 {
        return;
    }
    let spotify = match SPOTIFY.get() {
        Some(s) => s,
        None => return,
    };
    if !ensure_spotify_token_valid(spotify).await {
        return;
    }
    if let Ok(id) = TrackId::from_uri(uri) {
        let _ = spotify
            .start_uris_playback([PlayableId::Track(id)], None, None, None)
            .await;
    }
}

// ── OSC integration ───────────────────────────────────────────────────────────

pub async fn start_spotify_osc_updates(stop_rx: std::sync::mpsc::Receiver<()>) {
    use tokio::time::{sleep, Duration};
    loop {
        if stop_rx.try_recv().is_ok() {
            break;
        }
        if let Some(ref song) = get_current_spotify_song().await {
            osc::send_message_to_chat(&song.info);
        }
        sleep(Duration::from_secs(2)).await;
    }
}

// ── Token cache cleanup ───────────────────────────────────────────────────────

pub fn delete_spotify_token_cache() {
    use std::fs;
    use std::path::PathBuf;
    let _ = fs::remove_file(crate::secrets::spotify_token_path());
    fn del_dir(dir: &PathBuf) {
        if let Ok(entries) = fs::read_dir(dir) {
            for entry in entries.flatten() {
                let path = entry.path();
                if path.is_dir() {
                    del_dir(&path);
                } else if path.file_name().map(|n| n == ".spotify_token_cache.json").unwrap_or(false) {
                    let _ = fs::remove_file(&path);
                }
            }
        }
    }
    if let Ok(exe_dir) = std::env::current_exe()
        .and_then(|p| p.parent().map(|p| p.to_path_buf())
            .ok_or_else(|| std::io::Error::new(std::io::ErrorKind::Other, "")))
    {
        del_dir(&exe_dir);
    }
    if let Ok(cwd) = std::env::current_dir() {
        let f = cwd.join(".spotify_token_cache.json");
        if f.exists() {
            let _ = fs::remove_file(&f);
        }
    }
}

// ── Auth code channel ─────────────────────────────────────────────────────────

lazy_static! {
    pub static ref SPOTIFY_AUTH_CODE_SENDER_RECEIVER: (Sender<String>, Receiver<String>) =
        unbounded();
    /// `true` = auth is needed (show the modal), `false` = already authenticated.
    pub static ref SPOTIFY_AUTH_NEEDED_SENDER_RECEIVER: (Sender<bool>, Receiver<bool>) =
        unbounded();
    /// 0 = pending, 1 = success, 2 = failed/cancelled.
    pub static ref SPOTIFY_AUTH_STATE: AtomicU8 = AtomicU8::new(0);
}

// ── Auth code auto-capture ────────────────────────────────────────────────────

/// Starts a tiny local HTTP server on 127.0.0.1:8000 that catches Spotify's
/// OAuth redirect and forwards the `code` query param to the auth channel.
/// Returns a shutdown handle, or `None` if the port could not be bound
/// (in which case the caller falls back to manual code entry).
async fn start_callback_server() -> Option<tokio::sync::oneshot::Sender<()>> {
    use axum::{extract::Query, routing::get, Router};
    use std::collections::HashMap;

    let listener = match tokio::net::TcpListener::bind("127.0.0.1:8000").await {
        Ok(l) => l,
        Err(e) => {
            eprintln!("[Spotify] Auto-capture server unavailable on 127.0.0.1:8000: {e}");
            eprintln!("[Spotify] Falling back to manual code entry.");
            return None;
        }
    };

    let (shutdown_tx, shutdown_rx) = tokio::sync::oneshot::channel::<()>();
    let tx = SPOTIFY_AUTH_CODE_SENDER_RECEIVER.0.clone();

    let app = Router::new().route(
        "/callback",
        get(move |Query(params): Query<HashMap<String, String>>| {
            let tx = tx.clone();
            async move {
                if let Some(code) = params.get("code") {
                    let _ = tx.send(code.clone());
                }
                "Spotify authorization complete! You can close this tab and return to Chocola."
            }
        }),
    );

    tokio::spawn(async move {
        let _ = axum::serve(listener, app)
            .with_graceful_shutdown(async {
                let _ = shutdown_rx.await;
            })
            .await;
    });

    Some(shutdown_tx)
}
