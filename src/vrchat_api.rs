//! VRChat web API wrapper.

use std::sync::{Arc, mpsc::{Receiver, Sender, TryRecvError}};
use std::time::{Duration, Instant};

use reqwest::cookie::{CookieStore, Jar};
use serde::{Deserialize, Serialize};

const BASE: &str = "https://api.vrchat.cloud/api/1";

/// Persist the VRChat `auth` cookie so the next launch can restore the session
/// without asking for credentials again.
fn save_auth_cookie(jar: &Arc<Jar>) {
    let Ok(url) = reqwest::Url::parse(BASE) else { return };
    let mut auth = String::new();
    // reqwest 0.12: cookies() yields Option<HeaderValue> — a single header
    // containing all cookies like "auth=abc123; twoFactorAuth=..."
    if let Some(header) = jar.cookies(&url) {
        let s = header.to_str().unwrap_or("");
        for pair in s.split(';') {
            let pair = pair.trim();
            if let Some(rest) = pair.strip_prefix("auth=") {
                auth = rest.to_string();
            }
        }
    }
    if auth.is_empty() {
        return;
    }
    match crate::secrets::set(crate::secrets::VRCHAT_AUTH, &auth) {
        // set() logs on persist failure
        _ => println!("[VRChat] Auth cookie saved — you'll stay logged in."),
    }
}

/// Load a previously saved `auth` cookie into the jar. Returns true if one was
/// found (it may still be expired — the caller validates it against the API).
fn load_auth_cookie(jar: &Arc<Jar>) -> bool {
    let Some(auth) = crate::secrets::get(crate::secrets::VRCHAT_AUTH) else {
        return false;
    };
    let auth = auth.trim();
    if auth.is_empty() {
        return false;
    }
    let Ok(url) = reqwest::Url::parse(BASE) else { return false };
    jar.add_cookie_str(&format!("auth={}", auth), &url);
    true
}

// ── Public data types ─────────────────────────────────────────────────────────

#[derive(Debug, Clone, Deserialize, Default)]
#[allow(dead_code)]
pub struct VRChatFriend {
    #[serde(default)]
    pub id: String,
    #[serde(rename = "displayName", default)]
    pub display_name: String,
    #[serde(default)]
    pub status: String,
    #[serde(rename = "statusDescription", default)]
    pub status_description: String,
    #[serde(default)]
    pub location: String,
    #[serde(rename = "currentAvatarThumbnailImageUrl", default)]
    pub avatar_thumbnail_url: String,
    #[serde(rename = "profilePicOverride", default)]
    pub profile_pic_override: String,
    #[serde(default)]
    pub tags: Vec<String>,
    #[serde(default)]
    pub bio: String,
    #[serde(rename = "lastPlatform", default)]
    pub last_platform: String,
}

#[allow(dead_code)]
impl VRChatFriend {
    pub fn location_display(&self) -> String { parse_location(&self.location) }
    pub fn instance_type(&self) -> &'static str { instance_type_from_location(&self.location) }

    pub fn trust_rank(&self) -> &'static str { trust_rank_from_tags(&self.tags) }

    pub fn status_priority(&self) -> u8 {
        match self.status.as_str() {
            "join me" => 0,
            "active"  => 1,
            "ask me"  => 2,
            "busy"    => 3,
            _         => 4,
        }
    }

    pub fn can_join(&self) -> bool {
        !self.location.is_empty()
            && self.location != "private"
            && self.location != "offline"
            && self.location != "traveling"
            && self.location.starts_with("wrld_")
    }

    pub fn join_url(&self) -> String {
        format!("vrchat://launch?ref=vrchat.com&id={}", self.location)
    }

    pub fn platform_display(&self) -> &'static str { platform_from_str(&self.last_platform) }

    pub fn cache_key(&self) -> String {
        if self.id.is_empty() { self.display_name.clone() } else { self.id.clone() }
    }

    /// Best image URL for the friend card (profilePicOverride > avatar thumbnail)
    pub fn best_image_url(&self) -> &str {
        if !self.profile_pic_override.is_empty() {
            &self.profile_pic_override
        } else {
            &self.avatar_thumbnail_url
        }
    }

    /// First unicode char of display name (safe, no panic on multibyte)
    pub fn initial(&self) -> String {
        self.display_name.chars().next().map(|c| c.to_string()).unwrap_or_else(|| "?".to_string())
    }
}

// ── Group reference (returned in representedGroup) ────────────────────────────

#[derive(Debug, Clone, Deserialize, Default)]
#[allow(dead_code)]
pub struct VRChatGroupRef {
    #[serde(default)]
    pub id: String,
    #[serde(default)]
    pub name: String,
    #[serde(rename = "shortCode", default)]
    pub short_code: String,
    #[serde(default)]
    pub discriminator: String,
    #[serde(rename = "memberCount", default)]
    pub member_count: u32,
    #[serde(rename = "iconUrl", default)]
    pub icon_url: String,
    #[serde(default)]
    pub privacy: String,
}

// ── Full user detail (fetched on demand) ──────────────────────────────────────

#[derive(Debug, Clone, Deserialize, Default)]
#[allow(dead_code)]
pub struct VRChatUserDetail {
    #[serde(default)]
    pub id: String,
    #[serde(rename = "displayName", default)]
    pub display_name: String,
    #[serde(default)]
    pub username: String,
    #[serde(default)]
    pub bio: String,
    #[serde(default)]
    pub status: String,
    #[serde(rename = "statusDescription", default)]
    pub status_description: String,
    #[serde(default)]
    pub location: String,
    #[serde(default)]
    pub state: String,
    #[serde(default)]
    pub tags: Vec<String>,
    #[serde(rename = "currentAvatarThumbnailImageUrl", default)]
    pub avatar_thumbnail_url: String,
    #[serde(rename = "currentAvatarImageUrl", default)]
    pub avatar_image_url: String,
    #[serde(rename = "profilePicOverride", default)]
    pub profile_pic_override: String,
    #[serde(rename = "currentAvatarId", default)]
    pub current_avatar_id: String,
    #[serde(rename = "allowAvatarCopying", default)]
    pub allow_avatar_copying: bool,
    #[serde(rename = "lastActivity", default)]
    pub last_activity: String,
    #[serde(rename = "date_joined", default)]
    pub date_joined: String,
    #[serde(rename = "lastLogin", default)]
    pub last_login: String,
    #[serde(rename = "lastPlatform", default)]
    pub last_platform: String,
    #[serde(rename = "homeLocation", default)]
    pub home_location: String,
    #[serde(default)]
    pub note: String,
    #[serde(default)]
    pub badges: Vec<VRChatBadge>,
    /// Group the user is currently representing (shown under their name in-game)
    #[serde(rename = "representedGroup")]
    pub represented_group: Option<VRChatGroupRef>,
}

#[derive(Debug, Clone, Deserialize, Default)]
#[allow(dead_code)]
pub struct VRChatBadge {
    #[serde(rename = "badgeId", default)]
    pub badge_id: String,
    #[serde(rename = "badgeName", default)]
    pub badge_name: String,
    #[serde(rename = "badgeDescription", default)]
    pub badge_description: String,
    #[serde(rename = "badgeImageUrl", default)]
    pub badge_image_url: String,
    #[serde(default)]
    pub showcased: bool,
}

#[allow(dead_code)]
impl VRChatUserDetail {
    pub fn trust_rank(&self) -> &'static str { trust_rank_from_tags(&self.tags) }
    pub fn location_display(&self) -> String { parse_location(&self.location) }
    pub fn instance_type(&self) -> &'static str { instance_type_from_location(&self.location) }

    pub fn can_join(&self) -> bool {
        !self.location.is_empty()
            && self.location != "private"
            && self.location != "offline"
            && self.location != "traveling"
            && self.location.starts_with("wrld_")
    }

    pub fn join_url(&self) -> String {
        format!("vrchat://launch?ref=vrchat.com&id={}", self.location)
    }

    pub fn platform_display(&self) -> &'static str { platform_from_str(&self.last_platform) }

    pub fn is_online(&self) -> bool {
        matches!(self.state.as_str(), "online" | "active")
    }

    /// Best profile image URL (override → thumbnail fallback)
    pub fn profile_image_url(&self) -> &str {
        if !self.profile_pic_override.is_empty() {
            &self.profile_pic_override
        } else {
            &self.avatar_thumbnail_url
        }
    }

    pub fn initial(&self) -> String {
        self.display_name.chars().next().map(|c| c.to_string()).unwrap_or_else(|| "?".to_string())
    }

    /// Parsed "YYYY-MM-DD" from date_joined
    pub fn date_joined_display(&self) -> &str {
        if self.date_joined.is_empty() { "—" } else { &self.date_joined }
    }

    /// Compact last-activity: strip the T and trailing milliseconds
    pub fn last_activity_display(&self) -> String {
        if self.last_activity.is_empty() {
            return "—".to_string();
        }
        // "2024-01-15T12:34:56.000Z" → "2024-01-15  12:34"
        let s = self.last_activity.replace('T', "  ");
        s.splitn(2, '.').next().unwrap_or(&s).to_string()
    }

    /// Badge emoji display from tag list (in-game system badges)
    pub fn system_badge_labels(&self) -> Vec<(&'static str, &'static str)> {
        let mut v = Vec::new();
        let t = &self.tags;
        if t.iter().any(|s| s == "system_supporter")        { v.push(("VRC+",           "🟣")); }
        if t.iter().any(|s| s == "system_early_adopter")    { v.push(("Early Adopter",  "⭐")); }
        if t.iter().any(|s| s == "system_probable_troll")   { v.push(("Troll",          "⚠")); }
        if t.iter().any(|s| s == "admin_moderator")         { v.push(("Moderator",      "🛡")); }
        // age verify
        if t.iter().any(|s| s == "system_age_verified")     { v.push(("18+",            "🔞")); }
        // platform
        if t.iter().any(|s| s == "show_social_rank")        { v.push(("Social",         "👥")); }
        v
    }
}

// ── Commands / Events ─────────────────────────────────────────────────────────

pub enum VRChatCommand {
    Login { username: String, password: String },
    Verify2FA { code: String, method: String },
    RefreshFriends,
    Logout,
    FetchUserDetail { user_id: String },
    CloneAvatar { avatar_id: String },
    SelectAvatar { avatar_id: String },
    UpdateNote { user_id: String, note: String },
    /// Fetch one or more images through the authenticated client.
    /// Each entry: (url, cache_key). Results arrive as ImageFetched events.
    FetchImages(Vec<(String, String)>),
}

pub enum VRChatEvent {
    LoginSuccess { display_name: String },
    Needs2FA { method: String },
    AuthError(String),
    TwoFASuccess,
    TwoFAError(String),
    FriendsUpdate(Vec<VRChatFriend>),
    UserDetail(Box<VRChatUserDetail>),
    AvatarCloneResult(Result<String, String>),
    AvatarSelectResult(Result<(), String>),
    NoteUpdated,
    ImageFetched { key: String, data: Result<(Vec<u8>, u32, u32), String> },
    /// Current player presence fetched via API (VRCX-style) — the single source of truth.
    #[allow(dead_code)]
    LocationUpdate {
        /// Human-readable world name, e.g. "The Black Cat"
        world_name: String,
        /// World ID, e.g. "wrld_xxx"
        world_id: String,
        /// Raw instance number, e.g. "12345"
        instance_id: String,
        /// "Public" | "Friends+" | "Friends" | "Invite+" | "Invite" | "Group" | ""
        instance_type: String,
        /// Group name if this is a Group instance, e.g. "VRC Fan Club"
        group_name: Option<String>,
        /// Full raw location string, e.g. "wrld_xxx:12345~group(grp_yyy)~region(us)"
        /// Also carries "offline" | "private" | "traveling" when not in a world.
        full_location: String,
        /// "active" (in game) | "online" (website) | "offline"
        user_state: String,
        /// VRChat status: "active" | "join me" | "ask me" | "busy" | "offline"
        status: String,
        /// Free-text status description
        status_description: String,
        /// ISO timestamp of last activity
        last_activity: String,
        /// Last platform, e.g. "standalonewindows"
        last_platform: String,
    },
}

// ── Worker ────────────────────────────────────────────────────────────────────

pub fn spawn_worker(cmd_rx: Receiver<VRChatCommand>, event_tx: Sender<VRChatEvent>) {
    std::thread::spawn(move || {
        let rt = tokio::runtime::Runtime::new().expect("tokio runtime");

        let jar = Arc::new(Jar::default());
        let client = reqwest::Client::builder()
            .cookie_provider(Arc::clone(&jar))
            .user_agent("Chocola/1.0 vrchat-osc-toolkit")
            .build()
            .expect("build http client");

        // VRCX-style persistent login: restore the saved auth cookie and
        // validate it against the API. If it's still valid we're logged in
        // without the user typing anything.
        let mut logged_in = false;
        // Our own VRChat user id — fetched once, then used to poll /users/{id}
        // (the canonical presence source; /auth/user self-view is stale).
        let mut user_id = String::new();
        let mut last_poll = Instant::now();
        // Presence polls on a fast interval (VRCX-style) so Discord RPC stays fresh
        let mut last_location_poll = Instant::now()
            .checked_sub(Duration::from_secs(61))
            .unwrap_or_else(Instant::now);
        const POLL: Duration = Duration::from_secs(30);
        const LOCATION_POLL: Duration = Duration::from_secs(10);

        rt.block_on(async {
            // If a saved auth cookie exists, validate it against the API.
            // Valid → we're logged in without the user typing anything.
            if load_auth_cookie(&jar) {
                let resp = client
                    .get(&format!("{}/auth/user", BASE))
                    .send()
                    .await
                    .map_err(|e| format!("Network error: {}", e));
                match resp {
                    Ok(r) if r.status().is_success() => {
                        logged_in = true;
                        let restored_name = r
                            .json::<serde_json::Value>()
                            .await
                            .ok()
                            .and_then(|user| {
                                user.get("displayName")
                                    .and_then(|v| v.as_str())
                                    .map(|s| s.to_string())
                            })
                            .unwrap_or_default();
                        println!("[VRChat] Restored session from saved auth cookie.");
                        if !restored_name.is_empty() {
                            let _ = event_tx.send(VRChatEvent::LoginSuccess { display_name: restored_name });
                        }
                        send_friends(&client, &event_tx).await;
                        send_location(&client, &event_tx, &mut user_id).await;
                    }
                    _ => {
                        println!("[VRChat] Saved auth cookie expired — login required.");
                        crate::secrets::remove(crate::secrets::VRCHAT_AUTH);
                    }
                }
            }
            loop {
                match cmd_rx.try_recv() {
                    Ok(cmd) => match cmd {
                        VRChatCommand::Login { username, password } => {
                            match api_login(&client, &username, &password).await {
                                Ok(LoginResult::Success { name }) => {
                                    logged_in = true;
                                    save_auth_cookie(&jar);
                                    let _ = event_tx.send(VRChatEvent::LoginSuccess { display_name: name });
                                    send_friends(&client, &event_tx).await;
                                    send_location(&client, &event_tx, &mut user_id).await;
                                    last_poll = Instant::now();
                                    last_location_poll = Instant::now();
                                }
                                Ok(LoginResult::Needs2FA { method }) => {
                                    let _ = event_tx.send(VRChatEvent::Needs2FA { method });
                                }
                                Err(e) => { let _ = event_tx.send(VRChatEvent::AuthError(e)); }
                            }
                        }
                        VRChatCommand::Verify2FA { code, method } => {
                            match api_verify_2fa(&client, &code, &method).await {
                                Ok(()) => {
                                    logged_in = true;
                                    save_auth_cookie(&jar);
                                    let _ = event_tx.send(VRChatEvent::TwoFASuccess);
                                    send_friends(&client, &event_tx).await;
                                    send_location(&client, &event_tx, &mut user_id).await;
                                    last_poll = Instant::now();
                                    last_location_poll = Instant::now();
                                }
                                Err(e) => { let _ = event_tx.send(VRChatEvent::TwoFAError(e)); }
                            }
                        }
                        VRChatCommand::RefreshFriends => {
                            if logged_in {
                                send_friends(&client, &event_tx).await;
                                last_poll = Instant::now();
                            }
                        }
                        VRChatCommand::Logout => {
                            logged_in = false;
                            let _ = client.post(&format!("{}/logout", BASE)).send().await;
                            crate::secrets::remove(crate::secrets::VRCHAT_AUTH);
                            println!("[VRChat] Logged out — auth cookie removed.");
                        }
                        VRChatCommand::FetchUserDetail { user_id } => {
                            match api_get_user_detail(&client, &user_id).await {
                                Ok(detail) => {
                                    let _ = event_tx.send(VRChatEvent::UserDetail(Box::new(detail)));
                                }
                                Err(e) => {
                                    // Send back an error-state detail so UI can show it
                                    let mut d = VRChatUserDetail::default();
                                    d.display_name = format!("Error: {}", e);
                                    let _ = event_tx.send(VRChatEvent::UserDetail(Box::new(d)));
                                }
                            }
                        }
                        VRChatCommand::CloneAvatar { avatar_id } => {
                            let result = api_clone_avatar(&client, &avatar_id).await;
                            let _ = event_tx.send(VRChatEvent::AvatarCloneResult(result));
                        }
                        VRChatCommand::SelectAvatar { avatar_id } => {
                            let result = api_select_avatar(&client, &avatar_id).await;
                            let _ = event_tx.send(VRChatEvent::AvatarSelectResult(result));
                        }
                        VRChatCommand::UpdateNote { user_id, note } => {
                            let _ = api_update_note(&client, &user_id, &note).await;
                            let _ = event_tx.send(VRChatEvent::NoteUpdated);
                        }
                        VRChatCommand::FetchImages(batch) => {
                            // Download + decode + resize OFF the UI thread so a
                            // login-time flood of profile images can't freeze the app.
                            // Concurrency capped at 8 to be polite to the CDN.
                            let sem = Arc::new(tokio::sync::Semaphore::new(8));
                            for (url, key) in batch {
                                let c = client.clone();
                                let tx = event_tx.clone();
                                let sem = Arc::clone(&sem);
                                tokio::spawn(async move {
                                    let _permit = sem.acquire_owned().await;
                                    let data = c.get(&url).send().await
                                        .map_err(|e| e.to_string())
                                        .and_then(|r| {
                                            if r.status().is_success() { Ok(r) }
                                            else { Err(format!("HTTP {}", r.status())) }
                                        });
                                    let data = match data {
                                        Ok(r) => r.bytes().await
                                            .map(|b| b.to_vec())
                                            .map_err(|e| e.to_string()),
                                        Err(e) => Err(e),
                                    };
                                    // Decode + resize here (worker thread), send
                                    // ready-to-upload RGBA pixels to the UI.
                                    let data = data.and_then(|bytes| {
                                        let img = image::load_from_memory(&bytes)
                                            .map_err(|e| e.to_string())?;
                                        let (tw, th) = if key.starts_with("profile_") || key.starts_with("avatar_img_") {
                                            (128u32, 128u32)
                                        } else if key.starts_with("badge_") {
                                            (32u32, 32u32)
                                        } else {
                                            (64u32, 64u32)
                                        };
                                        let resized = img
                                            .resize(tw, th, image::imageops::FilterType::Lanczos3)
                                            .to_rgba8();
                                        Ok((resized.as_raw().clone(), resized.width(), resized.height()))
                                    });
                                    let _ = tx.send(VRChatEvent::ImageFetched { key, data });
                                });
                            }
                        }
                    },
                    Err(TryRecvError::Disconnected) => break,
                    Err(TryRecvError::Empty) => {}
                }

                if logged_in && last_poll.elapsed() >= POLL {
                    send_friends(&client, &event_tx).await;
                    last_poll = Instant::now();
                }
                if logged_in && last_location_poll.elapsed() >= LOCATION_POLL {
                    send_location(&client, &event_tx, &mut user_id).await;
                    last_location_poll = Instant::now();
                }

                tokio::time::sleep(Duration::from_millis(250)).await;
            }
        });
    });
}

// ── API helpers ───────────────────────────────────────────────────────────────

enum LoginResult {
    Success { name: String },
    Needs2FA { method: String },
}

#[derive(Deserialize)]
struct AuthUserResp {
    #[serde(rename = "requiresTwoFactorAuth")]
    requires_two_factor_auth: Option<Vec<String>>,
    id: Option<String>,
    #[serde(rename = "displayName")]
    display_name: Option<String>,
}

async fn api_login(client: &reqwest::Client, username: &str, password: &str) -> Result<LoginResult, String> {
    let resp = client
        .get(&format!("{}/auth/user", BASE))
        .basic_auth(username, Some(password))
        .send()
        .await
        .map_err(|e| format!("Network error: {}", e))?;

    let status = resp.status();
    if status == 401 { return Err("Invalid username or password.".to_string()); }
    if !status.is_success() { return Err(format!("Auth failed: HTTP {}", status)); }

    let body: AuthUserResp = resp.json().await.map_err(|e| format!("Parse error: {}", e))?;

    if let Some(methods) = &body.requires_two_factor_auth {
        if !methods.is_empty() {
            return Ok(LoginResult::Needs2FA { method: methods[0].clone() });
        }
    }
    if body.id.is_some() {
        return Ok(LoginResult::Success { name: body.display_name.unwrap_or_default() });
    }
    Err("Login response missing user ID.".to_string())
}

#[derive(Serialize)]
struct TwoFABody { code: String }

async fn api_verify_2fa(client: &reqwest::Client, code: &str, method: &str) -> Result<(), String> {
    let ordered: &[&str] = match method {
        "emailOtp" => &["emailotp", "otp", "totp"],
        "otp"      => &["otp", "totp", "emailotp"],
        _          => &["totp", "otp", "emailotp"],
    };
    let code_str = code.trim().to_string();
    let mut last_err = String::new();

    for &path in ordered {
        let url  = format!("{}/auth/twofactorauth/{}/verify", BASE, path);
        let body = TwoFABody { code: code_str.clone() };
        let resp = match client.post(&url).json(&body).send().await {
            Ok(r)  => r,
            Err(e) => return Err(format!("Network error: {}", e)),
        };
        let status = resp.status();
        if status.is_success() { return Ok(()); }
        if status.as_u16() == 404 {
            last_err = format!("404 on /auth/twofactorauth/{}/verify", path);
            continue;
        }
        let body_txt = resp.text().await.unwrap_or_default();
        return Err(format!("2FA rejected via /auth/twofactorauth/{}/verify — HTTP {}\n{}", path, status, body_txt));
    }
    Err(format!("All 2FA endpoints returned 404. Last: {}\nMethod: \"{}\"", last_err, method))
}

async fn api_get_friends(client: &reqwest::Client) -> Result<Vec<VRChatFriend>, String> {
    let mut all = Vec::new();
    let mut offset: usize = 0;
    loop {
        let resp = client
            .get(&format!("{}/auth/user/friends", BASE))
            .query(&[("n", "100"), ("offline", "false"), ("offset", &offset.to_string())])
            .send()
            .await
            .map_err(|e| format!("Network error: {}", e))?;

        if !resp.status().is_success() {
            return Err(format!("Friends: HTTP {}", resp.status()));
        }
        let batch: Vec<VRChatFriend> = resp.json().await
            .map_err(|e| format!("Parse error: {}", e))?;
        let count = batch.len();
        all.extend(batch);
        if count < 100 { break; }
        offset += 100;
    }
    Ok(all)
}

async fn api_get_user_detail(client: &reqwest::Client, user_id: &str) -> Result<VRChatUserDetail, String> {
    let resp = client
        .get(&format!("{}/users/{}", BASE, user_id))
        .send()
        .await
        .map_err(|e| format!("Network error: {}", e))?;

    if !resp.status().is_success() {
        return Err(format!("User detail: HTTP {}", resp.status()));
    }
    resp.json::<VRChatUserDetail>().await
        .map_err(|e| format!("Parse error: {}", e))
}

#[derive(Deserialize)]
struct AvatarCloneResp {
    id: Option<String>,
}

async fn api_clone_avatar(client: &reqwest::Client, avatar_id: &str) -> Result<String, String> {
    let resp = client
        .post(&format!("{}/avatars/{}/duplicate", BASE, avatar_id))
        .send()
        .await
        .map_err(|e| format!("Network error: {}", e))?;

    let status = resp.status();
    if status.is_success() {
        let body: AvatarCloneResp = resp.json().await.unwrap_or(AvatarCloneResp { id: None });
        Ok(body.id.unwrap_or_else(|| "cloned".to_string()))
    } else {
        let txt = resp.text().await.unwrap_or_default();
        Err(format!("Clone failed HTTP {} — {}", status, txt))
    }
}

async fn api_select_avatar(client: &reqwest::Client, avatar_id: &str) -> Result<(), String> {
    let resp = client
        .put(&format!("{}/avatars/{}/select", BASE, avatar_id))
        .send()
        .await
        .map_err(|e| format!("Network error: {}", e))?;

    if resp.status().is_success() { Ok(()) }
    else {
        let status = resp.status();
        let txt = resp.text().await.unwrap_or_default();
        Err(format!("Select failed HTTP {} — {}", status, txt))
    }
}

#[derive(Serialize)]
#[allow(dead_code)]
struct NoteBody { note: String }

async fn api_update_note(client: &reqwest::Client, user_id: &str, note: &str) -> Result<(), String> {
    let resp = client
        .post(&format!("{}/userNotes", BASE))
        .json(&serde_json::json!({ "targetUserId": user_id, "note": note }))
        .send()
        .await
        .map_err(|e| format!("Network error: {}", e))?;

    if resp.status().is_success() { Ok(()) }
    else { Err(format!("Note update HTTP {}", resp.status())) }
}

/// Poll current user presence via API (VRCX-style), resolve world name and group
/// name, and emit a full LocationUpdate. This is the single source of truth for
/// Discord RPC — no log parsing.
///
/// IMPORTANT: we poll `/users/{id}`, NOT `/auth/user`. The `/auth/user` self-view
/// updates its own `location`/`state` lazily and frequently reports stale data
/// (e.g. "offline" while in a world). `/users/{id}` is the canonical presence
/// source — the same one friends see.
async fn send_location(client: &reqwest::Client, event_tx: &Sender<VRChatEvent>, user_id: &mut String) {
    // Fetch our own user id once from /auth/user (the id field is reliable).
    if user_id.is_empty() {
        if let Ok(r) = client.get(&format!("{}/auth/user", BASE)).send().await {
            if r.status().is_success() {
                if let Ok(v) = r.json::<serde_json::Value>().await {
                    if let Some(id) = v.get("id").and_then(|x| x.as_str()) {
                        *user_id = id.to_string();
                    }
                }
            }
        }
    }
    if user_id.is_empty() {
        return;
    }

    let resp = match client
        .get(&format!("{}/users/{}", BASE, user_id))
        .send()
        .await
    {
        Ok(r) if r.status().is_success() => r,
        _ => return,
    };
    let user: serde_json::Value = match resp.json().await {
        Ok(v) => v,
        Err(_) => return,
    };

    let location = user
        .get("location")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_string();
    let user_state = user
        .get("state")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_string();
    let status = user
        .get("status")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_string();
    let status_description = user
        .get("statusDescription")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_string();
    let last_activity = user
        .get("last_activity")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_string();
    let last_platform = user
        .get("last_platform")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_string();

    // Not in a world
    if location.is_empty()
        || matches!(location.as_str(), "offline" | "private" | "traveling")
        || !location.starts_with("wrld_")
    {
        let _ = event_tx.send(VRChatEvent::LocationUpdate {
            world_name: String::new(),
            world_id: String::new(),
            instance_id: String::new(),
            instance_type: String::new(),
            group_name: None,
            full_location: location,
            user_state,
            status,
            status_description,
            last_activity,
            last_platform,
        });
        return;
    }

    // Parse world_id and instance_id
    // Location format: "wrld_xxx:12345~modifier(arg)~..."
    let world_id = location.split(':').next().unwrap_or("").to_string();
    let after_colon = location.splitn(2, ':').nth(1).unwrap_or("");
    let instance_id = after_colon.split('~').next().unwrap_or("").to_string();
    let itype = instance_type_from_location(&location).to_string();

    // Fetch world name
    let world_name = match client
        .get(&format!("{}/worlds/{}", BASE, world_id))
        .send()
        .await
    {
        Ok(r) if r.status().is_success() => {
            let w: serde_json::Value = r.json().await.unwrap_or_default();
            w.get("name")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .to_string()
        }
        _ => String::new(),
    };

    // For Group instances extract group ID from e.g. "~group(grp_xxx)"
    let group_name = if itype == "Group" {
        let gid = location.split('~').find_map(|seg| {
            if seg.starts_with("group(") && seg.ends_with(')') {
                Some(seg[6..seg.len() - 1].to_string())
            } else {
                None
            }
        });
        if let Some(gid) = gid {
            match client
                .get(&format!("{}/groups/{}", BASE, gid))
                .send()
                .await
            {
                Ok(r) if r.status().is_success() => {
                    let g: serde_json::Value = r.json().await.unwrap_or_default();
                    g.get("name")
                        .and_then(|v| v.as_str())
                        .map(|s| s.to_string())
                }
                _ => None,
            }
        } else {
            None
        }
    } else {
        None
    };

    let _ = event_tx.send(VRChatEvent::LocationUpdate {
        world_name,
        world_id,
        instance_id,
        instance_type: itype,
        group_name,
        full_location: location,
        user_state,
        status,
        status_description,
        last_activity,
        last_platform,
    });
}

async fn send_friends(client: &reqwest::Client, event_tx: &Sender<VRChatEvent>) {
    if let Ok(friends) = api_get_friends(client).await {
        let _ = event_tx.send(VRChatEvent::FriendsUpdate(friends));
    }
}

// ── Shared helpers ────────────────────────────────────────────────────────────

pub fn trust_rank_from_tags(tags: &[String]) -> &'static str {
    if      tags.iter().any(|s| s == "system_trust_legend")  { "Legend" }
    else if tags.iter().any(|s| s == "system_trust_veteran") { "Trusted User" }
    else if tags.iter().any(|s| s == "system_trust_trusted") { "Known User" }
    else if tags.iter().any(|s| s == "system_trust_known")   { "User" }
    else if tags.iter().any(|s| s == "system_trust_basic")   { "New User" }
    else                                                      { "Visitor" }
}

pub fn instance_type_from_location(loc: &str) -> &'static str {
    if let Some(colon) = loc.find(':') {
        let rest = &loc[colon + 1..];
        let mods: Vec<&str> = rest
            .split('~')
            .skip(1)
            .map(|s| s.split('(').next().unwrap_or("").trim())
            .collect();
        if mods.contains(&"hidden")   { return "Friends+"; }
        if mods.contains(&"friends")  { return "Friends"; }
        if mods.contains(&"private") && rest.contains("canRequestInvite") { return "Invite+"; }
        if mods.contains(&"private") { return "Invite"; }
        if mods.contains(&"group")   { return "Group"; }
        "Public"
    } else {
        "Public"
    }
}

pub fn parse_location(loc: &str) -> String {
    match loc {
        "" | "offline" => "Offline".to_string(),
        "private"      => "Private world".to_string(),
        "traveling"    => "Loading…".to_string(),
        l if l.starts_with("wrld_") => {
            format!("In a {} world", instance_type_from_location(l))
        }
        other => other.to_string(),
    }
}

fn platform_from_str(p: &str) -> &'static str {
    if p.contains("standalonewindows") { "PC" }
    else if p.contains("android")     { "Quest / Android" }
    else if p.contains("ios")         { "iOS" }
    else                              { "" }
}
