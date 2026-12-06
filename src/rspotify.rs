use rspotify::{
    prelude::*,
    AuthCodeSpotify, Credentials, OAuth, scopes, Config, Token,
    model::{
        FullTrack, Image, Offset, PlayContextId, PlayableItem, PlayableId, TrackId, PlaylistId, AlbumId,
        SearchType, SearchResult,
    },
};
use once_cell::sync::OnceCell;
use std::sync::Arc;
use std::sync::atomic::{AtomicU8, Ordering};
use std::time::Duration;
use webbrowser;
use crossbeam_channel::{unbounded, Sender, Receiver};
use lazy_static::lazy_static;

// ── Public data types ────────────────────────────────────────────────────────

#[derive(Clone)]
pub struct NowPlayingInfo {
    pub song_name: String,
    pub artist: String,
    pub progress_ms: u64,
    pub duration_ms: u64,
    pub album: String,
    pub album_art_url: Option<String>,
    pub track_uri: Option<String>,
    pub is_playing: bool,
}

#[derive(Clone)]
pub struct TrackResult {
    pub name: String,
    pub artist: String,
    pub album: String,
    pub uri: String,
    /// "spotify:album:…", so playing from search continues through the album.
    pub album_uri: Option<String>,
    /// Small (~64 px) cover for lists.
    pub image_url: Option<String>,
    pub duration_ms: u64,
}

#[derive(Clone)]
pub struct PlaylistInfo {
    pub name: String,
    pub id: String,
    pub track_count: u32,
    pub owner: String,
    pub image_url: Option<String>,
}

/// Smallest image at least `min` px wide (Spotify lists 640/300/64).
fn pick_image(images: &[Image], min: u32) -> Option<String> {
    images
        .iter()
        .filter(|i| i.width.map_or(true, |w| w >= min))
        .min_by_key(|i| i.width.unwrap_or(u32::MAX))
        .or_else(|| images.first())
        .map(|i| i.url.clone())
}

fn artists(t: &FullTrack) -> String {
    t.artists.iter().map(|a| a.name.as_str()).collect::<Vec<_>>().join(", ")
}

fn track_result(t: FullTrack) -> TrackResult {
    TrackResult {
        artist: artists(&t),
        album: t.album.name.clone(),
        uri: t.id.as_ref().map(|id| id.uri()).unwrap_or_default(),
        album_uri: t.album.id.as_ref().map(|id| id.uri()),
        image_url: pick_image(&t.album.images, 60),
        duration_ms: t.duration.num_milliseconds().max(0) as u64,
        name: t.name,
    }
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
    // rspotify's own cache writes the token as plaintext JSON; we persist it
    // in the DPAPI store instead (see `load_saved_token` / `save_token`).
    Config {
        token_cached: false,
        token_refreshing: false,
        ..Default::default()
    }
}

/// The saved token, if it still covers every scope we request.
fn load_saved_token(oauth: &OAuth) -> Option<Token> {
    let json = crate::secrets::get(crate::secrets::SPOTIFY_TOKEN)?;
    let token: Token = serde_json::from_str(&json).ok()?;
    oauth.scopes.is_subset(&token.scopes).then_some(token)
}

/// Persist the client's current token into the encrypted store.
async fn save_token(spotify: &AuthCodeSpotify) {
    let json = match spotify.get_token().lock().await {
        Ok(guard) => guard.as_ref().and_then(|t| serde_json::to_string(t).ok()),
        Err(_) => None,
    };
    if let Some(json) = json {
        crate::secrets::set(crate::secrets::SPOTIFY_TOKEN, &json);
    }
}

/// Internal async restore logic used by both `init_spotify` and the startup
/// wrapper. Installs the saved token into the client, refreshes if expired,
/// and stores the client in `SPOTIFY`.
async fn try_restore_spotify_from_cache_inner() -> Option<Arc<AuthCodeSpotify>> {
    let spotify = build_spotify_client()?;
    let token = load_saved_token(spotify.get_oauth())?;

    // Install the token into the client's internal mutex. Without this step
    // every API call panics with "RSpotify not authenticated".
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
    save_token(&spotify).await;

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
    // http://127.0.0.1:8000/callback?code=…&state=… and a tiny local server
    // grabs it. Drop codes left over from an earlier, abandoned attempt.
    while SPOTIFY_AUTH_CODE_SENDER_RECEIVER.1.try_recv().is_ok() {}
    let shutdown = start_callback_server(spotify.get_oauth().state.clone()).await;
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
    save_token(&spotify).await;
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
        save_token(spotify).await;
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
        let progress_ms = playback.progress.map(|d| d.num_milliseconds().max(0) as u64).unwrap_or(0);
        return Some(NowPlayingInfo {
            song_name: track.name.clone(),
            artist: artists(&track),
            progress_ms,
            duration_ms: track.duration.num_milliseconds().max(0) as u64,
            album: track.album.name.clone(),
            album_art_url: pick_image(&track.album.images, 300),
            track_uri: track.id.as_ref().map(|id| id.uri()),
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
        Ok(SearchResult::Tracks(page)) => page.items.into_iter().map(track_result)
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
                        id: p.id.id().to_string(),
                        track_count: p.tracks.total,
                        owner: p.owner.display_name.clone().unwrap_or_default(),
                        image_url: pick_image(&p.images, 160),
                        name: p.name,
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
                        all.push(track_result(t));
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

/// Play `track_uri`. With a context ("spotify:playlist:…" / "spotify:album:…")
/// playback continues through it afterwards, like clicking a row in Spotify.
pub async fn play(track_uri: &str, context_uri: Option<&str>) {
    if SPOTIFY_AUTH_STATE.load(Ordering::Relaxed) != 1 {
        return;
    }
    let Some(spotify) = SPOTIFY.get() else { return };
    if !ensure_spotify_token_valid(spotify).await {
        return;
    }
    let context = context_uri.and_then(|c| {
        if let Some(id) = c.strip_prefix("spotify:playlist:") {
            PlaylistId::from_id(id).ok().map(PlayContextId::Playlist)
        } else if let Some(id) = c.strip_prefix("spotify:album:") {
            AlbumId::from_id(id).ok().map(PlayContextId::Album)
        } else {
            None
        }
    });
    let result = match context {
        Some(ctx) => {
            spotify
                .start_context_playback(ctx, None, Some(Offset::Uri(track_uri.to_string())), None)
                .await
        }
        None => match TrackId::from_uri(track_uri) {
            Ok(id) => spotify.start_uris_playback([PlayableId::Track(id)], None, None, None).await,
            Err(_) => return,
        },
    };
    if let Err(e) = result {
        eprintln!("[spotify] play failed: {e}");
    }
}

pub async fn seek(position_ms: u64) {
    if SPOTIFY_AUTH_STATE.load(Ordering::Relaxed) != 1 {
        return;
    }
    if let Some(s) = SPOTIFY.get() {
        if ensure_spotify_token_valid(s).await {
            let _ = s.seek_track(chrono::Duration::milliseconds(position_ms as i64), None).await;
        }
    }
}

// ── Token cache cleanup ───────────────────────────────────────────────────────

pub fn delete_spotify_token_cache() {
    crate::secrets::remove(crate::secrets::SPOTIFY_TOKEN);
    for path in crate::secrets::legacy_spotify_token_paths() {
        let _ = std::fs::remove_file(path);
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
/// OAuth redirect and forwards the `code` query param to the auth channel —
/// only when `state` matches the value we put in the authorize URL, so a web
/// page or local process can't inject a code for someone else's account.
/// Returns a shutdown handle, or `None` if the port could not be bound
/// (in which case the caller falls back to manual code entry).
async fn start_callback_server(expected_state: String) -> Option<tokio::sync::oneshot::Sender<()>> {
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
            let expected_state = expected_state.clone();
            async move {
                if params.get("state") != Some(&expected_state) {
                    return "Sign-in request didn't match this Chocola session. Start Spotify sign-in again from Chocola.";
                }
                match params.get("code") {
                    Some(code) => {
                        let _ = tx.send(code.clone());
                        "Spotify authorization complete! You can close this tab and return to Chocola."
                    }
                    None => "Spotify sign-in was cancelled or failed. You can close this tab.",
                }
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
