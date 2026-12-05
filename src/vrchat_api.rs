//! VRChat web API wrapper.

use std::collections::{HashMap, HashSet};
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
    /// Profile icon (VRC+); the friends endpoint now sends this instead of
    /// the avatar thumbnail.
    #[serde(rename = "iconUrl", default)]
    pub icon_url: String,
    #[serde(rename = "userIcon", default)]
    pub user_icon: String,
    #[serde(rename = "currentAvatarImageUrl", default)]
    pub avatar_image_url: String,
    #[serde(default)]
    pub tags: Vec<String>,
    #[serde(default)]
    pub bio: String,
    #[serde(rename = "lastPlatform", alias = "last_platform", default)]
    pub last_platform: String,
    /// "web" when the friend is only on the website.
    #[serde(default)]
    pub platform: String,
    #[serde(rename = "last_login", default)]
    pub last_login: String,
    #[serde(rename = "last_activity", default)]
    pub last_activity: String,
    /// Only meaningful in user search results.
    #[serde(rename = "isFriend", default)]
    pub is_friend: bool,
}

#[allow(dead_code)]
impl VRChatFriend {
    /// In VRChat right now (in a world, private, or loading) — not just on the website.
    pub fn in_game(&self) -> bool {
        in_game_location(&self.location)
    }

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

    /// Best image for the friend's picture: profile picture override, VRC+
    /// icon, then the current avatar.
    pub fn best_image_url(&self) -> &str {
        first_url(&[&self.profile_pic_override, &self.user_icon, &self.icon_url, &self.avatar_thumbnail_url, &self.avatar_image_url])
    }

    /// Identifies the current avatar (changes when they switch avatars).
    pub fn avatar_url(&self) -> &str {
        first_url(&[&self.avatar_thumbnail_url, &self.avatar_image_url])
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
    #[serde(rename = "userIcon", default)]
    pub user_icon: String,
    #[serde(rename = "iconUrl", default)]
    pub icon_url: String,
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
    /// Profile banner: "avatarBanner" | "color" | "customImage".
    #[serde(rename = "bannerType", default)]
    pub banner_type: String,
    #[serde(rename = "bannerUrl", default)]
    pub banner_url: String,
    /// Six hex digits, no '#'.
    #[serde(rename = "bannerColor", default)]
    pub banner_color: String,
    /// Group the user is currently representing (shown under their name in-game)
    #[serde(rename = "representedGroup")]
    pub represented_group: Option<VRChatGroupRef>,
    #[serde(default)]
    pub pronouns: String,
    #[serde(rename = "isFriend", default)]
    pub is_friend: bool,
    /// From /user/{id}/friendStatus (filled in by the worker).
    #[serde(skip)]
    pub outgoing_request: bool,
    #[serde(skip)]
    pub incoming_request: bool,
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

    /// Best profile image URL (override → icon → avatar).
    pub fn profile_image_url(&self) -> &str {
        first_url(&[&self.profile_pic_override, &self.user_icon, &self.icon_url, &self.avatar_thumbnail_url, &self.avatar_image_url])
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

    /// Short labels for profile chips: VRC+, Early Adopter, 18+, languages.
    pub fn tag_labels(&self) -> Vec<String> {
        let mut v = Vec::new();
        let has = |t: &str| self.tags.iter().any(|s| s == t);
        if has("system_supporter") { v.push("VRC+".to_string()); }
        if has("system_early_adopter") { v.push("Early Adopter".to_string()); }
        if has("admin_moderator") { v.push("Moderator".to_string()); }
        if has("system_age_verified") || has("system_age_verified_18") { v.push("18+".to_string()); }
        for t in &self.tags {
            if let Some(code) = t.strip_prefix("language_") {
                v.push(language_name(code).to_string());
            }
        }
        v
    }
}

fn language_name(code: &str) -> &str {
    match code {
        "eng" => "English", "jpn" => "Japanese", "kor" => "Korean", "zho" => "Chinese",
        "spa" => "Spanish", "fra" => "French", "deu" => "German", "rus" => "Russian",
        "por" => "Portuguese", "ita" => "Italian", "nld" => "Dutch", "pol" => "Polish",
        "swe" => "Swedish", "tha" => "Thai", "vie" => "Vietnamese", "tur" => "Turkish",
        "ase" => "ASL", "bfi" => "BSL", "jsl" => "JSL", "fsl" => "LSF", "dse" => "NGT",
        "kvk" => "KSL", "csl" => "CSL", "ara" => "Arabic", "ukr" => "Ukrainian",
        other => other,
    }
}

// ── Worlds, feed, favourites, requests ────────────────────────────────────────

#[derive(Debug, Clone, Deserialize, Default)]
pub struct WorldInfo {
    #[serde(default)]
    pub id: String,
    #[serde(default)]
    pub name: String,
    #[serde(rename = "thumbnailImageUrl", default)]
    pub thumbnail_url: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum FeedKind {
    Online,
    Offline,
    Gps,
    Status,
    Avatar,
    Bio,
}

/// One friend activity event, VRCX-style, found by diffing friend snapshots.
#[derive(Clone, Debug)]
pub struct FeedEntry {
    pub at: chrono::DateTime<chrono::Local>,
    pub kind: FeedKind,
    pub user_id: String,
    pub display_name: String,
    /// Online / GPS: where they are now. Offline: where they were.
    pub location: String,
    /// Status: the new status ("join me", "busy"…).
    pub status: String,
    /// Status: new description. Bio: new bio. Avatar: new thumbnail URL.
    pub text: String,
}

/// Feed events between two snapshots of online friends.
pub fn diff_friends(old: &[VRChatFriend], new: &[VRChatFriend], at: chrono::DateTime<chrono::Local>) -> Vec<FeedEntry> {
    let before: HashMap<&str, &VRChatFriend> = old.iter().map(|f| (f.id.as_str(), f)).collect();
    let now_ids: HashSet<&str> = new.iter().map(|f| f.id.as_str()).collect();
    let mut out = Vec::new();
    let entry = |kind, f: &VRChatFriend, location: &str| FeedEntry {
        at,
        kind,
        user_id: f.id.clone(),
        display_name: f.display_name.clone(),
        location: location.to_string(),
        status: f.status.clone(),
        text: String::new(),
    };
    for n in new {
        let Some(o) = before.get(n.id.as_str()) else {
            if n.in_game() {
                out.push(entry(FeedKind::Online, n, &n.location));
            }
            continue;
        };
        match (o.in_game(), n.in_game()) {
            (false, true) => out.push(entry(FeedKind::Online, n, &n.location)),
            (true, false) => out.push(entry(FeedKind::Offline, n, &o.location)),
            (true, true) if n.location != o.location && n.location != "traveling" => {
                out.push(entry(FeedKind::Gps, n, &n.location))
            }
            _ => {}
        }
        if n.status != o.status || n.status_description != o.status_description {
            let mut e = entry(FeedKind::Status, n, &n.location);
            e.text = n.status_description.clone();
            out.push(e);
        }
        if !o.avatar_url().is_empty() && !n.avatar_url().is_empty() && n.avatar_url() != o.avatar_url() {
            let mut e = entry(FeedKind::Avatar, n, &n.location);
            e.text = n.avatar_url().to_string();
            out.push(e);
        }
        if n.bio != o.bio && !n.bio.is_empty() {
            let mut e = entry(FeedKind::Bio, n, &n.location);
            e.text = n.bio.clone();
            out.push(e);
        }
    }
    for o in old {
        if !now_ids.contains(o.id.as_str()) && o.in_game() {
            out.push(entry(FeedKind::Offline, o, &o.location));
        }
    }
    out
}

fn first_url<'a>(urls: &[&'a String]) -> &'a str {
    urls.iter().find(|u| !u.is_empty()).map_or("", |u| u.as_str())
}

pub fn in_game_location(loc: &str) -> bool {
    !loc.is_empty() && loc != "offline"
}

/// "wrld_xxx" from "wrld_xxx:12345~…".
pub fn world_id_of(loc: &str) -> Option<&str> {
    loc.starts_with("wrld_").then(|| loc.split(':').next().unwrap_or(loc))
}

#[derive(Debug, Clone, Deserialize)]
pub struct FavoriteFriend {
    /// Favourite record id ("fvrt_…"), needed to remove it.
    pub id: String,
    /// The friend's user id.
    #[serde(rename = "favoriteId")]
    pub user_id: String,
}

#[derive(Debug, Clone, Deserialize)]
pub struct FriendRequest {
    /// Notification id, used to accept / decline.
    pub id: String,
    #[serde(rename = "senderUserId", default)]
    pub user_id: String,
    #[serde(rename = "senderUsername", default)]
    pub display_name: String,
    #[serde(default)]
    pub created_at: String,
}

/// Friendship and social actions. Each reports back with `ActionResult`.
#[derive(Debug, Clone)]
pub enum SocialAction {
    Unfriend(String),
    SendRequest(String),
    CancelRequest(String),
    Accept { notification_id: String, user_id: String },
    Decline { notification_id: String },
    Favorite(String),
    Unfavorite { favorite_id: String, user_id: String },
    /// Invite a friend to `location` (your current instance).
    Invite { user_id: String, location: String },
    RequestInvite(String),
    Note { user_id: String, note: String },
}

impl SocialAction {
    /// The user whose profile should be refreshed afterwards.
    fn user_id(&self) -> Option<&str> {
        match self {
            SocialAction::Unfriend(id)
            | SocialAction::SendRequest(id)
            | SocialAction::CancelRequest(id)
            | SocialAction::Favorite(id)
            | SocialAction::RequestInvite(id) => Some(id),
            SocialAction::Accept { user_id, .. }
            | SocialAction::Unfavorite { user_id, .. }
            | SocialAction::Invite { user_id, .. }
            | SocialAction::Note { user_id, .. } => Some(user_id),
            SocialAction::Decline { .. } => None,
        }
    }
}


// ── Commands / Events ─────────────────────────────────────────────────────────

pub enum VRChatCommand {
    Login { username: String, password: String },
    Verify2FA { code: String, method: String },
    /// Re-fetch online + offline friends, favourites and requests.
    RefreshFriends,
    Logout,
    FetchUserDetail { user_id: String },
    Social(SocialAction),
    SearchUsers(String),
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
    /// Friends currently online (in game or on the website).
    FriendsUpdate(Vec<VRChatFriend>),
    /// Every other friend.
    OfflineFriends(Vec<VRChatFriend>),
    /// New activity, oldest first.
    Feed(Vec<FeedEntry>),
    /// Newly resolved worlds (names + thumbnails).
    Worlds(Vec<WorldInfo>),
    Favorites(Vec<FavoriteFriend>),
    FriendRequests(Vec<FriendRequest>),
    SearchResults(Vec<VRChatFriend>),
    /// Outcome of a `SocialAction`, as a message for the user.
    ActionResult(Result<String, String>),
    UserDetail(Box<VRChatUserDetail>),
    ImageFetched { key: String, data: Result<(Vec<u8>, u32, u32), String> },
    /// Current player presence fetched via API (VRCX-style) — the single source of truth.
    LocationUpdate {
        /// Human-readable world name, e.g. "The Black Cat"
        world_name: String,
        /// World ID, e.g. "wrld_xxx"
        world_id: String,
        /// World thumbnail (public image URL), for Discord.
        world_image: String,
        /// Raw instance number, e.g. "12345"
        instance_id: String,
        /// "Public" | "Friends+" | "Friends" | "Invite+" | "Invite" | "Group" | ""
        instance_type: String,
        /// (players, capacity) in the instance, when known.
        instance_users: Option<(u32, u32)>,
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

/// Everything the worker remembers between polls.
#[derive(Default)]
struct Session {
    logged_in: bool,
    /// Our own user id (presence is polled from /users/{id}).
    user_id: String,
    /// Last online snapshot, for the activity feed. None until the first poll.
    online: Option<Vec<VRChatFriend>>,
    /// Last full offline list (refreshed every few minutes).
    offline: Vec<VRChatFriend>,
    worlds: HashMap<String, WorldInfo>,
    /// World ids that failed to load (deleted / private), not retried.
    worlds_failed: HashSet<String>,
    groups: HashMap<String, String>,
}

const POLL: Duration = Duration::from_secs(30);
const LOCATION_POLL: Duration = Duration::from_secs(10);
const OFFLINE_POLL: Duration = Duration::from_secs(300);
const REQUESTS_POLL: Duration = Duration::from_secs(60);
/// World lookups per poll, so a big friends list doesn't burst the API.
const WORLDS_PER_POLL: usize = 10;

pub fn spawn_worker(cmd_rx: Receiver<VRChatCommand>, event_tx: Sender<VRChatEvent>) {
    std::thread::spawn(move || {
        let rt = tokio::runtime::Runtime::new().expect("tokio runtime");

        let jar = Arc::new(Jar::default());
        let client = reqwest::Client::builder()
            .cookie_provider(Arc::clone(&jar))
            .user_agent("Chocola/1.0 vrchat-osc-toolkit")
            .build()
            .expect("build http client");

        let mut s = Session::default();
        let long_ago = || Instant::now().checked_sub(Duration::from_secs(3600)).unwrap_or_else(Instant::now);
        let mut last_poll = long_ago();
        let mut last_location_poll = long_ago();
        let mut last_offline_poll = long_ago();
        let mut last_requests_poll = long_ago();

        rt.block_on(async {
            // VRCX-style persistent login: restore the saved auth cookie and
            // validate it against the API.
            if load_auth_cookie(&jar) {
                let resp = client.get(format!("{}/auth/user", BASE)).send().await;
                match resp {
                    Ok(r) if r.status().is_success() => {
                        s.logged_in = true;
                        let user = r.json::<serde_json::Value>().await.unwrap_or_default();
                        if let Some(id) = user.get("id").and_then(|v| v.as_str()) {
                            s.user_id = id.to_string();
                        }
                        let name = user.get("displayName").and_then(|v| v.as_str()).unwrap_or("").to_string();
                        println!("[VRChat] Restored session from saved auth cookie.");
                        let _ = event_tx.send(VRChatEvent::LoginSuccess { display_name: name });
                        send_favorites(&client, &event_tx).await;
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
                                    s.logged_in = true;
                                    save_auth_cookie(&jar);
                                    let _ = event_tx.send(VRChatEvent::LoginSuccess { display_name: name });
                                    send_favorites(&client, &event_tx).await;
                                    last_poll = long_ago();
                                    last_location_poll = long_ago();
                                    last_offline_poll = long_ago();
                                    last_requests_poll = long_ago();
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
                                    s.logged_in = true;
                                    save_auth_cookie(&jar);
                                    let _ = event_tx.send(VRChatEvent::TwoFASuccess);
                                    send_favorites(&client, &event_tx).await;
                                    last_poll = long_ago();
                                    last_location_poll = long_ago();
                                    last_offline_poll = long_ago();
                                    last_requests_poll = long_ago();
                                }
                                Err(e) => { let _ = event_tx.send(VRChatEvent::TwoFAError(e)); }
                            }
                        }
                        VRChatCommand::RefreshFriends => {
                            if s.logged_in {
                                last_poll = long_ago();
                                last_offline_poll = long_ago();
                                last_requests_poll = long_ago();
                                send_favorites(&client, &event_tx).await;
                            }
                        }
                        VRChatCommand::Logout => {
                            let _ = client.post(format!("{}/logout", BASE)).send().await;
                            crate::secrets::remove(crate::secrets::VRCHAT_AUTH);
                            s = Session::default();
                            println!("[VRChat] Logged out — auth cookie removed.");
                        }
                        VRChatCommand::FetchUserDetail { user_id } => {
                            send_user_detail(&client, &event_tx, &mut s, &user_id).await;
                        }
                        VRChatCommand::Social(action) => {
                            let target = action.user_id().map(str::to_string);
                            let refresh_friends = matches!(
                                action,
                                SocialAction::Unfriend(_) | SocialAction::Accept { .. }
                            );
                            let refresh_favs = matches!(
                                action,
                                SocialAction::Favorite(_) | SocialAction::Unfavorite { .. }
                            );
                            let refresh_requests = matches!(
                                action,
                                SocialAction::Accept { .. } | SocialAction::Decline { .. }
                            );
                            let result = api_social(&client, &action).await;
                            let ok = result.is_ok();
                            let _ = event_tx.send(VRChatEvent::ActionResult(result));
                            if ok {
                                if refresh_friends {
                                    last_poll = long_ago();
                                    last_offline_poll = long_ago();
                                }
                                if refresh_favs {
                                    send_favorites(&client, &event_tx).await;
                                }
                                if refresh_requests {
                                    last_requests_poll = long_ago();
                                }
                            }
                            if let Some(id) = target {
                                send_user_detail(&client, &event_tx, &mut s, &id).await;
                            }
                        }
                        VRChatCommand::SearchUsers(query) => {
                            let results = api_search_users(&client, &query).await.unwrap_or_default();
                            let _ = event_tx.send(VRChatEvent::SearchResults(results));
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
                                    let data = fetch_image(&c, &url, image_size_for(&key)).await;
                                    let _ = tx.send(VRChatEvent::ImageFetched { key, data });
                                });
                            }
                        }
                    },
                    Err(TryRecvError::Disconnected) => break,
                    Err(TryRecvError::Empty) => {}
                }

                if s.logged_in && last_poll.elapsed() >= POLL {
                    let full = last_offline_poll.elapsed() >= OFFLINE_POLL;
                    poll_friends(&client, &event_tx, &mut s, full).await;
                    last_poll = Instant::now();
                    if full {
                        last_offline_poll = Instant::now();
                    }
                }
                if s.logged_in && last_location_poll.elapsed() >= LOCATION_POLL {
                    send_location(&client, &event_tx, &mut s).await;
                    last_location_poll = Instant::now();
                }
                if s.logged_in && last_requests_poll.elapsed() >= REQUESTS_POLL {
                    if let Ok(reqs) = api_friend_requests(&client).await {
                        let _ = event_tx.send(VRChatEvent::FriendRequests(reqs));
                    }
                    last_requests_poll = Instant::now();
                }

                tokio::time::sleep(Duration::from_millis(250)).await;
            }
        });
    });
}

/// Thumbnail size by cache-key prefix.
fn image_size_for(key: &str) -> u32 {
    if key.starts_with("avatar_img_") {
        // Profile banner: shown up to ~800 px wide, so keep it sharp.
        1024
    } else if key.starts_with("profile_") || key.starts_with("world_") {
        256
    } else {
        // Friend rows, feed thumbnails, badges.
        96
    }
}

async fn fetch_image(client: &reqwest::Client, url: &str, size: u32) -> Result<(Vec<u8>, u32, u32), String> {
    let resp = client.get(url).send().await.map_err(|e| e.to_string())?;
    if !resp.status().is_success() {
        return Err(format!("HTTP {}", resp.status()));
    }
    let bytes = resp.bytes().await.map_err(|e| e.to_string())?;
    // Decode + resize here (worker thread); the UI only uploads RGBA.
    let img = image::load_from_memory(&bytes).map_err(|e| e.to_string())?;
    let resized = img.resize(size, size, image::imageops::FilterType::Triangle).to_rgba8();
    let (w, h) = resized.dimensions();
    Ok((resized.into_raw(), w, h))
}

/// Online friends (every poll), offline friends (`full`), the activity feed
/// from the difference, and names for any new worlds.
async fn poll_friends(client: &reqwest::Client, tx: &Sender<VRChatEvent>, s: &mut Session, full: bool) {
    let Ok(online) = api_get_friends(client, false).await else { return };
    if full {
        if let Ok(offline) = api_get_friends(client, true).await {
            s.offline = offline;
        }
    }
    if let Some(prev) = &s.online {
        let feed = diff_friends(prev, &online, chrono::Local::now());
        if !feed.is_empty() {
            let _ = tx.send(VRChatEvent::Feed(feed));
        }
        // Friends who went offline since the last full fetch.
        let now_ids: HashSet<&str> = online.iter().map(|f| f.id.as_str()).collect();
        for f in prev {
            if !now_ids.contains(f.id.as_str()) && !s.offline.iter().any(|o| o.id == f.id) {
                let mut f = f.clone();
                f.location = "offline".into();
                f.status = "offline".into();
                s.offline.push(f);
            }
        }
    }
    s.offline.retain(|o| !online.iter().any(|f| f.id == o.id));
    let _ = tx.send(VRChatEvent::OfflineFriends(s.offline.clone()));

    let wanted: Vec<String> = online
        .iter()
        .filter_map(|f| world_id_of(&f.location).map(str::to_string))
        .collect();
    let _ = tx.send(VRChatEvent::FriendsUpdate(online.clone()));
    s.online = Some(online);
    resolve_worlds(client, tx, s, wanted, WORLDS_PER_POLL).await;
}

/// Look up worlds not seen before (at most `limit`), cache them, and send them.
async fn resolve_worlds(client: &reqwest::Client, tx: &Sender<VRChatEvent>, s: &mut Session, ids: Vec<String>, limit: usize) {
    let mut seen = HashSet::new();
    let mut found = Vec::new();
    for id in ids {
        if found.len() >= limit {
            break;
        }
        if s.worlds.contains_key(&id) || s.worlds_failed.contains(&id) || !seen.insert(id.clone()) {
            continue;
        }
        match client.get(format!("{}/worlds/{}", BASE, id)).send().await {
            Ok(r) if r.status().is_success() => match r.json::<WorldInfo>().await {
                Ok(w) => {
                    s.worlds.insert(id, w.clone());
                    found.push(w);
                }
                Err(_) => { s.worlds_failed.insert(id); }
            },
            Ok(r) if r.status().is_client_error() => { s.worlds_failed.insert(id); }
            _ => break, // network trouble: try again next poll
        }
    }
    if !found.is_empty() {
        let _ = tx.send(VRChatEvent::Worlds(found));
    }
}

async fn send_favorites(client: &reqwest::Client, tx: &Sender<VRChatEvent>) {
    let resp = client
        .get(format!("{}/favorites", BASE))
        .query(&[("type", "friend"), ("n", "100")])
        .send()
        .await;
    if let Ok(r) = resp {
        if r.status().is_success() {
            if let Ok(favs) = r.json::<Vec<FavoriteFriend>>().await {
                let _ = tx.send(VRChatEvent::Favorites(favs));
            }
        }
    }
}

async fn send_user_detail(client: &reqwest::Client, tx: &Sender<VRChatEvent>, s: &mut Session, user_id: &str) {
    let detail = match api_get_user_detail(client, user_id).await {
        Ok(mut d) => {
            if let Ok(r) = client.get(format!("{}/user/{}/friendStatus", BASE, user_id)).send().await {
                if let Ok(v) = r.json::<serde_json::Value>().await {
                    let flag = |k: &str| v.get(k).and_then(|x| x.as_bool()).unwrap_or(false);
                    d.is_friend = flag("isFriend");
                    d.outgoing_request = flag("outgoingRequest");
                    d.incoming_request = flag("incomingRequest");
                }
            }
            let mut worlds: Vec<String> = Vec::new();
            worlds.extend(world_id_of(&d.location).map(str::to_string));
            worlds.extend(world_id_of(&d.home_location).map(str::to_string));
            resolve_worlds(client, tx, s, worlds, 2).await;
            d
        }
        Err(e) => {
            // Send back an error-state detail so the UI can show it.
            VRChatUserDetail { id: user_id.to_string(), display_name: format!("Error: {}", e), ..Default::default() }
        }
    };
    let _ = tx.send(VRChatEvent::UserDetail(Box::new(detail)));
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

async fn api_get_friends(client: &reqwest::Client, offline: bool) -> Result<Vec<VRChatFriend>, String> {
    let mut all = Vec::new();
    let mut offset: usize = 0;
    let offline = if offline { "true" } else { "false" };
    loop {
        let resp = client
            .get(format!("{}/auth/user/friends", BASE))
            .query(&[("n", "100"), ("offline", offline), ("offset", &offset.to_string())])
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
        if count < 100 || offset > 5000 { break; }
        offset += 100;
    }
    Ok(all)
}

async fn api_get_user_detail(client: &reqwest::Client, user_id: &str) -> Result<VRChatUserDetail, String> {
    let resp = client
        .get(format!("{}/users/{}", BASE, user_id))
        .send()
        .await
        .map_err(|e| format!("Network error: {}", e))?;

    if !resp.status().is_success() {
        return Err(format!("User detail: HTTP {}", resp.status()));
    }
    let mut raw: serde_json::Value = resp.json().await.map_err(|e| format!("Parse error: {}", e))?;
    // /users/{id} no longer carries badges, banner or avatar pictures; the
    // newer /profile/{id} does. Merge it in (best effort).
    if let Ok(r) = client.get(format!("{}/profile/{}", BASE, user_id)).send().await {
        if r.status().is_success() {
            if let (Ok(serde_json::Value::Object(prof)), Some(base)) = (r.json::<serde_json::Value>().await, raw.as_object_mut()) {
                for (k, v) in prof {
                    let empty = match base.get(&k) {
                        None | Some(serde_json::Value::Null) => true,
                        Some(serde_json::Value::String(s)) => s.is_empty(),
                        Some(serde_json::Value::Array(a)) => a.is_empty(),
                        _ => false,
                    };
                    if empty {
                        base.insert(k, v);
                    }
                }
            }
        }
    }
    if std::env::var_os("CHOCOLA_DUMP_USER").is_some() {
        let mut v = raw.clone();
        if let Some(o) = v.as_object_mut() { o.remove("bio"); o.remove("note"); }
        eprintln!("[USERDUMP] {}", v);
    }
    serde_json::from_value(raw).map_err(|e| format!("Parse error: {}", e))
}

async fn api_search_users(client: &reqwest::Client, query: &str) -> Result<Vec<VRChatFriend>, String> {
    let resp = client
        .get(format!("{}/users", BASE))
        .query(&[("search", query), ("n", "30")])
        .send()
        .await
        .map_err(|e| e.to_string())?;
    if !resp.status().is_success() {
        return Err(format!("Search: HTTP {}", resp.status()));
    }
    resp.json().await.map_err(|e| e.to_string())
}

async fn api_friend_requests(client: &reqwest::Client) -> Result<Vec<FriendRequest>, String> {
    let resp = client
        .get(format!("{}/auth/user/notifications", BASE))
        .query(&[("type", "friendRequest"), ("n", "100")])
        .send()
        .await
        .map_err(|e| e.to_string())?;
    if !resp.status().is_success() {
        return Err(format!("Requests: HTTP {}", resp.status()));
    }
    resp.json().await.map_err(|e| e.to_string())
}

async fn api_social(client: &reqwest::Client, action: &SocialAction) -> Result<String, String> {
    use reqwest::Method;
    use serde_json::json;
    let (method, path, body, done): (Method, String, Option<serde_json::Value>, &str) = match action {
        SocialAction::Unfriend(id) => (Method::DELETE, format!("/auth/user/friends/{id}"), None, "Removed from friends."),
        SocialAction::SendRequest(id) => (Method::POST, format!("/user/{id}/friendRequest"), None, "Friend request sent."),
        SocialAction::CancelRequest(id) => (Method::DELETE, format!("/user/{id}/friendRequest"), None, "Friend request cancelled."),
        SocialAction::Accept { notification_id, .. } => {
            (Method::PUT, format!("/auth/user/notifications/{notification_id}/accept"), None, "Friend request accepted.")
        }
        SocialAction::Decline { notification_id } => {
            (Method::PUT, format!("/auth/user/notifications/{notification_id}/hide"), None, "Friend request declined.")
        }
        SocialAction::Favorite(id) => (
            Method::POST,
            "/favorites".into(),
            Some(json!({ "type": "friend", "favoriteId": id, "tags": ["group_0"] })),
            "Added to favourites.",
        ),
        SocialAction::Unfavorite { favorite_id, .. } => {
            (Method::DELETE, format!("/favorites/{favorite_id}"), None, "Removed from favourites.")
        }
        SocialAction::Invite { user_id, location } => (
            Method::POST,
            format!("/invite/{user_id}"),
            Some(json!({ "instanceId": location })),
            "Invite sent.",
        ),
        SocialAction::RequestInvite(id) => (Method::POST, format!("/requestInvite/{id}"), Some(json!({})), "Invite requested."),
        SocialAction::Note { user_id, note } => (
            Method::POST,
            "/userNotes".into(),
            Some(json!({ "targetUserId": user_id, "note": note })),
            "Note saved.",
        ),
    };
    let mut req = client.request(method, format!("{BASE}{path}"));
    if let Some(b) = body {
        req = req.json(&b);
    }
    let resp = req.send().await.map_err(|e| format!("Network error: {e}"))?;
    let status = resp.status();
    if status.is_success() {
        return Ok(done.to_string());
    }
    // VRChat errors look like {"error":{"message":"…","status_code":400}}.
    let text = resp.text().await.unwrap_or_default();
    let msg = serde_json::from_str::<serde_json::Value>(&text)
        .ok()
        .and_then(|v| v.pointer("/error/message").and_then(|m| m.as_str()).map(str::to_string))
        .unwrap_or_else(|| format!("HTTP {status}"));
    Err(msg.trim_matches('"').to_string())
}

/// Poll current user presence via API (VRCX-style), resolve world name and group
/// name, and emit a full LocationUpdate. This is the single source of truth for
/// Discord RPC — no log parsing.
///
/// IMPORTANT: we poll `/users/{id}`, NOT `/auth/user`. The `/auth/user` self-view
/// updates its own `location`/`state` lazily and frequently reports stale data
/// (e.g. "offline" while in a world). `/users/{id}` is the canonical presence
/// source — the same one friends see.
async fn send_location(client: &reqwest::Client, event_tx: &Sender<VRChatEvent>, s: &mut Session) {
    // Fetch our own user id once from /auth/user (the id field is reliable).
    if s.user_id.is_empty() {
        if let Ok(r) = client.get(format!("{}/auth/user", BASE)).send().await {
            if let Ok(v) = r.json::<serde_json::Value>().await {
                if let Some(id) = v.get("id").and_then(|x| x.as_str()) {
                    s.user_id = id.to_string();
                }
            }
        }
    }
    if s.user_id.is_empty() {
        return;
    }

    let user: serde_json::Value = match client.get(format!("{}/users/{}", BASE, s.user_id)).send().await {
        Ok(r) if r.status().is_success() => match r.json().await {
            Ok(v) => v,
            Err(_) => return,
        },
        _ => return,
    };
    let field = |k: &str| user.get(k).and_then(|v| v.as_str()).unwrap_or("").to_string();
    let location = field("location");
    let mut update = VRChatEvent::LocationUpdate {
        world_name: String::new(),
        world_id: String::new(),
        world_image: String::new(),
        instance_id: String::new(),
        instance_type: String::new(),
        instance_users: None,
        group_name: None,
        full_location: location.clone(),
        user_state: field("state"),
        status: field("status"),
        status_description: field("statusDescription"),
        last_activity: field("last_activity"),
        last_platform: field("last_platform"),
    };

    if let (Some(world_id), VRChatEvent::LocationUpdate {
        world_name, world_id: wid, world_image, instance_id, instance_type, instance_users, group_name, ..
    }) = (world_id_of(&location).map(str::to_string), &mut update)
    {
        resolve_worlds(client, event_tx, s, vec![world_id.clone()], 1).await;
        if let Some(w) = s.worlds.get(&world_id) {
            *world_name = w.name.clone();
            *world_image = w.thumbnail_url.clone();
        }
        *instance_id = location.splitn(2, ':').nth(1).unwrap_or("").split('~').next().unwrap_or("").to_string();
        *instance_type = instance_type_from_location(&location).to_string();
        *wid = world_id;

        // Player count for the instance.
        if let Ok(r) = client.get(format!("{}/instances/{}", BASE, location)).send().await {
            if let Ok(v) = r.json::<serde_json::Value>().await {
                let n = v.get("userCount").or_else(|| v.get("n_users")).and_then(|x| x.as_u64());
                let cap = v.get("capacity").and_then(|x| x.as_u64());
                if let (Some(n), Some(cap)) = (n, cap) {
                    *instance_users = Some((n as u32, cap as u32));
                }
            }
        }

        // Group instances: "~group(grp_xxx)" → group name (cached).
        if instance_type == "Group" {
            let gid = location.split('~').find_map(|seg| {
                seg.strip_prefix("group(").and_then(|g| g.strip_suffix(')')).map(str::to_string)
            });
            if let Some(gid) = gid {
                if !s.groups.contains_key(&gid) {
                    if let Ok(r) = client.get(format!("{}/groups/{}", BASE, gid)).send().await {
                        if let Ok(g) = r.json::<serde_json::Value>().await {
                            if let Some(name) = g.get("name").and_then(|v| v.as_str()) {
                                s.groups.insert(gid.clone(), name.to_string());
                            }
                        }
                    }
                }
                *group_name = s.groups.get(&gid).cloned();
            }
        }
    }
    let _ = event_tx.send(update);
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

#[cfg(test)]
mod tests {
    use super::*;

    fn friend(id: &str, location: &str, status: &str) -> VRChatFriend {
        VRChatFriend {
            id: id.into(),
            display_name: id.into(),
            location: location.into(),
            status: status.into(),
            avatar_thumbnail_url: "a1".into(),
            ..Default::default()
        }
    }

    fn kinds(old: &[VRChatFriend], new: &[VRChatFriend]) -> Vec<(String, FeedKind)> {
        diff_friends(old, new, chrono::Local::now()).into_iter().map(|e| (e.user_id, e.kind)).collect()
    }

    #[test]
    fn feed_from_snapshots() {
        let w1 = "wrld_1:100~hidden(usr_x)";
        let w2 = "wrld_2:200";
        let old = vec![
            friend("stay", w1, "active"),
            friend("move", w1, "active"),
            friend("leave", w2, "active"),
            friend("web", "offline", "active"),
            friend("load", w1, "active"),
        ];
        let mut new = vec![
            friend("stay", w1, "join me"),
            friend("move", w2, "active"),
            friend("web", w2, "active"),
            friend("arrive", "private", "busy"),
            friend("load", "traveling", "active"),
        ];
        new[0].avatar_thumbnail_url = "a2".into();
        let got = kinds(&old, &new);
        use FeedKind::*;
        assert!(got.contains(&("stay".into(), Status)));
        assert!(got.contains(&("stay".into(), Avatar)));
        assert!(got.contains(&("move".into(), Gps)));
        assert!(got.contains(&("web".into(), Online)), "website → game is coming online");
        assert!(got.contains(&("arrive".into(), Online)));
        assert!(got.contains(&("leave".into(), Offline)));
        assert!(!got.iter().any(|(id, _)| id == "load"), "loading is not a world change");
        assert_eq!(got.len(), 6, "{got:?}");
    }

    #[test]
    fn going_to_website_is_offline() {
        let old = vec![friend("a", "wrld_1:1", "active")];
        let new = vec![friend("a", "offline", "active")];
        assert_eq!(kinds(&old, &new), vec![("a".to_string(), FeedKind::Offline)]);
    }
}
