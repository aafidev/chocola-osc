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
#[derive(PartialEq, Copy, Clone)]
#[derive(PartialEq, Copy, Clone)]
pub enum SpotifyTab {
    NowPlaying,
    Search,
    Playlists,
}

#[derive(PartialEq, Copy, Clone)]
pub enum VRChatDetailTab {
    Info,
    Avatars,
}

#[derive(PartialEq, Copy, Clone)]
pub enum MenuSection {
    Home,
    Apps,
    Joystick,
    Spotify,
    MediaSession,
    Clock,
    YtDl,
    VRChat,
    ShaderAudio,
}

/// Rich data sent from the main thread to the Discord RPC worker.
struct RpcUpdate {
    app_id: String,
    state: String,
    details: String,
    world_start: Option<u64>,
    join_secret: Option<String>,
}
pub struct AppMonitor {
pub struct AppMonitor {
    pub custom_text: String,
    pub app_list: Vec<String>,
    pub joystick_pos: egui::Vec2,
    pub speed_multiplier: f32,
    pub clock_enabled: bool,
    pub last_clock_send: Instant,
    discord_app_id_input: String,
    discord_app_id_input: String,
    app_list_sender: Sender<()>,
    app_list_sender: Sender<()>,
    app_list_receiver: Receiver<Vec<String>>,

    rpc_update_sender: Sender<RpcUpdate>,

    uptime_receiver: Receiver<u64>,
    uptime_seconds: u64,

    send_all_sender: Option<Sender<()>>,

    last_joystick_send: Instant,
    last_joystick_pos: egui::Vec2,
    last_joystick_pos: egui::Vec2,
    last_discord_update: Instant,
    last_discord_update: Instant,
    /// Last auto-refresh of the running-apps list (30 s cadence).
    last_apps_refresh: Instant,
    pub spotify_authenticated: bool,
    pub selected_section: MenuSection,
    pub spotify_osc_stop: Option<std::sync::mpsc::Sender<()>>,

    pub spotify_now_playing: Option<crate::rspotify::NowPlayingInfo>,
    spotify_update_receiver: Option<std::sync::mpsc::Receiver<Option<crate::rspotify::NowPlayingInfo>>>,
    spotify_update_receiver: Option<std::sync::mpsc::Receiver<Option<crate::rspotify::NowPlayingInfo>>>,
    pub youtube_url: String,
    pub ytdl_status: String,
    ytdl_status_sender: Option<std::sync::mpsc::Sender<String>>,
    ytdl_status_receiver: Option<std::sync::mpsc::Receiver<String>>,
    ytdl_status_receiver: Option<std::sync::mpsc::Receiver<String>>,
    pub yt_search_query: String,
    pub yt_search_results: Vec<YouTubeVideo>,
    pub yt_search_status: String,
    pub yt_search_result_receiver: Option<std::sync::mpsc::Receiver<Result<Vec<YouTubeVideo>, String>>>,
    pub yt_search_result_receiver: Option<std::sync::mpsc::Receiver<Result<Vec<YouTubeVideo>, String>>>,
    pub weather_location: String,
    pub weather_temp: Option<f64>,
    pub weather_status: String,
    pub last_weather_update: Instant,
    pub weather_api_key_input: String,
    pub weather_result_receiver: Option<std::sync::mpsc::Receiver<Result<crate::weather::WeatherResult, Box<dyn std::error::Error + Send>>>>,
    pub weather_result_receiver: Option<std::sync::mpsc::Receiver<Result<crate::weather::WeatherResult, Box<dyn std::error::Error + Send>>>>,
    pub weather_osc_enabled: bool,
    pub show_spotify_auth_modal: bool,
    pub show_spotify_auth_modal: bool,
    pub spotify_auth_code_input: String,
    pub spotify_client_id: String,
    pub spotify_client_secret: String,
    pub spotify_redirect_uri: String,
    pub spotify_playlist_tracks_receiver: Option<std::sync::mpsc::Receiver<Vec<crate::rspotify::TrackResult>>>,
    fonts_loaded: bool,
    pub show_weather_settings: bool,
    pub show_discord_settings: bool,
    pub show_appearance: bool,
    theme_id: ThemeId,
    chocola_avatar: Option<egui::TextureHandle>,
    /// Lines from the log file containing world markers, populated on demand.
    vrchat_log_sample: Vec<String>,
    vrchat_world_group_name: Option<String>,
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
    vrchat_world_receiver: Option<std::sync::mpsc::Receiver<crate::vrchat_log::WorldInfo>>,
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
    pub spotify_tab: SpotifyTab,
    pub spotify_progress_ms: u64,
    pub spotify_duration_ms: u64,
    pub spotify_is_playing: bool,
    pub spotify_album_art: Option<egui::TextureHandle>,
    spotify_album_art_url: String,
    spotify_art_receiver: Option<std::sync::mpsc::Receiver<Result<Vec<u8>, String>>>,

    pub spotify_search_query: String,
    pub spotify_search_results: Vec<crate::rspotify::TrackResult>,
    spotify_search_receiver: Option<std::sync::mpsc::Receiver<Vec<crate::rspotify::TrackResult>>>,
    pub spotify_search_status: String,

    pub spotify_playlists: Vec<crate::rspotify::PlaylistInfo>,
    spotify_playlists_receiver: Option<std::sync::mpsc::Receiver<Vec<crate::rspotify::PlaylistInfo>>>,
    pub spotify_playlist_tracks: Vec<crate::rspotify::TrackResult>,
    spotify_playlist_tracks_receiver: Option<std::sync::mpsc::Receiver<Vec<crate::rspotify::TrackResult>>>,
    pub spotify_selected_playlist_name: String,

    // Media Session (Windows SMTC)
    pub media_info: Option<crate::media::MediaInfo>,
    media_update_receiver: Option<std::sync::mpsc::Receiver<Option<crate::media::MediaInfo>>>,
    pub media_osc_enabled: bool,
    #[allow(dead_code)]
fn card_frame() -> egui::Frame {
    egui::Frame::none()
        .fill(egui::Color32::from_rgb(24, 24, 42))
        .rounding(egui::Rounding::same(8.0))
        .inner_margin(egui::Margin::same(14.0))
        .stroke(egui::Stroke::new(1.0, egui::Color32::from_rgb(42, 42, 68)))
}
const BORDER_COLOR: egui::Color32 = egui::Color32::from_rgb(50, 50, 80);
fn section_heading(text: &str, color: egui::Color32) -> egui::RichText {
    egui::RichText::new(text).size(22.0).strong().color(color)
}
        .fill(CARD_COLOR)
fn label_dim(text: impl Into<String>) -> egui::RichText {
    egui::RichText::new(text.into())
        .size(13.0)
        .color(egui::Color32::from_rgb(130, 140, 185))
}
fn section_heading(text: &str, color: egui::Color32) -> egui::RichText {
impl Default for AppMonitor {
}

fn label_dim(text: impl Into<String>) -> egui::RichText {
    egui::RichText::new(text.into())
        .size(14.0)
        .color(TEXT_DIM)
}

impl Default for AppMonitor {
            loop {
                thread::sleep(Duration::from_secs(1));
                if tx_uptime.send(start.elapsed().as_secs()).is_err() {
                    break;
fn section_heading(text: &str, color: egui::Color32) -> egui::RichText {
            }
        });
                    break;
        thread::spawn(move || {
            let mut app_id = "986747491649224704".to_string();
            let mut ipc = crate::discord_ipc::DiscordIpc::new(&app_id);
            let app_start_time = unix_timestamp_now();
        std::cell::RefCell::new(std::collections::HashMap::new());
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
            let mut app_id_u64 = 986747491649224704u64;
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
                let state_c   = upd.state.clone();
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
                    let act = act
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
        };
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
        let (vrc_cmd_tx, vrc_cmd_rx) = std::sync::mpsc::channel::<crate::vrchat_api::VRChatCommand>();
        thread::spawn(move || {
            let mut app_id = "986747491649224704".to_string();
            let mut ipc = crate::discord_ipc::DiscordIpc::new(&app_id);
            let app_start_time = unix_timestamp_now();
        // VRChat friend manager worker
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
                if let Ok(new_id) = upd.app_id.parse::<u64>() {
            while let Ok(upd) = rx_rpc_update.recv() {
                if upd.app_id != app_id {
                    app_id = upd.app_id.clone();
                    ipc = crate::discord_ipc::DiscordIpc::new(&app_id);
                }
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
                    } else {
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
                let result = rt.block_on(crate::weather::get_weather_for_current_location(api_key));
        let (ytdl_status_sender, ytdl_status_receiver) = std::sync::mpsc::channel();
            weather_osc_enabled: false,
        // Media Session polling thread (every 2 s)
        let (media_sender, media_receiver) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            loop {
                let info = crate::media::get_current_media();
                let _ = media_sender.send(info);
                std::thread::sleep(std::time::Duration::from_secs(2));
            }
        });
609:pub fn spawn() {
622:fn capture_thread() {
648:fn run_session() -> windows::core::Result<()> {
        // VRChat presence is polled by the API worker (VRCX-style) — no log parsing.
            vrchat_world_group_name: None,
        // VRChat friend manager worker
        let (vrc_cmd_tx, vrc_cmd_rx) =
            std::sync::mpsc::channel::<crate::vrchat_api::VRChatCommand>();
        let (vrc_evt_tx, vrc_evt_rx) = std::sync::mpsc::channel::<crate::vrchat_api::VRChatEvent>();
        crate::vrchat_api::spawn_worker(vrc_cmd_rx, vrc_evt_tx);
        let (weather_result_sender, weather_result_receiver) = std::sync::mpsc::channel();
        let (weather_result_sender, weather_result_receiver) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            // First fetch runs immediately — the UI starts on "Loading..." and
            // this worker otherwise fills it 10 s in (the "app catches up"
            // feeling on relaunch). Re-reads the key every poll so pasted
            // keys land without a restart.
            let mut last_poll = Instant::now()
                .checked_sub(Duration::from_secs(60))
                .unwrap_or_else(Instant::now);
            loop {
                if last_poll.elapsed() >= std::time::Duration::from_secs(10) {
                    let api_key = crate::secrets::get(crate::secrets::WEATHER_API_KEY);
                    let result = rt.block_on(crate::weather::get_weather_for_current_location(api_key));
                    let _ = weather_result_sender.send(result);
                    last_poll = Instant::now();
                }
                std::thread::sleep(std::time::Duration::from_millis(200));
            }
        });
        });

        Self {
            custom_text: String::new(),
            app_list: get_running_apps(),
            joystick_pos: egui::Vec2::ZERO,
            speed_multiplier: 1.0,
            clock_enabled: false,
            last_clock_send: Instant::now(),

            discord_app_id_input: crate::secrets::get(crate::secrets::DISCORD_APP_ID)
        // Load fonts and base style once
        if !self.fonts_loaded {
            let mut fonts = egui::FontDefinitions::default();
            if let Ok(font_data) = std::fs::read("fonts/ZedMonoNerdFont-Regular.ttf") {
                fonts.font_data.insert(
                    "nerd".to_owned(),
                    egui::FontData::from_owned(font_data).into(),
                );
                fonts.families
                    .entry(egui::FontFamily::Proportional)
                    .or_default()
                    .insert(0, "nerd".to_owned());
                fonts.families
                    .entry(egui::FontFamily::Monospace)
                    .or_default()
                    .insert(0, "nerd".to_owned());
            }
            ctx.set_fonts(fonts);
                    );
            let mut style = (*ctx.style()).clone();
            style.text_styles.insert(
                egui::TextStyle::Heading,
                egui::FontId::proportional(24.0),
            last_joystick_pos: egui::Vec2::ZERO,
            style.text_styles.insert(
            last_discord_update: Instant::now(),
                egui::FontId::proportional(15.0),
            last_apps_refresh: Instant::now().checked_sub(Duration::from_secs(60))
                .unwrap_or_else(Instant::now),
                egui::TextStyle::Button,
            selected_section: MenuSection::Home,
            );
            style.spacing.item_spacing = egui::vec2(8.0, 5.0);
            style.spacing.button_padding = egui::vec2(12.0, 6.0);
            style.spacing.window_margin = egui::Margin::same(16.0);
            ctx.set_style(style);
                }
            self.fonts_loaded = true;
        }
        if !self.fonts_loaded {
        // Theme — applied every frame
        let mut visuals = egui::Visuals::dark();
        visuals.window_fill           = egui::Color32::from_rgb(18, 18, 32);
        visuals.panel_fill            = egui::Color32::from_rgb(18, 18, 32);
        visuals.extreme_bg_color      = egui::Color32::from_rgb(10, 10, 20);
        visuals.faint_bg_color        = egui::Color32::from_rgb(22, 22, 38);
        visuals.window_rounding       = egui::Rounding::same(8.0);
        visuals.window_stroke         = egui::Stroke::new(1.0, egui::Color32::from_rgb(48, 48, 72));
        visuals.widgets.inactive.bg_fill      = egui::Color32::from_rgb(28, 28, 50);
        visuals.widgets.inactive.weak_bg_fill = egui::Color32::from_rgb(28, 28, 50);
        visuals.widgets.inactive.rounding     = egui::Rounding::same(5.0);
        visuals.widgets.hovered.bg_fill       = egui::Color32::from_rgb(38, 38, 64);
        visuals.widgets.hovered.weak_bg_fill  = egui::Color32::from_rgb(38, 38, 64);
        visuals.widgets.hovered.rounding      = egui::Rounding::same(5.0);
        visuals.widgets.active.bg_fill        = egui::Color32::from_rgb(60, 110, 220);
        visuals.widgets.active.weak_bg_fill   = egui::Color32::from_rgb(60, 110, 220);
        visuals.widgets.active.rounding       = egui::Rounding::same(5.0);
        visuals.selection.bg_fill             = egui::Color32::from_rgb(60, 110, 220);
        visuals.override_text_color = Some(egui::Color32::from_rgb(220, 225, 255));
        ctx.set_visuals(visuals);
                    println!("✅ Inter font loaded successfully.");
        // --- Push overview snapshot to the SteamVR overlay ---
        let mut style = (*ctx.style()).clone();
        let mut visuals = egui::Visuals::dark();
        visuals.window_fill = egui::Color32::from_rgba_unmultiplied(18, 18, 32, 220); // Semi-transparent
        visuals.panel_fill = egui::Color32::from_rgba_unmultiplied(18, 18, 32, 220); // Semi-transparent
        visuals.extreme_bg_color = egui::Color32::from_rgba_unmultiplied(10, 10, 20, 200); // Semi-transparent
        visuals.faint_bg_color = egui::Color32::from_rgba_unmultiplied(22, 22, 38, 220); // Semi-transparent
        visuals.window_rounding = egui::Rounding::same(12.0); // Rounded corners for VR
        visuals.window_stroke = egui::Stroke::new(1.5, egui::Color32::from_rgb(60, 110, 220)); // Accent color
        visuals.widgets.inactive.bg_fill = egui::Color32::from_rgba_unmultiplied(28, 28, 50, 200); // Semi-transparent
        visuals.widgets.inactive.weak_bg_fill = egui::Color32::from_rgba_unmultiplied(28, 28, 50, 200); // Semi-transparent
        visuals.widgets.inactive.rounding = egui::Rounding::same(8.0);
        visuals.widgets.hovered.bg_fill = egui::Color32::from_rgba_unmultiplied(60, 110, 220, 220); // Accent color
        visuals.widgets.hovered.weak_bg_fill = egui::Color32::from_rgba_unmultiplied(60, 110, 220, 220); // Accent color
        visuals.widgets.hovered.rounding = egui::Rounding::same(8.0);
        visuals.widgets.active.bg_fill = egui::Color32::from_rgba_unmultiplied(80, 140, 255, 220); // Brighter accent
        visuals.widgets.active.weak_bg_fill = egui::Color32::from_rgba_unmultiplied(80, 140, 255, 220); // Brighter accent
        visuals.widgets.active.rounding = egui::Rounding::same(8.0);
            vrchat_vrc_login_status: String::new(),
            vrchat_vrc_friends: Vec::new(),
            vrchat_vrc_cmd_sender: vrc_cmd_tx,
            vrchat_vrc_event_receiver: vrc_evt_rx,
            vrchat_selected_friend: None,
            vrchat_friend_filter: String::new(),
            vrchat_image_cache: std::collections::HashMap::new(),
            vrchat_image_pending: std::collections::HashSet::new(),
                Err(e) => {
            vrchat_detail_user: None,
            vrchat_detail_loading: false,
            vrchat_detail_tab: VRChatDetailTab::Info,
            vrchat_note_edit: String::new(),
            vrchat_action_status: String::new(),
            // VR-specific scaling (adjust based on overlay distance)
            spotify_tab: SpotifyTab::NowPlaying,
            spotify_progress_ms: 0,
            spotify_duration_ms: 0,
            spotify_is_playing: false,
            spotify_album_art: None,
            spotify_album_art_url: String::new(),
            spotify_art_receiver: None,
            spotify_search_query: String::new(),
            spotify_search_results: Vec::new(),
            spotify_search_receiver: None,
            spotify_search_status: String::new(),
            spotify_playlists: Vec::new(),
            spotify_playlists_receiver: None,
            spotify_playlist_tracks: Vec::new(),
            spotify_playlist_tracks_receiver: None,
            spotify_selected_playlist_name: String::new(),
            ctx.set_style(style);
            media_info: None,
            media_update_receiver: Some(media_receiver),
            media_osc_enabled: false,
            last_media_osc_send: Instant::now()
                .checked_sub(Duration::from_secs(60))
                .unwrap_or_else(Instant::now),
            media_last_title: String::new(),
                if let Ok(img) = image::load_from_memory(&bytes) {
        }
    }
}
                        rgba.as_raw(),
                    );
impl eframe::App for AppMonitor {
    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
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
                .push("inter".to_owned());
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
        ctx.set_visuals(visuals);
            self.fonts_loaded = true;
        }
            style.text_styles.insert(
                egui::TextStyle::Heading,
                egui::FontId::proportional(28.0), // Larger headings for VR
            );
            style.text_styles.insert(
                egui::TextStyle::Body,
                egui::FontId::proportional(20.0), // Larger body text for VR
            );
            style.text_styles.insert(
                egui::TextStyle::Button,
                egui::FontId::proportional(18.0), // Larger buttons for VR
            );
            style.spacing.item_spacing = egui::vec2(12.0, 8.0); // More spacing for VR
            style.spacing.button_padding = egui::vec2(16.0, 10.0); // Larger buttons
            style.spacing.window_margin = egui::Margin::same(20.0); // More margin for VR
            ctx.set_style(style);
        ctx.set_style(style);
            self.fonts_loaded = true;
        }
        }
        // If the startup Spotify restore succeeded, reflect that in the UI.
        if !self.spotify_authenticated
            && crate::rspotify::SPOTIFY_AUTH_STATE.load(std::sync::atomic::Ordering::Relaxed)
                == 1
        {
            self.spotify_authenticated = true;
        }
            }
        }
                    } else {
        // Shared desktop type scale + widget metrics (also fixes the
        // double-apply with the removed first-frame block above).
        crate::style::apply(ctx);
        if self.chocola_avatar.is_none() {
        // --- Push overview snapshot to the SteamVR overlay ---
        {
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
            }
        // VR-specific scaling (adjust based on overlay distance)
        let mut style = (*ctx.style()).clone();
        style.text_styles.insert(
            egui::TextStyle::Heading,
            egui::FontId::proportional(28.0), // Larger headings for VR
        );
        style.text_styles.insert(
            egui::TextStyle::Body,

        );
        style.text_styles.insert(
            egui::TextStyle::Button,
            egui::FontId::proportional(18.0), // Larger buttons for VR
        );
        style.spacing.item_spacing = egui::vec2(12.0, 8.0); // More spacing for VR
        style.spacing.button_padding = egui::vec2(16.0, 10.0); // Larger buttons
        style.spacing.window_margin = egui::Margin::same(20.0); // More margin for VR
        ctx.set_style(style);

        // --- Push overview snapshot to the SteamVR overlay ---
        {
            let track = if let Some(np) = &self.spotify_now_playing {
                format!("{} — {}", np.song_name, np.artist)
            } else if let Some(m) = &self.media_info {
                format!("{} — {}", m.title, m.artist)
            } else {
                String::new()
            };
            let weather = match self.weather_temp {
                Some(t) => format!("{}  {:.0}°C", self.weather_location, t),
                None => self.weather_status.clone(),
            };
            let vrchat = if self.vrchat_world.is_empty() {
                String::new()
            } else {
                format!("{} [{}]", self.vrchat_world, self.vrchat_instance_type)
            };
            let user = if self.vrchat_vrc_logged_in {
                self.vrchat_vrc_display_name.clone()
            } else {
                String::new()
            };
            let spotify_progress = if self.spotify_duration_ms > 0 {
                format!("{} / {}", fmt_ms(self.spotify_progress_ms), fmt_ms(self.spotify_duration_ms))
            } else {
                String::new()
            };
            crate::vr_overlay::set_overview(crate::vr_overlay::Overview {
                time: Local::now().format("%a %H:%M:%S").to_string(),
                weather,
                track,
                vrchat,
                user,
                apps: self.app_list.clone(),
                spotify_playing: self.spotify_is_playing,
                spotify_progress,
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
                    self.vrchat_action_status = "Note saved.".to_string();
                    // Badge images
                    for badge in &detail.badges {
                        if badge.badge_image_url.is_empty() { continue; }
                        let badge_key = format!("badge_{}", badge.badge_id);
                        if !self.vrchat_image_cache.contains_key(&badge_key) && !self.vrchat_image_pending.contains(&badge_key) {
                            self.vrchat_image_pending.insert(badge_key.clone());
                            to_fetch.push((badge.badge_image_url.clone(), badge_key));
                        }
                    }
                        // API has real data — it wins over log
                    if !to_fetch.is_empty() {
                        let _ = self.vrchat_vrc_cmd_sender.send(
                            crate::vrchat_api::VRChatCommand::FetchImages(to_fetch)
                        );
                    }
                            self.vrchat_instance_type = instance_type;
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
                        if !instance_id.is_empty() {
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
                    self.vrchat_last_platform = last_platform;
                    let new_world = if world_name.is_empty() {
                        "Not in world".to_string()
                    } else {
                        world_name
                    };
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
                            self.send_rpc_update();
                            self.last_discord_update = Instant::now();
                        }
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
                if let Some(ref info) = new_now_playing {
                    self.spotify_progress_ms = info.progress_ms;
                    self.spotify_duration_ms = info.duration_ms;
                    self.spotify_is_playing  = info.is_playing;

                    // Trigger album art download when track changes
                    let art_url = info.album_art_url.clone().unwrap_or_default();
                    if !art_url.is_empty() && art_url != self.spotify_album_art_url {
                        self.spotify_album_art_url = art_url.clone();
                        let (tx, rx) = std::sync::mpsc::channel();
                        self.spotify_art_receiver = Some(rx);
                        std::thread::spawn(move || {
                            let result = reqwest::blocking::get(&art_url)
                                .and_then(|r| r.bytes())
                                .map(|b| b.to_vec())
                                .map_err(|e| e.to_string());
                            let _ = tx.send(result);
                        });
                    }
                }
                self.spotify_now_playing = new_now_playing;
            }
        }

        // Album art — decode + load texture on main thread
        if let Some(rx) = &self.spotify_art_receiver {
            if let Ok(result) = rx.try_recv() {
                self.spotify_art_receiver = None;
                if let Ok(bytes) = result {
                    if let Ok(img) = image::load_from_memory(&bytes) {
                        let resized = img
                            .resize(160, 160, image::imageops::FilterType::Nearest)
                            .to_rgba8();
                        let color_img = egui::ColorImage::from_rgba_unmultiplied(
                            [resized.width() as usize, resized.height() as usize],
                            resized.as_raw(),
                        );
                        self.spotify_album_art = Some(ctx.load_texture(
                            "spotify_album_art",
                            color_img,
                            egui::TextureOptions::LINEAR,
                        ));
                    }
                }
            }
        }
                        );
        // Spotify search results
        if let Some(rx) = &self.spotify_search_receiver {
            if let Ok(results) = rx.try_recv() {
                self.spotify_search_status = if results.is_empty() {
                    "No results.".to_string()
                } else {
                    format!("{} results", results.len())
                };
                self.spotify_search_results = results;
                self.spotify_search_receiver = None;
            }
        }
                    ui.add_space(4.0);
        // Playlists list
        if let Some(rx) = &self.spotify_playlists_receiver {
            if let Ok(list) = rx.try_recv() {
                self.spotify_playlists = list;
                self.spotify_playlists_receiver = None;
            }
        }
                                    .size(12.0)
        // Playlist tracks
        if let Some(rx) = &self.spotify_playlist_tracks_receiver {
            if let Ok(tracks) = rx.try_recv() {
                self.spotify_playlist_tracks = tracks;
                self.spotify_playlist_tracks_receiver = None;
            }
        }
                        |ui| {
        if let Some(receiver) = &self.ytdl_status_receiver {
            if let Ok(msg) = receiver.try_recv() {
                self.ytdl_status = msg;
            }
        }

        if let Some(receiver) = &self.weather_result_receiver {
            while let Ok(result) = receiver.try_recv() {
                self.media_info = info;
            }
        }
                        self.weather_location = weather.location;
        AppMonitor::update_shared_state(self, ctx);
                        self.weather_status = weather.status;
        // ── Top panel ─────────────────────────────────────────────────────────
        egui::TopBottomPanel::top("top_panel")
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
        }
        // Media Session updates

            if let Ok(info) = rx.try_recv() {
                if let Some(ref m) = info {
                    // Auto-send to OSC when track changes
                    if self.media_osc_enabled && m.title != self.media_last_title {
                        let msg = if m.artist.is_empty() {
                            format!("♪ {}", m.title)
                        } else {
                            format!("♪ {} — {}", m.title, m.artist)
                        };
                        send_message_to_chat(&msg);
                        self.media_last_title = m.title.clone();
                    }
                }
                self.media_info = info;
            }
        }

        // ── Top panel ─────────────────────────────────────────────────────────
        egui::TopBottomPanel::top("top_panel")
            .min_height(52.0)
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
                                .rounding(egui::Rounding::same(8.0)),
                        );
                        ui.add_space(8.0);
                    }
                    ui.vertical(|ui| {
                        ui.add_space(2.0);
                        ui.label(
                            egui::RichText::new("Chocola")
                                .size(20.0)
                                .strong()
                                .color(theme.accent),
                        );
                        ui.label(
                            egui::RichText::new("VRChat OSC Toolkit")
                                .size(11.0)
                                .color(theme.text_muted),
                        );
                    });
                                egui::RichText::new("  Discord RPC")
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
                        ("󰋎  Offline".to_string(), egui::Color32::from_rgb(120, 120, 150))
                    };
                    ui.add_space(4.0);
                    egui::Frame::none()
                        .fill(egui::Color32::from_rgba_unmultiplied(pill_color.r(), pill_color.g(), pill_color.b(), 28))
                        .rounding(egui::Rounding::same(12.0))
                        .inner_margin(egui::Margin::symmetric(10.0, 4.0))
                        .show(ui, |ui| {
                            ui.label(
                                egui::RichText::new(&pill_text)
                                    .size(12.0)
                                    .strong()
                                    .color(pill_color),
                            );
                        });
                        );
                    ui.with_layout(
                        egui::Layout::right_to_left(egui::Align::Center),
                        |ui| {
                            let h = self.uptime_seconds / 3600;
                            let m = (self.uptime_seconds % 3600) / 60;
                            let s = self.uptime_seconds % 60;
                            ui.label(
                                egui::RichText::new(format!("{:02}:{:02}:{:02}", h, m, s))
                                    .size(14.0)
                                    .color(theme.accent),
                            );
                            ui.label(
                                egui::RichText::new("󰔟 Uptime  ")
                                    .size(13.0)
                                    .color(theme.text_muted),
                            );
                        },
                    );
                });
            });
            });
        // ── Left nav panel ────────────────────────────────────────────────────
        egui::SidePanel::left("side_panel")
            .resizable(false)
            .exact_width(180.0)
            .frame(
                egui::Frame::none()
                    .fill(theme.chrome)
                    .inner_margin(egui::Margin::symmetric(8.0, 12.0))
                    .stroke(egui::Stroke::new(1.0, theme.border)),
            )
            .show(ctx, |ui| {
                egui::ScrollArea::vertical()
                    .auto_shrink([false, false])
                    .show(ui, |ui| {
                ui.label(
                    egui::RichText::new("NAVIGATE")
                        .size(10.0)
                        .color(theme.text_muted),
                );
                ui.add_space(6.0);

                let nav_items: &[(MenuSection, &str)] = &[
                    (MenuSection::Home,         "󰋜  Home"),
                    (MenuSection::VRChat,       "󰋎  VRChat"),
                            (MenuSection::ShaderAudio, "󰎈  Shader Audio"),
                    (MenuSection::Apps,         "󰍹  Apps"),
                    (MenuSection::Joystick,     "󰊖  Joystick"),
                    (MenuSection::Spotify,      "󰓇  Spotify"),
                    (MenuSection::MediaSession, "󰝚  Media"),
                    (MenuSection::Clock,        "󰥔  Clock"),
                    (MenuSection::YtDl,         "󰗃  yt-dl"),
                ];
                        }
                ui.with_layout(
                    egui::Layout::top_down_justified(egui::Align::LEFT),
                    |ui| {
                        for (section, label) in nav_items {
                            let selected = self.selected_section == *section;
                            let (fill, text_color) = if selected {
                                (theme.accent_dim, egui::Color32::WHITE)
                            } else {
                                (egui::Color32::TRANSPARENT, theme.text_dim)
                            };
                            egui::Button::new(
                            let btn = egui::Button::new(
                                egui::RichText::new(*label).size(14.0).color(text_color),
                            )
                            .fill(fill)
                            .rounding(egui::Rounding::same(6.0))
                            .min_size(egui::vec2(0.0, 34.0));
                            .min_size(egui::vec2(0.0, 34.0)),
                            if ui.add(btn).clicked() {
                                self.selected_section = *section;
                            }
                            ui.add_space(1.0);
                        }
                    },
                );
        // ── Central content panel ─────────────────────────────────────────────
                ui.add_space(12.0);
                ui.separator();
                ui.add_space(8.0);

                ui.label(
                    egui::RichText::new("SETTINGS")
                        .size(10.0)
                        .color(theme.text_muted),
                );
                ui.add_space(6.0);

                ui.with_layout(
                    egui::Layout::top_down_justified(egui::Align::LEFT),
                    |ui| {
                        // Discord settings button
                        let dfill = if self.show_discord_settings {
                            theme.accent_dim
                        } else {
                            egui::Color32::TRANSPARENT
                        };
                        if ui.add(
                            egui::Button::new(
                                egui::RichText::new("󰙯  Discord RPC")
                                    .size(14.0)
                                    .color(theme.text_dim),
                            )
                            .fill(dfill)
                            .rounding(egui::Rounding::same(6.0))
                            .min_size(egui::vec2(0.0, 34.0)),
                        ).clicked() {
                            self.show_discord_settings = !self.show_discord_settings;
                        }

                        let wfill = if self.show_weather_settings {
                            theme.accent_dim
                        } else {
                            egui::Color32::TRANSPARENT
                        };
                        if ui.add(
                            egui::Button::new(
                                egui::RichText::new("󰖐  Weather API")
                                    .size(14.0)
                                    .color(theme.text_dim),
                            )
                            .fill(wfill)
                            .rounding(egui::Rounding::same(6.0))
                            .min_size(egui::vec2(0.0, 34.0)),
                        ).clicked() {
                            self.show_weather_settings = !self.show_weather_settings;
                        }

                        let afill = if self.show_appearance {
                            theme.accent_dim
                        } else {
                            egui::Color32::TRANSPARENT
                        };
                        if ui.add(
                            egui::Button::new(
                                egui::RichText::new("󰏘  Appearance")
                                    .size(14.0)
                                    .color(theme.text_dim),
                            )
                            .fill(afill)
                            .rounding(egui::Rounding::same(6.0))
                            .min_size(egui::vec2(0.0, 34.0)),
                        ).clicked() {
                            self.show_appearance = !self.show_appearance;
                        }


                    },
                );
                    }); // ScrollArea
            });

        // ── Central content panel ─────────────────────────────────────────────
        egui::CentralPanel::default()
            .frame(
                egui::Frame::none()
                    .fill(theme.content)
                    .inner_margin(egui::Margin::same(18.0)),
            )
            .show(ctx, |ui| {
                match self.selected_section {
                    // ── Home ──────────────────────────────────────────────────
                    MenuSection::Home => {
                        ui.label(section_heading("Welcome", theme.accent));
                        ui.add_space(2.0);
                        ui.label(label_dim("Select a section from the nav panel to get started."));
                        ui.add_space(16.0);

                        card_frame().show(ui, |ui| {
                            ui.label(
                                overline("WEATHER"),
                            );
                            ui.add_space(8.0);
                            ui.label(
                                egui::RichText::new(format!("󰍎  {}", self.weather_location))
                                    .size(17.0)
                                    .color(egui::Color32::from_rgb(200, 215, 255)),
                            );
                            ui.add_space(4.0);
                            let temp_str = self.weather_temp
                                .map(|t| format!("{:.1}°C", t))
                                .unwrap_or_else(|| "N/A".to_string());
                            ui.horizontal(|ui| {
                                ui.label(
                                    egui::RichText::new(format!("󰔄  {}", temp_str))
                                        .size(15.0)
                                        .color(egui::Color32::from_rgb(220, 225, 255)),
                                );
                                ui.label(
                                    egui::RichText::new(format!("·  {}", self.weather_status))
                                        .size(14.0)
                                        .color(egui::Color32::from_rgb(130, 140, 185)),
                                );
                            });
                        });

                        ui.add_space(12.0);
                        card_frame().show(ui, |ui| {
                            ui.label(
                                overline("STEAMVR OVERLAY"),
                            );
                            ui.add_space(8.0);
                            let mut on = crate::vr_overlay::enabled();
                            if switch(ui, &mut on, "Show Chocola VR overlay").changed() {
                                crate::vr_overlay::set_enabled(on);
                            }
                            ui.add_space(6.0);
                            ui.label(
                                overline("ATTACH TO"),
                            );
                            ui.add_space(2.0);
                            let cur = crate::vr_overlay::attach();
                            let shown = crate::vr_overlay::panel_shown();
                            ui.horizontal(|ui| {
                                for (mode, label) in [(0u8, "󰏶  Left hand"), (1, "󰏶  Right hand"), (2, "󰍹  World")] {
                                    if ui.selectable_label(shown && cur == mode, label).clicked() {
                                        crate::vr_overlay::set_attach(mode);
                                        crate::vr_overlay::set_panel_shown(true);
                                    }
                                }
                                if ui.button("Close").clicked() {
                                    crate::vr_overlay::set_panel_shown(false);
                                }
                            });
                            ui.add_space(4.0);
                            ui.label(
                                egui::RichText::new(format!("󰋽  {}", crate::vr_overlay::status()))
                                    .size(13.0)
                                    .color(egui::Color32::from_rgb(130, 140, 185)),
                            );
                            ui.label(
                                egui::RichText::new("Or control it in VR: SteamVR dashboard → Chocola tab. Watch mode reveals it when you look at your hand.")
                                    .size(12.0)
                                    .color(egui::Color32::from_rgb(95, 105, 145)),
                            );
                        });
                    }

                    // ── Shader Audio ─────────────────────────────────────────
                    MenuSection::ShaderAudio => {
                        ui.label(section_heading("󰎈  Shader Audio", theme.accent));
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
                                                                    .color(egui::Color32::WHITE),
                                                            );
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
                                                } else {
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
                    fill.max.x = fill.min.x + fill.width() * level;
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
                    }
                    // ── Apps ──────────────────────────────────────────────────
MenuSection::Apps => {
                        ui.label(section_heading("Running Apps", theme.accent));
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
                                            .color(egui::Color32::from_rgb(170, 210, 255)),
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
                        ui.label(section_heading("Joystick", theme.accent));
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
                                    egui::Color32::from_rgb(30, 30, 52),
                                );
                                painter.circle_stroke(
                                    center,
                                    radius,
                                    egui::Stroke::new(2.0, egui::Color32::from_rgb(55, 75, 140)),
                                );

                                // Cross-hair guides
                                let guide_color = egui::Color32::from_rgb(38, 42, 65);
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
                                    egui::Color32::from_rgb(70, 130, 240),
                                );
                                painter.circle_stroke(
                                    knob_pos,
                                    12.0,
                                    egui::Stroke::new(1.5, egui::Color32::from_rgb(130, 180, 255)),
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
MenuSection::Spotify => {
                        ui.horizontal(|ui| {
                            ui.label(section_heading("  Spotify", theme.accent));
                            ui.add_space(2.0);
                            ui.label(label_dim("Playback control and OSC track info."));
                            if self.spotify_authenticated {
                                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                    if ui.small_button("󰆴 Disconnect").clicked() {
                                        delete_spotify_token_cache();
                                        self.spotify_authenticated = false;
                                        self.spotify_album_art = None;
                                        self.spotify_album_art_url.clear();
                                        if self.spotify_osc_running {
                                            if let Some(s) = self.spotify_osc_stop.take() { let _ = s.send(()); }
                                            self.spotify_osc_running = false;
                                        }
                                    }
                                });
                            }
                        });
                        ui.add_space(8.0);

                        if !self.spotify_authenticated {
                            // ── Developer app keys (end users paste these) ─────
                            card_frame().show(ui, |ui| {
                                ui.label(
                                    overline("SPOTIFY APP KEYS"),
                                );
                                ui.add_space(4.0);
                                ui.label(label_dim(
                                    "Create a Spotify Developer app, then paste Client ID and Secret. Saved encrypted for this Windows user.",
                                ui.label(label_dim(
                                    "Create a Spotify Developer app, then paste Client ID and Secret. Saved encrypted for this Windows user.",
                                ));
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
                                        .color(egui::Color32::from_rgb(200, 160, 60)),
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
                        } else {
                            // ── Tab bar ────────────────────────────────────────
                            ui.horizontal(|ui| {
                                for (tab, label) in [
                                    (SpotifyTab::NowPlaying, "  Now Playing"),
                                    (SpotifyTab::Search,     "󰍉  Search"),
                                    (SpotifyTab::Playlists,  "󰗆  Playlists"),
                                    let fill = if selected {
                                        egui::Color32::from_rgb(20, 80, 40)
                                    } else {
                                        egui::Color32::TRANSPARENT
                                    };
                                    let color = if selected {
                                        egui::Color32::from_rgb(30, 215, 96)
                                    } else {
                                        egui::Color32::from_rgb(130, 160, 140)
                                    };
                                    if ui.add(
                                        egui::Button::new(egui::RichText::new(label).color(color).size(13.0))
                                            .fill(fill)
                                            .rounding(egui::Rounding::same(5.0)),
                                    ).clicked() {
                                        self.spotify_tab = tab;
                                    }
                                }
                            });
                            ui.separator();
                            ui.add_space(6.0);

                            match self.spotify_tab {
                                // ── Now Playing ────────────────────────────────
                                SpotifyTab::NowPlaying => {
                                    egui::ScrollArea::vertical().show(ui, |ui| {
                                        egui::Frame::none()
                                            .fill(egui::Color32::from_rgb(14, 26, 18))
                                            .rounding(egui::Rounding::same(8.0))
                                            .inner_margin(egui::Margin::same(14.0))
                                            .stroke(egui::Stroke::new(1.0, egui::Color32::from_rgb(25, 70, 40)))
                                            .show(ui, |ui| {
                                                ui.horizontal(|ui| {
                                                    // Album art
                                                    if let Some(ref tex) = self.spotify_album_art {
                                                        ui.add(
                                                            egui::Image::new(tex)
                                                                .max_size(egui::vec2(100.0, 100.0))
                                                                .rounding(egui::Rounding::same(6.0)),
                                                        );
                                                        ui.add_space(10.0);
                                                    }

                                                    ui.vertical(|ui| {
                                                        if let Some(ref info) = self.spotify_now_playing {
                                                            let status = if info.is_playing { "▶  PLAYING" } else { "⏸  PAUSED" };
                                                            ui.label(
                                                                egui::RichText::new(status)
                                                                    .size(10.0)
                                                                    .color(egui::Color32::from_rgb(30, 150, 70)),
                                                            );
                                                            ui.add_space(4.0);
                                                            ui.label(
                                                                egui::RichText::new(&info.song_name)
                                                                    .size(18.0)
                                                                    .strong()
                                                                    .color(egui::Color32::WHITE),
                                                            );
                                                            ui.add_space(2.0);
                                                            ui.label(
                                                                egui::RichText::new(&info.artist)
                                                                    .size(13.0)
                                                                    .color(egui::Color32::from_rgb(130, 180, 150)),
                                                            );
                                                        } else {
                                                            ui.label(label_dim("Nothing playing."));
                                                        }
                                                    });
                                                });

                                                ui.add_space(10.0);

                                                // Progress bar
                                                let prog = if self.spotify_duration_ms > 0 {
                                                    self.spotify_progress_ms as f32 / self.spotify_duration_ms as f32
                                                } else { 0.0 };
                                                ui.add(
                                                    egui::ProgressBar::new(prog)
                                                        .text(egui::RichText::new(format!(
                                                            "{}  /  {}",
                                                            fmt_ms(self.spotify_progress_ms),
                                                            fmt_ms(self.spotify_duration_ms),
                                                        )).size(12.0))
                                                        .desired_width(ui.available_width()),
                                                );

                                                ui.add_space(10.0);

                                                // Playback controls
                                                ui.vertical_centered(|ui| {
                                                    ui.horizontal(|ui| {
                                                        ui.add_space(10.0);
                                                        if ui.add(egui::Button::new(
                                                            egui::RichText::new("⏮").size(20.0)
                                                        ).min_size(egui::vec2(44.0, 36.0))).clicked() {
                                                            std::thread::spawn(|| {
                                                                let rt = tokio::runtime::Runtime::new().unwrap();
                                                                rt.block_on(crate::rspotify::prev_track());
                                                            });
                                                        }
                                                        ui.add_space(6.0);
                                                        let play_icon = if self.spotify_is_playing { "⏸" } else { "▶" };
                                                        let is_playing = self.spotify_is_playing;
                                                        if ui.add(egui::Button::new(
                                                            egui::RichText::new(play_icon).size(22.0).color(egui::Color32::from_rgb(30, 215, 96))
                                                        ).min_size(egui::vec2(50.0, 40.0))).clicked() {
                                                            std::thread::spawn(move || {
                                                                let rt = tokio::runtime::Runtime::new().unwrap();
                                                                rt.block_on(crate::rspotify::toggle_playback(is_playing));
                                                            });
                                                        }
                                                        ui.add_space(6.0);
                                                        if ui.add(egui::Button::new(
                                                            egui::RichText::new("⏭").size(20.0)
                                                        ).min_size(egui::vec2(44.0, 36.0))).clicked() {
                                                            std::thread::spawn(|| {
                                                                let rt = tokio::runtime::Runtime::new().unwrap();
                                                                rt.block_on(crate::rspotify::next_track());
                                                            });
                                                        }
                                                    });
                                                });
                                            });
                            });
                                        ui.add_space(10.0);
                        } else if self.vrchat_vrc_needs_2fa {
                                        // OSC controls
                                        card_frame().show(ui, |ui| {
                                            ui.horizontal(|ui| {
                                                let (osc_label, osc_color) = if self.spotify_osc_running {
                                                    ("󰓛  Stop OSC", egui::Color32::from_rgb(220, 80, 80))
                                                } else {
                                                    ("󰓇  Start OSC", egui::Color32::from_rgb(30, 215, 96))
                                                };
                                                if ui.button(egui::RichText::new(osc_label).color(osc_color)).clicked() {
                                                    if self.spotify_osc_running {
                                                        if let Some(s) = self.spotify_osc_stop.take() { let _ = s.send(()); }
                                                        self.spotify_osc_running = false;
                                                    } else {
                                                        let (tx, rx) = std::sync::mpsc::channel::<()>();
                                                        self.spotify_osc_stop = Some(tx);
                                                        self.spotify_osc_running = true;
                                                        std::thread::spawn(move || {
                                                            let rt = tokio::runtime::Runtime::new().unwrap();
                                                            rt.block_on(crate::rspotify::start_spotify_osc_updates(rx));
                                                        });
                                                    }
                                                }
                                                if self.spotify_osc_running {

                                                }
                                            });
                                        });
                                    });
                                }

                                // ── Search ─────────────────────────────────────
                                SpotifyTab::Search => {
                                    card_frame().show(ui, |ui| {
                                        ui.horizontal(|ui| {
                                            let resp = ui.add(
                                                egui::TextEdit::singleline(&mut self.spotify_search_query)
                                                    .hint_text("Song, artist, album…")
                                                    .desired_width(ui.available_width() - 80.0),
                                            );
                                            let enter = resp.lost_focus()
                                                && ui.input(|i| i.key_pressed(egui::Key::Enter));
                                            let searching = self.spotify_search_receiver.is_some();
                                            if (ui.add_enabled(
                                                !searching,
                                                egui::Button::new(if searching { "…" } else { "󰍉  Search" }),
                                            ).clicked() || enter) && !searching {
                                                let q = self.spotify_search_query.clone();
                                                let (tx, rx) = std::sync::mpsc::channel();
                                                self.spotify_search_receiver = Some(rx);
                                                self.spotify_search_status = "Searching…".to_string();
                                                self.spotify_search_results.clear();
                                                std::thread::spawn(move || {
                                                    let rt = tokio::runtime::Runtime::new().unwrap();
                                                    let r = rt.block_on(crate::rspotify::search_tracks(&q, 20));
                                                    let _ = tx.send(r);
                                                });
                                            }
                                        });

                                        if !self.spotify_search_status.is_empty() {
                                            ui.add_space(4.0);
                                            ui.label(label_dim(&self.spotify_search_status));
                                        }
                                    });

                                    ui.add_space(8.0);

                                    egui::ScrollArea::vertical().max_height(380.0).show(ui, |ui| {
                                        let mut play_uri: Option<String> = None;
                                        for track in &self.spotify_search_results {
                                            ui.horizontal(|ui| {
                                                if ui.small_button("▶").on_hover_text("Play").clicked() {
                                                    play_uri = Some(track.uri.clone());
                                                }
                                                ui.vertical(|ui| {
                                                    ui.label(
                                                        egui::RichText::new(&track.name)
                                                            .size(14.0)
                                                            .color(egui::Color32::WHITE),
                                                    );
                                                    ui.label(
                                                        egui::RichText::new(format!(
                                                            "{}  ·  {}",
                                                            track.artist,
                                                            fmt_ms(track.duration_ms)
                                                        ))
                                                        .size(12.0)
                                                        .color(egui::Color32::from_rgb(120, 140, 130)),
                                                    );
                                                });
                                            });
                                            ui.add(egui::Separator::default().spacing(4.0));
                                        }
                                        if let Some(uri) = play_uri {
                                            std::thread::spawn(move || {
                                                let rt = tokio::runtime::Runtime::new().unwrap();
                                                rt.block_on(crate::rspotify::play_uri(&uri));
                                            });
                                        }
                                    });
                                }

                                // ── Playlists ──────────────────────────────────
                                SpotifyTab::Playlists => {
                                    card_frame().show(ui, |ui| {
                                        let loading = self.spotify_playlists_receiver.is_some();
                                        if ui.add_enabled(
                                            !loading,
                                            egui::Button::new(if loading { "Loading…" } else { "  Load My Playlists" }),
                                        ).clicked() && !loading {
                                            let (tx, rx) = std::sync::mpsc::channel();
                                            self.spotify_playlists_receiver = Some(rx);
                                            self.spotify_playlist_tracks.clear();
                                            std::thread::spawn(move || {
                                                let rt = tokio::runtime::Runtime::new().unwrap();
                                                let _ = tx.send(rt.block_on(crate::rspotify::get_user_playlists()));
                                            });
                                        }
                                    });

                                    ui.add_space(8.0);

                                    egui::ScrollArea::vertical().max_height(180.0).show(ui, |ui| {
                                        let mut load_playlist: Option<(String, String)> = None;
                                        for pl in &self.spotify_playlists {
                                            ui.horizontal(|ui| {
                                                if ui.small_button("⊞").on_hover_text("Load tracks").clicked() {
                                                    load_playlist = Some((pl.id.clone(), pl.name.clone()));
                                                }
                                                ui.label(
                                                    egui::RichText::new(format!("{}  ({} tracks)", pl.name, pl.track_count))
                                                        .size(14.0)
                                                        .color(egui::Color32::from_rgb(200, 220, 210)),
                                                );
                                            });
                                        }
                                        if let Some((id, name)) = load_playlist {
                                            self.spotify_selected_playlist_name = name;
                                            self.spotify_playlist_tracks.clear();
                                            let (tx, rx) = std::sync::mpsc::channel();
                                            self.spotify_playlist_tracks_receiver = Some(rx);
                                            std::thread::spawn(move || {
                                                let rt = tokio::runtime::Runtime::new().unwrap();

                                            });
                                        }
                                    });

                                    if !self.spotify_selected_playlist_name.is_empty() {
                                        ui.add_space(6.0);
                                        ui.label(label_dim(format!("Tracks — {}", self.spotify_selected_playlist_name)));
                                        ui.add_space(4.0);

                                        egui::ScrollArea::vertical().max_height(240.0).id_source("pl_tracks").show(ui, |ui| {
                                            let mut play_uri: Option<String> = None;
                                            for track in &self.spotify_playlist_tracks {
                                                ui.horizontal(|ui| {
                                                    if ui.small_button("▶").clicked() {
                                                        play_uri = Some(track.uri.clone());
                                                    }
                                                    ui.vertical(|ui| {
                                                        ui.label(
                                                            egui::RichText::new(&track.name)
                                                                .size(14.0)
                                                                .color(egui::Color32::WHITE),
                                                        );
                                                        ui.label(
                                                            egui::RichText::new(format!(
                                                                "{}  ·  {}",
                                                                track.artist,
                                                                fmt_ms(track.duration_ms)
                                                            ))
                                                            .size(12.0)
                                                            .color(egui::Color32::from_rgb(120, 140, 130)),
                                                        );
                                                    });
                                                });
                                                ui.add(egui::Separator::default().spacing(4.0));
                                            }
                                            if let Some(uri) = play_uri {
                                                std::thread::spawn(move || {
                                                    let rt = tokio::runtime::Runtime::new().unwrap();
                                                    rt.block_on(crate::rspotify::play_uri(&uri));
                                                });
                                            }
                                        });
                                    }
                                }
                            }
                        }
                    }

                    // ── Clock ─────────────────────────────────────────────────
                    MenuSection::Clock => {
                        ui.label(section_heading("󰥔  Clock OSC", theme.accent));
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
                                        .color(egui::Color32::from_rgb(255, 210, 70)),
                                );
                            });
                            ui.add_space(12.0);
                            switch(ui, &mut self.clock_enabled, "Send clock to VRChat chatbox every 2 s");
                            if self.clock_enabled {
                                ui.add_space(4.0);
                                ui.label(
                                    egui::RichText::new("●  Sending")
                                        .size(13.0)
                                        .color(egui::Color32::from_rgb(255, 200, 50)),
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

                    // ── Media Session ─────────────────────────────────────────
                    MenuSection::MediaSession => {
                        ui.label(section_heading("󰝚  Now Playing", theme.accent));
                        ui.add_space(2.0);
                        ui.label(label_dim("Windows media session, forwarded to VRChat."));
                        ui.add_space(10.0);

                        match &self.media_info {
                            Some(m) => {
                                // Playback card
                                let card_fill = if m.is_playing {
                                    egui::Color32::from_rgb(16, 24, 40)
                                } else {
                                    egui::Color32::from_rgb(22, 22, 38)
                                };
                                egui::Frame::none()
                                    .fill(card_fill)
                                    .rounding(egui::Rounding::same(8.0))
                                    .inner_margin(egui::Margin::same(16.0))
                                    .stroke(egui::Stroke::new(
                                        1.0,
                                        if m.is_playing {
                                            egui::Color32::from_rgb(40, 70, 140)
                                        } else {
                                            egui::Color32::from_rgb(42, 42, 68)
                                        },
                                    ))
                                    .show(ui, |ui| {
                                        let status_text = if m.is_playing { "▶  PLAYING" } else { "⏸  PAUSED" };
                                        let status_color = if m.is_playing {
                                            egui::Color32::from_rgb(80, 160, 255)
                                        } else {
                                            egui::Color32::from_rgb(100, 100, 140)
                                        };
                                        ui.label(
                                            egui::RichText::new(status_text)
                                                .size(10.0)
                                                .color(status_color),
                                        );
                                        ui.add_space(8.0);
                            ui.horizontal(|ui| {
                                        // Clone to avoid borrow issues
                                        let title = m.title.clone();
                                        let artist = m.artist.clone();
                                        let album = m.album.clone();
                                        let source = m.source_app.clone();
                                if ui
                                        ui.label(
                                            egui::RichText::new(&title)
                                                .size(20.0)
                                                .strong()
                                                .color(egui::Color32::WHITE),
                                        );
                                        if !artist.is_empty() {
                                            ui.add_space(3.0);
                                            ui.label(
                                                egui::RichText::new(&artist)
                                                    .size(15.0)
                                                    .color(egui::Color32::from_rgb(160, 175, 220)),
                                            );
                                        }
                                        if !album.is_empty() {
                                            ui.label(
                                                egui::RichText::new(&album)
                                                    .size(13.0)
                                                    .color(egui::Color32::from_rgb(110, 120, 165)),
                                            );
                                        }
                                        ui.add_space(10.0);
                                            if let Some(s) = self.spotify_osc_stop.take() { let _ = s.send(()); }
                                        // Progress bar + timestamp
                                        let m_ref = self.media_info.as_ref().unwrap();
                                        let progress = m_ref.progress();
                                        let time_label = if m_ref.duration_secs > 0.0 {
                                            format!(
                                                "{}  /  {}",
                                                m_ref.position_str(),
                                                m_ref.duration_str()
                                            )
                                        } else {
                                            m_ref.position_str()
                                        };
                                    overline("SPOTIFY APP KEYS"),
                                        ui.add(
                                            egui::ProgressBar::new(progress)
                                                .text(egui::RichText::new(&time_label).size(12.0))
                                                .desired_width(ui.available_width()),
                                        );

                                        ui.add_space(6.0);
                                        ui.label(label_dim(format!("via  {}", source)));
                                    });
                        if now.duration_since(self.last_joystick_send) >= Duration::from_millis(50)
                                ui.add_space(12.0);
                        {
                                card_frame().show(ui, |ui| {
                                    ui.horizontal(|ui| {
                                        if ui.button("󰚰  Send Now to VRChat").clicked() {
                                            let msg = if self.media_info.as_ref().map(|m| m.artist.is_empty()).unwrap_or(true) {
                                                format!("♪ {}", self.media_info.as_ref().map(|m| m.title.as_str()).unwrap_or(""))
                                            } else {
                                                format!(
                                                    "♪ {} — {}",
                                                    self.media_info.as_ref().map(|m| m.title.as_str()).unwrap_or(""),
                                                    self.media_info.as_ref().map(|m| m.artist.as_str()).unwrap_or(""),
                                                )
                                            };
                                            send_message_to_chat(&msg);
                                        }
                                    });
                                    ui.add_space(6.0);
                                    switch(
                                        ui,
                                        &mut self.media_osc_enabled,
                                        "Auto-send to chatbox on track change",
                                    );
                                    if self.media_osc_enabled {
                                        ui.add_space(4.0);
                                        ui.label(
                                            egui::RichText::new("●  Active — will announce new tracks")
                                                .size(13.0)
                                                .color(egui::Color32::from_rgb(80, 160, 255)),
                                        );
                                    }
                                });
                            }
                            None => {
                                card_frame().show(ui, |ui| {
                                    ui.vertical_centered(|ui| {
                                        ui.add_space(16.0);
                                        ui.label(
                                            egui::RichText::new("󰝛  Nothing playing")
                                                .size(18.0)
                                                .color(egui::Color32::from_rgb(80, 90, 130)),
                                        );
                                        ui.add_space(6.0);
                                        ui.label(label_dim(
                                            "Play something in Spotify, YouTube Music, \
                                             Windows Media Player, or any other app.",
                                        ));
                                        ui.add_space(16.0);
                                    });
                                });
                            }
                        }
                    }

                    // ── VRChat ───────────────────────────────────────────────
                    MenuSection::VRChat => {
                        // ── Header ──────────────────────────────────────────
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
                            ui.label(section_heading("  VRChat", theme.accent));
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
                                            .color(egui::Color32::from_rgb(130, 190, 255)),
                                    );
                                });
                            }
                        });
                        ui.add_space(8.0);

                        if !self.vrchat_vrc_logged_in && !self.vrchat_vrc_needs_2fa {
                            // ── Login form ─────────────────────────────────────
                            card_frame().show(ui, |ui| {
                                ui.label(egui::RichText::new("VRCHAT LOGIN").size(10.0).color(egui::Color32::from_rgb(75, 85, 130)));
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
                                ui.label(egui::RichText::new("Your password is never stored — only the VRChat session cookie is saved so you stay logged in (like VRCX).").size(11.0).color(egui::Color32::from_rgb(90, 100, 140)));
                            });

                        } else if self.vrchat_vrc_needs_2fa {
                            // ── 2FA form ───────────────────────────────────────
                            card_frame().show(ui, |ui| {
                                ui.label(egui::RichText::new("TWO-FACTOR AUTHENTICATION").size(10.0).color(egui::Color32::from_rgb(75, 85, 130)));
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
                                        // Profile image (left)
                                        let img_size = egui::vec2(96.0, 96.0);
                                        let profile_key = format!("profile_{}", detail.id);
                                        if let Some(tex) = self.vrchat_image_cache.get(&profile_key) {
                                            ui.image(egui::load::SizedTexture::new(tex.id(), img_size));
                                        } else {
                                            let (rect, _) = ui.allocate_exact_size(img_size, egui::Sense::hover());
                                            ui.painter().rect_filled(rect, egui::Rounding::same(10.0), egui::Color32::from_rgb(30, 30, 48));
                                            ui.painter().text(
                                                rect.center(),
                                                egui::Align2::CENTER_CENTER,
                                                let sc = status_color_for(&detail.status);
//HERMES_MISSING_2602
//HERMES_MISSING_2603
//HERMES_MISSING_2604
//HERMES_MISSING_2605
//HERMES_MISSING_2606
//HERMES_MISSING_2607
//HERMES_MISSING_2608
//HERMES_MISSING_2609
//HERMES_MISSING_2610
//HERMES_MISSING_2611
//HERMES_MISSING_2612
//HERMES_MISSING_2613
//HERMES_MISSING_2614
//HERMES_MISSING_2615
//HERMES_MISSING_2616
//HERMES_MISSING_2617
//HERMES_MISSING_2618
//HERMES_MISSING_2619
//HERMES_MISSING_2620
//HERMES_MISSING_2621
//HERMES_MISSING_2622
-> 2629 (+57)
//HERMES_MISSING_2624
//HERMES_MISSING_2625
//HERMES_MISSING_2626
//HERMES_MISSING_2627
//HERMES_MISSING_2628
-> 2824 (+222)
//HERMES_MISSING_2630
//HERMES_MISSING_2631
//HERMES_MISSING_2632
//HERMES_MISSING_2633
//HERMES_MISSING_2634
//HERMES_MISSING_2635
//HERMES_MISSING_2636
//HERMES_MISSING_2637
//HERMES_MISSING_2638
//HERMES_MISSING_2639
//HERMES_MISSING_2640
//HERMES_MISSING_2641
//HERMES_MISSING_2642
//HERMES_MISSING_2643
//HERMES_MISSING_2644
//HERMES_MISSING_2645
//HERMES_MISSING_2646
//HERMES_MISSING_2647
//HERMES_MISSING_2648
//HERMES_MISSING_2649
//HERMES_MISSING_2650
//HERMES_MISSING_2651
//HERMES_MISSING_2652
//HERMES_MISSING_2653
//HERMES_MISSING_2654
//HERMES_MISSING_2655
//HERMES_MISSING_2656
//HERMES_MISSING_2657
//HERMES_MISSING_2658
//HERMES_MISSING_2659
//HERMES_MISSING_2660
//HERMES_MISSING_2661
//HERMES_MISSING_2662
//HERMES_MISSING_2663
//HERMES_MISSING_2664
//HERMES_MISSING_2665
//HERMES_MISSING_2666
//HERMES_MISSING_2667
//HERMES_MISSING_2668
//HERMES_MISSING_2669
//HERMES_MISSING_2670
//HERMES_MISSING_2671
//HERMES_MISSING_2672
//HERMES_MISSING_2673
//HERMES_MISSING_2674
//HERMES_MISSING_2675
//HERMES_MISSING_2676
//HERMES_MISSING_2677
//HERMES_MISSING_2678
//HERMES_MISSING_2679
//HERMES_MISSING_2680
//HERMES_MISSING_2681
//HERMES_MISSING_2682
//HERMES_MISSING_2683
//HERMES_MISSING_2684
//HERMES_MISSING_2685
//HERMES_MISSING_2686
//HERMES_MISSING_2687
//HERMES_MISSING_2688
//HERMES_MISSING_2689
//HERMES_MISSING_2690
//HERMES_MISSING_2691
//HERMES_MISSING_2692
//HERMES_MISSING_2693
//HERMES_MISSING_2694
//HERMES_MISSING_2695
//HERMES_MISSING_2696
//HERMES_MISSING_2697
//HERMES_MISSING_2698
//HERMES_MISSING_2699
//HERMES_MISSING_2700
//HERMES_MISSING_2701
//HERMES_MISSING_2702
//HERMES_MISSING_2703
                            );
                        });

                    ui.with_layout(
                        egui::Layout::right_to_left(egui::Align::Center),
                        |ui| {
                            let h = self.uptime_seconds / 3600;
                            let m = (self.uptime_seconds % 3600) / 60;
                            let s = self.uptime_seconds % 60;
                            ui.label(
                                egui::RichText::new(format!("{:02}:{:02}:{:02}", h, m, s))
                                    .size(14.0)
                                    .color(egui::Color32::from_rgb(100, 160, 255)),
                            );
                            ui.label(
                                egui::RichText::new("󰔟 Uptime  ")
                                    .size(13.0)
                                    .color(egui::Color32::from_rgb(85, 95, 140)),
                            );
                        },
                    );
                });
            });

        // ── Left nav panel ────────────────────────────────────────────────────
        egui::SidePanel::left("side_panel")
            .resizable(false)
            .exact_width(180.0)
            .frame(
                egui::Frame::none()
                    .fill(egui::Color32::from_rgb(13, 13, 24))
        }

        // Media Session updates
        if let Some(rx) = &self.media_update_receiver {
            if let Ok(info) = rx.try_recv() {
                if let Some(ref m) = info {
                    // Auto-send to OSC when track changes
                    if self.media_osc_enabled && m.title != self.media_last_title {
                        let msg = if m.artist.is_empty() {
                            format!("♪ {}", m.title)
                        } else {
                            format!("♪ {} — {}", m.title, m.artist)
                        };
                        send_message_to_chat(&msg);
                        self.media_last_title = m.title.clone();
                    }
                }
                self.media_info = info;
            }
        }
 34 fills at [1920, 1921, 1922, 1923, 1924, 1925, 1926, 1927, 1928, 1929, 1930, 1931, 1932, 1933, 1934, 1935, 1936, 1937, 1938, 1939, 1940, 1941, 1942, 1943, 1944, 1945, 1946, 1947, 1948, 1949, 1950, 1951, 1952, 1953]
        // ── Top panel ─────────────────────────────────────────────────────────
        egui::TopBottomPanel::top("top_panel")
            .min_height(52.0)
            .frame(
                egui::Frame::none()
                    .fill(egui::Color32::from_rgb(13, 13, 24))
                    .inner_margin(egui::Margin::symmetric(18.0, 10.0))
                    .stroke(egui::Stroke::new(
                        1.0,
                        egui::Color32::from_rgb(38, 38, 60),
                    )),
            )
            .show(ctx, |ui| {
                ui.horizontal(|ui| {
                    ui.vertical(|ui| {
                        ui.add_space(2.0);
                        ui.label(
                            egui::RichText::new("Chocola")
                                .size(20.0)
                                .strong()
                                .color(egui::Color32::from_rgb(100, 160, 255)),
                        );
                        ui.label(
                            egui::RichText::new("VRChat OSC Toolkit")
                                .size(11.0)
                                .color(egui::Color32::from_rgb(85, 95, 140)),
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
                        ("󰋎  Offline".to_string(), egui::Color32::from_rgb(120, 120, 150))
                    };
                    ui.add_space(4.0);
                    egui::Frame::none()
                        .fill(egui::Color32::from_rgba_unmultiplied(pill_color.r(), pill_color.g(), pill_color.b(), 28))
                        .rounding(egui::Rounding::same(12.0))
                        .inner_margin(egui::Margin::symmetric(10.0, 4.0))
                        .show(ui, |ui| {
                            ui.label(
                                egui::RichText::new(&pill_text)
                                    .size(12.0)
                                    .strong()
                                    .color(pill_color),
                            );
                        });

                .collapsible(false)
                .default_width(300.0)
                .show(ctx, |ui| {
                    ui.label(label_dim("OpenWeatherMap API key (leave blank for free tier)"));
                    ui.add_space(4.0);
                    if ui
                        .add(
                            egui::TextEdit::singleline(&mut self.weather_api_key_input)
                                .hint_text("API key…")
                                .desired_width(ui.available_width()),
                        )
                        .changed()
                    {
                        let key = self.weather_api_key_input.trim().to_string();
                        let _ = std::fs::write(".weather_api_key", &key);
                    }
                    ui.add_space(8.0);
                    ui.checkbox(&mut self.weather_osc_enabled, "Send weather to VRChat via OSC");
                    ui.add_space(8.0);
                        );
                    }
                    ui.add_space(6.0);
                    if ui.button("Get a free OpenWeatherMap key").clicked() {
                        let _ = open::that("https://home.openweathermap.org/api_keys");
                    }
                    ui.add_space(4.0);
                    ui.label(label_dim("Saved encrypted in %APPDATA%\\Chocola (Windows DPAPI)."));
                    ui.add_space(8.0);
                    ui.checkbox(&mut self.weather_osc_enabled, "Send weather to VRChat via OSC");
                    ui.add_space(8.0);
        if self.show_discord_settings {
            egui::Window::new("  Discord RPC Settings")
                .resizable(true)
                .collapsible(false)
                .default_width(420.0)
                .show(ctx, |ui| {
                    // ── App ID ──────────────────────────────────────────────
                    ui.label(egui::RichText::new("APPLICATION ID").size(10.0).color(egui::Color32::from_rgb(75, 85, 130)));
                    ui.add_space(4.0);
                });
        }
        }
        // ── Discord RPC settings window ───────────────────────────────────────
        if self.show_discord_settings {
            egui::Window::new("  Discord RPC Settings")
                .resizable(false)
                .collapsible(false)
// ── Shader Audio ─────────────────────────────────────────
                    MenuSection::ShaderAudio => {
                        ui.label(section_heading("󰎈  Shader Audio", theme.accent));
// ── Shader Audio ─────────────────────────────────────────
                    MenuSection::ShaderAudio => {
                        ui.label(section_heading("󰎈  Shader Audio", theme.accent));
                        ui.add_space(2.0);
                        ui.label(label_dim("Captures desktop audio (Spotify, YouTube, games) and drives your avatar's shader over OSC."));
                        ui.add_space(10.0);
                            .show(ui, |ui| {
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
                                            .color(egui::Color32::from_rgb(170, 210, 255)),
                                    );
ui.add_space(8.0);
                            // ── GRID VIEW ──────────────────────────────────────
                            let filter_lc = self.vrchat_friend_filter.to_lowercase();
                            let online_count = self.vrchat_vrc_friends.len();
                        } else if let Some(detail) = self.vrchat_detail_user.clone() {
                            ui.horizontal(|ui| {
                                ui.label(label_dim(format!("{}  online", online_count)));
                                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                    ui.add(egui::TextEdit::singleline(&mut self.vrchat_friend_filter).hint_text("🔍 Search…").desired_width(160.0));
                                });
                            });
                            ui.add_space(8.0);
                                        let profile_key = format!("profile_{}", detail.id);
                            let mut sorted: Vec<usize> = (0..self.vrchat_vrc_friends.len())
                                .filter(|&i| {
                                    let f = &self.vrchat_vrc_friends[i];
                                    filter_lc.is_empty()
                                        || f.display_name.to_lowercase().contains(&filter_lc)
                                        || f.status_description.to_lowercase().contains(&filter_lc)
                                })
                                .collect();
                            sorted.sort_by_key(|&i| self.vrchat_vrc_friends[i].status_priority());
                            });
                            const CARD_W: f32 = 160.0;
                            const CARD_H: f32 = 190.0;

                            egui::ScrollArea::vertical().id_source("vrc_grid").show(ui, |ui| {
                                let avail = ui.available_width();
                                let cols  = ((avail / (CARD_W + 8.0)) as usize).max(1);
                        ui.add_space(2.0);
                                // Draw grid using chunks
                                for row in sorted.chunks(cols) {
                                    ui.horizontal(|ui| {
                                        for &orig_idx in row {
                                            let friend = &self.vrchat_vrc_friends[orig_idx];
                                            let status_color = status_color_for(&friend.status);
                                            let cache_key = friend.cache_key();
                                            let friend_id = friend.id.clone();
                                            let friend_name = friend.display_name.clone();
                                            let friend_status = friend.status.clone();
                                            let friend_status_desc = friend.status_description.clone();
                                            let friend_location = friend.location_display();
                                            let friend_initial = friend.initial();
1207:                    (MenuSection::Spotify,      "󰓇  Spotify"),
                                            let card_resp = egui::Frame::none()
                                                .fill(egui::Color32::from_rgb(20, 22, 40))
                                                .rounding(egui::Rounding::same(10.0))
                                                .stroke(egui::Stroke::new(1.0, egui::Color32::from_rgb(36, 40, 68)))
                                                .inner_margin(egui::Margin::same(0.0))
                                                .show(ui, |ui| {
                                                    ui.set_width(CARD_W);
                                                    ui.set_height(CARD_H);
                                                    ui.vertical(|ui| {
                                                        // Avatar thumbnail area (uses unified image cache)
                                                        let (thumb_rect, _) = ui.allocate_exact_size(egui::vec2(CARD_W, 110.0), egui::Sense::hover());
                                                        if let Some(tex) = self.vrchat_image_cache.get(&cache_key) {
                                                            let uv = egui::Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0));
                                                            ui.painter().image(tex.id(), thumb_rect, uv, egui::Color32::WHITE);
                                                        } else {
                                                            ui.painter().rect_filled(thumb_rect, egui::Rounding::same(10.0), egui::Color32::from_rgb(25, 28, 50));
                                                            ui.painter().text(
                                                                thumb_rect.center(),
                                                                egui::Align2::CENTER_CENTER,
                                                                &friend_initial,
                                                                egui::FontId::proportional(36.0),
                                                                egui::Color32::from_rgb(60, 90, 160),
                                                            );
                                                        }
        };
                                                        // Status dot bar at top of avatar
                                                        let dot_pos = thumb_rect.min + egui::vec2(8.0, 8.0);
            // In game but not in a world (loading / menus)
                                                        ui.painter().circle_filled(dot_pos, 5.0, status_color);
    /// Call whenever presence changes, and also on the 15 s heartbeat.
                                                        ui.add_space(4.0);
                                                        // Name
                                                        ui.label(
                                                            egui::RichText::new(&friend_name)
                                                                .size(13.0)
                                                                .strong()
                                                                .color(egui::Color32::WHITE),
                                                        );
                                                        // Status / location
                                                        let status_str = match friend_status.as_str() {
                                                            "join me" => "Join Me",
                                                            "active"  => "Active",
                                                            "ask me"  => "Ask Me",
                                                            "busy"    => "Busy",
                                                            other     => other,
                                                        };
                                                        ui.label(egui::RichText::new(status_str).size(11.0).color(status_color));
                                                        if !friend_status_desc.is_empty() {
                                                            ui.label(egui::RichText::new(&friend_status_desc).size(10.0).italics().color(egui::Color32::from_rgb(120, 130, 175)));
                                                        } else {
                                                            ui.label(egui::RichText::new(&friend_location).size(10.0).color(egui::Color32::from_rgb(100, 115, 160)));
                                                        }
                                                    });
                                                });
                    let level = crate::loopback::current_level();
                                            // Click → fetch detail
                                            if card_resp.response.interact(egui::Sense::click()).clicked() {
                                                if !friend_id.is_empty() {
                                                    self.vrchat_detail_loading = true;
                                                    self.vrchat_detail_user = None;
                                                    self.vrchat_action_status.clear();
                                                    let _ = self.vrchat_vrc_cmd_sender.send(crate::vrchat_api::VRChatCommand::FetchUserDetail { user_id: friend_id });
                                                }
                                            }
                    ui.label(label_dim(
                                            ui.add_space(4.0);
                                        }
                                    });
                                    ui.add_space(6.0);
                                }
                    ));
                                if sorted.is_empty() && !self.vrchat_vrc_friends.is_empty() {
                                    ui.vertical_centered(|ui| {
                                        ui.add_space(20.0);
                                        ui.label(label_dim("No friends match the filter."));
                                    });
                                } else if self.vrchat_vrc_friends.is_empty() {
                                    ui.vertical_centered(|ui| {
                                        ui.add_space(40.0);
                                        ui.label(label_dim("No friends online right now."));
                                    });
                                }
                            });
                        }
                    }
                            }
                    // ── YtDl ──────────────────────────────────────────────────
MenuSection::YtDl => {
                        ui.label(section_heading("󰗃  YouTube Downloader", theme.accent));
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
                            ui.add_space(4.0);
                            if !self.ytdl_status.is_empty() {
                                ui.add_space(6.0);
                                ui.label(
                                    egui::RichText::new(&self.ytdl_status)
                                        .size(13.0)
                                        .color(egui::Color32::from_rgb(130, 140, 185)),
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
                                                .on_hover_text("Download audio")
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
                }
            });

        // ── Weather settings window ────────────────────────────────────────────
        if self.show_weather_settings {
            egui::Window::new("󰖐  Weather Settings")
                .resizable(false)
                .collapsible(false)
                .default_width(300.0)
                .show(ctx, |ui| {
                    ui.label(label_dim(
                        "Paste your OpenWeatherMap API key. It is stored encrypted for this Windows user.",
                    ));
                    ui.add_space(4.0);
                    if ui
                        .add(
                            egui::TextEdit::singleline(&mut self.weather_api_key_input)
                                .password(true)
                                .hint_text("API key…")
                                .desired_width(ui.available_width()),
                        )
                        .changed()
                    {
                        crate::secrets::set(
                            crate::secrets::WEATHER_API_KEY,
                            &self.weather_api_key_input,
                        );
                    }
                    ui.add_space(6.0);
                    if ui.button("Get a free OpenWeatherMap key").clicked() {
                        let _ = open::that("https://home.openweathermap.org/api_keys");
                    }
                    ui.add_space(4.0);
                    ui.label(label_dim("Saved encrypted in %APPDATA%\\Chocola (Windows DPAPI)."));
                    ui.add_space(8.0);
                    switch(ui, &mut self.weather_osc_enabled, "Send weather to VRChat via OSC");
                    ui.add_space(8.0);
                    if ui.button("Close").clicked() {
                        self.show_weather_settings = false;
                    }
                });
        }

        // ── Appearance / theme picker ─────────────────────────────────────────
        if self.show_appearance {
            egui::Window::new("󰏘  Appearance")
                .resizable(false)
                .collapsible(false)
                .default_width(360.0)
                .show(ctx, |ui| {
                    ui.label(label_dim("Pick a color theme. Saved for next launch."));
                    ui.add_space(10.0);
                    for id in ThemeId::ALL {
                        let selected = self.theme_id == id;
                        let colors = id.colors();
                        let fill = if selected { colors.accent_dim } else { colors.card };
                        let resp = ui.add(
                            egui::Button::new(
                                egui::RichText::new(format!("{}  —  {}", id.name(), id.blurb()))
                                    .size(13.0)
                                    .color(if selected { egui::Color32::WHITE } else { colors.text }),
                            )
                            .fill(fill)
                            .rounding(egui::Rounding::same(8.0))
                            .min_size(egui::vec2(0.0, 36.0)),
                        );
                        ui.horizontal(|ui| {
                            for swatch in [colors.chrome, colors.card, colors.accent, colors.accent_light] {
                                let (rect, _) = ui.allocate_exact_size(
                                    egui::vec2(18.0, 10.0),
                                    egui::Sense::hover(),
                                );
                                ui.painter().rect_filled(rect, 3.0, swatch);
                            }
                        });
                        if resp.clicked() {
                            self.theme_id = id;
                            id.save();
                        }
                        ui.add_space(6.0);
                    }
                    ui.add_space(6.0);
                    if ui.button("Close").clicked() {
                        self.show_appearance = false;
                    }
                });
        }

        // ── Discord RPC settings window ───────────────────────────────────────
        if self.show_discord_settings {
            egui::Window::new("  Discord RPC Settings")
                .resizable(true)
                .collapsible(false)
                .default_width(420.0)
                .show(ctx, |ui| {
                    // ── App ID ──────────────────────────────────────────────
                    ui.label(egui::RichText::new("APPLICATION ID").size(10.0).color(egui::Color32::from_rgb(75, 85, 130)));
                    ui.add_space(4.0);
                    if ui.add(
                        egui::TextEdit::singleline(&mut self.discord_app_id_input)
                            .hint_text("Discord App ID…")
                            .desired_width(ui.available_width()),
                    ).changed() {
                        crate::secrets::set(
                            crate::secrets::DISCORD_APP_ID,
                            &self.discord_app_id_input,
                        );
                    }
                    ui.add_space(4.0);
                    ui.label(label_dim("Rename the app in Discord Developer Portal → your app → change name there."));

                    ui.add_space(10.0);
                    ui.separator();
                    ui.add_space(8.0);

                    // ── Current world status ─────────────────────────────────
                    ui.label(egui::RichText::new("CURRENT WORLD (RPC)").size(10.0).color(egui::Color32::from_rgb(75, 85, 130)));
                    ui.add_space(4.0);

                    let world_str = if self.vrchat_world.is_empty() || self.vrchat_world == "Not in world" {
                        "Not in world".to_string()
                    } else {
                        self.vrchat_world.clone()
                    };
                    let world_color = if world_str == "Not in world" {
                        egui::Color32::from_rgb(160, 100, 100)
                    } else {
                        egui::Color32::from_rgb(100, 210, 140)
                    };
                    ui.label(egui::RichText::new(&world_str).size(15.0).strong().color(world_color));

                    if !self.vrchat_instance_id.is_empty() {
                        let grp_suffix = match &self.vrchat_world_group_name {
                            Some(g) if !g.is_empty() => format!(" · {}", g),
                            _ => String::new(),
                        };
                        ui.label(egui::RichText::new(format!(
                            "#{} · {}{}",
                            self.vrchat_instance_id,
                            self.vrchat_instance_type,
                            grp_suffix,
                        )).size(12.0).color(egui::Color32::from_rgb(130, 160, 200)));
                    }

                    ui.add_space(10.0);
                    ui.separator();
                    ui.add_space(8.0);

                    // ── VRCX-style presence (API) ────────────────────────────
                    ui.label(egui::RichText::new("PRESENCE (VRCX-STYLE API)").size(10.0).color(egui::Color32::from_rgb(75, 85, 130)));
                    ui.add_space(4.0);

                    egui::Grid::new("presence_grid").num_columns(2).spacing([8.0, 3.0]).show(ui, |ui| {
                        ui.label(label_dim("State"));
                        let state_disp = match self.vrchat_user_state.as_str() {
                            "active" => "In game",
                            "online" => "On website",
                            "offline" => "Offline",
                            other => other,
                        };
                        ui.label(egui::RichText::new(state_disp).size(11.0).color(egui::Color32::from_rgb(100, 210, 140)));
                        ui.end_row();
                        ui.label(label_dim("Status"));
                        let status_disp = if self.vrchat_status.is_empty() { "—" } else { &self.vrchat_status };
                        ui.label(egui::RichText::new(status_disp).size(11.0).color(status_color_for(status_disp)));
                        ui.end_row();
                        if !self.vrchat_status_description.is_empty() {
                            ui.label(label_dim("Status text"));
                            ui.label(egui::RichText::new(&self.vrchat_status_description).size(11.0).color(egui::Color32::from_rgb(160, 175, 220)));
                            ui.end_row();
                        }
                        ui.label(label_dim("Platform"));
                        let plat = if self.vrchat_last_platform.contains("standalonewindows") {
                            "PC"
                        } else if self.vrchat_last_platform.contains("android") {
                            "Quest / Android"
                        } else if self.vrchat_last_platform.is_empty() {
                            "—"
                        } else {
                            &self.vrchat_last_platform
                        };
                        ui.label(egui::RichText::new(plat).size(11.0).color(egui::Color32::from_rgb(160, 175, 220)));
                        ui.end_row();
                        ui.label(label_dim("Last activity"));
                        let act = if self.vrchat_last_activity.is_empty() {
                            "—".to_string()
                        } else {
                            self.vrchat_last_activity.replace('T', "  ").splitn(2, '.').next().unwrap_or("").to_string()
                        };
                        ui.label(egui::RichText::new(act).size(11.0).color(egui::Color32::from_rgb(160, 175, 220)));
                        ui.end_row();
                    });
                            }
                    ui.add_space(6.0);
                    ui.label(label_dim("Presence is polled from the VRChat API every 10 s — no log parsing."));

                    ui.add_space(10.0);
                    if ui.button("Close").clicked() {
                        self.show_discord_settings = false;
                        self.vrchat_log_sample.clear();
                    }
                });
        }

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
}

impl AppMonitor {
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
        let in_world = !self.vrchat_world.is_empty() && self.vrchat_world != "Not in world";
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
        let state = if in_world {
            let itype = if self.vrchat_instance_type.is_empty() { "Public" } else { &self.vrchat_instance_type };
            match &self.vrchat_world_group_name {
            join_secret,
        });
    }
                    truncated
    /// Kick the workers that rebuild state from scratch on relaunch, so panels
    /// are current within a second instead of "catching up" over the next
    /// 10-30 s: the weather worker's first poll is delayed by the 10 s sleep
    /// order, the VRChat worker holds its first presence tick for LOCATION_POLL,
    /// and the running-apps list can go stale between Default() and first frame.
    fn update_shared_state(&mut self, _ctx: &egui::Context) {
        if self.last_weather_update.elapsed() >= Duration::from_secs(30) {
            let weather_status = self.weather_status.clone();
            self.weather_status = weather_status; // unchanged; see worker-side fix
            self.last_weather_update = Instant::now();
        }
    }
        });
    }
        };
    /// Refresh the running-apps list every 30 s so the Apps panel stays
    /// current without a manual "Refresh" click (weather, VRChat presence and
    /// Spotify all live-poll on worker threads; this was the only list that
    /// only updated on demand).
    fn update_shared_state(&mut self, _ctx: &egui::Context) {
        if self.last_apps_refresh.elapsed() >= Duration::from_secs(30) {
            self.last_apps_refresh = Instant::now();
            let _ = self.app_list_sender.send(());
        }
    }
}
            details,
}
}
// ── Free helper functions ─────────────────────────────────────────────────────
fn trust_rank_color(rank: &str) -> egui::Color32 {
    match rank {
        "Legend"       => egui::Color32::from_rgb(255, 100, 220),
// ── Free helper functions ─────────────────────────────────────────────────────
        "active"  => egui::Color32::from_rgb(80, 210, 100),
fn status_color_for(status: &str) -> egui::Color32 {
    match status {
        "join me" => egui::Color32::from_rgb(0, 200, 255),
    }
}
        "busy" => egui::Color32::from_rgb(210, 60, 60),
fn status_color_for(status: &str) -> egui::Color32 {
    match status {
        "join me" => egui::Color32::from_rgb(0, 200, 255),
        "active"  => egui::Color32::from_rgb(80, 210, 100),
        "ask me"  => egui::Color32::from_rgb(255, 160, 40),
        "busy"    => egui::Color32::from_rgb(210, 60, 60),
        _         => egui::Color32::from_rgb(100, 100, 130),
    }
}
}
#[allow(dead_code)]
fn detail_row(ui: &mut egui::Ui, label: &str, value: impl AsRef<str>) {
    ui.horizontal(|ui| {
}

#[allow(dead_code)]
fn detail_row(ui: &mut egui::Ui, label: &str, value: impl AsRef<str>) {

        ui.label(
            egui::RichText::new(label)
                .size(12.0)
                .color(egui::Color32::from_rgb(100, 110, 160)),
        );
        ui.label(
            egui::RichText::new(value.as_ref())
                .size(13.0)
                .color(egui::Color32::from_rgb(200, 210, 255)),
        );
    });
    ui.add_space(2.0);
}

fn stat_row(ui: &mut egui::Ui, label: &str, value: impl AsRef<str>) {
    ui.label(egui::RichText::new(label).size(12.0).color(egui::Color32::from_rgb(100, 110, 160)));
    ui.label(egui::RichText::new(value.as_ref()).size(12.0).color(egui::Color32::from_rgb(200, 210, 255)));
    ui.end_row();
}