use eframe::egui;
use std::{
    sync::{
        mpsc::{self, Receiver, Sender},
    },
    thread,
    time::{Duration, Instant},
};
use chrono::Local;
use crate::utils::process::get_running_apps;
use crate::osc::{send_message_to_chat, send_osc_control};
use rosc::OscType;
use crate::rspotify::delete_spotify_token_cache;
use crate::rspotify::SPOTIFY_AUTH_CODE_SENDER_RECEIVER;
use crate::rspotify::SPOTIFY_AUTH_NEEDED_SENDER_RECEIVER;
use crate::theme::{Theme, ThemeId};
use crate::ytdl::{download_youtube_audio, search_youtube};
use open;
use rfd::FileDialog;
use std::path::PathBuf;


#[derive(PartialEq, Copy, Clone)]
pub enum LibraryTab {
    Search,
    Playlists,
}

/// Cover of the playing track: sharp texture for the player, a tiny one
/// that stretches into a soft blurred backdrop, and the RGBA for SteamVR.
struct NowArt {
    key: String,
    tex: egui::TextureHandle,
    backdrop: egui::TextureHandle,
    rgba: std::sync::Arc<image::RgbaImage>,
}

#[derive(PartialEq, Copy, Clone)]
pub enum VRChatDetailTab {
    Info,
    Avatars,
}

#[derive(PartialEq, Eq, Hash, Copy, Clone, Debug)]
pub enum MenuSection {
    Home,
    Apps,
    Joystick,
    Music,
    Clock,
    YtDl,
    VRChat,
    ShaderAudio,
    Chatbox,
    Playspace,
    Settings,
}

impl MenuSection {
    /// Name shown in the sidebar and as the page heading (kept identical).
    fn title(self) -> &'static str {
        match self {
            MenuSection::Home => "Home",
            MenuSection::VRChat => "VRChat",
            MenuSection::Chatbox => "Chatbox",
            MenuSection::Music => "Music",
            MenuSection::Playspace => "Playspace",
            MenuSection::ShaderAudio => "Shader Audio",
            MenuSection::Joystick => "Joystick",
            MenuSection::Apps => "Apps",
            MenuSection::Clock => "Clock",
            MenuSection::YtDl => "Downloader",
            MenuSection::Settings => "Settings",
        }
    }

    /// Nerd Font glyph (rendered via the FiraCode Nerd fallback font).
    fn icon(self) -> &'static str {
        match self {
            MenuSection::Home => "󰋜",
            MenuSection::VRChat => "󰡉",
            MenuSection::Chatbox => "󰍩",
            MenuSection::Music => "󰝚",
            MenuSection::Playspace => "󰹹",
            MenuSection::ShaderAudio => "󰎈",
            MenuSection::Joystick => "󰊖",
            MenuSection::Apps => "󰍹",
            MenuSection::Clock => "󰥔",
            MenuSection::YtDl => "󰇚",
            MenuSection::Settings => "󰒓",
        }
    }
}

/// Sidebar layout: (group heading, sections). Settings is pinned separately.
const NAV_GROUPS: &[(&str, &[MenuSection])] = &[
    ("", &[MenuSection::Home]),
    ("SOCIAL", &[MenuSection::VRChat, MenuSection::Chatbox]),
    ("MUSIC", &[MenuSection::Music, MenuSection::ShaderAudio]),
    ("VR", &[MenuSection::Playspace, MenuSection::Joystick]),
    ("TOOLS", &[MenuSection::Apps, MenuSection::Clock, MenuSection::YtDl]),
];

/// Rich data sent from the main thread to the Discord RPC worker.
struct RpcUpdate {
    app_id: String,
    state: String,
    details: String,
    world_start: Option<u64>,
    join_secret: Option<String>,
}

pub struct AppMonitor {
    pub custom_text: String,
    pub app_list: Vec<String>,
    pub joystick_pos: egui::Vec2,
    pub speed_multiplier: f32,
    pub clock_enabled: bool,
    pub last_clock_send: Instant,

    discord_app_id_input: String,

    app_list_sender: Sender<()>,
    app_list_receiver: Receiver<Vec<String>>,

    rpc_update_sender: Sender<RpcUpdate>,

    uptime_receiver: Receiver<u64>,
    uptime_seconds: u64,

    send_all_sender: Option<Sender<()>>,

    last_joystick_send: Instant,
    last_joystick_pos: egui::Vec2,

    last_discord_update: Instant,

    pub selected_section: MenuSection,

    pub spotify_authenticated: bool,

    pub spotify_now_playing: Option<crate::rspotify::NowPlayingInfo>,
    /// When the last Spotify / media poll arrived (positions advance from it).
    spotify_polled_at: Instant,
    media_polled_at: Instant,
    spotify_update_receiver: Option<std::sync::mpsc::Receiver<Option<crate::rspotify::NowPlayingInfo>>>,

    pub youtube_url: String,
    pub ytdl_status: String,
    ytdl_status_sender: Option<std::sync::mpsc::Sender<String>>,
    ytdl_status_receiver: Option<std::sync::mpsc::Receiver<String>>,

    pub yt_search_query: String,
    pub yt_search_results: Vec<YouTubeVideo>,
    pub yt_search_status: String,
    pub yt_search_result_receiver: Option<std::sync::mpsc::Receiver<Result<Vec<YouTubeVideo>, String>>>,

    pub weather_location: String,
    pub weather_temp: Option<f64>,
    pub weather_status: String,
    pub last_weather_update: Instant,
    pub weather_api_key_input: String,
    pub weather_result_receiver: Option<std::sync::mpsc::Receiver<Result<crate::weather::WeatherResult, Box<dyn std::error::Error + Send>>>>,

    pub weather_osc_enabled: bool,

    pub show_spotify_auth_modal: bool,
    pub spotify_auth_code_input: String,
    pub spotify_client_id: String,
    pub spotify_client_secret: String,
    pub spotify_redirect_uri: String,

    fonts_loaded: bool,
    theme_id: ThemeId,
    chocola_avatar: Option<egui::TextureHandle>,
    /// Lines from the log file containing world markers, populated on demand.
    vrchat_log_sample: Vec<String>,

    // VRChat world + instance (parsed from log)
    pub vrchat_world: String,
    pub vrchat_instance_id: String,
    pub vrchat_instance_type: String,
    /// Full VRChat location string for deep-links / RPC join (e.g. "wrld_xxx:12345~hidden(...)")
    vrchat_current_location: String,
    /// Group name if current world is a Group instance, e.g. "VRC Fan Club"
    vrchat_world_group_name: Option<String>,
    /// Unix timestamp (secs) of when we entered the current world (for RPC elapsed timer)
    vrchat_world_entered_at: Option<u64>,

    // VRCX-style presence (from the VRChat API — single source of truth)
    /// "active" (in game) | "online" (website) | "offline"
    pub vrchat_user_state: String,
    /// VRChat status: "active" | "join me" | "ask me" | "busy" | "offline"
    pub vrchat_status: String,
    /// Free-text status description
    pub vrchat_status_description: String,
    /// ISO timestamp of last activity
    pub vrchat_last_activity: String,
    /// Last platform, e.g. "standalonewindows"
    pub vrchat_last_platform: String,

    // VRChat friend manager
    pub vrchat_vrc_username: String,
    pub vrchat_vrc_password: String,
    pub vrchat_vrc_2fa_code: String,
    pub vrchat_vrc_2fa_method: String,
    pub vrchat_vrc_display_name: String,
    pub vrchat_vrc_logged_in: bool,
    pub vrchat_vrc_needs_2fa: bool,
    pub vrchat_vrc_login_status: String,
    pub vrchat_vrc_friends: Vec<crate::vrchat_api::VRChatFriend>,
    vrchat_vrc_cmd_sender: std::sync::mpsc::Sender<crate::vrchat_api::VRChatCommand>,
    vrchat_vrc_event_receiver: std::sync::mpsc::Receiver<crate::vrchat_api::VRChatEvent>,
    vrchat_selected_friend: Option<usize>,
    vrchat_friend_filter: String,
    /// Unified image cache: cache_key → TextureHandle (thumbnails + profile + avatar + badges)
    vrchat_image_cache: std::collections::HashMap<String, egui::TextureHandle>,
    /// Keys currently being fetched (to avoid duplicate requests)
    vrchat_image_pending: std::collections::HashSet<String>,

    // Detail view
    vrchat_detail_user: Option<crate::vrchat_api::VRChatUserDetail>,
    vrchat_detail_loading: bool,
    vrchat_detail_tab: VRChatDetailTab,
    vrchat_note_edit: String,
    vrchat_action_status: String,

    // Spotify extended state
    library_tab: LibraryTab,
    /// Search fires this long after the last keystroke.
    search_due: Option<Instant>,
    search_sent: String,
    open_playlist: Option<crate::rspotify::PlaylistInfo>,
    track_filter: String,
    covers: crate::player::Covers,
    /// List covers by URL (64 px) / playlist covers (160 px).
    cover_tex: std::collections::HashMap<String, egui::TextureHandle>,
    cover_pending: std::collections::HashSet<String>,
    now_art: Option<NowArt>,
    now_art_requested: String,
    vis_peaks: [f32; 32],
    playlists_loaded: bool,
    /// Progress-bar drag in progress (0..1).
    seek_drag: Option<f32>,

    pub spotify_search_query: String,
    pub spotify_search_results: Vec<crate::rspotify::TrackResult>,
    spotify_search_receiver: Option<std::sync::mpsc::Receiver<Vec<crate::rspotify::TrackResult>>>,
    pub spotify_search_status: String,

    pub spotify_playlists: Vec<crate::rspotify::PlaylistInfo>,
    spotify_playlists_receiver: Option<std::sync::mpsc::Receiver<Vec<crate::rspotify::PlaylistInfo>>>,
    pub spotify_playlist_tracks: Vec<crate::rspotify::TrackResult>,
    spotify_playlist_tracks_receiver: Option<std::sync::mpsc::Receiver<Vec<crate::rspotify::TrackResult>>>,

    // Media Session (Windows SMTC)
    pub media_info: Option<crate::media::MediaInfo>,
    media_update_receiver: Option<std::sync::mpsc::Receiver<Option<crate::media::MediaInfo>>>,

    // Chatbox now-playing status (template + live sender)
    chatbox: crate::chatbox::Settings,
    /// Last text sent to the chatbox ("" = cleared / nothing sent).
    chatbox_last_sent: String,
    chatbox_last_send: Instant,
}

pub struct YouTubeVideo {
    pub title: String,
    pub url: String,
}

fn unix_timestamp_now() -> u64 {
    chrono::Utc::now().timestamp().max(0) as u64
}

fn fmt_ms(ms: u64) -> String {
    let s = ms / 1000;
    format!("{:02}:{:02}", s / 60, s % 60)
}

thread_local! {
    static CURRENT_THEME: std::cell::Cell<Theme> =
        std::cell::Cell::new(ThemeId::Chocola.colors());
    /// Theme last pushed to the native title bar; re-applied only on change.
    static TITLEBAR_THEME: std::cell::Cell<Option<ThemeId>> = std::cell::Cell::new(None);
}

fn t() -> Theme {
    CURRENT_THEME.with(|c| c.get())
}

fn card_frame() -> egui::Frame {
    t().card_frame()
}

fn section_heading(text: &str) -> egui::RichText {
    egui::RichText::new(text).size(26.0).strong().color(t().text)
}

/// Per-widget animation state for the toggle switch (egui 0.27 has no
/// per-Response animation value — keep an eased f32 per widget id).
thread_local! {
    static SWITCH_ANIM: std::cell::RefCell<std::collections::HashMap<egui::Id, f32>> =
        std::cell::RefCell::new(std::collections::HashMap::new());
    static VRC_STATUS_FILTER: std::cell::Cell<&'static str> = std::cell::Cell::new("");
}

fn vrc_status_filter() -> &'static str {
    VRC_STATUS_FILTER.with(|c| c.get())
}

fn set_vrc_status_filter(v: &'static str) {
    VRC_STATUS_FILTER.with(|c| c.set(v));
}

fn lerp(a: f32, b: f32, t: f32) -> f32 {
    a + (b - a) * t
}

fn mix(c0: egui::Color32, c1: egui::Color32, t: f32) -> egui::Color32 {
    egui::Color32::from_rgb(
        (c0.r() as f32 * (1.0 - t) + c1.r() as f32 * t) as u8,
        (c0.g() as f32 * (1.0 - t) + c1.g() as f32 * t) as u8,
        (c0.b() as f32 * (1.0 - t) + c1.b() as f32 * t) as u8,
    )
}

/// A themed toggle switch: pill track + sliding knob + label.
/// Drop-in for `ui.checkbox(&mut x, "label")` — returns the widget Response.
fn switch(ui: &mut egui::Ui, on: &mut bool, text: &str) -> egui::Response {
    let th = t();
    let track_h = 20.0;
    let track_w = 36.0;
    let knob_r = 7.0;
    let gap = 8.0;

    // Layout the label once; measure it to size the widget.
    let galley = ui.ctx().fonts(|f| f.layout_job(
        egui::text::LayoutJob::single_section(
            text.to_owned(),
            egui::text::TextFormat {
                font_id: egui::FontId::proportional(14.0),
                color: th.text,
                ..Default::default()
            },
        ),
    ));
    let text_w = galley.size().x;
    let size = egui::vec2(track_w + gap + text_w, track_h);
    let (rect, mut resp) = ui.allocate_exact_size(size, egui::Sense::click());
    if resp.clicked() {
        *on = !*on;
        resp.mark_changed();
    }
    resp = resp.on_hover_cursor(egui::CursorIcon::PointingHand);
    resp.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Checkbox, text));

    // Ease the knob toward the target state (frame-rate independent).
    let target = if *on { 1.0f32 } else { 0.0f32 };
    let dt = ui.input(|i| i.unstable_dt);
    let t_now = SWITCH_ANIM.with(|m| {
        let mut m = m.borrow_mut();
        let cur = m.get(&resp.id).copied().unwrap_or(target);
        let step = 1.0 - (-10.0 * dt).exp();
        let nt = cur + (target - cur) * step;
        m.insert(resp.id, nt);
        nt
    });

    // Paint track + knob + label.
    let painter = ui.painter_at(rect);
    let track_rect = egui::Rect::from_min_size(
        egui::pos2(rect.left(), rect.center().y - track_h / 2.0),
        egui::vec2(track_w, track_h),
    );
    let track_col = mix(th.chrome, th.accent, t_now);
    painter.rect_filled(track_rect, track_h / 2.0, track_col);
    let knob_x = lerp(
        track_rect.left() + knob_r + 2.0,
        track_rect.right() - knob_r - 2.0,
        t_now,
    );
    painter.circle_filled(
        egui::pos2(knob_x, track_rect.center().y),
        knob_r,
        egui::Color32::WHITE,
    );
    painter.add(egui::epaint::Shape::galley(
        egui::pos2(track_rect.right() + gap, rect.center().y - galley.size().y / 2.0),
        galley,
        th.text,
    ));
    resp
}

/// Frame-rate independent ease toward `target`, keyed by widget id.
fn ease(ui: &egui::Ui, id: egui::Id, target: f32) -> f32 {
    let dt = ui.input(|i| i.unstable_dt).clamp(0.0, 0.05);
    SWITCH_ANIM.with(|m| {
        let mut m = m.borrow_mut();
        let cur = m.get(&id).copied().unwrap_or(target);
        let step = 1.0 - (-14.0 * dt).exp();
        let mut nt = cur + (target - cur) * step;
        if (nt - target).abs() < 0.004 {
            nt = target;
        }
        m.insert(id, nt);
        nt
    })
}

/// Sidebar row: eased fill + accent bar. Returns click response.
fn nav_row(ui: &mut egui::Ui, label: &str, selected: bool) -> egui::Response {
    let th = t();
    let (rect, resp) =
        ui.allocate_exact_size(egui::vec2(ui.available_width(), 32.0), egui::Sense::click());
    let resp = resp.on_hover_cursor(egui::CursorIcon::PointingHand);
    let hot = resp.hovered() || selected;
    let hover = ease(ui, resp.id.with("hover"), if hot { 1.0 } else { 0.0 });
    let sel = ease(ui, resp.id.with("sel"), if selected { 1.0 } else { 0.0 });
    if hover < 0.99 && hover > 0.01 || (sel - if selected { 1.0 } else { 0.0 }).abs() > 0.01 {
        ui.ctx().request_repaint();
    }

    let painter = ui.painter_at(rect);
    let alpha = ((hover * 36.0) + (sel * 56.0)).min(220.0) as u8;
    painter.rect_filled(
        rect,
        8.0,
        egui::Color32::from_rgba_unmultiplied(th.accent.r(), th.accent.g(), th.accent.b(), alpha),
    );
    let bar_h = lerp(0.0, rect.height() - 14.0, sel);
    if bar_h > 1.0 {
        let bar = egui::Rect::from_center_size(
            egui::pos2(rect.left() + 3.0, rect.center().y),
            egui::vec2(3.0, bar_h),
        );
        painter.rect_filled(bar, 2.0, th.accent);
    }
    let color = mix(th.text_dim, th.text, hover.max(sel));
    let galley = ui.ctx().fonts(|f| {
        f.layout_job(egui::text::LayoutJob::single_section(
            label.to_owned(),
            egui::text::TextFormat {
                font_id: egui::FontId::proportional(14.0),
                color,
                ..Default::default()
            },
        ))
    });
    painter.add(egui::epaint::Shape::galley(
        egui::pos2(rect.left() + 14.0, rect.center().y - galley.size().y / 2.0),
        galley,
        color,
    ));
    resp
}

fn chip(ui: &mut egui::Ui, label: &str, on: bool) -> egui::Response {
    let th = t();
    let galley = ui.ctx().fonts(|f| {
        f.layout_job(egui::text::LayoutJob::single_section(
            label.to_owned(),
            egui::text::TextFormat {
                font_id: egui::FontId::proportional(12.0),
                color: if on { th.chrome } else { th.text_dim },
                ..Default::default()
            },
        ))
    });
    let size = egui::vec2(galley.size().x + 16.0, 26.0);
    let (rect, resp) = ui.allocate_exact_size(size, egui::Sense::click());
    let resp = resp.on_hover_cursor(egui::CursorIcon::PointingHand);
    let fill = if on { th.accent } else { th.card };
    ui.painter_at(rect).rect_filled(rect, 13.0, fill);
    if !on {
        ui.painter_at(rect).rect_stroke(rect, 13.0, egui::Stroke::new(1.0, th.border));
    }
    ui.painter_at(rect).add(egui::epaint::Shape::galley(
        egui::pos2(rect.left() + 8.0, rect.center().y - galley.size().y / 2.0),
        galley,
        if on { th.chrome } else { th.text_dim },
    ));
    resp
}

fn overline(text: impl Into<String>) -> egui::RichText {
    egui::RichText::new(text.into()).size(10.0).color(t().text_muted)
}

fn label_dim(text: impl Into<String>) -> egui::RichText {
    egui::RichText::new(text.into()).size(14.0).color(t().text_dim)
}

impl Default for AppMonitor {
    fn default() -> Self {
        let (tx_request, rx_request) = mpsc::channel::<()>();
        let (tx_apps, rx_apps) = mpsc::channel::<Vec<String>>();

        thread::spawn(move || {
            while rx_request.recv().is_ok() {
                let apps = get_running_apps();
                let _ = tx_apps.send(apps);
            }
        });
        let tx_apps_auto = tx_request.clone();
        thread::spawn(move || loop {
            let _ = tx_apps_auto.send(());
            thread::sleep(Duration::from_secs(30));
        });

        let (tx_rpc_update, rx_rpc_update) = mpsc::channel::<RpcUpdate>();
        let (tx_uptime, rx_uptime) = mpsc::channel::<u64>();
        thread::spawn(move || {
            let start = Instant::now();
            loop {
                thread::sleep(Duration::from_secs(1));
                if tx_uptime.send(start.elapsed().as_secs()).is_err() {
                    break;
                }
            }
        });

        thread::spawn(move || {
            let mut app_id = "986747491649224704".to_string();
            let mut ipc = crate::discord_ipc::DiscordIpc::new(&app_id);
            let app_start_time = unix_timestamp_now();

            // Initial activity — non-blocking; retries automatically if Discord
            // isn't running yet.
            let initial = serde_json::json!({
                "state": "In the menus",
                "details": "Chocola — VRChat OSC Toolkit",
                "timestamps": { "start": app_start_time },
                "assets": { "large_image": "app_logo", "large_text": "Chocola" },
            });
            if !ipc.set_activity(initial.clone()) {
                // Asset key may not exist in the Discord app — retry without.
                let mut bare = initial;
                bare.as_object_mut().map(|a| a.remove("assets"));
                let _ = ipc.set_activity(bare);
            }

            while let Ok(upd) = rx_rpc_update.recv() {
                if upd.app_id != app_id {
                    app_id = upd.app_id.clone();
                    ipc = crate::discord_ipc::DiscordIpc::new(&app_id);
                }

                let state_c   = upd.state.clone();
                let details_c = upd.details.clone();
                let ts        = upd.world_start.unwrap_or(app_start_time);
                // Discord hard-limits every field to 128 chars; join secret via VRChat
                // deep-link regularly exceeds this and causes the entire set_activity to
                // fail silently. Send the raw location (≤128 chars) as secret instead.
                let secret_c: Option<String> = upd.join_secret.map(|s| {
                    let chars: String = s.chars().take(128).collect();
                    chars
                });

                let mut activity = serde_json::json!({
                    "state": state_c,
                    "details": details_c,
                    "instance": true,
                    "timestamps": { "start": ts },
                    "assets": { "large_image": "app_logo", "large_text": "Chocola — VRChat OSC" },
                });
                if let Some(ref s) = secret_c {
                    activity["secrets"] = serde_json::json!({ "join": s });
                }

                let mut ok = ipc.set_activity(activity.clone());
                if !ok {
                    // Discord rejected the activity — the most common cause is an
                    // asset key that doesn't exist in the Discord app. Retry once
                    // without assets so presence still shows.
                    println!("[DiscordRPC] Retrying without assets…");
                    activity.as_object_mut().map(|a| a.remove("assets"));
                    ok = ipc.set_activity(activity);
                }
                if !ok {
                    println!("[DiscordRPC] update not delivered (Discord closed?) — will retry");
                }
            }
        });

        let (spotify_update_sender, spotify_update_receiver) = std::sync::mpsc::channel();
        let sender_clone = spotify_update_sender.clone();
        std::thread::spawn(move || {
            let rt = tokio::runtime::Runtime::new().unwrap();
            loop {
                let now_playing = rt.block_on(crate::rspotify::get_current_spotify_song());
                let _ = sender_clone.send(now_playing);
                std::thread::sleep(std::time::Duration::from_secs(2));
            }
        });

        let (ytdl_status_sender, ytdl_status_receiver) = std::sync::mpsc::channel();

        // Media Session polling thread (every 2 s)
        let (media_sender, media_receiver) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            loop {
                let info = crate::media::get_current_media();
                let _ = media_sender.send(info);
                std::thread::sleep(std::time::Duration::from_secs(2));
            }
        });

        // VRChat presence is polled by the API worker (VRCX-style) — no log parsing.

        // VRChat friend manager worker
        let (vrc_cmd_tx, vrc_cmd_rx) = std::sync::mpsc::channel::<crate::vrchat_api::VRChatCommand>();
        let (vrc_evt_tx, vrc_evt_rx) = std::sync::mpsc::channel::<crate::vrchat_api::VRChatEvent>();
        crate::vrchat_api::spawn_worker(vrc_cmd_rx, vrc_evt_tx);

        let (weather_result_sender, weather_result_receiver) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let rt = tokio::runtime::Runtime::new().unwrap();
            loop {
                let api_key = crate::secrets::get(crate::secrets::WEATHER_API_KEY);
                let result = rt.block_on(crate::weather::get_weather_for_current_location(api_key));
                let _ = weather_result_sender.send(result);
                std::thread::sleep(std::time::Duration::from_secs(10));
            }
        });

        // Spotify: try to restore an existing cached session on startup so the
        // user doesn't have to click "Authenticate" every launch.
        std::thread::spawn(|| {
            crate::rspotify::try_restore_spotify_from_cache_blocking();
        });

        Self {
            custom_text: String::new(),
            app_list: get_running_apps(),
            joystick_pos: egui::Vec2::ZERO,
            speed_multiplier: 1.0,
            clock_enabled: false,
            last_clock_send: Instant::now(),

            discord_app_id_input: crate::secrets::get(crate::secrets::DISCORD_APP_ID)
                .filter(|s| !s.is_empty())
                .unwrap_or_else(|| "986747491649224704".to_string()),

            app_list_sender: tx_request,
            app_list_receiver: rx_apps,

            rpc_update_sender: tx_rpc_update,

            uptime_receiver: rx_uptime,
            uptime_seconds: 0,

            send_all_sender: None,

            last_joystick_send: Instant::now(),
            last_joystick_pos: egui::Vec2::ZERO,

            last_discord_update: Instant::now(),

            selected_section: MenuSection::Home,

            spotify_authenticated: false,

            spotify_now_playing: None,
            spotify_polled_at: Instant::now(),
            media_polled_at: Instant::now(),
            spotify_update_receiver: Some(spotify_update_receiver),

            youtube_url: String::new(),
            ytdl_status: String::new(),
            ytdl_status_sender: Some(ytdl_status_sender),
            ytdl_status_receiver: Some(ytdl_status_receiver),

            yt_search_query: String::new(),
            yt_search_results: Vec::new(),
            yt_search_status: String::new(),
            yt_search_result_receiver: None,

            weather_location: String::from("Unknown"),
            weather_temp: None,
            weather_status: String::from("Loading..."),
            last_weather_update: Instant::now()
                .checked_sub(Duration::from_secs(3600))
                .unwrap_or_else(Instant::now),
            weather_api_key_input: crate::secrets::get(crate::secrets::WEATHER_API_KEY).unwrap_or_default(),
            weather_result_receiver: Some(weather_result_receiver),

            weather_osc_enabled: false,
            show_spotify_auth_modal: false,
            spotify_auth_code_input: String::new(),
            spotify_client_id: crate::secrets::get(crate::secrets::SPOTIFY_CLIENT_ID)
                .unwrap_or_default(),
            spotify_client_secret: crate::secrets::get(crate::secrets::SPOTIFY_CLIENT_SECRET)
                .unwrap_or_default(),
            spotify_redirect_uri: crate::secrets::get(crate::secrets::SPOTIFY_REDIRECT_URI)
                .unwrap_or_else(|| "http://127.0.0.1:8000/callback".to_string()),

            fonts_loaded: false,
            theme_id: ThemeId::load_saved(),
            chocola_avatar: None,
            vrchat_log_sample: Vec::new(),

            vrchat_world: String::from("Not in world"),
            vrchat_instance_id: String::new(),
            vrchat_instance_type: String::new(),
            vrchat_current_location: String::new(),
            vrchat_world_group_name: None,
            vrchat_world_entered_at: None,

            vrchat_user_state: String::new(),
            vrchat_status: String::new(),
            vrchat_status_description: String::new(),
            vrchat_last_activity: String::new(),
            vrchat_last_platform: String::new(),

            vrchat_vrc_username: String::new(),
            vrchat_vrc_password: String::new(),
            vrchat_vrc_2fa_code: String::new(),
            vrchat_vrc_2fa_method: String::new(),
            vrchat_vrc_display_name: String::new(),
            vrchat_vrc_logged_in: false,
            vrchat_vrc_needs_2fa: false,

            vrchat_vrc_login_status: String::new(),
            vrchat_vrc_friends: Vec::new(),
            vrchat_vrc_cmd_sender: vrc_cmd_tx,
            vrchat_vrc_event_receiver: vrc_evt_rx,
            vrchat_selected_friend: None,
            vrchat_friend_filter: String::new(),
            vrchat_image_cache: std::collections::HashMap::new(),
            vrchat_image_pending: std::collections::HashSet::new(),

            vrchat_detail_user: None,
            vrchat_detail_loading: false,
            vrchat_detail_tab: VRChatDetailTab::Info,
            vrchat_note_edit: String::new(),
            vrchat_action_status: String::new(),

            library_tab: LibraryTab::Search,
            search_due: None,
            search_sent: String::new(),
            open_playlist: None,
            track_filter: String::new(),
            covers: crate::player::Covers::new(),
            cover_tex: std::collections::HashMap::new(),
            cover_pending: std::collections::HashSet::new(),
            now_art: None,
            now_art_requested: String::new(),
            vis_peaks: [0.0; 32],
            playlists_loaded: false,
            seek_drag: None,
            spotify_search_query: String::new(),
            spotify_search_results: Vec::new(),
            spotify_search_receiver: None,
            spotify_search_status: String::new(),
            spotify_playlists: Vec::new(),
            spotify_playlists_receiver: None,
            spotify_playlist_tracks: Vec::new(),
            spotify_playlist_tracks_receiver: None,

            media_info: None,
            media_update_receiver: Some(media_receiver),
            chatbox: crate::chatbox::Settings::load(),
            chatbox_last_sent: String::new(),
            chatbox_last_send: Instant::now()
                .checked_sub(Duration::from_secs(60))
                .unwrap_or_else(Instant::now),

        }
    }
}


impl eframe::App for AppMonitor {
    fn update(&mut self, ctx: &egui::Context, frame: &mut eframe::Frame) {
        // Load fonts once
        if !self.fonts_loaded {
            let mut fonts = egui::FontDefinitions::default();
            let inter = crate::assets::read_asset(
                "fonts/extras/ttf/Inter-Regular.ttf",
                crate::assets::INTER_TTF,
            );
            fonts.font_data.insert(
                "inter".to_owned(),
                egui::FontData::from_owned(inter).into(),
            );
            fonts
                .families
                .entry(egui::FontFamily::Proportional)
                .or_default()
                .insert(0, "inter".to_owned());
            fonts
                .families
                .entry(egui::FontFamily::Monospace)
                .or_default()
                .push("inter".to_owned());
            println!("✅ Inter font loaded.");

            let nerd = crate::assets::read_asset(
                "fonts/FiraCodeNerdFont-Regular.ttf",
                crate::assets::NERD_TTF,
            );
            fonts.font_data.insert(
                "nerd".to_owned(),
                egui::FontData::from_owned(nerd).into(),
            );
            fonts
                .families
                .entry(egui::FontFamily::Proportional)
                .or_default()
                .push("nerd".to_owned());
            fonts
                .families
                .entry(egui::FontFamily::Monospace)
                .or_default()
                .push("nerd".to_owned());
            println!("✅ Nerd Font (icons) loaded.");
            ctx.set_fonts(fonts);
            self.fonts_loaded = true;
        }

        // If the startup Spotify restore succeeded, reflect that in the UI.
        if !self.spotify_authenticated
            && crate::rspotify::SPOTIFY_AUTH_STATE.load(std::sync::atomic::Ordering::Relaxed)
                == 1
        {
            self.spotify_authenticated = true;
        }

        CURRENT_THEME.with(|c| c.set(self.theme_id.colors()));
        if TITLEBAR_THEME.with(|c| c.replace(Some(self.theme_id))) != Some(self.theme_id) {
            #[cfg(windows)]
            self.theme_id.colors().apply_titlebar(frame);
        }
        let theme = t();
        theme.apply_visuals(ctx);
        crate::style::apply(ctx);

        if self.chocola_avatar.is_none() {
            let bytes = crate::assets::read_asset("chocola_icon.png", crate::assets::ICON_PNG);
            if let Ok(img) = image::load_from_memory(&bytes) {
                let rgba = img.to_rgba8();
                let color_img = egui::ColorImage::from_rgba_unmultiplied(
                    [rgba.width() as usize, rgba.height() as usize],
                    rgba.as_raw(),
                );
                self.chocola_avatar = Some(ctx.load_texture(
                    "chocola_avatar",
                    color_img,
                    egui::TextureOptions::LINEAR,
                ));
                println!("✅ Header avatar loaded (Chocola).");
            }
        }

        // --- Push overview snapshot to the SteamVR overlay ---
        {
            let now = Local::now();
            let world = match self.vrchat_world.as_str() {
                "" | "Not in world" => String::new(),
                w if self.vrchat_instance_type.is_empty() => w.to_string(),
                w => format!("{w} · {}", self.vrchat_instance_type),
            };
            crate::vr_overlay::set_overview(crate::vr_overlay::Overview {
                theme: self.theme_id,
                clock: now.format("%H:%M").to_string(),
                date: now.format("%A %-d %B").to_string(),
                weather_temp: self.weather_temp.map(|t| format!("{t:.0}°")).unwrap_or_default(),
                weather_place: self.weather_location.clone(),
                weather_desc: self.weather_status.clone(),
                track: self.current_track(),
                source: self.now_playing().map(|n| n.source).unwrap_or_default(),
                art: self.now_art.as_ref().map(|a| (a.key.clone(), a.rgba.clone())),
                world,
                user: if self.vrchat_vrc_logged_in { self.vrchat_vrc_display_name.clone() } else { String::new() },
                friends_online: self.vrchat_vrc_friends.len(),
                apps: self.app_list.clone(),
                chatbox_text: self
                    .current_track()
                    .map(|tr| crate::chatbox::render(&self.chatbox.template, &tr))
                    .unwrap_or_default(),
            });
        }

        // --- Background tasks ---
        if let Ok(uptime) = self.uptime_receiver.try_recv() {
            self.uptime_seconds = uptime;
        }
        if let Ok(new_apps) = self.app_list_receiver.try_recv() {
            self.app_list = new_apps;
        }

        // VRChat presence comes exclusively from the API worker (VRCX-style).
        // The world receiver is kept for compatibility but no longer polled.

        // VRChat friend manager events
        while let Ok(event) = self.vrchat_vrc_event_receiver.try_recv() {
            use crate::vrchat_api::VRChatEvent;
            match event {
                VRChatEvent::LoginSuccess { display_name } => {
                    self.vrchat_vrc_logged_in = true;
                    self.vrchat_vrc_needs_2fa = false;
                    self.vrchat_vrc_display_name = display_name;
                    self.vrchat_vrc_login_status = String::new();
                }
                VRChatEvent::Needs2FA { method } => {
                    self.vrchat_vrc_needs_2fa = true;
                    self.vrchat_vrc_2fa_method = method.clone();
                    self.vrchat_vrc_login_status = if method == "emailOtp" {
                        "Check your email for a code.".to_string()
                    } else {
                        "Enter your authenticator code.".to_string()
                    };
                }
                VRChatEvent::AuthError(e) => {
                    self.vrchat_vrc_login_status = format!("Login error: {}", e);
                }
                VRChatEvent::TwoFASuccess => {
                    self.vrchat_vrc_logged_in = true;
                    self.vrchat_vrc_needs_2fa = false;
                    self.vrchat_vrc_login_status = String::new();
                }
                VRChatEvent::TwoFAError(e) => {
                    self.vrchat_vrc_login_status = format!("2FA error: {}", e);
                }
                VRChatEvent::FriendsUpdate(friends) => {
                    if let Some(idx) = self.vrchat_selected_friend {
                        if idx >= friends.len() { self.vrchat_selected_friend = None; }
                    }
                    // Queue image fetches for all friends not yet cached.
                    // Prefer profilePicOverride (actual profile pic) over avatar thumbnail.
                    let to_fetch: Vec<(String, String)> = friends.iter()
                        .filter_map(|f| {
                            let key = f.cache_key();
                            let url = f.best_image_url().to_string();
                            if !url.is_empty()
                                && !self.vrchat_image_cache.contains_key(&key)
                                && !self.vrchat_image_pending.contains(&key)
                            {
                                self.vrchat_image_pending.insert(key.clone());
                                Some((url, key))
                            } else { None }
                        })
                        .collect();
                    if !to_fetch.is_empty() {
                        let _ = self.vrchat_vrc_cmd_sender.send(
                            crate::vrchat_api::VRChatCommand::FetchImages(to_fetch)
                        );
                    }
                    self.vrchat_vrc_friends = friends;
                }
                VRChatEvent::UserDetail(detail) => {
                    self.vrchat_detail_loading = false;
                    let mut to_fetch: Vec<(String, String)> = Vec::new();

                    // Profile image (profilePicOverride > avatarThumbnail)
                    let profile_key = format!("profile_{}", detail.id);
                    let profile_url = detail.profile_image_url().to_string();
                    if !profile_url.is_empty() && !self.vrchat_image_cache.contains_key(&profile_key) && !self.vrchat_image_pending.contains(&profile_key) {
                        self.vrchat_image_pending.insert(profile_key.clone());
                        to_fetch.push((profile_url, profile_key));
                    }

                    // Current avatar full image
                    let avatar_key = format!("avatar_img_{}", detail.id);
                    if !detail.avatar_image_url.is_empty() && !self.vrchat_image_cache.contains_key(&avatar_key) && !self.vrchat_image_pending.contains(&avatar_key) {
                        self.vrchat_image_pending.insert(avatar_key.clone());
                        to_fetch.push((detail.avatar_image_url.clone(), avatar_key));
                    }

                    // Badge images
                    for badge in &detail.badges {
                        if badge.badge_image_url.is_empty() { continue; }
                        let badge_key = format!("badge_{}", badge.badge_id);
                        if !self.vrchat_image_cache.contains_key(&badge_key) && !self.vrchat_image_pending.contains(&badge_key) {
                            self.vrchat_image_pending.insert(badge_key.clone());
                            to_fetch.push((badge.badge_image_url.clone(), badge_key));
                        }
                    }

                    if !to_fetch.is_empty() {
                        let _ = self.vrchat_vrc_cmd_sender.send(
                            crate::vrchat_api::VRChatCommand::FetchImages(to_fetch)
                        );
                    }

                    self.vrchat_note_edit = detail.note.clone();
                    self.vrchat_detail_user = Some(*detail);
                }
                VRChatEvent::ImageFetched { key, data } => {
                    self.vrchat_image_pending.remove(&key);
                    if let Ok((rgba, w, h)) = data {
                        // Pixels arrive pre-decoded and pre-resized from the
                        // worker thread — just upload the texture (fast).
                        let ci = egui::ColorImage::from_rgba_unmultiplied(
                            [w as usize, h as usize],
                            &rgba,
                        );
                        let tex = ctx.load_texture(
                            format!("vrc_{}", key),
                            ci,
                            egui::TextureOptions::LINEAR,
                        );
                        self.vrchat_image_cache.insert(key, tex);
                    }
                }
                VRChatEvent::AvatarCloneResult(result) => {
                    self.vrchat_action_status = match result {
                        Ok(id) => format!("Avatar cloned! New ID: {}", id),
                        Err(e) => format!("Clone failed: {}", e),
                    };
                }
                VRChatEvent::AvatarSelectResult(result) => {
                    self.vrchat_action_status = match result {
                        Ok(()) => "Avatar selected!".to_string(),
                        Err(e) => format!("Select failed: {}", e),
                    };
                }
                VRChatEvent::NoteUpdated => {
                    self.vrchat_action_status = "Note saved.".to_string();
                }
                VRChatEvent::LocationUpdate {
                    world_name,
                    world_id: _,
                    instance_id,
                    instance_type,
                    group_name,
                    full_location,
                    user_state,
                    status,
                    status_description,
                    last_activity,
                    last_platform,
                } => {
                    // VRCX-style: the API is the single source of truth for presence.
                    // No log parsing — /auth/user reports location, state, status, etc.
                    let state_changed = self.vrchat_user_state != user_state
                        || self.vrchat_status != status
                        || self.vrchat_status_description != status_description;
                    self.vrchat_user_state = user_state;
                    self.vrchat_status = status;
                    self.vrchat_status_description = status_description;
                    self.vrchat_last_activity = last_activity;
                    self.vrchat_last_platform = last_platform;

                    let new_world = if world_name.is_empty() {
                        "Not in world".to_string()
                    } else {
                        world_name
                    };

                    if new_world != self.vrchat_world {
                        self.vrchat_world_entered_at = if new_world != "Not in world" {
                            Some(unix_timestamp_now())
                        } else {
                            None
                        };
                        self.vrchat_world = new_world;
                        self.vrchat_instance_id = instance_id;
                        self.vrchat_instance_type = instance_type;
                        self.vrchat_current_location = full_location;
                        self.vrchat_world_group_name = group_name;
                        self.send_rpc_update();
                        self.last_discord_update = Instant::now();
                    } else {
                        // Same world — refresh instance details + group name
                        if !instance_id.is_empty() {
                            self.vrchat_instance_id = instance_id;
                        }
                        if !instance_type.is_empty() {
                            self.vrchat_instance_type = instance_type;
                        }
                        if !full_location.is_empty() {
                            self.vrchat_current_location = full_location;
                        }
                        if group_name.is_some() && self.vrchat_world_group_name != group_name {
                            self.vrchat_world_group_name = group_name;
                            self.send_rpc_update();
                            self.last_discord_update = Instant::now();
                        }
                        // Online/offline/status changed without a world change —
                        // push an RPC update immediately (VRCX-style freshness).
                        if state_changed {

                            self.last_discord_update = Instant::now();
                        }
                    }
                }
            }
        }

        let now = Instant::now();
        if now.duration_since(self.last_discord_update) >= Duration::from_secs(15) {
            self.send_rpc_update();
            self.last_discord_update = now;
        }

        if let Some(receiver) = &self.spotify_update_receiver {
            if let Ok(new_now_playing) = receiver.try_recv() {
                self.spotify_now_playing = new_now_playing;
                self.spotify_polled_at = Instant::now();
            }
        }
        self.sync_covers(ctx);
        self.tick_search();

        // Spotify search results
        if let Some(rx) = &self.spotify_search_receiver {
            if let Ok(results) = rx.try_recv() {
                self.spotify_search_results = results;
                self.spotify_search_receiver = None;
                self.spotify_search_status.clear();
            }
        }

        // Playlists list
        if let Some(rx) = &self.spotify_playlists_receiver {
            if let Ok(list) = rx.try_recv() {
                self.spotify_playlists = list;
                self.spotify_playlists_receiver = None;
            }
        }

        // Playlist tracks
        if let Some(rx) = &self.spotify_playlist_tracks_receiver {
            if let Ok(tracks) = rx.try_recv() {
                self.spotify_playlist_tracks = tracks;
                self.spotify_playlist_tracks_receiver = None;
            }
        }

        if let Some(receiver) = &self.ytdl_status_receiver {
            if let Ok(msg) = receiver.try_recv() {
                self.ytdl_status = msg;
            }
        }

        if let Some(receiver) = &self.weather_result_receiver {
            while let Ok(result) = receiver.try_recv() {
                match result {
                    Ok(weather) => {
                        self.weather_location = weather.location;
                        self.weather_temp = weather.temp;
                        self.weather_status = weather.status;
                        if self.weather_osc_enabled {
                            self.send_weather_osc();
                        }
                    }
                    Err(e) => {
                        self.weather_status = format!("Error: {}", e);
                        self.weather_location = "Unknown".to_string();
                        self.weather_temp = None;
                    }
                }
                self.last_weather_update = Instant::now();
            }
        }

        // Media Session updates
        if let Some(rx) = &self.media_update_receiver {
            if let Ok(info) = rx.try_recv() {
                self.media_info = info;
                self.media_polled_at = Instant::now();
            }
        }

        self.tick_live_chatbox();

        // ── Top panel ─────────────────────────────────────────────────────────
        egui::TopBottomPanel::top("top_panel")
            .min_height(56.0)
            .frame(
                egui::Frame::none()
                    .fill(theme.chrome)
                    .inner_margin(egui::Margin::symmetric(18.0, 10.0))
                    .stroke(egui::Stroke::new(1.0, theme.border)),
            )
            .show(ctx, |ui| {
                ui.horizontal(|ui| {
                    if let Some(tex) = &self.chocola_avatar {
                        ui.add(
                            egui::Image::new(tex)
                                .max_size(egui::vec2(36.0, 36.0))
                                .rounding(egui::Rounding::same(12.0)),
                        );
                        ui.add_space(8.0);
                    }
                    ui.vertical(|ui| {
                        ui.add_space(2.0);
                        ui.label(
                            egui::RichText::new("Chocola")
                                .size(18.0)
                                .strong()
                                .color(theme.text),
                        );
                        ui.label(
                            egui::RichText::new("VRChat OSC Toolkit")
                                .size(11.0)
                                .color(theme.text_muted),
                        );
                    });

                    // ── VRCX-style presence pill ──────────────────────────────
                    // VRChat API: `state` is "online"/"offline"; `status` is
                    // "active" (in game) | "join me" | "ask me" | "busy" | "offline".
                    let in_game = self.vrchat_status == "active";
                    let (pill_text, pill_color) = if self.vrchat_world != "Not in world" && !self.vrchat_world.is_empty() {
                        (format!("󰋎  {}", self.vrchat_world), egui::Color32::from_rgb(30, 215, 96))
                    } else if in_game {
                        ("󰋎  In VRChat".to_string(), egui::Color32::from_rgb(30, 215, 96))
                    } else if self.vrchat_user_state == "online" {
                        ("󰋎  On website".to_string(), egui::Color32::from_rgb(255, 180, 60))
                    } else {
                        ("󰋎  Offline".to_string(), t().text_muted)
                    };
                    ui.add_space(8.0);
                    let (dot, _) = ui.allocate_exact_size(egui::vec2(10.0, 18.0), egui::Sense::hover());
                    ui.painter().circle_filled(dot.center(), 6.0, pill_color.gamma_multiply(0.25));
                    ui.painter().circle_filled(dot.center(), 3.5, pill_color);
                    ui.label(
                        egui::RichText::new(&pill_text)
                            .size(12.5)
                            .color(t().text_dim),
                    );

                    ui.with_layout(
                        egui::Layout::right_to_left(egui::Align::Center),
                        |ui| {
                            let h = self.uptime_seconds / 3600;
                            let m = (self.uptime_seconds % 3600) / 60;
                            let s = self.uptime_seconds % 60;
                            ui.label(
                                egui::RichText::new(format!("{:02}:{:02}:{:02}", h, m, s))
                                    .size(12.5)
                                    .monospace()
                                    .color(theme.text_dim),
                            );
                            ui.label(
                                egui::RichText::new("󰔟")
                                    .size(13.0)
                                    .color(theme.text_muted),
                            );
                        },
                    );
                });
            });

        // ── Left nav panel ────────────────────────────────────────────────────
        egui::SidePanel::left("side_panel")
            .resizable(false)
            .exact_width(196.0)
            .frame(
                egui::Frame::none()
                    .fill(theme.chrome)
                    .inner_margin(egui::Margin::symmetric(10.0, 14.0))
                    .stroke(egui::Stroke::NONE),
            )
            .show(ctx, |ui| {
                // Tight, uniform row pitch (row 32 + 2) so every group fits.
                ui.spacing_mut().item_spacing.y = 2.0;
                let nav_to = |ui: &mut egui::Ui, section: MenuSection, current: &mut MenuSection| {
                    let label = format!("{}  {}", section.icon(), section.title());
                    if nav_row(ui, &label, *current == section).clicked() {
                        *current = section;
                    }
                };

                // Settings pinned to the bottom; groups scroll above it.
                egui::TopBottomPanel::bottom("nav_footer")
                    .frame(egui::Frame::none().inner_margin(egui::Margin { top: 8.0, ..Default::default() }))
                    .show_separator_line(true)
                    .show_inside(ui, |ui| {
                        ui.with_layout(egui::Layout::top_down_justified(egui::Align::LEFT), |ui| {
                            nav_to(ui, MenuSection::Settings, &mut self.selected_section);
                        });
                    });

                egui::ScrollArea::vertical()
                    .auto_shrink([false, false])
                    .show(ui, |ui| {
                        ui.with_layout(egui::Layout::top_down_justified(egui::Align::LEFT), |ui| {
                            for (group, sections) in NAV_GROUPS {
                                if !group.is_empty() {
                                    ui.add_space(10.0);
                                    ui.horizontal(|ui| {
                                        ui.add_space(14.0);
                                        ui.label(overline(*group));
                                    });
                                    ui.add_space(2.0);
                                }
                                for section in *sections {
                                    nav_to(ui, *section, &mut self.selected_section);
                                }
                            }
                        });
                    });
            });

        // ── Central content panel ─────────────────────────────────────────────
        egui::CentralPanel::default()
            .frame(
                egui::Frame::none()
                    .fill(theme.content)
                    .inner_margin(egui::Margin::symmetric(28.0, 22.0)),
            )
            .show(ctx, |ui| {
                // Each page gets its own id scope so scroll offsets and other
                // widget state don't leak from one page to the next.
                let section = self.selected_section;
                // Readable line lengths on wide / maximized windows.
                ui.set_max_width(ui.available_width().min(1180.0));
                ui.push_id(section, |ui| match section {
                    MenuSection::Chatbox => self.chatbox_page(ui),
                    MenuSection::Playspace => playspace_page(ui),
                    MenuSection::Home => self.home_page(ui),
                    MenuSection::Settings => self.settings_page(ui),

                    // ── Shader Audio ─────────────────────────────────────────
                    MenuSection::ShaderAudio => {
                        ui.label(section_heading(MenuSection::ShaderAudio.title()));
                        ui.add_space(2.0);
                        ui.label(label_dim("Captures desktop audio (Spotify, YouTube, games) and drives your avatar's shader over OSC."));
                        ui.add_space(10.0);

                        egui::ScrollArea::vertical()
                            .auto_shrink([false, false])
                            .show(ui, |ui| {
                                card_frame().show(ui, |ui| {
                                    ui.label(overline("CAPTURE"));
                                    ui.add_space(4.0);
                                    let mut on = crate::loopback::ENABLED.load(std::sync::atomic::Ordering::Relaxed);
                                    if switch(ui, &mut on, "Send desktop audio to avatar").changed() {
                                        crate::loopback::set_enabled(on);
                                    }
                                    ui.add_space(4.0);
                                    ui.label(label_dim(crate::loopback::ui_status()));
                                });
                                ui.add_space(10.0);

                                card_frame().show(ui, |ui| {
                                    ui.label(overline("AUDIO DEVICE"));
                                    ui.add_space(4.0);
                                    let current_id = crate::loopback::get_device_id();
                                    let devices = crate::loopback::enumerate_devices();
                                    let mut selected = 0usize;
                                    let labels: Vec<String> = devices.iter().enumerate().map(|(i, d)| {
                                        if d.is_default { selected = i; }
                                        let marker = if d.is_default { " (default)" } else { "" };
                                        let kind = if d.capture { "  ·  mix" } else { "  ·  out" };
                                        format!("{}{}{}", d.name, marker, kind)
                                    }).collect();
                                    if labels.is_empty() {
                                        ui.label(label_dim("No audio devices found"));
                                    } else {
                                        if !current_id.is_empty() {
                                            for (i, d) in devices.iter().enumerate() {
                                                if d.id == current_id { selected = i; break; }
                                            }
                                        }
                                        let mut choice = selected;
                                        egui::ComboBox::from_id_source("audio_device_combo")
                                            .selected_text(labels.get(choice).map(|s| s.as_str()).unwrap_or("Default"))
                                            .show_ui(ui, |ui| {
                                                for (i, label) in labels.iter().enumerate() {
                                                    ui.selectable_value(&mut choice, i, label);
                                                }
                                            });
                                        if choice != selected {
                                            if let Some(d) = devices.get(choice) {
                                                crate::loopback::set_device_id(&d.id);
                                            }
                                        }
                                        ui.add_space(4.0);
                                        if !current_id.is_empty() && ui.small_button("Reset to default device").clicked() {
                                            crate::loopback::set_device_id("");
                                        }
                                    }
                                    ui.add_space(8.0);
                                    ui.label(overline("LEVEL"));
                                    ui.add_space(4.0);
                                    let level = crate::loopback::current_level();
                                    ui.label(label_dim(format!("Level  {:.0}%", level * 100.0)));
                                    let (rect, _) = ui.allocate_exact_size(egui::vec2(ui.available_width(), 10.0), egui::Sense::hover());
                                    ui.painter().rect_filled(rect, 4.0, theme.chrome);
                                    let mut fill = rect;
                                    fill.max.x = fill.min.x + fill.width() * level;
                                    ui.painter().rect_filled(fill, 4.0, theme.accent);
                                });
                                ui.add_space(10.0);

                                card_frame().show(ui, |ui| {
                                    ui.label(overline("REACTIVITY PRESET"));
                                    ui.add_space(4.0);
                                    let names = crate::loopback::preset_names();
                                    let mut p = crate::loopback::current_preset();
                                    let mut pick = p.name.clone();
                                    egui::ComboBox::from_id_source("shader_preset_combo")
                                        .selected_text(pick.clone())
                                        .show_ui(ui, |ui| {
                                            for n in &names {
                                                ui.selectable_value(&mut pick, n.clone(), n);
                                            }
                                        });
                                    if pick != p.name {
                                        crate::loopback::apply_preset_by_name(&pick);
                                        p = crate::loopback::current_preset();
                                    }
                                    ui.add_space(6.0);
                                    let mut edited = false;
                                    egui::Grid::new("shader_preset_grid")
                                        .num_columns(2)
                                        .spacing([8.0, 4.0])
                                        .show(ui, |ui| {
                                            ui.label(label_dim("Gain"));
                                            edited |= ui.add(egui::Slider::new(&mut p.gain, 1.0..=10.0)).changed();
                                            ui.end_row();
                                            ui.label(label_dim("Attack ms"));
                                            edited |= ui.add(egui::Slider::new(&mut p.attack_ms, 2.0..=200.0).logarithmic(true)).changed();
                                            ui.end_row();
                                            ui.label(label_dim("Release ms"));
                                            edited |= ui.add(egui::Slider::new(&mut p.release_ms, 40.0..=1000.0).logarithmic(true)).changed();
                                            ui.end_row();
                                            ui.label(label_dim("Bass"));
                                            edited |= ui.add(egui::Slider::new(&mut p.bass, 0.0..=2.0)).changed();
                                            ui.end_row();
                                            ui.label(label_dim("Low mid"));
                                            edited |= ui.add(egui::Slider::new(&mut p.low_mid, 0.0..=2.0)).changed();
                                            ui.end_row();
                                            ui.label(label_dim("High mid"));
                                            edited |= ui.add(egui::Slider::new(&mut p.high_mid, 0.0..=2.0)).changed();
                                            ui.end_row();
                                            ui.label(label_dim("Treble"));
                                            edited |= ui.add(egui::Slider::new(&mut p.treble, 0.0..=2.0)).changed();
                                            ui.end_row();
                                        });
                                    if edited {
                                        crate::loopback::edit_preset_values(&p);
                                    }
                                    ui.add_space(4.0);
                                    ui.horizontal(|ui| {
                                        let mut name = crate::loopback::get_save_name();
                                        ui.label(label_dim("Save as:"));
                                        let resp = ui.add(egui::TextEdit::singleline(&mut name).desired_width(110.0));
                                        if resp.changed() {
                                            crate::loopback::set_save_name(&name);
                                        }
                                        if ui.button("Save preset").clicked() {
                                            let n = name.trim().to_string();
                                            if !n.is_empty() {
                                                crate::loopback::save_user_preset(&n, &p);
                                            }
                                        }
                                        if crate::loopback::is_user_preset(&p.name) && ui.button("Delete preset").clicked() {
                                            crate::loopback::delete_user_preset(&p.name);
                                        }
                                    });
                                });
                                ui.add_space(10.0);

                                card_frame().show(ui, |ui| {
                                    ui.label(overline("VISUALIZER"));
                                    ui.add_space(6.0);
                                    // Live spectrum: 32 log-spaced bars, theme gradient.
                                    let spec = crate::loopback::spectrum();
                                    let bar_w = 5.0;
                                    let gap_w = 2.0;
                                    let total_w = ui.available_width();
                                    let h = 64.0;
                                    let (rect, _) = ui.allocate_exact_size(
                                        egui::vec2(total_w, h + 14.0),
                                        egui::Sense::hover(),
                                    );
                                    let painter = ui.painter_at(rect);
                                    let mut x = rect.left() + 2.0;
                                    for (i, &v) in spec.iter().enumerate() {
                                        let bh = (v * h).clamp(2.0, h);
                                        let bar = egui::Rect::from_min_max(
                                            egui::pos2(x, rect.bottom() - 14.0 - bh),
                                            egui::pos2(x + bar_w, rect.bottom() - 14.0),
                                        );
                                        // Accent → accent_light gradient by height.
                                        let col = {
                                            let a = theme.accent;
                                            let b = theme.accent_light;
                                            egui::Color32::from_rgb(
                                                (a.r() as f32 + (b.r() as f32 - a.r() as f32) * v) as u8,
                                                (a.g() as f32 + (b.g() as f32 - a.g() as f32) * v) as u8,
                                                (a.b() as f32 + (b.b() as f32 - a.b() as f32) * v) as u8,
                                            )
                                        };
                                        painter.rect_filled(bar, 1.5, col);
                                        x += bar_w + gap_w;
                                        let _ = i;
                                        if x > rect.right() - bar_w {
                                            break;
                                        }
                                    }
                                    // Frequency axis hint.
                                    painter.text(
                                        egui::pos2(rect.left() + 2.0, rect.bottom() - 10.0),
                                        egui::Align2::LEFT_BOTTOM,
                                        "20 Hz",
                                        egui::FontId::proportional(9.0),
                                        theme.text_muted,
                                    );
                                    painter.text(
                                        egui::pos2(rect.right() - 2.0, rect.bottom() - 10.0),
                                        egui::Align2::RIGHT_BOTTOM,
                                        "20 kHz",
                                        egui::FontId::proportional(9.0),
                                        theme.text_muted,
                                    );
                                    ui.add_space(6.0);
                                    // Per-band meters: what's actually being sent.
                                    let bands = crate::loopback::band_out();
                                    let names = ["Bass", "Low mid", "High mid", "Treble"];
                                    for (b, name) in names.iter().enumerate() {
                                        ui.horizontal(|ui| {
                                            ui.label(label_dim(format!("{: >9}", name)));
                                            let (r, _) = ui.allocate_exact_size(
                                                egui::vec2(ui.available_width() - 44.0, 8.0),
                                                egui::Sense::hover(),
                                            );
                                            let painter = ui.painter_at(r);
                                            painter.rect_filled(r, 3.0, theme.chrome);
                                            let mut fill = r;
                                            fill.max.x = fill.min.x + fill.width() * bands[b];
                                            painter.rect_filled(fill, 3.0, theme.accent);
                                        });
                                    }
                                });
                                ui.add_space(10.0);

                                card_frame().show(ui, |ui| {
                                    ui.label(overline("AUTO TUNE"));
                                    ui.add_space(4.0);
                                    ui.label(label_dim(
                                        "Learns the audio that's playing and continuously adjusts gain + band balance for the best drive. Locks when converged.",
                                    ));
                                    ui.add_space(6.0);
                                    let mut at = crate::loopback::autotune_on();
                                    if switch(ui, &mut at, "Auto Tune — adapt to the music").changed() {
                                        crate::loopback::set_autotune(at);
                                    }
                                    if crate::loopback::autotune_on() {
                                        let (g, m) = crate::loopback::autotune_values();
                                        let locked = crate::loopback::autotune_locked();
                                        ui.add_space(4.0);
                                        let state = if locked {
                                            "Locked — converged. Toggle off/on to re-learn."
                                        } else {
                                            "Learning…"
                                        };
                                        ui.label(label_dim(format!(
                                            "{state}   master ×{m:.2}   bass ×{:.2}  low ×{:.2}  high ×{:.2}  treble ×{:.2}",
                                            g[0], g[1], g[2], g[3]
                                        )));
                                        if ui.button("Bake into preset").clicked() {
                                            crate::loopback::bake_autotune();
                                        }
                                    }
                                });
                                ui.add_space(10.0);

                                card_frame().show(ui, |ui| {
                                    ui.label(overline("VRCHAT FEEDBACK"));
                                    ui.add_space(4.0);
                                    let echo = crate::loopback::feedback_recent(4000);
                                    let (dot, txt) = if echo {
                                        (egui::Color32::from_rgb(60, 220, 120), "VRChat is receiving OSC — params live")
                                    } else {
                                        (egui::Color32::from_rgb(230, 90, 90), "No OSC echo — check VRChat OSC enabled / avatar loaded")
                                    };
                                    ui.horizontal(|ui| {
                                        let (drect, _) = ui.allocate_exact_size(egui::vec2(8.0, 8.0), egui::Sense::hover());
                                        ui.painter().circle_filled(drect.center(), 4.0, dot);
                                        ui.label(label_dim(txt));
                                    });
                                    ui.add_space(4.0);
                                    let mut echoed: Vec<String> = Vec::new();
                                    for key in ["ChocolaAmp", "audioLink_amplitude", "Bass", "LowMid", "HighMid", "Treble"] {
                                        if let Some(v) = crate::loopback::feedback_value(&format!("/avatar/parameters/{key}")) {
                                            echoed.push(format!("{key}={v:.2}"));
                                        }
                                    }
                                    if echoed.is_empty() {
                                        ui.label(label_dim("Echoed params: none yet"));
                                    } else {
                                        ui.label(label_dim(format!("Echoed: {}", echoed.join("  "))));
                                    }
                                    ui.add_space(8.0);
                                    ui.label(overline("HOW IT WORKS"));
                                    ui.add_space(4.0);
                                    ui.label(label_dim("OSC params: ChocolaAmp, audioLink_amplitude, audioLink_volume, Bass/LowMid/HighMid/Treble"));
                                    ui.label(label_dim("Auto mode: AudioLink worlds use the world's music. Everywhere else, ChocolaAmp drives the Voice path (FX blend tree)."));
                                    ui.label(label_dim("Setup: Unity → Tools/Aayuri/Chocola Audio Bridge → Install Connector → upload → VRChat OSC On."));
                                });
                            });
                    }

                    // ── Apps ──────────────────────────────────────────────────
                    MenuSection::Apps => {
                        ui.label(section_heading(MenuSection::Apps.title()));
                        ui.add_space(2.0);
                        ui.label(label_dim("Apps running on this PC — send them to VRChat."));
                        ui.add_space(10.0);

                        card_frame().show(ui, |ui| {
                            ui.horizontal(|ui| {
                                if ui.button("󰑓  Refresh").clicked() {
                                    let _ = self.app_list_sender.send(());
                                }
                                if ui.button("󰄬  Send All to VRChat").clicked() {
                                    let apps_clone = self.app_list.clone();
                                    let (tx_send, rx_stop) = std::sync::mpsc::channel::<()>();
                                    self.send_all_sender = Some(tx_send);
                                    std::thread::spawn(move || {
                                        for app in apps_clone {
                                            if rx_stop.try_recv().is_ok() { break; }
                                            send_message_to_chat(&format!("Running: {}", app));
                                            std::thread::sleep(std::time::Duration::from_millis(100));
                                        }
                                    });
                                }
                            });
                            ui.add_space(8.0);
                            egui::ScrollArea::vertical().max_height(180.0).show(ui, |ui| {
                                for app in &self.app_list {
                                    ui.label(
                                        egui::RichText::new(format!("  {}", app))
                                            .size(13.0)
                                            .color(t().accent_light),
                                    );
                                }
                            });
                        });

                        ui.add_space(14.0);

                        card_frame().show(ui, |ui| {
                            ui.label(
                                overline("SEND CUSTOM MESSAGE"),
                            );
                            ui.add_space(8.0);
                            ui.horizontal(|ui| {
                                let response = ui.add(
                                    egui::TextEdit::singleline(&mut self.custom_text)
                                        .hint_text("Type a message…")
                                        .desired_width(ui.available_width() - 80.0),
                                );
                                let send_key = response.lost_focus()
                                    && ui.input(|i| i.key_pressed(egui::Key::Enter));
                                if ui.button("󰚰  Send").clicked() || send_key {
                                    send_message_to_chat(&self.custom_text);
                                }
                            });
                        });
                    }

                    // ── Joystick ──────────────────────────────────────────────
                    MenuSection::Joystick => {
                        ui.label(section_heading(MenuSection::Joystick.title()));
                        ui.add_space(2.0);

                        ui.add_space(10.0);

                        card_frame().show(ui, |ui| {
                            ui.vertical_centered(|ui| {
                                let (response, painter) =
                                    ui.allocate_painter(egui::Vec2::splat(180.0), egui::Sense::drag());
                                let center = response.rect.center();
                                let radius = 72.0;

                                // Outer ring
                                painter.circle_filled(
                                    center,
                                    radius + 2.0,
                                    t().chrome,
                                );
                                painter.circle_stroke(
                                    center,
                                    radius,
                                    egui::Stroke::new(2.0, t().accent_dim),
                                );

                                // Cross-hair guides
                                let guide_color = t().border;
                                painter.line_segment(
                                    [center - egui::vec2(radius, 0.0), center + egui::vec2(radius, 0.0)],
                                    egui::Stroke::new(1.0, guide_color),
                                );
                                painter.line_segment(
                                    [center - egui::vec2(0.0, radius), center + egui::vec2(0.0, radius)],
                                    egui::Stroke::new(1.0, guide_color),
                                );

                                if response.dragged() {
                                    let offset = response
                                        .interact_pointer_pos()
                                        .unwrap_or(center)
                                        - center;
                                    let length = offset.length();
                                    self.joystick_pos = if length > radius {
                                        offset * (radius / length)
                                    } else {
                                        offset
                                    };
                                } else if response.drag_stopped() {
                                    self.joystick_pos = egui::Vec2::ZERO;
                                }

                                let knob_pos = center + self.joystick_pos;
                                // Knob shadow
                                painter.circle_filled(
                                    knob_pos + egui::vec2(1.5, 2.0),
                                    13.0,
                                    egui::Color32::from_rgba_premultiplied(0, 0, 0, 80),
                                );
                                painter.circle_filled(
                                    knob_pos,
                                    12.0,
                                    t().accent,
                                );
                                painter.circle_stroke(
                                    knob_pos,
                                    12.0,
                                    egui::Stroke::new(1.5, t().accent_light),
                                );
                            });

                            ui.add_space(10.0);

                            ui.add(
                                egui::Slider::new(&mut self.speed_multiplier, 0.1..=10.0)
                                    .text("Speed")
                                    .logarithmic(true),
                            );

                            ui.add_space(4.0);
                            let normalized = self.joystick_pos / 72.0;
                            let scaled = normalized * self.speed_multiplier;
                            ui.label(label_dim(format!(
                                "X: {:.2}   Y: {:.2}",
                                scaled.x, scaled.y
                            )));
                        });

                        let normalized = self.joystick_pos / 72.0;
                        let scaled = normalized * self.speed_multiplier;
                        let now = Instant::now();
                        if now.duration_since(self.last_joystick_send) >= Duration::from_millis(50)
                            && (scaled - self.last_joystick_pos).length_sq() > 0.0001
                        {
                            send_osc_control("/input/Vertical", OscType::Float(scaled.y));
                            send_osc_control("/input/Horizontal", OscType::Float(scaled.x));
                            send_osc_control("/input/LookHorizontal", OscType::Float(scaled.x));
                            self.last_joystick_send = now;
                            self.last_joystick_pos = scaled;
                        }
                    }

                    // ── Spotify ───────────────────────────────────────────────
                    MenuSection::Music => self.music_page(ui),

                    // ── Clock ─────────────────────────────────────────────────
                    MenuSection::Clock => {
                        ui.label(section_heading(MenuSection::Clock.title()));
                        ui.add_space(2.0);
                        ui.label(label_dim("Sends the local time to VRChat."));
                        ui.add_space(10.0);

                        card_frame().show(ui, |ui| {
                            let time_str = Local::now().format("%H:%M:%S").to_string();
                            ui.vertical_centered(|ui| {
                                ui.label(
                                    egui::RichText::new(&time_str)
                                        .size(36.0)
                                        .strong()
                                        .color(t().accent),
                                );
                            });
                            ui.add_space(12.0);
                            switch(ui, &mut self.clock_enabled, "Send clock to VRChat chatbox every 2 s");
                            if self.clock_enabled {
                                ui.add_space(4.0);
                                ui.label(
                                    egui::RichText::new("●  Sending")
                                        .size(13.0)
                                        .color(t().accent_light),
                                );
                            }
                        });

                        if self.clock_enabled {
                            let now = Instant::now();
                            if now.duration_since(self.last_clock_send) >= Duration::from_secs(2) {
                                let time = Local::now().format("%H:%M:%S").to_string();
                                send_message_to_chat(&format!("🕒 {}", time));
                                self.last_clock_send = now;
                            }
                        }
                    }

                    // ── VRChat ───────────────────────────────────────────────
                    MenuSection::VRChat => {

                        ui.horizontal(|ui| {
                            // Back button when viewing detail
                            if self.vrchat_detail_user.is_some() || self.vrchat_detail_loading {
                                if ui.small_button("← Back").clicked() {
                                    self.vrchat_detail_user = None;
                                    self.vrchat_detail_loading = false;
                                    self.vrchat_action_status.clear();
                                }
                                ui.add_space(6.0);
                            }
                            ui.label(section_heading(MenuSection::VRChat.title()));
                            ui.add_space(2.0);
                            ui.label(label_dim("Status, friends and world presence."));
                            if self.vrchat_vrc_logged_in {
                                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                    if ui.small_button("Logout").clicked() {
                                        let _ = self.vrchat_vrc_cmd_sender.send(crate::vrchat_api::VRChatCommand::Logout);
                                        self.vrchat_vrc_logged_in = false;
                                        self.vrchat_vrc_needs_2fa = false;
                                        self.vrchat_vrc_friends.clear();
                                        self.vrchat_vrc_display_name.clear();
                                        self.vrchat_vrc_login_status.clear();
                                        self.vrchat_selected_friend = None;
                                        self.vrchat_image_cache.clear();
                                        self.vrchat_image_pending.clear();
                                        self.vrchat_detail_user = None;
                                    }
                                    if ui.small_button("󰑓 Refresh").clicked() {
                                        let _ = self.vrchat_vrc_cmd_sender.send(crate::vrchat_api::VRChatCommand::RefreshFriends);
                                    }
                                    ui.label(
                                        egui::RichText::new(format!("  {}", self.vrchat_vrc_display_name))
                                            .size(13.0)
                                            .color(t().accent_light),
                                    );
                                });
                            }
                        });
                        ui.add_space(8.0);

                        if !self.vrchat_vrc_logged_in && !self.vrchat_vrc_needs_2fa {
                            // ── Login form ─────────────────────────────────────
                            card_frame().show(ui, |ui| {
                                ui.label(egui::RichText::new("VRCHAT LOGIN").size(10.0).color(t().text_muted));
                                ui.add_space(8.0);
                                egui::Grid::new("vrc_login_grid").num_columns(2).spacing([8.0, 6.0]).show(ui, |ui| {
                                    ui.label(label_dim("Username"));
                                    ui.add(egui::TextEdit::singleline(&mut self.vrchat_vrc_username).hint_text("username or email").desired_width(240.0));
                                    ui.end_row();
                                    ui.label(label_dim("Password"));
                                    ui.add(egui::TextEdit::singleline(&mut self.vrchat_vrc_password).password(true).hint_text("password").desired_width(240.0));
                                    ui.end_row();
                                });
                                ui.add_space(8.0);
                                if ui.button("  Login to VRChat").clicked() {
                                    self.vrchat_vrc_login_status = "Logging in…".to_string();
                                    let _ = self.vrchat_vrc_cmd_sender.send(crate::vrchat_api::VRChatCommand::Login {
                                        username: self.vrchat_vrc_username.clone(),
                                        password: self.vrchat_vrc_password.clone(),
                                    });
                                }
                                if !self.vrchat_vrc_login_status.is_empty() {
                                    ui.add_space(6.0);
                                    ui.label(label_dim(&self.vrchat_vrc_login_status));
                                }
                                ui.add_space(6.0);
                                ui.label(egui::RichText::new("Your password is never stored — only the VRChat session cookie is saved so you stay logged in (like VRCX).").size(11.0).color(t().text_muted));
                            });

                        } else if self.vrchat_vrc_needs_2fa {
                            // ── 2FA form ───────────────────────────────────────
                            card_frame().show(ui, |ui| {
                                ui.label(egui::RichText::new("TWO-FACTOR AUTHENTICATION").size(10.0).color(t().text_muted));
                                ui.add_space(8.0);
                                let hint = if self.vrchat_vrc_2fa_method == "emailOtp" { "Enter the code sent to your email:" } else { "Enter your authenticator app code:" };
                                ui.label(label_dim(hint));
                                ui.add_space(4.0);
                                let resp = ui.add(egui::TextEdit::singleline(&mut self.vrchat_vrc_2fa_code).hint_text("6-digit code").desired_width(150.0));
                                let enter = resp.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
                                ui.add_space(6.0);
                                ui.horizontal(|ui| {
                                    if ui.button("Verify").clicked() || enter {
                                        self.vrchat_vrc_login_status = "Verifying…".to_string();
                                        let _ = self.vrchat_vrc_cmd_sender.send(crate::vrchat_api::VRChatCommand::Verify2FA {
                                            code: self.vrchat_vrc_2fa_code.clone(),
                                            method: self.vrchat_vrc_2fa_method.clone(),
                                        });
                                    }
                                    if ui.small_button("← Back").clicked() {
                                        self.vrchat_vrc_needs_2fa = false;
                                        self.vrchat_vrc_login_status.clear();
                                        self.vrchat_vrc_2fa_code.clear();
                                        self.vrchat_vrc_2fa_method.clear();
                                    }
                                });
                                if !self.vrchat_vrc_login_status.is_empty() {
                                    ui.add_space(6.0);
                                    ui.label(label_dim(&self.vrchat_vrc_login_status));
                                }
                            });

                        } else if self.vrchat_detail_loading {
                            // ── Loading spinner ────────────────────────────────
                            ui.vertical_centered(|ui| {
                                ui.add_space(60.0);
                                ui.spinner();
                                ui.add_space(8.0);
                                ui.label(label_dim("Loading profile…"));
                            });

                        } else if let Some(detail) = self.vrchat_detail_user.clone() {
                            // ── DETAIL VIEW ────────────────────────────────────
                            egui::ScrollArea::vertical().id_source("vrc_detail").show(ui, |ui| {
                                // ── Profile header card ─────────────────────────
                                card_frame().show(ui, |ui| {
                                    ui.horizontal(|ui| {
                                        let sc = status_color_for(&detail.status);
                                        let img_size = egui::vec2(96.0, 96.0);
                                        let profile_key = format!("profile_{}", detail.id);
                                        if let Some(tex) = self.vrchat_image_cache.get(&profile_key) {
                                            ui.image(egui::load::SizedTexture::new(tex.id(), img_size));
                                        } else {
                                            let (rect, _) = ui.allocate_exact_size(img_size, egui::Sense::hover());
                                            ui.painter().rect_filled(rect, egui::Rounding::same(10.0), t().chrome);
                                            let ch = detail.display_name.chars().next().unwrap_or('?').to_string();
                                            ui.painter().text(
                                                rect.center(),
                                                egui::Align2::CENTER_CENTER,
                                                ch,
                                                egui::FontId::proportional(40.0),
                                                t().text_muted,
                                            );
                                        }

                                        // Name + status chip (right)
                                        ui.vertical(|ui| {
                                            ui.label(
                                                egui::RichText::new(&detail.display_name)
                                                    .size(19.0)
                                                    .strong()
                                                    .color(t().text),
                                            );
                                            ui.add_space(3.0);
                                            ui.horizontal(|ui| {
                                                let (rect, _) = ui.allocate_exact_size(egui::vec2(8.0, 8.0), egui::Sense::hover());
                                                ui.painter().circle_filled(rect.center(), 4.0, sc);
                                                ui.label(label_dim(&detail.status));
                                            });
                                        });

                                    });

                                ui.add_space(10.0);

                                // ── Info / stats card ─────────────────────────

                                card_frame().show(ui, |ui| {
                                ui.horizontal(|ui| {
                                    for (tab, label) in [
                                        (VRChatDetailTab::Info, "  Info"),
                                        (VRChatDetailTab::Avatars, "  Avatars"),
                                    ] {
                                        let selected = self.vrchat_detail_tab == tab;
                                        if ui.add(
                                            egui::Button::new(label).fill(if selected {
                                                theme.accent_dim
                                            } else {
                                                egui::Color32::TRANSPARENT
                                            })
                                        )
                                        .clicked()
                                        {
                                            self.vrchat_detail_tab = tab;
                                        }
                                    }
                                });

                                // ── Info card ──────────────────────────────
                                card_frame().show(ui, |ui| {
                                    ui.label(overline("USER INFO"));
                                    ui.add_space(6.0);
                                    egui::Grid::new("vrc_detail_grid")
                                        .num_columns(2)
                                        .spacing([12.0, 5.0])
                                        .show(ui, |ui| {
                                            stat_row(ui, "Status", &detail.status_description);
                                            stat_row(
                                                ui,
                                                "Location",
                                                &detail.location_display(),
                                            );
                                            stat_row(ui, "Instance", detail.instance_type());
                                            stat_row(ui, "Trust rank", detail.trust_rank());
                                            stat_row(ui, "Platform", &detail.last_platform);
                                            stat_row(ui, "User ID", &detail.id);
                                        });
                                    ui.add_space(8.0);
                                    if !detail.bio.is_empty() {
                                        ui.add_space(8.0);
                                        ui.label(
                                            egui::RichText::new("BIO")
                                                .size(10.0)
                                                .color(t().text_muted),
                                        );
                                        ui.add_space(4.0);
                                        ui.label(label_dim(&detail.bio));
                                    }
                                    ui.add_space(10.0);
                                    ui.horizontal(|ui| {
                                        if ui
                                            .button("󰑔  Send Message")
                                            .clicked()
                                        {
                                            let _ = self
                                                .vrchat_vrc_cmd_sender
                                                .send(crate::vrchat_api::VRChatCommand::FetchUserDetail { user_id: detail.id.clone() });
                                        }
                                        if ui.button("󰌷  Open Profile").clicked() {
                                            let _ = open::that(format!(
                                                "https://vrchat.com/home/user/{}",
                                                detail.id
                                            ));
                                        }
                                    });
                                });
                                });
                            });
                        });
                        } else {





































































































































































































                            // ── LIST VIEW (VRCX-style) ─────────────────────────
                            let filter_lc = self.vrchat_friend_filter.to_lowercase();
                            let status_filter = vrc_status_filter();
                            let mut n_join = 0usize;
                            let mut n_active = 0usize;
                            let mut n_ask = 0usize;
                            let mut n_busy = 0usize;
                            for f in &self.vrchat_vrc_friends {
                                match f.status.as_str() {
                                    "join me" => n_join += 1,
                                    "active" => n_active += 1,
                                    "ask me" => n_ask += 1,
                                    "busy" => n_busy += 1,
                                    _ => {}
                                }
                            }
                            let online_count = self.vrchat_vrc_friends.len();

                            ui.horizontal_wrapped(|ui| {
                                for (key, label, n) in [
                                    ("", "All", online_count),
                                    ("join me", "Join Me", n_join),
                                    ("active", "Active", n_active),
                                    ("ask me", "Ask Me", n_ask),
                                    ("busy", "Busy", n_busy),
                                ] {
                                    if chip(ui, &format!("{label}  {n}"), status_filter == key).clicked() {
                                        set_vrc_status_filter(key);
                                    }
                                }
                            });
                            ui.add_space(6.0);
                            ui.add(
                                egui::TextEdit::singleline(&mut self.vrchat_friend_filter)
                                    .hint_text("Search name, status, or world…")
                                    .desired_width(ui.available_width()),
                            );
                            ui.add_space(8.0);

                            let mut sorted: Vec<usize> = (0..self.vrchat_vrc_friends.len())
                                .filter(|&i| {
                                    let f = &self.vrchat_vrc_friends[i];
                                    let status_ok = status_filter.is_empty() || f.status == status_filter;
                                    let loc = f.location_display();
                                    let text_ok = filter_lc.is_empty()
                                        || f.display_name.to_lowercase().contains(&filter_lc)
                                        || f.status_description.to_lowercase().contains(&filter_lc)
                                        || loc.to_lowercase().contains(&filter_lc);
                                    status_ok && text_ok
                                })
                                .collect();
                            sorted.sort_by(|&a, &b| {
                                let fa = &self.vrchat_vrc_friends[a];
                                let fb = &self.vrchat_vrc_friends[b];
                                fa.status_priority().cmp(&fb.status_priority()).then_with(|| {
                                    fa.display_name.to_lowercase().cmp(&fb.display_name.to_lowercase())
                                })
                            });

                            let missing: Vec<(String, String)> = self
                                .vrchat_vrc_friends
                                .iter()
                                .filter_map(|f| {
                                    let key = f.cache_key();
                                    let url = f.best_image_url().to_string();
                                    if url.is_empty()
                                        || self.vrchat_image_cache.contains_key(&key)
                                        || self.vrchat_image_pending.contains(&key)
                                    {
                                        None
                                    } else {
                                        Some((url, key))
                                    }
                                })
                                .take(12)
                                .collect();
                            if !missing.is_empty() {
                                for (_, key) in &missing {
                                    self.vrchat_image_pending.insert(key.clone());
                                }
                                let _ = self.vrchat_vrc_cmd_sender.send(
                                    crate::vrchat_api::VRChatCommand::FetchImages(missing),
                                );
                            }

                            egui::ScrollArea::vertical()
                                .id_source("vrc_list")
                                .auto_shrink([false, false])
                                .show(ui, |ui| {
                                    let mut last_group = "";
                                    for &orig_idx in &sorted {
                                        let friend = &self.vrchat_vrc_friends[orig_idx];
                                        let group = match friend.status.as_str() {
                                            "join me" => "Join Me",
                                            "active" => "Active",
                                            "ask me" => "Ask Me",
                                            "busy" => "Busy",
                                            _ => "Other",
                                        };
                                        if group != last_group {
                                            ui.add_space(8.0);
                                            ui.label(overline(group));
                                            ui.add_space(4.0);
                                            last_group = group;
                                        }
                                        let status_color = status_color_for(&friend.status);
                                        let cache_key = friend.cache_key();
                                        let friend_id = friend.id.clone();
                                        let friend_name = friend.display_name.clone();
                                        let friend_status_desc = friend.status_description.clone();
                                        let friend_location = friend.location_display();
                                        let friend_initial = friend.initial();
                                        let can_join = friend.can_join();
                                        let join_url = friend.join_url();
                                        let sub = if !friend_status_desc.is_empty() {
                                            friend_status_desc.clone()
                                        } else {
                                            friend_location.clone()
                                        };

                                        let trust = friend.trust_rank();
                                        let platform = friend.platform_display();
                                        let instance = friend.instance_type();
                                        let vrc_plus = friend.tags.iter().any(|s| s == "system_supporter");
                                        let mut joined = false;
                                        let row = egui::Frame::none()
                                            .fill(t().card)
                                            .rounding(egui::Rounding::same(12.0))
                                            .stroke(egui::Stroke::new(1.0, t().border))
                                            .inner_margin(egui::Margin::symmetric(12.0, 8.0))
                                            .show(ui, |ui| {
                                                ui.horizontal(|ui| {
                                                    let (thumb, _) = ui.allocate_exact_size(
                                                        egui::vec2(44.0, 44.0),
                                                        egui::Sense::hover(),
                                                    );
                                                    ui.painter().circle_stroke(
                                                        thumb.center(),
                                                        23.0,
                                                        egui::Stroke::new(2.0, status_color),
                                                    );
                                                    let photo = thumb.shrink(3.0);
                                                    if let Some(tex) = self.vrchat_image_cache.get(&cache_key) {
                                                        egui::Image::new(tex)
                                                            .rounding(egui::Rounding::same(20.0))
                                                            .paint_at(ui, photo);
                                                    } else {
                                                        ui.painter().circle_filled(
                                                            photo.center(),
                                                            18.0,
                                                            t().chrome,
                                                        );
                                                        ui.painter().text(
                                                            photo.center(),
                                                            egui::Align2::CENTER_CENTER,
                                                            &friend_initial,
                                                            egui::FontId::proportional(16.0),
                                                            t().text_dim,
                                                        );
                                                    }
                                                    ui.add_space(10.0);
                                                    let mid_w = (ui.available_width() - if can_join { 78.0 } else { 0.0 }).max(80.0);
                                                    ui.allocate_ui_with_layout(
                                                        egui::vec2(mid_w, 44.0),
                                                        egui::Layout::top_down(egui::Align::LEFT),
                                                        |ui| {
                                                            ui.horizontal(|ui| {
                                                                ui.label(
                                                                    egui::RichText::new(&friend_name)
                                                                        .size(14.0)
                                                                        .strong()
                                                                        .color(t().text),
                                                                );
                                                                ui.label(
                                                                    egui::RichText::new(trust)
                                                                        .size(11.0)
                                                                        .color(trust_rank_color(trust)),
                                                                );
                                                                ui.label(
                                                                    egui::RichText::new(platform)
                                                                        .size(11.0)
                                                                        .color(t().text_muted),
                                                                );
                                                                if vrc_plus {
                                                                    ui.label(
                                                                        egui::RichText::new("VRC+")
                                                                            .size(11.0)
                                                                            .color(t().accent_light),
                                                                    );
                                                                }
                                                                if can_join {
                                                                    ui.label(
                                                                        egui::RichText::new(instance)
                                                                            .size(11.0)
                                                                            .color(t().text_muted),
                                                                    );
                                                                }
                                                            });
                                                            let line = if !friend_status_desc.is_empty() && friend_location != "Offline" {
                                                                format!("{sub}  ·  {friend_location}")
                                                            } else {
                                                                sub.clone()
                                                            };
                                                            ui.label(
                                                                egui::RichText::new(line)
                                                                    .size(12.0)
                                                                    .color(t().text_dim),
                                                            );
                                                        },
                                                    );
                                                    if can_join {
                                                        if ui.button("Join").clicked() {
                                                            joined = true;
                                                            let _ = open::that(&join_url);
                                                        }
                                                    }
                                                });
                                            });
                                        if !joined
                                            && row.response.interact(egui::Sense::click()).clicked()
                                            && !friend_id.is_empty()
                                        {
                                            self.vrchat_detail_loading = true;
                                            self.vrchat_detail_user = None;
                                            self.vrchat_action_status.clear();
                                            let _ = self.vrchat_vrc_cmd_sender.send(
                                                crate::vrchat_api::VRChatCommand::FetchUserDetail {
                                                    user_id: friend_id,
                                                },
                                            );
                                        }
                                        ui.add_space(4.0);
                                    }
                                    if sorted.is_empty() {
                                        ui.add_space(28.0);
                                        ui.label(label_dim(if self.vrchat_vrc_friends.is_empty() {
                                            "No friends online right now."
                                        } else {
                                            "No friends match that filter."
                                        }));
                                    }
                                });
                        }
                    }


                    // ── YtDl ──────────────────────────────────────────────────
                    MenuSection::YtDl => {
                        ui.label(section_heading(MenuSection::YtDl.title()));
                        ui.add_space(2.0);
                        ui.label(label_dim("Download or search YouTube audio."));
                        ui.add_space(10.0);

                        card_frame().show(ui, |ui| {
                            ui.label(
                                overline("DOWNLOAD BY URL"),
                            );
                            ui.add_space(8.0);
                            ui.horizontal(|ui| {
                                ui.add(
                                    egui::TextEdit::singleline(&mut self.youtube_url)
                                        .hint_text("https://youtube.com/watch?v=…")
                                        .desired_width(ui.available_width() - 130.0),
                                );
                                if ui
                                    .button("  Download Audio")
                                    .clicked()
                                {
                                    let url = self.youtube_url.clone();
                                    let ytdl_status_sender =
                                        self.ytdl_status_sender.as_ref().unwrap().clone();
                                    let title_result = std::process::Command::new("yt-dlp")
                                        .arg("--get-title")
                                        .arg(&url)
                                        .output();
                                    let title = title_result.as_ref().ok().and_then(|output| {
                                        if output.status.success() {
                                            let mut t = String::from_utf8_lossy(&output.stdout)
                                                .trim()
                                                .to_string();
                                            let forbidden =
                                                ['/', '\\', ':', '*', '?', '"', '<', '>', '|'];
                                            t = t
                                                .chars()
                                                .map(|c| {
                                                    if forbidden.contains(&c) { '_' } else { c }
                                                })
                                                .collect();
                                            Some(t)
                                        } else {
                                            None
                                        }
                                    });
                                    if title.is_none() {
                                        let msg =
                                            "Failed to retrieve YouTube title.".to_string();
                                        let _ = ytdl_status_sender.send(msg.clone());
                                        send_message_to_chat(&msg);
                                    }
                                    let title =
                                        title.unwrap_or_else(|| "yt_audio".to_string());
                                    let default_name = format!("{}.mp3", title);
                                    if let Some(path) = FileDialog::new()
                                        .set_title("Save YouTube Audio As")
                                        .set_file_name(&default_name)
                                        .save_file()
                                    {
                                        std::thread::spawn(move || {
                                            let output_dir = path
                                                .parent()
                                                .map(|p| p.to_path_buf())
                                                .unwrap_or_else(|| PathBuf::from("output"));
                                            let result =
                                                download_youtube_audio(&url, &output_dir);
                                            let msg = match result {
                                                Ok(f) => format!("Download complete: {f}"),
                                                Err(e) => format!("Download failed: {e}"),
                                            };
                                            let _ = ytdl_status_sender.send(msg.clone());
                                            send_message_to_chat(&msg);
                                        });
                                    } else {
                                        let msg =
                                            "Download cancelled.".to_string();
                                        let _ = ytdl_status_sender.send(msg.clone());
                                    }
                                }
                            });

                            if !self.ytdl_status.is_empty() {
                                ui.add_space(6.0);
                                ui.label(
                                    egui::RichText::new(&self.ytdl_status)
                                        .size(13.0)
                                        .color(t().text_dim),
                                );
                            }

                        ui.add_space(14.0);

                        card_frame().show(ui, |ui| {
                            ui.label(
                                overline("SEARCH YOUTUBE"),
                            );
                            ui.add_space(8.0);
                            ui.horizontal(|ui| {
                                let search_resp = ui.add(
                                    egui::TextEdit::singleline(&mut self.yt_search_query)
                                        .hint_text("Search YouTube…")
                                        .desired_width(ui.available_width() - 110.0),
                                );
                                let search_key = search_resp.lost_focus()
                                    && ui.input(|i| i.key_pressed(egui::Key::Enter));
                                if ui.button("󰍉  Search").clicked() || search_key {
                                    let query = self.yt_search_query.trim().to_string();
                                    if !query.is_empty() {
                                        self.yt_search_status =
                                            format!("Searching for \"{}\"…", query);
                                        let (tx, rx) = std::sync::mpsc::channel();
                                        std::thread::spawn(move || {
                                            let result = crate::ytdl::search_youtube(&query, 10)
                                                .map(|list| list.into_iter().map(|(title, url)| YouTubeVideo { title, url }).collect::<Vec<_>>())
                                                .map_err(|e| format!("{e}"));
                                            let _ = tx.send(result);
                                        });
                                        self.yt_search_result_receiver = Some(rx);
                                    }
                                }
                            });
                            ui.add_space(6.0);

                        });



                            if let Some(receiver) = &self.yt_search_result_receiver {
                                if let Ok(result) = receiver.try_recv() {
                                    match result {
                                        Ok(list) => {
                                            self.yt_search_status = format!(
                                                "{} results",
                                                list.len()
                                            );
                                            self.yt_search_results = list;
                                        }
                                        Err(e) => {
                                            self.yt_search_results.clear();
                                            self.yt_search_status =
                                                format!("Search failed: {e}");
                                        }
                                    }
                                    self.yt_search_result_receiver = None;
                                }
                            }

                            if !self.yt_search_status.is_empty() {
                                ui.add_space(4.0);
                                ui.label(label_dim(&self.yt_search_status));
                            }

                            ui.add_space(6.0);
                            egui::ScrollArea::vertical()
                                .max_height(220.0)
                                .show(ui, |ui| {
                                    for video in &self.yt_search_results {
                                        ui.horizontal(|ui| {
                                            if ui
                                                .link(
                                                    egui::RichText::new(&video.title)
                                                        .size(13.0),
                                                )
                                                .clicked()
                                            {
                                                let _ = open::that(&video.url);
                                            }
                                            if ui
                                                .small_button("⬇")

                                                .clicked()
                                            {
                                                let url = video.url.clone();
                                                let sender = self
                                                    .ytdl_status_sender
                                                    .as_ref()
                                                    .unwrap()
                                                    .clone();
                                                std::thread::spawn(move || {
                                                    let output_dir = PathBuf::from("output");
                                                    let _ = std::fs::create_dir_all(&output_dir);
                                                    let result = download_youtube_audio(
                                                        &url, &output_dir,
                                                    );
                                                    let msg = match result {
                                                        Ok(f) => {
                                                            format!("Download complete: {f}")
                                                        }
                                                        Err(e) => {
                                                            format!("Download failed: {e}")
                                                        }
                                                    };
                                                    let _ = sender.send(msg.clone());
                                                    send_message_to_chat(&msg);
                                                });
                                            }
                                            if ui
                                                .small_button("⎘")
                                                .on_hover_text("Copy link")
                                                .clicked()
                                            {
                                                ctx.copy_text(video.url.clone());
                                            }
                                        });
                                        ui.separator();
                                    }
                                });
                        });
                    }
                });
            });

        // ── Spotify auth modal ─────────────────────────────────────────────────
        // Only shown when the auto-capture server couldn't bind (fallback mode).
        if let Ok(true) = SPOTIFY_AUTH_NEEDED_SENDER_RECEIVER.1.try_recv() {
            self.show_spotify_auth_modal = true;
        }
        if self.show_spotify_auth_modal {
            egui::Window::new("Spotify Authentication")
                .resizable(false)
                .collapsible(false)
                .show(ctx, |ui| {
                    ui.label("Auto-capture unavailable. Authorize in the browser, then paste the code from the redirect URL (the ?code=… part):");
                    ui.add_space(6.0);
                    ui.horizontal(|ui| {
                        ui.add(
                            egui::TextEdit::singleline(&mut self.spotify_auth_code_input)
                                .desired_width(ui.available_width() - 70.0),
                        );
                        if ui.button("Submit").clicked() {
                            let code = self.spotify_auth_code_input.trim().to_string();
                            let sender = &SPOTIFY_AUTH_CODE_SENDER_RECEIVER.0;
                            let _ = sender.send(code);
                            self.show_spotify_auth_modal = false;
                        }
                    });
                    ui.add_space(4.0);
                    if ui.button("Cancel").clicked() {
                        self.show_spotify_auth_modal = false;
                    }
                });
        }

        ctx.request_repaint_after(Duration::from_millis(16));
    }

    fn on_exit(&mut self, _gl: Option<&eframe::glow::Context>) {
        // Never leave the user's SteamVR floor shifted after closing.
        crate::playspace::reset_and_wait(Duration::from_millis(800));
        if !self.chatbox_last_sent.is_empty() {
            crate::osc::send_chatbox("", false);
        }
    }
}
impl AppMonitor {
    fn now_playing(&self) -> Option<crate::player::NowPlaying> {
        use crate::player::{CoverSrc, NowPlaying, Source};
        // Polls arrive every 2 s; advance positions locally so bars move smoothly.
        let advance = |pos: f64, dur: f64, playing: bool, since: Instant| {
            let p = if playing { pos + since.elapsed().as_secs_f64() } else { pos };
            if dur > 0.0 { p.min(dur) } else { p }
        };
        let spotify = self.spotify_now_playing.as_ref().filter(|np| !np.song_name.is_empty()).map(|np| {
            let dur = np.duration_ms as f64 / 1000.0;
            NowPlaying {
                track: crate::chatbox::Track {
                    title: np.song_name.clone(),
                    artist: np.artist.clone(),
                    position_s: advance(np.progress_ms as f64 / 1000.0, dur, np.is_playing, self.spotify_polled_at),
                    duration_s: dur,
                    playing: np.is_playing,
                },
                album: np.album.clone(),
                source: Source::Spotify,
                app: "Spotify".into(),
                uri: np.track_uri.clone(),
                art: np.album_art_url.clone().map(|u| (format!("np:{u}"), CoverSrc::Url(u))),
            }
        });
        let session = self.media_info.as_ref().filter(|m| !m.title.is_empty()).map(|m| NowPlaying {
            track: crate::chatbox::Track {
                title: m.title.clone(),
                artist: m.artist.clone(),
                position_s: advance(m.position_secs, m.duration_secs, m.is_playing, self.media_polled_at),
                duration_s: m.duration_secs,
                playing: m.is_playing,
            },
            album: m.album.clone(),
            source: Source::Session,
            app: m.app_name(),
            uri: None,
            art: m.thumbnail.clone().map(|b| {
                (format!("np:{}\u{1}{}\u{1}{}\u{1}{}", m.source_app, m.title, m.artist, b.len()), CoverSrc::Bytes(b))
            }),
        });
        crate::player::pick(spotify, session)
    }

    fn current_track(&self) -> Option<crate::chatbox::Track> {
        self.now_playing().map(|n| n.track)
    }

    fn send_chatbox(&mut self, msg: String, notify: bool) {
        crate::osc::send_chatbox(&msg, notify);
        self.chatbox_last_sent = msg;
        self.chatbox_last_send = Instant::now();
    }

    /// Live mode: resend when the text changes (at most every `interval_s`,
    /// VRChat drops faster input) and every 20 s as a keepalive so the bubble
    /// doesn't time out. Clears the chatbox once when music stops.
    fn tick_live_chatbox(&mut self) {
        if !self.chatbox.live {
            return;
        }
        let interval = self.chatbox.interval_s.max(crate::chatbox::MIN_INTERVAL_S);
        let since = self.chatbox_last_send.elapsed();
        if since < Duration::from_secs_f32(interval) {
            return;
        }
        match self.current_track() {
            Some(tr) => {
                let msg = crate::chatbox::render(&self.chatbox.template, &tr);
                if msg != self.chatbox_last_sent || since >= Duration::from_secs(20) {
                    self.send_chatbox(msg, false);
                }
            }
            None if !self.chatbox_last_sent.is_empty() => self.send_chatbox(String::new(), false),
            None => {}
        }
    }

    pub fn send_weather_osc(&self) {
        let msg = format!(
            "Location: {} | Temp: {}°C | Status: {}",
            self.weather_location,
            self.weather_temp
                .map(|t| format!("{:.1}", t))
                .unwrap_or_else(|| "N/A".to_string()),
            self.weather_status
        );
        send_message_to_chat(&msg);
    }

    /// Build and push a Discord RPC activity update (VRCX-style).
    /// Call whenever presence changes, and also on the 15 s heartbeat.
    fn send_rpc_update(&self) {
        let in_world = !self.vrchat_world.is_empty() && self.vrchat_world != "Not in world";
        // VRChat API: `status == "active"` = in game (VRCX treats this as the
        // in-game signal). `state` is only "online"/"offline".
        let in_game = self.vrchat_status == "active";

        // Discord: `details` = top/primary line, `state` = bottom/secondary line.
        // Show world name prominently; instance type below it.
        let details = if in_world {
            // Truncate by char boundary (safe for multibyte names), max 128 chars
            let w = &self.vrchat_world;
            let truncated: String = w.chars().take(128).collect();
            truncated
        } else if in_game {
            "In VRChat".to_string()
        } else {
            "Chocola — VRChat OSC Toolkit".to_string()
        };

        let state = if in_world {
            let itype = if self.vrchat_instance_type.is_empty() { "Public" } else { &self.vrchat_instance_type };
            match &self.vrchat_world_group_name {
                Some(grp) if !grp.is_empty() => {
                    // "Group Instance · VRC Fan Club" — truncate to fit 128-char limit
                    let candidate = format!("{} Instance · {}", itype, grp);
                    let truncated: String = candidate.chars().take(128).collect();
                    truncated
                }
                _ => format!("{} Instance", itype),
            }
        } else if in_game {
            // In game but not in a world (loading / menus)
            "Loading…".to_string()
        } else if self.vrchat_user_state == "online" {
            // Logged in on the website
            "On the VRChat website".to_string()
        } else {
            "In the menus".to_string()
        };

        // Join secret: send raw location string (fits in 128-char Discord limit).
        // Full vrchat:// URLs blow the limit → whole set_activity fails silently.
        let join_secret = if in_world && !self.vrchat_current_location.is_empty() {
            let loc: String = self.vrchat_current_location.chars().take(128).collect();
            Some(loc)
        } else {
            None
        };

        let _ = self.rpc_update_sender.send(RpcUpdate {
            app_id:      self.discord_app_id_input.clone(),
            state,
            details,
            world_start: self.vrchat_world_entered_at,
            join_secret,
        });
    }
}

// ── Free helper functions ─────────────────────────────────────────────────────

fn status_color_for(status: &str) -> egui::Color32 {
    match status {
        "join me" => egui::Color32::from_rgb(0, 200, 255),
        "active"  => egui::Color32::from_rgb(80, 210, 100),
        "ask me"  => egui::Color32::from_rgb(255, 160, 40),
        "busy"    => egui::Color32::from_rgb(210, 60, 60),
        _         => t().text_muted,
    }
}

fn trust_rank_color(rank: &str) -> egui::Color32 {
    match rank {
        "Legend"       => egui::Color32::from_rgb(255, 100, 220),
        "Trusted User" => egui::Color32::from_rgb(130, 100, 255),
        "Known User"   => egui::Color32::from_rgb(255, 130, 40),
        "User"         => egui::Color32::from_rgb(80, 180, 255),
        "New User"     => egui::Color32::from_rgb(100, 200, 100),
        _              => t().text_muted,
    }
}

#[allow(dead_code)]
fn detail_row(ui: &mut egui::Ui, label: &str, value: impl AsRef<str>) {
    ui.horizontal(|ui| {
        ui.label(
            egui::RichText::new(label)
                .size(12.0)
                .color(t().text_dim),
        );
        ui.label(
            egui::RichText::new(value.as_ref())
                .size(13.0)
                .color(t().text),
        );
    });
    ui.add_space(2.0);
}

fn stat_row(ui: &mut egui::Ui, label: &str, value: impl AsRef<str>) {
    ui.label(egui::RichText::new(label).size(12.0).color(t().text_dim));
    ui.label(egui::RichText::new(value.as_ref()).size(12.0).color(t().text));
    ui.end_row();
}

// ── Chatbox page ──────────────────────────────────────────────────────────────
impl AppMonitor {
    fn chatbox_page(&mut self, ui: &mut egui::Ui) {
        use crate::chatbox::{self, Track, MAX_CHARS, MAX_LINES, MIN_INTERVAL_S};

        ui.label(section_heading(MenuSection::Chatbox.title()));
        ui.add_space(2.0);
        ui.label(label_dim("Design how your music shows up in the VRChat chatbox."));
        ui.add_space(16.0);

        let live_track = self.current_track();
        let preview_track = live_track.clone().unwrap_or_else(Track::sample);
        let mut changed = false;

        egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
            // Templates
            card_frame().show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.label(overline("TEMPLATES"));
                ui.add_space(8.0);
                ui.horizontal_wrapped(|ui| {
                    for (name, tpl) in chatbox::PRESETS {
                        if chip(ui, name, self.chatbox.template == *tpl).clicked() {
                            self.chatbox.template = tpl.to_string();
                            changed = true;
                        }
                    }
                });
            });
            ui.add_space(12.0);

            let filled = chatbox::fill(&self.chatbox.template, &preview_track);
            let rendered = chatbox::clamp(&filled);
            let chars = filled.chars().count();
            let lines = filled.lines().count();

            card_row(ui, "chatbox_row", 2, |i, ui| {
                if i == 0 {
                    // Editor
                    ui.label(overline("MESSAGE"));
                    ui.add_space(8.0);
                    let resp = ui.add(
                        egui::TextEdit::multiline(&mut self.chatbox.template)
                            .font(egui::FontId::monospace(14.0))
                            .desired_rows(5)
                            .desired_width(f32::INFINITY)
                            .hint_text("♪ {song} — {artist}"),
                    );
                    changed |= resp.changed();
                    ui.add_space(8.0);
                    ui.label(overline("INSERT"));
                    ui.add_space(4.0);
                    ui.horizontal_wrapped(|ui| {
                        for (tok, desc) in chatbox::PLACEHOLDERS {
                            if chip(ui, tok, false).on_hover_text(*desc).clicked() {
                                self.chatbox.template.push_str(tok);
                                changed = true;
                            }
                        }
                    });
                    ui.add_space(8.0);
                    let over = chars > MAX_CHARS || lines > MAX_LINES;
                    ui.label(
                        egui::RichText::new(format!(
                            "{chars} / {MAX_CHARS} characters  ·  {lines} / {MAX_LINES} lines{}",
                            if over { "  ·  VRChat will cut the end" } else { "" }
                        ))
                        .size(12.0)
                        .color(if over { egui::Color32::from_rgb(230, 90, 90) } else { t().text_dim }),
                    );
                } else {
                    // Preview: VRChat's dark bubble, identical on every theme.
                    ui.label(overline(if live_track.is_some() {
                        "PREVIEW  ·  NOW PLAYING"
                    } else {
                        "PREVIEW  ·  SAMPLE TRACK"
                    }));
                    ui.add_space(18.0);
                    ui.vertical_centered(|ui| {
                        egui::Frame::none()
                            .fill(egui::Color32::from_rgba_unmultiplied(16, 16, 20, 235))
                            .rounding(egui::Rounding::same(16.0))
                            .inner_margin(egui::Margin::symmetric(18.0, 12.0))
                            .show(ui, |ui| {
                                let text = if rendered.is_empty() { " " } else { rendered.as_str() };
                                ui.add(
                                    egui::Label::new(
                                        egui::RichText::new(text)
                                            .size(15.0)
                                            .color(egui::Color32::from_rgb(245, 245, 245)),
                                    )
                                    .wrap(true),
                                );
                            });
                    });
                }
            });
            ui.add_space(12.0);

            // Send: one full-width bar.
            card_frame().show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.horizontal(|ui| {
                    changed |= switch(ui, &mut self.chatbox.live, "Live updates").changed();
                    ui.add_space(16.0);
                    ui.label(label_dim("every"));
                    ui.spacing_mut().slider_width = 140.0;
                    changed |= ui
                        .add(
                            egui::Slider::new(&mut self.chatbox.interval_s, MIN_INTERVAL_S..=10.0)
                                .step_by(0.5)
                                .suffix(" s"),
                        )
                        .changed();
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if ui.button("Clear").clicked() {
                            self.send_chatbox(String::new(), false);
                        }
                        let send = ui
                            .add_enabled(live_track.is_some(), egui::Button::new("󰚰  Send once"))
                            .on_disabled_hover_text("Nothing is playing");
                        if send.clicked() {
                            if let Some(tr) = &live_track {
                                let msg = chatbox::render(&self.chatbox.template, tr);
                                self.send_chatbox(msg, true);
                            }
                        }
                    });
                });
                ui.add_space(6.0);
                let state = if live_track.is_none() {
                    "Nothing playing. Start Spotify or any media player.".to_string()
                } else if self.chatbox_last_sent.is_empty() {
                    "Ready.".to_string()
                } else {
                    format!("Last sent {} s ago.", self.chatbox_last_send.elapsed().as_secs())
                };
                ui.label(label_dim(state));
            });
        });

        if changed {
            self.chatbox.save();
        }
    }
}

// ── Playspace page ────────────────────────────────────────────────────────────
fn playspace_page(ui: &mut egui::Ui) {
    use crate::playspace;

    ui.label(section_heading(MenuSection::Playspace.title()));
    ui.add_space(2.0);
    ui.label(label_dim("Move yourself, and your avatar, up or down in VR."));
    ui.add_space(16.0);

    card_frame().show(ui, |ui| {
        ui.set_width(ui.available_width());
        if !playspace::connected() {
            ui.label(overline("STEAMVR"));
            ui.add_space(6.0);
            ui.label(egui::RichText::new("Not connected to SteamVR").size(16.0).strong().color(t().text));
            ui.add_space(4.0);
            ui.label(label_dim("Playspace runs through Chocola's SteamVR overlay. Start SteamVR, then connect."));
            ui.add_space(10.0);
            if ui.button("󰹹  Connect to SteamVR").clicked() {
                crate::vr_overlay::set_enabled(true);
            }
            let st = crate::vr_overlay::status();
            if !st.is_empty() && st != "Overlay off" {
                ui.add_space(6.0);
                ui.label(egui::RichText::new(st).size(12.0).color(t().text_muted));
            }
            return;
        }

        ui.label(overline("HEIGHT OFFSET"));
        ui.add_space(4.0);
        let mm = playspace::applied_mm();
        ui.label(
            egui::RichText::new(format!("{:+.1} cm", mm as f32 / 10.0))
                .size(40.0)
                .strong()
                .color(if mm == 0 { t().text } else { t().accent }),
        );
        ui.add_space(10.0);

        ui.horizontal(|ui| {
            for (label, delta) in [("▼ 10 cm", -100), ("▼ 1 cm", -10), ("▲ 1 cm", 10), ("▲ 10 cm", 100)] {
                if ui.button(label).clicked() {
                    playspace::nudge_mm(delta);
                }
            }
            ui.add_space(8.0);
            if ui.add_enabled(playspace::target_mm() != 0, egui::Button::new("Reset")).clicked() {
                playspace::reset();
            }
        });
        ui.add_space(10.0);

        let mut cm = playspace::target_mm() as f32 / 10.0;
        let slider = egui::Slider::new(
            &mut cm,
            playspace::MIN_MM as f32 / 10.0..=playspace::MAX_MM as f32 / 10.0,
        )
        .step_by(0.5)
        .suffix(" cm");
        if ui.add_sized([ui.available_width(), 20.0], slider).changed() {
            playspace::set_target_mm((cm * 10.0).round() as i32);
        }
        ui.add_space(8.0);
        ui.label(egui::RichText::new(playspace::status()).size(12.0).color(t().text_dim));
        ui.label(
            egui::RichText::new(
                "Also in VR: SteamVR dashboard → Chocola tab. Your floor goes back to normal when the overlay is turned off or Chocola closes.",
            )
            .size(12.0)
            .color(t().text_muted),
        );
    });
}

// ── Page header + small shared pieces ─────────────────────────────────────────
fn page_header(ui: &mut egui::Ui, section: MenuSection, blurb: &str) {
    ui.label(section_heading(section.title()));
    ui.add_space(2.0);
    ui.label(label_dim(blurb));
    ui.add_space(16.0);
}

/// Small text button that jumps to another page ("Open Chatbox →").
fn jump(ui: &mut egui::Ui, to: MenuSection, current: &mut MenuSection) {
    let label = format!("{}  {}", to.icon(), to.title());
    if ui.button(label).clicked() {
        *current = to;
    }
}

/// Thin rounded progress line.
fn progress_line(ui: &mut egui::Ui, frac: f32) {
    let (rect, _) = ui.allocate_exact_size(egui::vec2(ui.available_width(), 4.0), egui::Sense::hover());
    let p = ui.painter();
    p.rect_filled(rect, 2.0, t().border);
    let mut fill = rect;
    fill.set_width(rect.width() * frac.clamp(0.0, 1.0));
    p.rect_filled(fill, 2.0, t().accent);
}

/// Cards side by side with equal heights. egui lays out in one pass, so the
/// tallest natural content height is remembered from the previous frame and
/// applied as every card's min height (cards still shrink when content does).
fn card_row(ui: &mut egui::Ui, id: &str, n: usize, mut add: impl FnMut(usize, &mut egui::Ui)) {
    let key = ui.id().with(id);
    let target: f32 = ui.data(|d| d.get_temp(key)).unwrap_or(0.0);
    let mut tallest = 0.0f32;
    ui.columns(n, |cols| {
        for (i, col) in cols.iter_mut().enumerate() {
            card_frame().show(col, |ui| {
                ui.set_width(ui.available_width());
                // set_min_height extends from the cursor, so apply it first;
                // the cursor (unaffected by it) then gives the natural height.
                let top = ui.cursor().top();
                ui.set_min_height(target);
                add(i, ui);
                let natural = ui.cursor().top() - top - ui.spacing().item_spacing.y;
                tallest = tallest.max(natural);
            });
        }
    });
    if (tallest - target).abs() > 0.5 {
        ui.data_mut(|d| d.insert_temp(key, tallest));
        ui.ctx().request_repaint();
    }
}

fn fmt_secs_short(secs: f64) -> String {
    let s = secs.max(0.0) as u64;
    format!("{}:{:02}", s / 60, s % 60)
}

// ── Home: a dashboard of everything, each tile linking to its page ───────────
impl AppMonitor {
    fn home_page(&mut self, ui: &mut egui::Ui) {
        page_header(ui, MenuSection::Home, "Everything at a glance.");
        let track = self.current_track();

        egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
            card_row(ui, "home_row1", 2, |i, ui| match i {
                0 => self.home_music(ui, &track),
                _ => self.home_vrchat(ui),
            });
            ui.add_space(12.0);
            card_row(ui, "home_row2", 2, |i, ui| match i {
                0 => self.home_weather(ui),
                _ => self.home_steamvr(ui),
            });
        });
    }

    fn home_music(&mut self, ui: &mut egui::Ui, track: &Option<crate::chatbox::Track>) {
        ui.label(overline("NOW PLAYING"));
        ui.add_space(8.0);
        match track {
            Some(tr) => {
                ui.horizontal(|ui| {
                    cover_image(ui, self.now_art.as_ref().map(|a| &a.tex), 56.0, 8.0);
                    ui.add_space(4.0);
                    ui.vertical(|ui| {
                        ui.add(egui::Label::new(egui::RichText::new(&tr.title).size(17.0).strong().color(t().text)).truncate(true));
                        if !tr.artist.is_empty() {
                            ui.add(egui::Label::new(egui::RichText::new(&tr.artist).size(13.0).color(t().text_dim)).truncate(true));
                        }
                    });
                });
                ui.add_space(10.0);
                let frac = if tr.duration_s > 0.0 { (tr.position_s / tr.duration_s) as f32 } else { 0.0 };
                progress_line(ui, frac);
                ui.add_space(4.0);
                ui.label(
                    egui::RichText::new(format!(
                        "{}  {} / {}",
                        if tr.playing { "▶" } else { "‖" },
                        fmt_secs_short(tr.position_s),
                        fmt_secs_short(tr.duration_s)
                    ))
                    .size(12.0)
                    .monospace()
                    .color(t().text_muted),
                );
            }
            None => {
                ui.label(label_dim("Nothing playing."));
            }
        }
        ui.add_space(10.0);
        ui.horizontal(|ui| {
            jump(ui, MenuSection::Music, &mut self.selected_section);
            jump(ui, MenuSection::Chatbox, &mut self.selected_section);
            if self.chatbox.live {
                ui.label(egui::RichText::new("●  Live").size(12.0).color(t().accent));
            }
        });
    }

    fn home_vrchat(&mut self, ui: &mut egui::Ui) {
        ui.label(overline("VRCHAT"));
        ui.add_space(8.0);
        if self.vrchat_vrc_logged_in {
            ui.horizontal(|ui| {
                let color = status_color_for(&self.vrchat_status);
                let (dot, _) = ui.allocate_exact_size(egui::vec2(10.0, 18.0), egui::Sense::hover());
                ui.painter().circle_filled(dot.center(), 4.5, color);
                ui.label(
                    egui::RichText::new(&self.vrchat_vrc_display_name)
                        .size(17.0)
                        .strong()
                        .color(t().text),
                );
            });
            let world = if self.vrchat_world.is_empty() { "Not in a world" } else { self.vrchat_world.as_str() };
            ui.label(egui::RichText::new(world).size(13.0).color(t().text_dim));
            ui.add_space(10.0);
            ui.label(
                egui::RichText::new(format!("{}", self.vrchat_vrc_friends.len()))
                    .size(22.0)
                    .strong()
                    .color(t().text),
            );
            ui.label(egui::RichText::new("friends online").size(12.0).color(t().text_muted));
        } else {
            ui.label(label_dim("Not signed in."));
        }
        ui.add_space(10.0);
        jump(ui, MenuSection::VRChat, &mut self.selected_section);
    }

    fn home_weather(&mut self, ui: &mut egui::Ui) {
        ui.label(overline("WEATHER"));
        ui.add_space(6.0);
        let temp = self.weather_temp.map(|t| format!("{t:.0}°")).unwrap_or_else(|| "—".into());
        ui.label(egui::RichText::new(temp).size(38.0).strong().color(t().text));
        ui.label(egui::RichText::new(&self.weather_location).size(14.0).color(t().text));
        ui.label(egui::RichText::new(&self.weather_status).size(12.0).color(t().text_dim));
    }

    fn home_steamvr(&mut self, ui: &mut egui::Ui) {
        ui.label(overline("STEAMVR"));
        ui.add_space(8.0);
        let mut on = crate::vr_overlay::enabled();
        if switch(ui, &mut on, "Chocola overlay").changed() {
            crate::vr_overlay::set_enabled(on);
        }
        ui.add_space(8.0);
        let cur = crate::vr_overlay::attach();
        let shown = crate::vr_overlay::panel_shown();
        ui.horizontal_wrapped(|ui| {
            for (mode, label) in [(0u8, "Left hand"), (1, "Right hand"), (2, "World")] {
                if chip(ui, label, shown && cur == mode).clicked() {
                    crate::vr_overlay::set_attach(mode);
                    crate::vr_overlay::set_panel_shown(true);
                }
            }
            if shown && chip(ui, "Hide", false).clicked() {
                crate::vr_overlay::set_panel_shown(false);
            }
        });
        ui.add_space(6.0);
        let mut line = crate::vr_overlay::status();
        if crate::playspace::connected() && crate::playspace::applied_mm() != 0 {
            line.push_str(&format!("  ·  playspace {:+.1} cm", crate::playspace::applied_mm() as f32 / 10.0));
        }
        ui.label(egui::RichText::new(line).size(12.0).color(t().text_muted));
        ui.add_space(10.0);
        jump(ui, MenuSection::Playspace, &mut self.selected_section);
    }

    // ── Settings: appearance, weather, Discord (formerly floating windows) ──
    fn settings_page(&mut self, ui: &mut egui::Ui) {
        page_header(ui, MenuSection::Settings, "Appearance and connected services.");

        egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
            card_frame().show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.label(overline("APPEARANCE"));
                ui.add_space(10.0);
                self.theme_grid(ui);
            });
            ui.add_space(12.0);

            card_row(ui, "settings_row", 2, |i, ui| {
                if i == 0 {
                    ui.label(overline("WEATHER"));
                    ui.add_space(8.0);
                    ui.label(label_dim("OpenWeatherMap API key, stored encrypted for this Windows user."));
                    ui.add_space(6.0);
                    if ui
                        .add(
                            egui::TextEdit::singleline(&mut self.weather_api_key_input)
                                .password(true)
                                .hint_text("API key…")
                                .desired_width(ui.available_width()),
                        )
                        .changed()
                    {
                        crate::secrets::set(crate::secrets::WEATHER_API_KEY, &self.weather_api_key_input);
                    }
                    ui.add_space(6.0);
                    if ui.button("Get a free key").clicked() {
                        let _ = open::that("https://home.openweathermap.org/api_keys");
                    }
                    ui.add_space(10.0);
                    switch(ui, &mut self.weather_osc_enabled, "Send weather to the VRChat chatbox");
                    return;
                }
                {
                    ui.label(overline("DISCORD RICH PRESENCE"));
                    ui.add_space(8.0);
                    ui.label(label_dim("Discord application ID. Rename the app in the Discord Developer Portal."));
                    ui.add_space(6.0);
                    if ui
                        .add(
                            egui::TextEdit::singleline(&mut self.discord_app_id_input)
                                .hint_text("Application ID…")
                                .desired_width(ui.available_width()),
                        )
                        .changed()
                    {
                        crate::secrets::set(crate::secrets::DISCORD_APP_ID, &self.discord_app_id_input);
                    }
                    ui.add_space(12.0);
                    ui.label(overline("SHOWING NOW"));
                    ui.add_space(6.0);
                    egui::Grid::new("presence_grid").num_columns(2).spacing([12.0, 4.0]).show(ui, |ui| {
                        let world = if self.vrchat_world.is_empty() || self.vrchat_world == "Not in world" {
                            "—".to_string()
                        } else {
                            match &self.vrchat_world_group_name {
                                Some(g) if !g.is_empty() => format!("{} · {}", self.vrchat_world, g),
                                _ => self.vrchat_world.clone(),
                            }
                        };
                        let state = match self.vrchat_user_state.as_str() {
                            "active" => "In game",
                            "online" => "On website",
                            "offline" | "" => "Offline",
                            other => other,
                        };
                        let platform = if self.vrchat_last_platform.contains("standalonewindows") {
                            "PC"
                        } else if self.vrchat_last_platform.contains("android") {
                            "Quest / Android"
                        } else if self.vrchat_last_platform.is_empty() {
                            "—"
                        } else {
                            self.vrchat_last_platform.as_str()
                        };
                        let status = if self.vrchat_status.is_empty() { "—" } else { self.vrchat_status.as_str() };
                        let rows: [(&str, String, egui::Color32); 5] = [
                            ("World", world, t().text),
                            ("Instance", if self.vrchat_instance_type.is_empty() { "—".into() } else { self.vrchat_instance_type.clone() }, t().text),
                            ("State", state.to_string(), t().text),
                            ("Status", status.to_string(), status_color_for(status)),
                            ("Platform", platform.to_string(), t().text),
                        ];
                        for (k, v, c) in rows {
                            ui.label(label_dim(k));
                            ui.label(egui::RichText::new(v).size(13.0).color(c));
                            ui.end_row();
                        }
                    });
                    ui.add_space(6.0);
                    ui.label(
                        egui::RichText::new("Presence is read from the VRChat API every 10 s.")
                            .size(11.0)
                            .color(t().text_muted),
                    );
                }
            });
        });
    }

    /// Theme picker: each tile is a miniature of the app in that theme.
    fn theme_grid(&mut self, ui: &mut egui::Ui) {
        const GAP: f32 = 12.0;
        let width = ui.available_width();
        let cols = ((width + GAP) / (180.0 + GAP)).floor().max(1.0) as usize;
        let tile_w = (width - GAP * (cols as f32 - 1.0)) / cols as f32;
        for row in ThemeId::ALL.chunks(cols) {
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = GAP;
                for &id in row {
                    let c = id.colors();
                    let selected = self.theme_id == id;
                    let (rect, resp) = ui.allocate_exact_size(egui::vec2(tile_w, 92.0), egui::Sense::click());
                    let resp = resp.on_hover_cursor(egui::CursorIcon::PointingHand);
                    let p = ui.painter_at(rect.expand(2.0));
                    p.rect_filled(rect, 10.0, c.bg);
                    // mini sidebar + card + accent pill
                    let side = egui::Rect::from_min_size(rect.min, egui::vec2(28.0, rect.height()));
                    p.rect_filled(side, egui::Rounding { nw: 10.0, sw: 10.0, ne: 0.0, se: 0.0 }, c.chrome);
                    let pill = egui::Rect::from_min_size(side.min + egui::vec2(6.0, 12.0), egui::vec2(16.0, 6.0));
                    p.rect_filled(pill, 3.0, c.accent);
                    let card = egui::Rect::from_min_max(
                        egui::pos2(side.right() + 10.0, rect.top() + 10.0),
                        egui::pos2(rect.right() - 10.0, rect.top() + 42.0),
                    );
                    p.rect_filled(card, 6.0, c.card);
                    p.circle_filled(card.left_center() + egui::vec2(12.0, 0.0), 5.0, c.accent);
                    p.rect_filled(
                        egui::Rect::from_min_size(card.left_center() + egui::vec2(24.0, -2.0), egui::vec2((card.width() - 40.0).max(10.0) * 0.6, 4.0)),
                        2.0,
                        c.text_dim,
                    );
                    p.text(
                        egui::pos2(side.right() + 10.0, rect.bottom() - 34.0),
                        egui::Align2::LEFT_TOP,
                        id.name(),
                        egui::FontId::proportional(14.0),
                        c.text,
                    );
                    p.text(
                        egui::pos2(side.right() + 10.0, rect.bottom() - 17.0),
                        egui::Align2::LEFT_TOP,
                        id.blurb(),
                        egui::FontId::proportional(11.0),
                        c.text_dim,
                    );
                    let stroke = if selected {
                        egui::Stroke::new(2.0, t().accent)
                    } else if resp.hovered() {
                        egui::Stroke::new(1.0, t().text_muted)
                    } else {
                        egui::Stroke::new(1.0, t().border)
                    };
                    p.rect_stroke(rect, 10.0, stroke);
                    if resp.clicked() {
                        self.theme_id = id;
                        id.save();
                    }
                }
            });
            ui.add_space(GAP);
        }
    }
}

// ── Music: now playing (any source) + Spotify library ─────────────────────────

const ICON_PLAY: &str = "\u{F040A}";
const ICON_PAUSE: &str = "\u{F03E4}";
const ICON_PREV: &str = "\u{F04AE}";
const ICON_NEXT: &str = "\u{F04AD}";
const ICON_NOTE: &str = "\u{F075A}";
const ICON_BACK: &str = "\u{F004D}";
const ICON_SEARCH: &str = "\u{F0349}";

fn on_accent() -> egui::Color32 {
    let a = t().accent;
    if a.r() as u32 * 299 + a.g() as u32 * 587 + a.b() as u32 * 114 > 150_000 {
        egui::Color32::from_rgb(24, 20, 24)
    } else {
        egui::Color32::WHITE
    }
}

/// `text` shortened with "…" to fit `max_w` at `font`.
fn elide(ui: &egui::Ui, text: &str, font: &egui::FontId, max_w: f32) -> String {
    let width = |s: &str| ui.fonts(|f| f.layout_no_wrap(s.to_string(), font.clone(), egui::Color32::WHITE).size().x);
    if width(text) <= max_w {
        return text.to_string();
    }
    let chars: Vec<char> = text.chars().collect();
    let (mut lo, mut hi) = (0usize, chars.len());
    while lo < hi {
        let mid = (lo + hi + 1) / 2;
        let s: String = chars[..mid].iter().collect::<String>() + "…";
        if width(&s) <= max_w { lo = mid } else { hi = mid - 1 }
    }
    chars[..lo].iter().collect::<String>().trim_end().to_string() + "…"
}

/// One line of text painted at `pos` (left, vertically centred), elided to `max_w`.
fn paint_line(ui: &egui::Ui, pos: egui::Pos2, text: &str, size: f32, color: egui::Color32, max_w: f32) {
    let font = egui::FontId::proportional(size);
    let s = elide(ui, text, &font, max_w);
    ui.painter().text(pos, egui::Align2::LEFT_CENTER, s, font, color);
}

fn paint_cover(p: &egui::Painter, rect: egui::Rect, tex: Option<&egui::TextureHandle>, rounding: f32) {
    match tex {
        Some(tex) => {
            // Cover-fit: crop the centre so video thumbnails aren't squashed.
            let [w, h] = tex.size().map(|v| v.max(1) as f32);
            let (target, img) = (rect.width() / rect.height().max(1.0), w / h);
            let uv = if img > target {
                let u = target / img;
                egui::Rect::from_min_max(egui::pos2((1.0 - u) / 2.0, 0.0), egui::pos2((1.0 + u) / 2.0, 1.0))
            } else {
                let v = img / target;
                egui::Rect::from_min_max(egui::pos2(0.0, (1.0 - v) / 2.0), egui::pos2(1.0, (1.0 + v) / 2.0))
            };
            let mut shape = egui::epaint::RectShape::filled(rect, egui::Rounding::same(rounding), egui::Color32::WHITE);
            shape.fill_texture_id = tex.id();
            shape.uv = uv;
            p.add(shape);
        }
        None => {
            p.rect_filled(rect, rounding, mix(t().card, t().text, 0.08));
            p.text(
                rect.center(),
                egui::Align2::CENTER_CENTER,
                ICON_NOTE,
                egui::FontId::proportional((rect.height() * 0.38).max(10.0)),
                t().text_muted,
            );
        }
    }
}

/// Cover (or a placeholder note) at `size`, rounded.
fn cover_image(ui: &mut egui::Ui, tex: Option<&egui::TextureHandle>, size: f32, rounding: f32) -> egui::Response {
    let (rect, resp) = ui.allocate_exact_size(egui::vec2(size, size), egui::Sense::hover());
    paint_cover(ui.painter(), rect, tex, rounding);
    resp
}

/// Circular icon button; `primary` = filled accent (play/pause).
fn round_button(ui: &mut egui::Ui, icon: &str, radius: f32, primary: bool) -> egui::Response {
    let (rect, resp) = ui.allocate_exact_size(egui::Vec2::splat(radius * 2.0), egui::Sense::click());
    let resp = resp.on_hover_cursor(egui::CursorIcon::PointingHand);
    let hov = resp.hovered();
    let (bg, fg) = if primary {
        (if hov { mix(t().accent, egui::Color32::WHITE, 0.15) } else { t().accent }, on_accent())
    } else {
        (if hov { mix(t().card, t().text, 0.12) } else { egui::Color32::TRANSPARENT }, t().text)
    };
    let r = radius * if resp.is_pointer_button_down_on() { 0.93 } else { 1.0 };
    ui.painter().circle_filled(rect.center(), r, bg);
    ui.painter().text(rect.center(), egui::Align2::CENTER_CENTER, icon, egui::FontId::proportional(radius * 0.95), fg);
    resp
}

/// Seekable progress bar. Returns the fraction to seek to when a click or
/// drag ends; while dragging, `drag` holds the preview position.
fn seek_bar(ui: &mut egui::Ui, frac: f32, drag: &mut Option<f32>, enabled: bool) -> Option<f32> {
    let sense = if enabled { egui::Sense::click_and_drag() } else { egui::Sense::hover() };
    let (rect, resp) = ui.allocate_exact_size(egui::vec2(ui.available_width(), 16.0), sense);
    let to_frac = |x: f32| ((x - rect.left()) / rect.width().max(1.0)).clamp(0.0, 1.0);
    let mut seek = None;
    if enabled {
        if let Some(pos) = resp.interact_pointer_pos() {
            if resp.dragged() || resp.is_pointer_button_down_on() {
                *drag = Some(to_frac(pos.x));
            }
            if resp.drag_stopped() || resp.clicked() {
                seek = Some(to_frac(pos.x));
            }
        }
        if !resp.dragged() && !resp.is_pointer_button_down_on() && seek.is_none() {
            *drag = None;
        }
    }
    let shown = drag.unwrap_or(frac).clamp(0.0, 1.0);
    let active = enabled && (resp.hovered() || drag.is_some());
    let h = if active { 6.0 } else { 4.0 };
    let track = egui::Rect::from_center_size(rect.center(), egui::vec2(rect.width(), h));
    let p = ui.painter();
    p.rect_filled(track, h / 2.0, mix(t().card, t().text, 0.18));
    let mut fill = track;
    fill.set_width((track.width() * shown).max(h));
    p.rect_filled(fill, h / 2.0, t().accent);
    if active {
        p.circle_filled(egui::pos2(fill.right(), rect.center().y), 7.0, t().text);
    }
    if enabled {
        resp.on_hover_cursor(egui::CursorIcon::PointingHand);
    }
    if seek.is_some() {
        *drag = None;
    }
    seek
}

/// Spectrum bars with falling peak caps.
fn visualizer(ui: &mut egui::Ui, bins: &[f32; 32], peaks: &mut [f32; 32], height: f32) {
    let (rect, _) = ui.allocate_exact_size(egui::vec2(ui.available_width(), height), egui::Sense::hover());
    let p = ui.painter();
    let n = bins.len();
    let gap = 4.0;
    let bw = ((rect.width() - gap * (n as f32 - 1.0)) / n as f32).max(1.0);
    let silent = bins.iter().all(|v| *v < 0.01);
    let (a, b) = if silent {
        (mix(t().card, t().text, 0.15), mix(t().card, t().text, 0.15))
    } else {
        (t().accent, mix(t().accent, t().text, 0.55))
    };
    for (i, (&v, peak)) in bins.iter().zip(peaks.iter_mut()).enumerate() {
        // sqrt lifts quiet bands so the whole range moves.
        let v = v.clamp(0.0, 1.0).sqrt();
        *peak = v.max(*peak - 0.012);
        let x = rect.left() + i as f32 * (bw + gap);
        let h = (v * (height - 6.0)).max(3.0);
        let color = mix(a, b, i as f32 / (n - 1) as f32);
        p.rect_filled(
            egui::Rect::from_min_max(egui::pos2(x, rect.bottom() - h), egui::pos2(x + bw, rect.bottom())),
            (bw / 2.0).min(3.0),
            color,
        );
        if *peak > 0.03 {
            let y = rect.bottom() - (*peak * (height - 6.0)).max(3.0) - 3.0;
            p.rect_filled(egui::Rect::from_min_max(egui::pos2(x, y - 2.0), egui::pos2(x + bw, y)), 1.0, color.gamma_multiply(0.7));
        }
    }
}

/// One song row: cover, title, artist · album, duration. Click to play.
fn track_row(ui: &mut egui::Ui, cover: Option<&egui::TextureHandle>, tr: &crate::rspotify::TrackResult, current: bool) -> egui::Response {
    let (rect, resp) = ui.allocate_exact_size(egui::vec2(ui.available_width(), 54.0), egui::Sense::click());
    let resp = resp.on_hover_cursor(egui::CursorIcon::PointingHand);
    let hov = resp.hovered();
    if hov || current {
        let c = if current { mix(t().card, t().accent, 0.14) } else { mix(t().card, t().text, 0.06) };
        ui.painter().rect_filled(rect, 10.0, c);
    }
    let art = egui::Rect::from_min_size(rect.left_top() + egui::vec2(8.0, 7.0), egui::vec2(40.0, 40.0));
    paint_cover(ui.painter(), art, cover, 6.0);
    if hov {
        ui.painter().rect_filled(art, 6.0, egui::Color32::from_black_alpha(110));
        ui.painter().text(art.center(), egui::Align2::CENTER_CENTER, ICON_PLAY, egui::FontId::proportional(20.0), egui::Color32::WHITE);
    }
    let dur = fmt_ms(tr.duration_ms);
    let dur_w = 48.0;
    ui.painter().text(
        egui::pos2(rect.right() - 12.0, rect.center().y),
        egui::Align2::RIGHT_CENTER,
        dur,
        egui::FontId::proportional(12.5),
        t().text_muted,
    );
    let x = art.right() + 12.0;
    let max_w = rect.right() - 12.0 - dur_w - x;
    let title_c = if current { t().accent } else { t().text };
    paint_line(ui, egui::pos2(x, rect.center().y - 9.0), &tr.name, 14.5, title_c, max_w);
    let sub = if tr.album.is_empty() { tr.artist.clone() } else { format!("{}  ·  {}", tr.artist, tr.album) };
    paint_line(ui, egui::pos2(x, rect.center().y + 10.0), &sub, 12.5, t().text_dim, max_w);
    resp
}

impl AppMonitor {
    /// Loads the playing track's cover when it changes and turns finished
    /// downloads into textures.
    fn sync_covers(&mut self, ctx: &egui::Context) {
        match self.now_playing().and_then(|n| n.art) {
            Some((key, src)) if key != self.now_art_requested => {
                self.now_art_requested = key.clone();
                self.covers.request(key, src, 320);
            }
            None if !self.now_art_requested.is_empty() => {
                self.now_art_requested.clear();
                self.now_art = None;
            }
            _ => {}
        }
        while let Ok((key, img)) = self.covers.done.try_recv() {
            // Failed loads stay "pending" so they aren't retried every frame.
            let Some(img) = img else { continue };
            self.cover_pending.remove(&key);
            let to_color = |i: &image::RgbaImage| {
                egui::ColorImage::from_rgba_unmultiplied([i.width() as usize, i.height() as usize], i.as_raw())
            };
            if key.starts_with("np:") {
                if key != self.now_art_requested {
                    continue; // track changed while loading
                }
                let tex = ctx.load_texture("now_art", to_color(&img), egui::TextureOptions::LINEAR);
                let small = image::imageops::resize(&img, 5, 5, image::imageops::FilterType::Triangle);
                let backdrop = ctx.load_texture("now_art_bg", to_color(&small), egui::TextureOptions::LINEAR);
                self.now_art = Some(NowArt { key, tex, backdrop, rgba: std::sync::Arc::new(img) });
            } else {
                let tex = ctx.load_texture(key.clone(), to_color(&img), egui::TextureOptions::LINEAR);
                self.cover_tex.insert(key, tex);
            }
        }
    }

    /// Cached cover texture for a list item; starts the download if needed.
    fn cover(&mut self, url: &Option<String>, size: u32) -> Option<egui::TextureHandle> {
        let url = url.as_ref()?;
        if let Some(tex) = self.cover_tex.get(url) {
            return Some(tex.clone());
        }
        if self.cover_pending.insert(url.clone()) {
            self.covers.request(url.clone(), crate::player::CoverSrc::Url(url.clone()), size);
        }
        None
    }

    /// Search-as-you-type: fires once typing pauses.
    fn tick_search(&mut self) {
        let Some(due) = self.search_due else { return };
        if Instant::now() < due {
            return;
        }
        self.search_due = None;
        let q = self.spotify_search_query.trim().to_string();
        if q == self.search_sent {
            return;
        }
        self.search_sent = q.clone();
        if q.is_empty() {
            self.spotify_search_results.clear();
            self.spotify_search_receiver = None;
            self.spotify_search_status.clear();
            return;
        }
        let (tx, rx) = std::sync::mpsc::channel();
        self.spotify_search_receiver = Some(rx);
        self.spotify_search_status = "Searching…".into();
        std::thread::spawn(move || {
            if let Ok(rt) = tokio::runtime::Runtime::new() {
                let _ = tx.send(rt.block_on(crate::rspotify::search_tracks(&q, 40)));
            }
        });
    }

    fn music_page(&mut self, ui: &mut egui::Ui) {
        page_header(ui, MenuSection::Music, "What's playing in Spotify or any app, and your Spotify library.");
        let np = self.now_playing();
        if np.as_ref().map_or(false, |n| n.track.playing) || self.seek_drag.is_some() {
            ui.ctx().request_repaint(); // visualizer + progress
        }
        if ui.available_width() >= 620.0 {
            let h = ui.available_height();
            ui.horizontal_top(|ui| {
                let left_w = (ui.available_width() * 0.44).clamp(290.0, 400.0);
                ui.allocate_ui_with_layout(egui::vec2(left_w, h), egui::Layout::top_down(egui::Align::Min), |ui| {
                    egui::ScrollArea::vertical().id_source("player_col").auto_shrink([false, false]).show(ui, |ui| {
                        // Shrink the cover on short windows so the controls
                        // and visualizer stay in view.
                        self.player_card(ui, &np, (h - 330.0).clamp(140.0, 280.0));
                        ui.add_space(12.0);
                        self.chatbox_card(ui, &np);
                    });
                });
                ui.add_space(16.0);
                ui.allocate_ui_with_layout(
                    egui::vec2(ui.available_width(), h),
                    egui::Layout::top_down(egui::Align::Min),
                    |ui| self.library(ui, &np, None),
                );
            });
        } else {
            egui::ScrollArea::vertical().id_source("music_narrow").auto_shrink([false, false]).show(ui, |ui| {
                self.player_card(ui, &np, 240.0);
                ui.add_space(12.0);
                self.chatbox_card(ui, &np);
                ui.add_space(20.0);
                self.library(ui, &np, Some(440.0));
            });
        }
    }

    /// Big now-playing card: cover, track, seek, transport, visualizer, over
    /// a soft backdrop made from the cover's colours.
    fn player_card(&mut self, ui: &mut egui::Ui, np: &Option<crate::player::NowPlaying>, art_max: f32) {
        let bg = ui.painter().add(egui::Shape::Noop);
        let inner = egui::Frame::none().inner_margin(egui::Margin::same(22.0)).show(ui, |ui| {
            ui.set_width(ui.available_width());
            let tex = self.now_art.as_ref().filter(|_| np.is_some()).map(|a| a.tex.clone());
            // Album covers are square; video thumbnails keep their shape.
            let aspect = tex.as_ref().map_or(1.0, |t| t.aspect_ratio());
            let w = ui.available_width();
            let size = if aspect > 1.15 {
                egui::vec2(w, w / aspect).min(egui::vec2(art_max * aspect, art_max))
            } else {
                egui::Vec2::splat(w.min(art_max))
            };
            ui.vertical_centered(|ui| {
                let (rect, _) = ui.allocate_exact_size(size, egui::Sense::hover());
                ui.painter().add(egui::Shape::mesh(
                    egui::epaint::Shadow {
                        offset: egui::vec2(0.0, 10.0),
                        blur: 28.0,
                        spread: 0.0,
                        color: egui::Color32::from_black_alpha(if t().is_light() { 50 } else { 120 }),
                    }
                    .tessellate(rect, 16.0),
                ));
                paint_cover(ui.painter(), rect, tex.as_ref(), 16.0);
            });
            ui.add_space(18.0);
            let Some(n) = np else {
                ui.label(egui::RichText::new("Nothing playing").size(22.0).strong().color(t().text));
                ui.add_space(4.0);
                ui.label(label_dim("Play something in Spotify, a browser, or any music app."));
                ui.add_space(6.0);
                return;
            };
            let tr = &n.track;
            let status = if tr.playing { "NOW PLAYING" } else { "PAUSED" };
            ui.label(
                egui::RichText::new(format!("{status}  ·  {}", n.app.to_uppercase()))
                    .size(11.5)
                    .strong()
                    .color(if tr.playing { t().accent } else { t().text_muted }),
            );
            ui.add_space(4.0);
            ui.add(egui::Label::new(egui::RichText::new(&tr.title).size(22.0).strong().color(t().text)).truncate(true));
            let sub = if n.album.is_empty() || n.album == tr.title {
                tr.artist.clone()
            } else {
                format!("{}  ·  {}", tr.artist, n.album)
            };
            ui.add(egui::Label::new(egui::RichText::new(sub).size(14.0).color(t().text_dim)).truncate(true));
            ui.add_space(14.0);

            let dur = tr.duration_s;
            let frac = if dur > 0.0 { (tr.position_s / dur) as f32 } else { 0.0 };
            // Streams/videos without a length get no bar, just elapsed time.
            let seek = if dur > 0.0 { seek_bar(ui, frac, &mut self.seek_drag, true) } else { None };
            if let Some(f) = seek {
                let secs = f as f64 * dur;
                crate::player::send(n.source, crate::player::Cmd::Seek(secs), tr.playing);
                // Show the new position right away instead of waiting for a poll.
                match n.source {
                    crate::player::Source::Spotify => {
                        if let Some(sp) = self.spotify_now_playing.as_mut() {
                            sp.progress_ms = (secs * 1000.0) as u64;
                        }
                        self.spotify_polled_at = Instant::now();
                    }
                    crate::player::Source::Session => {
                        if let Some(m) = self.media_info.as_mut() {
                            m.position_secs = secs;
                        }
                        self.media_polled_at = Instant::now();
                    }
                }
            }
            let shown = self.seek_drag.map(|f| f as f64 * dur).unwrap_or(tr.position_s);
            ui.horizontal(|ui| {
                let small = |s: String| egui::RichText::new(s).size(12.0).monospace().color(t().text_muted);
                ui.label(small(fmt_secs_short(shown)));
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if dur > 0.0 {
                        ui.label(small(fmt_secs_short(dur)));
                    }
                });
            });
            ui.add_space(6.0);

            // Transport, centred.
            let row_w = 44.0 * 2.0 + 60.0 + 2.0 * 20.0;
            ui.horizontal(|ui| {
                ui.add_space(((ui.available_width() - row_w) / 2.0).max(0.0));
                ui.spacing_mut().item_spacing.x = 20.0;
                let mut cmd = None;
                ui.vertical(|ui| {
                    ui.add_space(8.0);
                    if round_button(ui, ICON_PREV, 22.0, false).on_hover_text("Previous").clicked() {
                        cmd = Some(crate::player::Cmd::Prev);
                    }
                });
                if round_button(ui, if tr.playing { ICON_PAUSE } else { ICON_PLAY }, 30.0, true).clicked() {
                    cmd = Some(crate::player::Cmd::TogglePlay);
                }
                ui.vertical(|ui| {
                    ui.add_space(8.0);
                    if round_button(ui, ICON_NEXT, 22.0, false).on_hover_text("Next").clicked() {
                        cmd = Some(crate::player::Cmd::Next);
                    }
                });
                if let Some(cmd) = cmd {
                    crate::player::send(n.source, cmd, tr.playing);
                }
            });
            ui.add_space(14.0);
            let bins = if tr.playing { crate::loopback::visualizer_spectrum() } else { [0.0; 32] };
            visualizer(ui, &bins, &mut self.vis_peaks, 56.0);
        });

        // Backdrop: card colour, the cover stretched from a 5×5 copy (reads as
        // a soft blur of its colours), then the card colour again on top so
        // text keeps contrast on any cover.
        let rect = inner.response.rect;
        let rounding = egui::Rounding::same(18.0);
        let mut shapes = vec![
            egui::Shape::mesh(card_frame().shadow.tessellate(rect, rounding)),
            egui::Shape::rect_filled(rect, rounding, t().card),
        ];
        if let Some(art) = self.now_art.as_ref().filter(|_| np.is_some()) {
            let light = t().is_light();
            let mut s = egui::epaint::RectShape::filled(
                rect,
                rounding,
                if light { egui::Color32::WHITE } else { egui::Color32::from_gray(120) },
            );
            s.fill_texture_id = art.backdrop.id();
            s.uv = egui::Rect::from_min_max(egui::pos2(0.1, 0.1), egui::pos2(0.9, 0.9));
            shapes.push(s.into());
            let veil = t().card.gamma_multiply(if light { 0.72 } else { 0.45 });
            shapes.push(egui::Shape::rect_filled(rect, rounding, veil));
        }
        shapes.push(egui::Shape::rect_stroke(rect, rounding, egui::Stroke::new(1.0, t().border)));
        ui.painter().set(bg, egui::Shape::Vec(shapes));
    }

    /// The one chatbox sender for music (Spotify or any app), using the
    /// template from the Chatbox page.
    fn chatbox_card(&mut self, ui: &mut egui::Ui, np: &Option<crate::player::NowPlaying>) {
        card_frame().show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.label(overline("VRCHAT CHATBOX"));
            ui.add_space(8.0);
            if switch(ui, &mut self.chatbox.live, "Show what's playing in your chatbox").changed() {
                self.chatbox.save();
            }
            ui.add_space(10.0);
            ui.label(egui::RichText::new(if self.chatbox.live { "SENDING" } else { "PREVIEW" }).size(10.5).color(
                if self.chatbox.live { t().accent } else { t().text_muted },
            ));
            ui.add_space(4.0);
            let preview = np.as_ref().map(|n| crate::chatbox::render(&self.chatbox.template, &n.track));
            egui::Frame::none()
                .fill(egui::Color32::from_rgba_unmultiplied(16, 16, 20, 235))
                .rounding(egui::Rounding::same(12.0))
                .inner_margin(egui::Margin::symmetric(14.0, 10.0))
                .show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    let text = preview.clone().filter(|p| !p.is_empty()).unwrap_or_else(|| "Nothing playing".into());
                    ui.add(egui::Label::new(egui::RichText::new(text).size(13.5).color(egui::Color32::from_gray(240))).wrap(true));
                });
            ui.add_space(10.0);
            ui.horizontal(|ui| {
                if ui.add_enabled(preview.is_some(), egui::Button::new("\u{F06A0}  Send once")).clicked() {
                    if let Some(msg) = preview {
                        self.send_chatbox(msg, true);
                    }
                }
                if ui.button("\u{F03EB}  Edit template").clicked() {
                    self.selected_section = MenuSection::Chatbox;
                }
            });
        });
    }

    /// Spotify search + playlists. `list_h`: fixed list height in the narrow
    /// layout; `None` fills the column.
    fn library(&mut self, ui: &mut egui::Ui, np: &Option<crate::player::NowPlaying>, list_h: Option<f32>) {
        if !self.spotify_authenticated {
            ui.label(overline("SPOTIFY LIBRARY"));
            ui.add_space(4.0);
            ui.label(label_dim("Connect Spotify to search songs and browse your playlists here."));
            ui.add_space(10.0);
            egui::ScrollArea::vertical().id_source("spotify_connect").show(ui, |ui| {
                self.spotify_connect(ui);
            });
            return;
        }
        let playing_uri = np.as_ref().and_then(|n| n.uri.clone());
        ui.horizontal(|ui| {
            for (tab, label) in [(LibraryTab::Search, "\u{F0349}  Search"), (LibraryTab::Playlists, "\u{F0CB8}  Playlists")] {
                if chip(ui, label, self.library_tab == tab).clicked() {
                    self.library_tab = tab;
                }
            }
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if ui.small_button("Disconnect").on_hover_text("Sign out of Spotify").clicked() {
                    delete_spotify_token_cache();
                    self.spotify_authenticated = false;
                    self.spotify_now_playing = None;
                }
            });
        });
        ui.add_space(10.0);
        match self.library_tab {
            LibraryTab::Search => self.search_view(ui, playing_uri.as_deref(), list_h),
            LibraryTab::Playlists => self.playlists_view(ui, playing_uri.as_deref(), list_h),
        }
    }

    fn search_view(&mut self, ui: &mut egui::Ui, playing: Option<&str>, list_h: Option<f32>) {
        let resp = ui.add(
            egui::TextEdit::singleline(&mut self.spotify_search_query)
                .hint_text(format!("{ICON_SEARCH}  Songs, artists, albums"))
                .desired_width(f32::INFINITY)
                .margin(egui::vec2(12.0, 9.0)),
        );
        if resp.changed() {
            self.search_due = Some(Instant::now() + Duration::from_millis(350));
        }
        if resp.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) {
            self.search_sent.clear(); // Enter re-runs the same query
            self.search_due = Some(Instant::now());
        }
        ui.add_space(8.0);
        if !self.spotify_search_status.is_empty() {
            ui.label(label_dim(&self.spotify_search_status));
        } else if self.spotify_search_results.is_empty() {
            ui.add_space(48.0);
            ui.vertical_centered(|ui| {
                ui.label(egui::RichText::new(ICON_SEARCH).size(44.0).color(t().text_muted));
                ui.add_space(8.0);
                let (head, sub) = if self.search_sent.is_empty() {
                    ("Search Spotify", "Find any song, then click it to play. It keeps going through the album.")
                } else {
                    ("No songs found", "Try a different spelling or the artist's name.")
                };
                ui.label(egui::RichText::new(head).size(18.0).strong().color(t().text));
                ui.add_space(2.0);
                ui.label(label_dim(sub));
            });
            return;
        }
        let tracks = std::mem::take(&mut self.spotify_search_results);
        let rows: Vec<usize> = (0..tracks.len()).collect();
        // Search results continue through the song's album.
        self.track_list(ui, &tracks, &rows, None, playing, list_h, "search_list");
        self.spotify_search_results = tracks;
    }

    fn playlists_view(&mut self, ui: &mut egui::Ui, playing: Option<&str>, list_h: Option<f32>) {
        let loading = self.spotify_playlists_receiver.is_some();
        if self.spotify_playlists.is_empty() && !loading && !self.playlists_loaded {
            self.load_playlists();
        }
        if let Some(pl) = self.open_playlist.clone() {
            self.playlist_detail(ui, &pl, playing, list_h);
            return;
        }
        if loading && self.spotify_playlists.is_empty() {
            ui.label(label_dim("Loading your playlists…"));
            return;
        }
        if self.spotify_playlists.is_empty() {
            ui.label(label_dim("No playlists on this account."));
            return;
        }
        // Cover grid.
        const GAP: f32 = 14.0;
        let width = ui.available_width() - 12.0; // room for the scrollbar
        let cols = ((width + GAP) / (150.0 + GAP)).floor().max(2.0) as usize;
        let tile = (width - GAP * (cols as f32 - 1.0)) / cols as f32;
        let row_h = tile + 52.0;
        let lists = std::mem::take(&mut self.spotify_playlists);
        let mut open = None;
        let mut area = egui::ScrollArea::vertical().id_source("playlist_grid").auto_shrink([false, false]);
        if let Some(h) = list_h {
            area = area.max_height(h);
        }
        area.show_rows(ui, row_h, (lists.len() + cols - 1) / cols, |ui, range| {
            for r in range {
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = GAP;
                    for pl in lists.iter().skip(r * cols).take(cols) {
                        let cover = self.cover(&pl.image_url, 320);
                        let (rect, resp) = ui.allocate_exact_size(egui::vec2(tile, row_h - 6.0), egui::Sense::click());
                        let resp = resp.on_hover_cursor(egui::CursorIcon::PointingHand);
                        if resp.hovered() {
                            ui.painter().rect_filled(rect.expand(6.0), 14.0, mix(t().card, t().text, 0.06));
                        }
                        let art = egui::Rect::from_min_size(rect.min, egui::Vec2::splat(tile));
                        paint_cover(ui.painter(), art, cover.as_ref(), 10.0);
                        if resp.hovered() {
                            let c = art.right_bottom() - egui::vec2(26.0, 26.0);
                            ui.painter().circle_filled(c, 18.0, t().accent);
                            ui.painter().text(c, egui::Align2::CENTER_CENTER, ICON_PLAY, egui::FontId::proportional(18.0), on_accent());
                        }
                        paint_line(ui, egui::pos2(rect.left(), art.bottom() + 15.0), &pl.name, 14.0, t().text, tile);
                        let sub = if pl.owner.is_empty() {
                            format!("{} songs", pl.track_count)
                        } else {
                            format!("{} songs  ·  {}", pl.track_count, pl.owner)
                        };
                        paint_line(ui, egui::pos2(rect.left(), art.bottom() + 34.0), &sub, 12.0, t().text_muted, tile);
                        if resp.clicked() {
                            open = Some(pl.clone());
                        }
                    }
                });
            }
        });
        self.spotify_playlists = lists;
        if let Some(pl) = open {
            self.open_playlist_tracks(pl);
        }
    }

    fn load_playlists(&mut self) {
        self.playlists_loaded = true;
        let (tx, rx) = std::sync::mpsc::channel();
        self.spotify_playlists_receiver = Some(rx);
        std::thread::spawn(move || {
            if let Ok(rt) = tokio::runtime::Runtime::new() {
                let _ = tx.send(rt.block_on(crate::rspotify::get_user_playlists()));
            }
        });
    }

    fn open_playlist_tracks(&mut self, pl: crate::rspotify::PlaylistInfo) {
        self.track_filter.clear();
        self.spotify_playlist_tracks.clear();
        let id = pl.id.clone();
        self.open_playlist = Some(pl);
        let (tx, rx) = std::sync::mpsc::channel();
        self.spotify_playlist_tracks_receiver = Some(rx);
        std::thread::spawn(move || {
            if let Ok(rt) = tokio::runtime::Runtime::new() {
                let _ = tx.send(rt.block_on(crate::rspotify::get_playlist_tracks(&id)));
            }
        });
    }

    fn playlist_detail(&mut self, ui: &mut egui::Ui, pl: &crate::rspotify::PlaylistInfo, playing: Option<&str>, list_h: Option<f32>) {
        let context = format!("spotify:playlist:{}", pl.id);
        let loading = self.spotify_playlist_tracks_receiver.is_some();
        ui.horizontal(|ui| {
            if round_button(ui, ICON_BACK, 18.0, false).on_hover_text("All playlists").clicked() {
                self.open_playlist = None;
            }
            ui.add_space(4.0);
            let cover = self.cover(&pl.image_url, 320);
            cover_image(ui, cover.as_ref(), 72.0, 10.0);
            ui.add_space(6.0);
            ui.vertical(|ui| {
                ui.add_space(6.0);
                ui.add(egui::Label::new(egui::RichText::new(&pl.name).size(20.0).strong().color(t().text)).truncate(true));
                ui.label(label_dim(format!("{} songs{}", pl.track_count, if pl.owner.is_empty() { String::new() } else { format!("  ·  {}", pl.owner) })));
            });
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                let first = self.spotify_playlist_tracks.first().map(|t| t.uri.clone());
                if let Some(uri) = first {
                    if round_button(ui, ICON_PLAY, 24.0, true).on_hover_text("Play").clicked() {
                        crate::player::play_spotify(uri, Some(context.clone()));
                    }
                }
            });
        });
        if self.open_playlist.is_none() {
            return;
        }
        ui.add_space(10.0);
        ui.add(
            egui::TextEdit::singleline(&mut self.track_filter)
                .hint_text(format!("{ICON_SEARCH}  Filter songs"))
                .desired_width(f32::INFINITY)
                .margin(egui::vec2(12.0, 8.0)),
        );
        ui.add_space(8.0);
        if loading && self.spotify_playlist_tracks.is_empty() {
            ui.label(label_dim("Loading songs…"));
            return;
        }
        let tracks = std::mem::take(&mut self.spotify_playlist_tracks);
        let needle = self.track_filter.trim().to_lowercase();
        let rows: Vec<usize> = (0..tracks.len())
            .filter(|&i| {
                needle.is_empty() || {
                    let tr = &tracks[i];
                    tr.name.to_lowercase().contains(&needle)
                        || tr.artist.to_lowercase().contains(&needle)
                        || tr.album.to_lowercase().contains(&needle)
                }
            })
            .collect();
        if rows.is_empty() {
            ui.label(label_dim("No songs match."));
        } else {
            self.track_list(ui, &tracks, &rows, Some(&context), playing, list_h, "playlist_list");
        }
        self.spotify_playlist_tracks = tracks;
    }

    /// Virtualised song list (only visible rows are laid out / load covers).
    /// `context`: playlist to keep playing through; `None` uses each song's album.
    #[allow(clippy::too_many_arguments)]
    fn track_list(
        &mut self,
        ui: &mut egui::Ui,
        tracks: &[crate::rspotify::TrackResult],
        rows: &[usize],
        context: Option<&str>,
        playing: Option<&str>,
        list_h: Option<f32>,
        id: &str,
    ) {
        let mut play = None;
        let mut area = egui::ScrollArea::vertical().id_source(id).auto_shrink([false, false]);
        if let Some(h) = list_h {
            area = area.max_height(h);
        }
        ui.spacing_mut().item_spacing.y = 2.0;
        area.show_rows(ui, 54.0, rows.len(), |ui, range| {
            for &i in &rows[range] {
                let tr = &tracks[i];
                let cover = self.cover(&tr.image_url, 96);
                let current = playing.map_or(false, |p| p == tr.uri);
                if track_row(ui, cover.as_ref(), tr, current).clicked() {
                    let ctx = context.map(str::to_string).or_else(|| tr.album_uri.clone());
                    play = Some((tr.uri.clone(), ctx));
                }
            }
        });
        if let Some((uri, ctx)) = play {
            crate::player::play_spotify(uri, ctx);
        }
    }

    /// App keys + sign-in, shown until Spotify is connected.
    fn spotify_connect(&mut self, ui: &mut egui::Ui) {
            // ── Developer app keys (end users paste these) ─────
            card_frame().show(ui, |ui| {
                ui.label(
                    overline("SPOTIFY APP KEYS"),
                );
                ui.add_space(4.0);
                ui.label(label_dim(
                    "Create a Spotify Developer app, then paste Client ID and Secret. Saved encrypted for this Windows user.",
                ));
                ui.add_space(8.0);

                ui.add_space(8.0);
                ui.label(label_dim("Client ID"));
                if ui
                    .add(
                        egui::TextEdit::singleline(&mut self.spotify_client_id)
                            .hint_text("Client ID")
                            .desired_width(ui.available_width()),
                    )
                    .changed()
                {
                    crate::secrets::set(
                        crate::secrets::SPOTIFY_CLIENT_ID,
                        &self.spotify_client_id,
                    );
                }
                ui.add_space(4.0);
                ui.label(label_dim("Client Secret"));
                if ui
                    .add(
                        egui::TextEdit::singleline(&mut self.spotify_client_secret)
                            .password(true)
                            .hint_text("Client Secret")
                            .desired_width(ui.available_width()),
                    )
                    .changed()
                {
                    crate::secrets::set(
                        crate::secrets::SPOTIFY_CLIENT_SECRET,
                        &self.spotify_client_secret,
                    );
                }
                ui.add_space(4.0);
                ui.label(label_dim("Redirect URI (must match the Spotify dashboard)"));
                if ui
                    .add(
                        egui::TextEdit::singleline(&mut self.spotify_redirect_uri)
                            .hint_text("http://127.0.0.1:8000/callback")
                            .desired_width(ui.available_width()),
                    )
                    .changed()
                {
                    crate::secrets::set(
                        crate::secrets::SPOTIFY_REDIRECT_URI,
                        &self.spotify_redirect_uri,
                    );
                }
                ui.add_space(8.0);
                if ui.button("Open Spotify Developer Dashboard").clicked() {
                    let _ = open::that("https://developer.spotify.com/dashboard");
                }
            });
            ui.add_space(10.0);

            // ── Not connected ──────────────────────────────────
            card_frame().show(ui, |ui| {
                ui.label(
                    egui::RichText::new("Not connected")
                        .size(15.0)
                        .color(t().accent),
                );
                ui.add_space(6.0);
                ui.label(label_dim(
                    "Connect your Spotify account to display now-playing info \
                     and send it to VRChat via OSC.",
                ));
                ui.add_space(12.0);
                if ui.button("󰌆  Authenticate with Spotify").clicked() {
                    std::thread::spawn(|| {
                        let rt = tokio::runtime::Runtime::new().unwrap();
                        let _ = rt.block_on(crate::rspotify::init_spotify());
                    });
                    // The modal only appears if auto-capture is
                    // unavailable (checked via the auth-needed channel).
                    self.spotify_authenticated = true;
                }
                ui.add_space(6.0);
                ui.label(label_dim(
                    "Tip: if controls stop working after adding new features, \
                     disconnect and re-authenticate to refresh scopes.",
                ));
            });
    }
}
