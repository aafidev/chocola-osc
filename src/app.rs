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
use open;

mod shader_audio;
mod social;
mod music_scene;

/// Picking a theme cross-fades the whole UI into it instead of snapping.
const THEME_FADE_SECS: f64 = 0.35;
/// Weather refresh: normally, and after a failed fetch.
const WEATHER_EVERY: Duration = Duration::from_secs(600);
const WEATHER_RETRY: Duration = Duration::from_secs(60);
/// Idle redraw rate: keeps the clock/uptime and polled data current. Pages
/// that animate (music, meters, hovers, fades) request faster repaints.
const IDLE_REPAINT: Duration = Duration::from_millis(500);
/// How often chatbox/Discord state and the SteamVR snapshot are refreshed.
const BG_PUSH_EVERY: Duration = Duration::from_millis(250);
mod home_assistant;
#[cfg(feature = "dev")]
mod dev_page;
mod updates;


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
    /// Dev builds only (`--features dev`); hidden until signed in.
    #[cfg(feature = "dev")]
    Developer,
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
            #[cfg(feature = "dev")]
            MenuSection::Developer => "Developer",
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
            #[cfg(feature = "dev")]
            MenuSection::Developer => "󰅩",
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

/// Sent to the Discord RPC thread; `None` clears your presence.
struct RpcUpdate {
    app_id: String,
    activity: Option<serde_json::Value>,
}

/// Live chatbox + Discord state, shared with a background ticker that keeps
/// both going while the window is minimised (eframe stops calling `update`).
struct Bg {
    /// Last time the UI ran a frame.
    ui_seen: Instant,
    chatbox: crate::chatbox::Settings,
    chat_last_sent: String,
    chat_last_send: Instant,
    /// Presence without music (world etc.), as of the last UI frame.
    presence_base: Option<crate::rich_presence::Presence>,
    rpc_app_id: String,
    rpc_sent: Option<(crate::rich_presence::Presence, Instant)>,
    rpc_tx: Sender<RpcUpdate>,
}

impl Bg {
    fn send_chat(&mut self, msg: String, notify: bool) {
        crate::osc::send_chatbox(&msg, notify);
        self.chat_last_sent = msg;
        self.chat_last_send = Instant::now();
    }

    /// Live mode: resend when the text changes (at most every `interval_s`,
    /// VRChat drops faster input) and every 20 s as a keepalive so the bubble
    /// doesn't time out. Clears the chatbox once when music stops.
    fn tick_chat(&mut self, track: Option<crate::chatbox::Track>) {
        if !self.chatbox.live {
            return;
        }
        let interval = self.chatbox.interval_s.max(crate::chatbox::MIN_INTERVAL_S);
        let since = self.chat_last_send.elapsed();
        if since < Duration::from_secs_f32(interval) {
            return;
        }
        match track {
            Some(tr) => {
                let msg = crate::chatbox::render(&self.chatbox.template, &tr);
                if msg != self.chat_last_sent || since >= Duration::from_secs(20) {
                    self.send_chat(msg, false);
                }
            }
            None if !self.chat_last_sent.is_empty() => self.send_chat(String::new(), false),
            None => {}
        }
    }

    /// Push presence to Discord when what it shows changes (at most every
    /// 5 s — Discord rate-limits) and every 15 s to keep timestamps exact.
    fn tick_rpc(&mut self, p: crate::rich_presence::Presence) {
        let due = match &self.rpc_sent {
            None => true,
            Some((last, at)) => {
                let since = at.elapsed();
                since >= Duration::from_secs(15) || (!last.same_shape(&p) && since >= Duration::from_secs(5))
            }
        };
        if !due {
            return;
        }
        let _ = self.rpc_tx.send(RpcUpdate { app_id: self.rpc_app_id.clone(), activity: p.activity(unix_timestamp_now()) });
        self.rpc_sent = Some((p, Instant::now()));
    }
}

fn music_of(n: crate::player::NowPlaying) -> crate::rich_presence::Music {
    crate::rich_presence::Music {
        title: n.track.title,
        artist: n.track.artist,
        album: n.album,
        art_url: n.art_url,
        link: n.link,
        playing: n.track.playing,
        position_s: n.track.position_s,
        duration_s: n.track.duration_s,
    }
}

/// Takes over the chatbox and Discord ticks when the UI hasn't run a frame
/// for a while (minimised).
fn spawn_bg_ticker(bg: std::sync::Arc<std::sync::Mutex<Bg>>) {
    std::thread::Builder::new()
        .name("chocola-bg-ticker".into())
        .spawn(move || loop {
            std::thread::sleep(Duration::from_millis(300));
            let mut b = bg.lock().unwrap_or_else(|e| e.into_inner());
            if b.ui_seen.elapsed() < Duration::from_millis(1500) {
                continue;
            }
            let np = crate::player::current();
            b.tick_chat(np.as_ref().map(|n| n.track.clone()));
            if let Some(mut p) = b.presence_base.clone() {
                p.music = np.map(music_of);
                b.tick_rpc(p);
            }
        })
        .expect("bg ticker");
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

    uptime_receiver: Receiver<u64>,
    uptime_seconds: u64,

    send_all_sender: Option<Sender<()>>,

    last_joystick_send: Instant,
    last_joystick_pos: egui::Vec2,


    pub selected_section: MenuSection,

    pub spotify_authenticated: bool,

    pub spotify_now_playing: Option<crate::rspotify::NowPlayingInfo>,
    /// When the last Spotify / media poll arrived (positions advance from it).
    spotify_polled_at: Instant,
    media_polled_at: Instant,
    spotify_update_receiver: Option<std::sync::mpsc::Receiver<Option<crate::rspotify::NowPlayingInfo>>>,

    pub youtube_url: String,
    /// Live download jobs, newest last.
    pub download_jobs: Vec<DownloadJob>,
    pub dl_settings: crate::ytdl::Settings,
    pub yt_search_engine: crate::ytdl::SearchEngine,

    pub video_cache_settings: crate::video_cache::Settings,
    video_cache_receiver: std::sync::mpsc::Receiver<crate::video_cache::Event>,
    /// Recent cache activity, newest first, capped for display.
    pub video_cache_log: Vec<crate::video_cache::Event>,
    /// (read at, file count, bytes) of the cache folder.
    video_cache_usage: Option<(f64, usize, u64)>,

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
    /// Wakes the weather worker early (API key edited).
    weather_refresh: Sender<()>,
    /// This frame's "now playing", composed once per frame (see `update`).
    np_cache: Option<crate::player::NowPlaying>,
    /// Last chatbox / Discord presence hand-off to the background ticker.
    last_bg_push: Instant,
    /// Theme whose visuals/style are currently installed in egui.
    applied_theme: Option<Theme>,

    pub show_spotify_auth_modal: bool,
    pub spotify_auth_code_input: String,
    pub spotify_client_id: String,
    pub spotify_client_secret: String,
    pub spotify_redirect_uri: String,

    fonts_loaded: bool,
    theme_id: ThemeId,
    /// Colours shown when the current theme fade began, and its start time.
    theme_fade: Option<(Theme, f64)>,
    chocola_avatar: Option<egui::TextureHandle>,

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
    vrchat_world_id: String,
    vrchat_world_image: String,
    /// (players, capacity) in your instance.
    vrchat_instance_users: Option<(u32, u32)>,
    /// Chatbox/Discord tick state shared with the background ticker.
    bg: std::sync::Arc<std::sync::Mutex<Bg>>,
    rpc_show_private: bool,
    /// Pop-out mini player (its own viewport and state).
    mini: std::sync::Arc<std::sync::Mutex<MiniShared>>,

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
    /// Unified image cache: cache_key → TextureHandle (thumbnails + profile + avatar + badges)
    vrchat_image_cache: std::collections::HashMap<String, egui::TextureHandle>,
    /// Keys currently being fetched (to avoid duplicate requests)
    vrchat_image_pending: std::collections::HashSet<String>,

    // Detail view
    /// VRChat page: feed, friends, requests, profile dialog.
    social: social::Social,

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
    scene: music_scene::Scene,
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
}

#[derive(Clone)]
pub struct YouTubeVideo {
    pub title: String,
    pub url: String,
}

/// What one download job is doing, for the downloads card.
#[derive(Clone)]
enum JobState {
    Resolving,
    Downloading,
    Done(std::path::PathBuf),
    Failed(String),
}

pub struct DownloadJob {
    title: String,
    platform: String,
    state: JobState,
    percent: f32,
    speed: String,
    eta: String,
    finished_at: Option<Instant>,
    receiver: Option<std::sync::mpsc::Receiver<crate::ytdl::Event>>,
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
    /// Colours last pushed to the native title bar; re-applied only on change
    /// (so it follows a theme fade frame by frame, then goes quiet).
    static TITLEBAR_THEME: std::cell::Cell<Option<Theme>> = std::cell::Cell::new(None);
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

// Per-widget animation state for the toggle switch (egui 0.27 has no
// per-Response animation value — keep an eased f32 per widget id).
thread_local! {
    static SWITCH_ANIM: std::cell::RefCell<std::collections::HashMap<egui::Id, f32>> =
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

/// Small rounded label, e.g. a trust rank or feed type.
fn pill(ui: &mut egui::Ui, text: &str, color: egui::Color32) -> egui::Response {
    let font = egui::FontId::proportional(11.5);
    let galley = ui.fonts(|f| f.layout_no_wrap(text.to_string(), font, color));
    let (rect, resp) = ui.allocate_exact_size(galley.size() + egui::vec2(14.0, 6.0), egui::Sense::hover());
    ui.painter().rect_filled(rect, rect.height() / 2.0, color.gamma_multiply(0.16));
    ui.painter().galley(rect.center() - galley.size() / 2.0, galley, color);
    resp
}

fn overline(text: impl Into<String>) -> egui::RichText {
    egui::RichText::new(text.into()).size(10.0).color(t().text_muted)
}

const FAILED: egui::Color32 = egui::Color32::from_rgb(226, 109, 90);

/// One download: site + title, then a thin progress bar with speed/ETA, or
/// the result (saved file with "Show in folder", or the error).
fn download_row(ui: &mut egui::Ui, job: &DownloadJob, now: f64) {
    ui.horizontal(|ui| {
        if !job.platform.is_empty() {
            platform_pill(ui, &job.platform);
        }
        let title = if job.title.is_empty() { "Fetching title…" } else { job.title.as_str() };
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            if let JobState::Done(path) = &job.state {
                if ui.small_button("\u{F0770}  Show in folder").on_hover_cursor(egui::CursorIcon::PointingHand).clicked() {
                    show_in_folder(path);
                }
            }
            ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                ui.add(egui::Label::new(egui::RichText::new(title).size(13.5).strong().color(t().text)).truncate(true));
            });
        });
    });
    ui.add_space(4.0);
    let (icon, text, color) = match &job.state {
        JobState::Resolving => {
            let spinner = crate::console::SPINNER[(now * 12.0) as usize % crate::console::SPINNER.len()];
            (spinner.to_string(), "Starting…".to_string(), t().text_muted)
        }
        JobState::Downloading => {
            let mut parts = vec![format!("{}%", job.percent as i32)];
            if !job.speed.is_empty() {
                parts.push(job.speed.clone());
            }
            if !job.eta.is_empty() && job.eta != "--" {
                parts.push(format!("{} left", job.eta));
            }
            (String::new(), parts.join("  ·  "), t().text_muted)
        }
        JobState::Done(path) => (
            "\u{F05E0}".into(),
            format!("Saved as {}", path.file_name().map(|f| f.to_string_lossy().into_owned()).unwrap_or_default()),
            t().accent,
        ),
        JobState::Failed(reason) => ("\u{F0028}".into(), reason.clone(), FAILED),
    };
    if matches!(job.state, JobState::Downloading | JobState::Resolving) {
        let frac = if matches!(job.state, JobState::Downloading) { (job.percent / 100.0).clamp(0.0, 1.0) } else { 0.0 };
        let (rect, _) = ui.allocate_exact_size(egui::vec2(ui.available_width(), 4.0), egui::Sense::hover());
        ui.painter().rect_filled(rect, 2.0, t().border);
        let mut fill = rect;
        fill.set_width(rect.width() * frac);
        ui.painter().rect_filled(fill, 2.0, t().accent);
        ui.add_space(2.0);
    }
    ui.horizontal(|ui| {
        if !icon.is_empty() {
            ui.label(egui::RichText::new(icon).size(13.0).color(color));
        }
        ui.add(egui::Label::new(egui::RichText::new(text).size(12.0).color(color)).wrap(true));
    });
}

/// Opens File Explorer with the file selected.
fn show_in_folder(path: &std::path::Path) {
    use std::os::windows::process::CommandExt;
    let _ = std::process::Command::new("explorer").raw_arg(format!("/select,\"{}\"", path.display())).spawn();
}

/// Small colored site tag, e.g. " YouTube ".
fn platform_pill(ui: &mut egui::Ui, name: &str) {
    ui.label(
        egui::RichText::new(format!(" {name} "))
            .size(11.0)
            .background_color(t().accent_light)
            .color(t().chrome)
            .strong(),
    );
}

fn label_dim(text: impl Into<String>) -> egui::RichText {
    egui::RichText::new(text.into()).size(14.0).color(t().text_dim)
}

impl Default for AppMonitor {
    fn default() -> Self {
        crate::console::step("unlocking the key store");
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
            let mut app_id = String::new();
            let mut ipc: Option<crate::discord_ipc::DiscordIpc> = None;
            while let Ok(upd) = rx_rpc_update.recv() {
                let id = if upd.app_id.trim().is_empty() { "986747491649224704".to_string() } else { upd.app_id.trim().to_string() };
                if ipc.is_none() || id != app_id {
                    app_id = id;
                    ipc = Some(crate::discord_ipc::DiscordIpc::new(&app_id));
                }
                let Some(ipc) = ipc.as_mut() else { continue };
                let Some(activity) = upd.activity else {
                    ipc.clear_activity();
                    continue;
                };
                // Discord rejects the whole activity if an asset key doesn't
                // exist in the app: retry with only image URLs, then bare.
                if ipc.set_activity(activity.clone()) {
                    continue;
                }
                let urls_only = crate::rich_presence::without_asset_keys(activity);
                if ipc.set_activity(urls_only.clone()) {
                    continue;
                }
                let mut bare = urls_only;
                bare.as_object_mut().map(|a| a.remove("assets"));
                if !ipc.set_activity(bare) {
                    println!("[DiscordRPC] update not delivered (Discord closed?) — will retry");
                }
            }
        });

        let (spotify_update_sender, spotify_update_receiver) = std::sync::mpsc::channel();
        let sender_clone = spotify_update_sender.clone();
        std::thread::spawn(move || {
            loop {
                let now_playing = crate::rt::block_on(crate::rspotify::get_current_spotify_song());
                crate::player::hub_set_spotify(now_playing.clone());
                let _ = sender_clone.send(now_playing);
                std::thread::sleep(std::time::Duration::from_secs(2));
            }
        });

        crate::console::step("watching media sessions");
        // Media Session polling thread (every 2 s)
        let (media_sender, media_receiver) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            loop {
                let info = crate::media::get_current_media();
                crate::player::hub_set_media(info.clone());
                let _ = media_sender.send(info);
                std::thread::sleep(std::time::Duration::from_secs(2));
            }
        });

        // VRChat presence is polled by the API worker (VRCX-style) — no log parsing.

        crate::console::step("starting the VRChat feed");
        // VRChat friend manager worker
        let (vrc_cmd_tx, vrc_cmd_rx) = std::sync::mpsc::channel::<crate::vrchat_api::VRChatCommand>();
        let (vrc_evt_tx, vrc_evt_rx) = std::sync::mpsc::channel::<crate::vrchat_api::VRChatEvent>();
        crate::vrchat_api::spawn_worker(vrc_cmd_rx, vrc_evt_tx);

        // VRChat video cache worker (idles until enabled in the UI).
        let (video_cache_tx, video_cache_rx) = std::sync::mpsc::channel::<crate::video_cache::Event>();
        crate::video_cache::spawn(video_cache_tx);

        crate::console::step("fetching the weather");
        let (weather_result_sender, weather_result_receiver) = std::sync::mpsc::channel();
        let (weather_refresh, weather_refresh_rx) = mpsc::channel::<()>();
        std::thread::spawn(move || {
            loop {
                let api_key = crate::secrets::get(crate::secrets::WEATHER_API_KEY);
                let result = crate::rt::block_on(crate::weather::get_weather_for_current_location(api_key));
                // Weather barely changes, and OpenWeatherMap's free tier allows
                // 1,000 calls/day: every 10 min, sooner after an error or when
                // the API key is edited.
                let wait = if result.is_ok() { WEATHER_EVERY } else { WEATHER_RETRY };
                let _ = weather_result_sender.send(result);
                if let Err(mpsc::RecvTimeoutError::Disconnected) = weather_refresh_rx.recv_timeout(wait) {
                    break;
                }
            }
        });

        crate::console::step("restoring the Spotify session");
        // Spotify: try to restore an existing cached session on startup so the
        // user doesn't have to click "Authenticate" every launch.
        std::thread::spawn(|| {
            crate::rspotify::try_restore_spotify_from_cache_blocking();
        });

        crate::console::step("laying out the window");

        let long_ago = Instant::now().checked_sub(Duration::from_secs(60)).unwrap_or_else(Instant::now);
        Self {
            custom_text: String::new(),
            // Filled by the app-list worker, which runs right away.
            app_list: Vec::new(),
            joystick_pos: egui::Vec2::ZERO,
            speed_multiplier: 1.0,
            clock_enabled: false,
            last_clock_send: Instant::now(),

            discord_app_id_input: crate::secrets::get(crate::secrets::DISCORD_APP_ID)
                .filter(|s| !s.is_empty())
                .unwrap_or_else(|| "986747491649224704".to_string()),

            app_list_sender: tx_request,
            app_list_receiver: rx_apps,

            uptime_receiver: rx_uptime,
            uptime_seconds: 0,

            send_all_sender: None,

            last_joystick_send: Instant::now(),
            last_joystick_pos: egui::Vec2::ZERO,


            selected_section: match std::env::var("CHOCOLA_PAGE").as_deref() {
                Ok("vrchat") => MenuSection::VRChat,
                Ok("playspace") => MenuSection::Playspace,
                Ok("music") => MenuSection::Music,
                Ok("shader") => MenuSection::ShaderAudio,
                Ok("settings") => MenuSection::Settings,
                #[cfg(feature = "dev")]
                Ok("dev") => MenuSection::Developer,
                _ => MenuSection::Home,
            },

            spotify_authenticated: false,

            spotify_now_playing: None,
            spotify_polled_at: Instant::now(),
            media_polled_at: Instant::now(),
            spotify_update_receiver: Some(spotify_update_receiver),

            youtube_url: String::new(),
            download_jobs: Vec::new(),
            dl_settings: crate::ytdl::Settings::load(),
            yt_search_engine: crate::ytdl::SearchEngine::YouTube,

            video_cache_settings: crate::video_cache::Settings::load(),
            video_cache_receiver: video_cache_rx,
            video_cache_log: Vec::new(),
            video_cache_usage: None,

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
            weather_refresh,
            np_cache: None,
            last_bg_push: long_ago,
            applied_theme: None,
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
            theme_fade: None,
            chocola_avatar: None,

            vrchat_world: String::from("Not in world"),
            vrchat_instance_id: String::new(),
            vrchat_instance_type: String::new(),
            vrchat_current_location: String::new(),
            vrchat_world_group_name: None,
            vrchat_world_entered_at: None,
            vrchat_world_id: String::new(),
            vrchat_world_image: String::new(),
            vrchat_instance_users: None,
            bg: {
                let bg = std::sync::Arc::new(std::sync::Mutex::new(Bg {
                    ui_seen: Instant::now(),
                    chatbox: crate::chatbox::Settings::default(),
                    chat_last_sent: String::new(),
                    chat_last_send: Instant::now(),
                    presence_base: None,
                    rpc_app_id: String::new(),
                    rpc_sent: None,
                    rpc_tx: tx_rpc_update.clone(),
                }));
                spawn_bg_ticker(bg.clone());
                bg
            },
            rpc_show_private: crate::rich_presence::load_show_private(),
            mini: {
                let (open, pos) = load_mini_player();
                std::sync::Arc::new(std::sync::Mutex::new(MiniShared { open, pos, ..Default::default() }))
            },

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
            vrchat_image_cache: std::collections::HashMap::new(),
            vrchat_image_pending: std::collections::HashSet::new(),

            social: social::Social::default(),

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
            scene: music_scene::Scene::default(),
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

        }
    }
}


impl eframe::App for AppMonitor {
    fn update(&mut self, ctx: &egui::Context, frame: &mut eframe::Frame) {
        Self::boot_finished();
        // Load fonts once
        if !self.fonts_loaded {
            ctx.set_fonts(crate::fonts::egui_definitions());
            self.fonts_loaded = true;
        }

        // If the startup Spotify restore succeeded, reflect that in the UI.
        if !self.spotify_authenticated
            && crate::rspotify::SPOTIFY_AUTH_STATE.load(std::sync::atomic::Ordering::Relaxed)
                == 1
        {
            self.spotify_authenticated = true;
        }

        let target = self.theme_id.colors();
        let shown = match self.theme_fade {
            Some((from, start)) => {
                let p = ((ctx.input(|i| i.time) - start) / THEME_FADE_SECS).clamp(0.0, 1.0) as f32;
                if p >= 1.0 {
                    self.theme_fade = None;
                    target
                } else {
                    ctx.request_repaint();
                    from.lerp(&target, p * p * (3.0 - 2.0 * p))
                }
            }
            None => target,
        };
        CURRENT_THEME.with(|c| c.set(shown));
        if TITLEBAR_THEME.with(|c| c.replace(Some(shown))) != Some(shown) {
            #[cfg(windows)]
            shown.apply_titlebar(frame);
        }
        let theme = t();
        // Visuals/style only change with the theme (or during its fade).
        if self.applied_theme != Some(shown) {
            theme.apply_visuals(ctx);
            crate::style::apply(ctx);
            self.applied_theme = Some(shown);
        }

        // Dev builds: Ctrl+Shift+D opens the Developer page (VRChat-gated).
        #[cfg(feature = "dev")]
        if ctx.input(|i| i.modifiers.ctrl && i.modifiers.shift && i.key_pressed(egui::Key::D)) {
            self.selected_section = MenuSection::Developer;
        }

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
                    self.vrchat_vrc_friends = friends;
                    self.social.version += 1;
                }
                VRChatEvent::OfflineFriends(friends) => {
                    self.social.offline = friends;
                    self.social.version += 1;
                }
                VRChatEvent::Feed(entries) => self.social.push_feed(entries),
                VRChatEvent::Worlds(worlds) => {
                    for w in worlds {
                        self.social.worlds.insert(w.id.clone(), w);
                    }
                    self.social.version += 1;
                }
                VRChatEvent::Favorites(favs) => self.social.set_favorites(favs),
                VRChatEvent::FriendRequests(reqs) => self.social.requests = reqs,
                VRChatEvent::SearchResults(results) => self.search_results_arrived(results),
                VRChatEvent::ActionResult(r) => self.social.set_toast(r),
                VRChatEvent::UserDetail(detail) => self.profile_arrived(*detail),
                VRChatEvent::ImageFetched { key, data } => {
                    // Failed keys stay "pending" so a broken URL isn't retried every frame.
                    if let Ok((rgba, w, h)) = data {
                        self.vrchat_image_pending.remove(&key);
                        // Pixels arrive decoded and resized from the worker.
                        let ci = egui::ColorImage::from_rgba_unmultiplied([w as usize, h as usize], &rgba);
                        let tex = ctx.load_texture(format!("vrc_{}", key), ci, egui::TextureOptions::LINEAR);
                        self.vrchat_image_cache.insert(key, tex);
                    }
                }
                VRChatEvent::LocationUpdate {
                    world_name,
                    world_id,
                    world_image,
                    instance_id,
                    instance_type,
                    instance_users,
                    group_name,
                    full_location,
                    user_state,
                    status,
                    status_description,
                    last_activity,
                    last_platform,
                } => {
                    // VRCX-style: the API is the single source of truth for presence.
                    self.vrchat_user_state = user_state;
                    self.vrchat_status = status;
                    self.vrchat_status_description = status_description;
                    self.vrchat_last_activity = last_activity;
                    self.vrchat_last_platform = last_platform;
                    let new_world = if world_name.is_empty() { "Not in world".to_string() } else { world_name };
                    if full_location != self.vrchat_current_location {
                        self.vrchat_world_entered_at = (new_world != "Not in world").then(unix_timestamp_now);
                    }
                    self.vrchat_world = new_world;
                    self.vrchat_world_id = world_id;
                    self.vrchat_world_image = world_image;
                    self.vrchat_instance_id = instance_id;
                    self.vrchat_instance_type = instance_type;
                    self.vrchat_instance_users = instance_users;
                    self.vrchat_current_location = full_location;
                    self.vrchat_world_group_name = group_name;
                }
            }
        }
        if let Some(receiver) = &self.spotify_update_receiver {
            if let Ok(new_now_playing) = receiver.try_recv() {
                self.spotify_now_playing = new_now_playing;
                self.spotify_polled_at = Instant::now();
            }
        }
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

        // Download jobs: drain their event streams into the download cards.
        for job in &mut self.download_jobs {
            loop {
                let ev = {
                    let Some(rx) = &job.receiver else { break };
                    rx.try_recv().ok()
                };
                let Some(ev) = ev else { break };
                match ev {
                    crate::ytdl::Event::Starting { title } => job.title = title,
                    crate::ytdl::Event::Progress { percent, speed, eta } => {
                        job.state = JobState::Downloading;
                        job.percent = percent;
                        job.speed = speed;
                        job.eta = eta;
                    }
                    crate::ytdl::Event::Done { path } => {
                        job.state = JobState::Done(path);
                        job.finished_at = Some(Instant::now());
                    }
                    crate::ytdl::Event::Failed { reason } => {
                        job.state = JobState::Failed(reason);
                        job.finished_at = Some(Instant::now());
                    }
                }
            }
        }
        // Finished cards linger a little, then go away.
        self.download_jobs.retain(|j| {
            j.finished_at.map(|t| t.elapsed() < Duration::from_secs(30)).unwrap_or(true)
        });

        // Video cache: drain events into a short recent-activity feed; a
        // finished video replaces its "saving…" row.
        while let Ok(ev) = self.video_cache_receiver.try_recv() {
            use crate::video_cache::Event;
            if let Event::Cached { url, .. } | Event::Failed { url, .. } = &ev {
                self.video_cache_log.retain(|e| !matches!(e, Event::Queued { url: u } if u == url));
                self.video_cache_usage = None;
            }
            self.video_cache_log.insert(0, ev);
        }
        self.video_cache_log.truncate(20);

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

        // "Now playing" is composed once per frame from the latest polls; every
        // page, the chatbox, Discord and the overlay read this copy.
        self.np_cache = crate::player::compose(
            self.spotify_now_playing.as_ref(),
            self.spotify_polled_at,
            self.media_info.as_ref(),
            self.media_polled_at,
        );
        self.sync_covers(ctx);
        self.tick_search();

        // Chatbox, Discord presence and the SteamVR snapshot don't need 60 Hz:
        // their own send intervals are seconds long.
        if self.last_bg_push.elapsed() >= BG_PUSH_EVERY {
            self.last_bg_push = Instant::now();
            self.tick_rich_presence();
            self.tick_live_chatbox();
            if crate::vr_overlay::enabled() {
                self.push_overview();
            }
        }
        self.mini_player(ctx);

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
                            updates::sidebar_notice(ui);
                            // Dev builds: shown only for an allowed VRChat account.
                            #[cfg(feature = "dev")]
                            if crate::dev::account::signed_in() {
                                nav_to(ui, MenuSection::Developer, &mut self.selected_section);
                            }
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

        // ── Update status bar (bottom of the content column) ─────────────────
        updates::bar(ctx);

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
                    #[cfg(feature = "dev")]
                    MenuSection::Developer => dev_page::page(ui, &mut self.selected_section),

                    MenuSection::ShaderAudio => shader_audio::page(ui),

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

                    MenuSection::VRChat => self.vrchat_page(ui),

                    // ── YtDl ──────────────────────────────────────────────────
                    MenuSection::YtDl => {
                        ui.label(section_heading(MenuSection::YtDl.title()));
                        ui.add_space(2.0);
                        ui.label(label_dim(
                            "Download audio from YouTube, SoundCloud, Bandcamp — any site yt-dlp supports.",
                        ));
                        ui.add_space(10.0);

                        self.download_folder_card(ui);
                        ui.add_space(12.0);

                        card_frame().show(ui, |ui| {
                            ui.label(overline("PASTE A LINK"));
                            ui.add_space(8.0);
                            ui.horizontal(|ui| {
                                let url = self.youtube_url.trim().to_string();
                                let pill_w = if url.is_empty() { 0.0 } else { 90.0 };
                                let resp = ui.add(
                                    egui::TextEdit::singleline(&mut self.youtube_url)
                                        .hint_text("https://youtube.com/watch?v=…  ·  https://soundcloud.com/…")
                                        .desired_width(ui.available_width() - 130.0 - pill_w),
                                );
                                let enter = resp.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
                                if !url.is_empty() {
                                    platform_pill(ui, crate::ytdl::platform(&url));
                                }
                                let go = ui
                                    .add_enabled(!url.is_empty(), egui::Button::new("\u{F01DA}  Download"))
                                    .on_hover_cursor(egui::CursorIcon::PointingHand)
                                    .clicked();
                                if (go || enter) && !url.is_empty() && self.spawn_download(url, None) {
                                    self.youtube_url.clear();
                                }
                            });
                        });

                        ui.add_space(12.0);

                        card_frame().show(ui, |ui| {
                            ui.set_width(ui.available_width());
                            ui.label(overline("DOWNLOADS"));
                            ui.add_space(6.0);
                            if self.download_jobs.is_empty() {
                                ui.label(label_dim("Nothing downloading yet — paste a link or search below."));
                            }
                            let now = ui.input(|i| i.time);
                            for (i, job) in self.download_jobs.iter().enumerate() {
                                if i > 0 {
                                    ui.add_space(4.0);
                                    ui.separator();
                                }
                                ui.add_space(4.0);
                                download_row(ui, job, now);
                            }
                        });
                        ui.add_space(12.0);

                        card_frame().show(ui, |ui| {
                            ui.label(overline("SEARCH"));
                            ui.add_space(6.0);
                            ui.horizontal(|ui| {
                                for engine in [
                                    crate::ytdl::SearchEngine::YouTube,
                                    crate::ytdl::SearchEngine::SoundCloud,
                                ] {
                                    if chip(ui, engine.name(), self.yt_search_engine == engine).clicked() {
                                        self.yt_search_engine = engine;
                                    }
                                }
                            });
                            ui.add_space(6.0);
                            ui.horizontal(|ui| {
                                let search_resp = ui.add(
                                    egui::TextEdit::singleline(&mut self.yt_search_query)
                                        .hint_text(format!("Search {}…", self.yt_search_engine.name()))
                                        .desired_width(ui.available_width() - 110.0),
                                );
                                let search_key = search_resp.lost_focus()
                                    && ui.input(|i| i.key_pressed(egui::Key::Enter));
                                if ui.button("  Search").clicked() || search_key {
                                    let query = self.yt_search_query.trim().to_string();
                                    if !query.is_empty() {
                                        let engine = self.yt_search_engine;
                                        self.yt_search_status =
                                            format!("Searching {} for \"{}\"…", engine.name(), query);
                                        let (tx, rx) = std::sync::mpsc::channel();
                                        std::thread::spawn(move || {
                                            let result = crate::ytdl::search(&query, engine, 10).map(|list| {
                                                list.into_iter()
                                                    .map(|(title, url)| YouTubeVideo { title, url })
                                                    .collect::<Vec<_>>()
                                            });
                                            let _ = tx.send(result);
                                        });
                                        self.yt_search_result_receiver = Some(rx);
                                    }
                                }
                            });
                            ui.add_space(6.0);

                            if let Some(receiver) = &self.yt_search_result_receiver {
                                if let Ok(result) = receiver.try_recv() {
                                    match result {
                                        Ok(list) => {
                                            self.yt_search_status =
                                                format!("{} results", list.len());
                                            self.yt_search_results = list;
                                        }
                                        Err(e) => {
                                            self.yt_search_results.clear();
                                            self.yt_search_status = format!("Search failed: {e}");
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
                            let results = self.yt_search_results.clone();
                            egui::ScrollArea::vertical()
                                .max_height(240.0)
                                .show(ui, |ui| {
                                    for (i, video) in results.iter().enumerate() {
                                        ui.horizontal(|ui| {
                                            ui.label(label_dim(format!("{:>2}.", i + 1)));
                                            if ui
                                                .link(egui::RichText::new(&video.title).size(13.0))
                                                .on_hover_text(&video.url)
                                                .clicked()
                                            {
                                                let _ = open::that(&video.url);
                                            }
                                            if ui
                                                .small_button("⬇")
                                                .on_hover_text("Download to your download folder")
                                                .clicked()
                                            {
                                                self.spawn_download(
                                                    video.url.clone(),
                                                    Some(video.title.clone()),
                                                );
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

                        ui.add_space(12.0);
                        self.video_cache_card(ui);
                        ui.add_space(12.0);
                        self.youtube_sign_in_card(ui);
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

        // Animated pages/widgets ask for faster repaints themselves; while a
        // reply is outstanding, poll for it quickly so results show at once.
        let waiting = self.spotify_search_receiver.is_some()
            || self.spotify_playlists_receiver.is_some()
            || self.spotify_playlist_tracks_receiver.is_some()
            || !self.download_jobs.is_empty();
        ctx.request_repaint_after(if waiting { Duration::from_millis(100) } else { IDLE_REPAINT });
    }

    fn on_exit(&mut self, _gl: Option<&eframe::glow::Context>) {
        // Never leave the user's SteamVR floor shifted after closing.
        crate::playspace::reset_and_wait(Duration::from_millis(800));
        if !self.bg().chat_last_sent.is_empty() {
            crate::osc::send_chatbox("", false);
        }
    }
}
impl AppMonitor {
    /// First frame: the UI is up, so the boot readout finishes.
    pub fn boot_finished() {
        static BOOT: std::sync::OnceLock<()> = std::sync::OnceLock::new();
        let _ = BOOT.get_or_init(|| crate::console::done());
    }

    /// Asks where downloads go (native folder picker). Returns whether a
    /// folder was chosen.
    fn pick_download_folder(&mut self) -> bool {
        let mut dialog = rfd::FileDialog::new().set_title("Where should Chocola save downloads?");
        let start = self.dl_settings.folder().filter(|p| p.is_dir()).or_else(|| {
            std::env::var_os("USERPROFILE").map(|h| std::path::PathBuf::from(h).join("Music")).filter(|p| p.is_dir())
        });
        if let Some(dir) = start {
            dialog = dialog.set_directory(dir);
        }
        let Some(dir) = dialog.pick_folder() else { return false };
        self.dl_settings.output_dir = dir.display().to_string();
        self.dl_settings.save();
        true
    }

    /// Where downloads go: the chosen folder with Change / Open, or a prompt
    /// to choose one. Plus the chatbox toggle.
    fn download_folder_card(&mut self, ui: &mut egui::Ui) {
        card_frame().show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.label(overline("SAVE TO"));
            ui.add_space(8.0);
            ui.horizontal(|ui| {
                let folder = self.dl_settings.folder();
                ui.label(egui::RichText::new("\u{F024B}").size(18.0).color(if folder.is_some() { t().accent } else { t().text_muted }));
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if let Some(dir) = &folder {
                        if ui.button("Change…").on_hover_cursor(egui::CursorIcon::PointingHand).clicked() {
                            self.pick_download_folder();
                        }
                        if ui
                            .add_enabled(dir.is_dir(), egui::Button::new("\u{F0770}  Open"))
                            .on_hover_text("Open in File Explorer")
                            .on_hover_cursor(egui::CursorIcon::PointingHand)
                            .clicked()
                        {
                            let _ = open::that(dir);
                        }
                        ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                            ui.add(
                                egui::Label::new(egui::RichText::new(dir.display().to_string()).size(13.5).color(t().text))
                                    .truncate(true),
                            )
                            .on_hover_text(dir.display().to_string());
                        });
                    } else {
                        if ui
                            .add(egui::Button::new(egui::RichText::new("Choose folder…").color(t().chrome)).fill(t().accent))
                            .on_hover_cursor(egui::CursorIcon::PointingHand)
                            .clicked()
                        {
                            self.pick_download_folder();
                        }
                        ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                            ui.label(label_dim("No folder chosen — you'll be asked on your first download."));
                        });
                    }
                });
            });
            ui.add_space(10.0);
            let mut announce = self.dl_settings.announce_chatbox;
            if switch(ui, &mut announce, "Show progress in VRChat chatbox")
                .on_hover_text("Posts the song and a progress bar to your chatbox while it downloads.")
                .changed()
            {
                self.dl_settings.announce_chatbox = announce;
                self.dl_settings.save();
            }
        });
    }

    /// Asks where cached VRChat videos go. Returns whether one was chosen.
    fn pick_video_cache_folder(&mut self) -> bool {
        let mut dialog = rfd::FileDialog::new().set_title("Where should Chocola cache VRChat videos?");
        let start = self.video_cache_settings.folder().filter(|p| p.is_dir()).or_else(|| {
            std::env::var_os("USERPROFILE").map(|h| std::path::PathBuf::from(h).join("Videos")).filter(|p| p.is_dir())
        });
        if let Some(dir) = start {
            dialog = dialog.set_directory(dir);
        }
        let Some(dir) = dialog.pick_folder() else { return false };
        self.video_cache_settings.cache_dir = dir.display().to_string();
        self.video_cache_settings.save();
        true
    }

    /// Where yt-dlp gets YouTube cookies, for the downloader, the video cache
    /// and VRChat's own lookups: gets past "confirm you're not a bot".
    fn youtube_sign_in_card(&mut self, ui: &mut egui::Ui) {
        use crate::ytdl::Cookies;
        let note_id = egui::Id::new("youtube_cookie_note");
        card_frame().show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.label(overline("YOUTUBE SIGN-IN"));
            ui.add_space(8.0);
            let current = self.dl_settings.cookies;
            let (color, text) = match current {
                Cookies::None => (t().text_muted, "Not signed in. Fine until YouTube asks to \"confirm you're not a bot\"."),
                Cookies::Firefox => (t().accent, "Using your Firefox sign-in. Stay signed in to YouTube there."),
                Cookies::File => (t().accent, "Using imported cookies.txt (stored encrypted)."),
            };
            ui.horizontal(|ui| {
                let (dot, _) = ui.allocate_exact_size(egui::vec2(8.0, 8.0), egui::Sense::hover());
                ui.painter().circle_filled(dot.center(), 4.0, color);
                ui.add(egui::Label::new(egui::RichText::new(text).size(13.0).color(t().text)).wrap(true));
            });
            ui.add_space(2.0);
            ui.label(label_dim(
                "Used for downloads, the video cache and VRChat's own video lookups. A spare Google account is safest. Chrome and Edge lock their cookies, so export cookies.txt from a private window (e.g. the \"Get cookies.txt LOCALLY\" extension), then close that window.",
            ));
            ui.add_space(10.0);
            let mut changed = None;
            ui.horizontal_wrapped(|ui| {
                if ui.button("\u{F0552}  Import cookies.txt…").on_hover_cursor(egui::CursorIcon::PointingHand).clicked() {
                    if let Some(file) = rfd::FileDialog::new().add_filter("cookies.txt", &["txt"]).pick_file() {
                        changed = Some(crate::ytdl::import_cookies(&file, &mut self.dl_settings).map(|()| "Imported.".to_string()));
                    }
                }
                if crate::ytdl::has_firefox() && current != Cookies::Firefox {
                    if ui.button("\u{F0239}  Use Firefox").on_hover_cursor(egui::CursorIcon::PointingHand).clicked() {
                        crate::ytdl::set_cookie_source(Cookies::Firefox, &mut self.dl_settings);
                        changed = Some(Ok(String::new()));
                    }
                }
                if current != Cookies::None && ui.button("Sign out").on_hover_cursor(egui::CursorIcon::PointingHand).clicked() {
                    crate::ytdl::set_cookie_source(Cookies::None, &mut self.dl_settings);
                    changed = Some(Ok(String::new()));
                }
            });
            if let Some(result) = changed {
                if result.is_ok() {
                    // Videos that hit the bot check get another go right away.
                    crate::video_cache::retry_failed();
                }
                let note = result.unwrap_or_else(|e| e);
                ui.data_mut(|d| d.insert_temp(note_id, note));
            }
            if let Some(note) = ui.data(|d| d.get_temp::<String>(note_id)).filter(|n| !n.is_empty()) {
                ui.label(label_dim(note));
            }
        });
    }

    /// One switch to start saving the videos VRChat worlds play; folder,
    /// tools and recent activity show once it's on.
    fn video_cache_card(&mut self, ui: &mut egui::Ui) {
        use crate::video_cache::Event;
        card_frame().show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.label(overline("VRCHAT VIDEO CACHE"));
            ui.add_space(8.0);
            let mut enabled = self.video_cache_settings.enabled;
            if switch(ui, &mut enabled, "Cache videos that play in VRChat").changed() {
                self.video_cache_settings.enabled = enabled;
                self.video_cache_settings.save();
                self.video_cache_usage = None;
            }
            ui.add_space(2.0);
            ui.label(label_dim(
                "Videos you've watched before load straight from your PC, and new ones save in the background the first time they play.",
            ));
            if !enabled {
                return;
            }
            let folder = self.video_cache_settings.folder();
            let yt_dlp = crate::ytdl::yt_dlp_path();
            ui.add_space(12.0);

            // Status line: working, or exactly what's missing.
            ui.horizontal(|ui| {
                use crate::video_cache::State;
                let state = crate::video_cache::state();
                let (color, text) = match (&folder, &state) {
                    (None, _) => (t().text_muted, "Pick a folder to save videos in.".to_string()),
                    (_, State::Error(e)) => (t().text_muted, e.clone()),
                    (_, State::WaitingForVrchat) => (t().text_muted, "Start VRChat once so it sets up its video tools; Chocola hooks in by itself.".to_string()),
                    (_, State::Off) => (t().text_muted, "Starting…".to_string()),
                    (_, State::Active) if yt_dlp.is_none() => (t().text_muted, "Needs yt-dlp to save new videos.".to_string()),
                    (_, State::Active) => (t().accent, "Active. VRChat checks here before streaming a video.".to_string()),
                };
                let (dot, _) = ui.allocate_exact_size(egui::vec2(8.0, 8.0), egui::Sense::hover());
                ui.painter().circle_filled(dot.center(), 4.0, color);
                ui.add(egui::Label::new(egui::RichText::new(text).size(13.0).color(t().text)).wrap(true));
            });
            if yt_dlp.is_some() && !crate::ytdl::has_ffmpeg() {
                ui.label(label_dim("Without ffmpeg, YouTube videos save at up to 360p. Install ffmpeg for full quality."));
            }

            ui.add_space(10.0);
            ui.horizontal(|ui| {
                ui.label(egui::RichText::new("\u{F024B}").size(16.0).color(t().accent));
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    let label = if folder.is_some() { "Change…" } else { "Choose folder…" };
                    if ui.button(label).on_hover_cursor(egui::CursorIcon::PointingHand).clicked() {
                        self.pick_video_cache_folder();
                        self.video_cache_usage = None;
                    }
                    if let Some(dir) = &folder {
                        if ui.button("\u{F0770}  Open").on_hover_cursor(egui::CursorIcon::PointingHand).clicked() {
                            let _ = std::fs::create_dir_all(dir);
                            let _ = open::that(dir);
                        }
                        ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                            ui.add(egui::Label::new(egui::RichText::new(dir.display().to_string()).size(13.0).color(t().text)).truncate(true))
                                .on_hover_text(dir.display().to_string());
                        });
                    }
                });
            });

            // Folder usage, re-read every few seconds (not every frame).
            if let Some(dir) = &folder {
                let now = ui.input(|i| i.time);
                if self.video_cache_usage.map_or(true, |(at, ..)| now - at > 5.0) {
                    let (n, bytes) = crate::video_cache::usage(dir);
                    self.video_cache_usage = Some((now, n, bytes));
                }
                if let Some((_, n, bytes)) = self.video_cache_usage {
                    let size = if bytes >= 1 << 30 { format!("{:.1} GB", bytes as f64 / (1u64 << 30) as f64) } else { format!("{:.0} MB", bytes as f64 / (1u64 << 20) as f64) };
                    let videos = if n == 1 { "1 video".to_string() } else { format!("{n} videos") };
                    ui.label(label_dim(format!("{videos} · {size}")));
                }
            }

            if !self.video_cache_log.is_empty() {
                ui.add_space(10.0);
                ui.label(overline("RECENT"));
                ui.add_space(4.0);
                egui::ScrollArea::vertical().id_source("video_cache_log").max_height(132.0).show(ui, |ui| {
                    for ev in &self.video_cache_log {
                        let (icon, color, url, note, file) = match ev {
                            Event::Queued { url } => ("\u{F01DA}", t().text_dim, url, "saving…".to_string(), None),
                            Event::Cached { url, path } => ("\u{F05E0}", t().accent, url, "saved · click to play".to_string(), Some(path)),
                            Event::Served { url, path } => ("\u{F040A}", t().accent_light, url, "played from your PC".to_string(), Some(path)),
                            Event::Failed { url, reason } => ("\u{F0159}", t().text_muted, url, reason.clone(), None),
                        };
                        ui.horizontal(|ui| {
                            ui.label(egui::RichText::new(icon).size(13.0).color(color));
                            let short = url.trim_start_matches("https://").trim_start_matches("http://").trim_start_matches("www.");
                            let resp = ui
                                .add(egui::Label::new(egui::RichText::new(short).size(12.5).color(t().text)).truncate(true).sense(egui::Sense::click()))
                                .on_hover_text(format!("{url}\n{note}"));
                            if let Some(file) = file {
                                if resp.on_hover_cursor(egui::CursorIcon::PointingHand).clicked() {
                                    let _ = open::that(file);
                                }
                            }
                        });
                    }
                });
            }
        });
    }

    /// Kicks off one download. The UI shows it as a live card; progress and
    /// the optional VRChat chatbox notes come from the worker thread. Asks
    /// for a folder first if none is set; returns false if that was cancelled.
    fn spawn_download(&mut self, url: String, title: Option<String>) -> bool {
        if self.dl_settings.folder().is_none() && !self.pick_download_folder() {
            return false;
        }
        let (tx, rx) = std::sync::mpsc::channel::<crate::ytdl::Event>();
        let settings = self.dl_settings.clone();
        let job_title = title.clone().unwrap_or_default();
        let job_platform = crate::ytdl::platform(&url).to_string();
        std::thread::spawn(move || {
            crate::ytdl::run_job(&url, title, &settings, &|ev| {
                let _ = tx.send(ev);
            });
        });
        self.download_jobs.push(DownloadJob {
            title: job_title,
            platform: job_platform,
            state: JobState::Resolving,
            percent: 0.0,
            speed: String::new(),
            eta: String::new(),
            finished_at: None,
            receiver: Some(rx),
        });
        true
    }

    fn now_playing(&self) -> Option<crate::player::NowPlaying> {
        self.np_cache.clone()
    }

    /// Hands the SteamVR overlay its data (it redraws only on change).
    fn push_overview(&mut self) {
        let now = Local::now();
        let world = match self.vrchat_world.as_str() {
            "" | "Not in world" => String::new(),
            w if self.vrchat_instance_type.is_empty() => w.to_string(),
            w => format!("{w} · {}", self.vrchat_instance_type),
        };
        let np = self.np_cache.as_ref();
        let track = np.map(|n| n.track.clone());
        crate::vr_overlay::set_overview(crate::vr_overlay::Overview {
            theme: self.theme_id,
            clock: now.format("%H:%M").to_string(),
            date: now.format("%A %-d %B").to_string(),
            weather_temp: self.weather_temp.map(|t| format!("{t:.0}°")).unwrap_or_default(),
            weather_place: self.weather_location.clone(),
            weather_desc: self.weather_status.clone(),
            chatbox_text: track.as_ref().map(|tr| crate::chatbox::render(&self.chatbox.template, tr)).unwrap_or_default(),
            track,
            source: np.map(|n| n.source).unwrap_or_default(),
            art: self.now_art.as_ref().map(|a| (a.key.clone(), a.rgba.clone())),
            world,
            user: if self.vrchat_vrc_logged_in { self.vrchat_vrc_display_name.clone() } else { String::new() },
            friends_online: self.vrchat_vrc_friends.len(),
            apps: self.app_list.clone(),
        });
    }

    fn current_track(&self) -> Option<crate::chatbox::Track> {
        self.now_playing().map(|n| n.track)
    }

    fn bg(&self) -> std::sync::MutexGuard<'_, Bg> {
        self.bg.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn send_chatbox(&mut self, msg: String, notify: bool) {
        self.bg().send_chat(msg, notify);
    }

    fn tick_live_chatbox(&mut self) {
        let track = self.current_track();
        let settings = self.chatbox.clone();
        let mut b = self.bg();
        b.ui_seen = Instant::now();
        b.chatbox = settings;
        b.tick_chat(track);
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

    /// What Discord should show right now (see `rich_presence`).
    fn presence(&self) -> crate::rich_presence::Presence {
        use crate::rich_presence::{Presence, World};
        let in_world = !self.vrchat_world_id.is_empty();
        let in_game = in_world
            || self.vrchat_status == "active" && self.vrchat_user_state != "offline"
            || matches!(self.vrchat_current_location.as_str(), "private" | "traveling");
        let music = self.now_playing().map(music_of);
        Presence {
            in_game,
            world: (in_world || self.vrchat_current_location == "private").then(|| World {
                id: self.vrchat_world_id.clone(),
                name: if in_world { self.vrchat_world.clone() } else { String::new() },
                image: self.vrchat_world_image.clone(),
                instance_type: if in_world { self.vrchat_instance_type.clone() } else { "Invite".into() },
                group: self.vrchat_world_group_name.clone(),
                users: self.vrchat_instance_users,
            }),
            since: self.vrchat_world_entered_at,
            music,
            show_private: self.rpc_show_private,
        }
    }

    /// Push presence to Discord when what it shows changes (at most every
    /// 5 s — Discord rate-limits) and every 15 s to keep timestamps exact.
    fn tick_rich_presence(&mut self) {
        let p = self.presence();
        let app_id = self.discord_app_id_input.clone();
        let mut b = self.bg();
        b.presence_base = Some(crate::rich_presence::Presence { music: None, ..p.clone() });
        b.rpc_app_id = app_id;
        b.tick_rpc(p);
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
                } else if self.bg().chat_last_sent.is_empty() {
                    "Ready.".to_string()
                } else {
                    format!("Last sent {} s ago.", self.bg().chat_last_send.elapsed().as_secs())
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
        // CHOCOLA_PLAYSPACE_PREVIEW shows the controls without SteamVR (layout checks).
        if !playspace::connected() && std::env::var_os("CHOCOLA_PLAYSPACE_PREVIEW").is_none() {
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

        ui.label(overline("HEIGHT"));
        ui.add_space(4.0);
        let mm = playspace::applied_mm();
        ui.label(
            egui::RichText::new(playspace::format_offset(mm))
                .size(44.0)
                .strong()
                .color(if mm == 0 { t().text } else { t().accent }),
        );
        ui.label(label_dim(match mm {
            0 => "At your real floor",
            m if m > 0 => "Above your real floor",
            _ => "Below your real floor",
        }));
        ui.add_space(14.0);

        // Hold to move: starts slow, speeds up the longer you hold.
        ui.horizontal(|ui| {
            let holding = playspace::holding();
            // Which hold this page started, so it never cancels a hold from VR.
            let key = egui::Id::new("desk_playspace_hold");
            let mine: Option<i32> = ui.data(|d| d.get_temp(key)).flatten();
            for (dir, label) in [(1, "\u{F0143}  Hold to rise"), (-1, "\u{F0140}  Hold to sink")] {
                let active = holding == Some(dir);
                let btn = egui::Button::new(egui::RichText::new(label).size(15.0).color(if active { on_accent() } else { t().text }))
                    .min_size(egui::vec2(170.0, 44.0))
                    .fill(if active { t().accent } else { t().card });
                let r = ui.add(btn);
                if r.is_pointer_button_down_on() {
                    if !active {
                        playspace::start_hold(dir);
                        ui.data_mut(|d| d.insert_temp(key, Some(dir)));
                    }
                    ui.ctx().request_repaint();
                } else if mine == Some(dir) {
                    playspace::stop_hold();
                    ui.data_mut(|d| d.insert_temp(key, None::<i32>));
                }
            }
        });
        ui.add_space(10.0);
        ui.horizontal_wrapped(|ui| {
            ui.label(label_dim("Step"));
            for (label, delta) in [("−10 cm", -100), ("−1 cm", -10), ("+1 cm", 10), ("+10 cm", 100)] {
                if ui.add(egui::Button::new(label).min_size(egui::vec2(64.0, 30.0))).clicked() {
                    playspace::nudge_mm(delta);
                }
            }
        });
        ui.add_space(6.0);
        ui.horizontal_wrapped(|ui| {
            ui.label(label_dim("Jump to"));
            for (label, target) in [("Floor", 0), ("+50 cm", 500), ("+1 m", 1000), ("+3 m", 3000), ("+10 m", 10_000)] {
                if chip(ui, label, playspace::target_mm() == target).clicked() {
                    playspace::set_target_mm(target);
                }
            }
        });
        ui.add_space(14.0);

        // Fine drag over the everyday range; holds and presets go further.
        const SLIDER_MAX_MM: i32 = 10_000;
        let mut m = playspace::target_mm().min(SLIDER_MAX_MM) as f32 / 1000.0;
        ui.spacing_mut().slider_width = (ui.available_width() - 90.0).max(120.0);
        let slider = egui::Slider::new(&mut m, playspace::MIN_MM as f32 / 1000.0..=SLIDER_MAX_MM as f32 / 1000.0)
            .suffix(" m")
            .fixed_decimals(2)
            .trailing_fill(true);
        if ui.add(slider).changed() {
            playspace::set_target_mm((m * 1000.0).round() as i32);
        }
        ui.add_space(8.0);
        ui.label(egui::RichText::new(playspace::status()).size(12.0).color(t().text_dim));
        ui.label(
            egui::RichText::new(
                "Also in VR: the Height page on the Chocola panel, or SteamVR dashboard → Chocola. Your floor goes back to normal when the overlay is turned off or Chocola closes.",
            )
            .size(12.0)
            .color(t().text_muted),
        );
    });
}

// ── Page header + small shared pieces ─────────────────────────────────────────
/// State of the pop-out mini player, shared with its own viewport.
#[derive(Default)]
struct MiniShared {
    open: bool,
    pos: Option<egui::Pos2>,
    pos_dirty: bool,
    seek_drag: Option<f32>,
    /// Cover texture for the current track key.
    art: Option<(String, egui::TextureHandle)>,
    /// Key being loaded, and the decoded result once ready.
    art_loading: String,
    art_ready: Option<(String, Option<image::RgbaImage>)>,
}

/// Reused across cover downloads (each blocking client owns a thread).
fn mini_cover_client() -> &'static reqwest::blocking::Client {
    static CLIENT: std::sync::OnceLock<reqwest::blocking::Client> = std::sync::OnceLock::new();
    CLIENT.get_or_init(|| reqwest::blocking::Client::builder().timeout(Duration::from_secs(10)).build().unwrap_or_default())
}

fn mini_player_ui(ctx: &egui::Context, shared: &std::sync::Arc<std::sync::Mutex<MiniShared>>) {
    let np = crate::player::current();
    let mut m = shared.lock().unwrap_or_else(|e| e.into_inner());

    // Cover: loaded on a worker thread, keyed like the main window's.
    let key = np.as_ref().and_then(|n| n.art.as_ref().map(|(k, _)| k.clone())).unwrap_or_default();
    if let Some((k, img)) = m.art_ready.take() {
        m.art = img.filter(|_| k == key).map(|img| {
            let ci = egui::ColorImage::from_rgba_unmultiplied([img.width() as usize, img.height() as usize], img.as_raw());
            (k, ctx.load_texture("mini_cover", ci, egui::TextureOptions::LINEAR))
        });
    }
    if m.art.as_ref().map_or(true, |(k, _)| *k != key) && m.art_loading != key {
        m.art_loading = key.clone();
        m.art = None;
        if let Some((k, src)) = np.as_ref().and_then(|n| n.art.clone()) {
            let shared = shared.clone();
            let ctx = ctx.clone();
            std::thread::spawn(move || {
                let bytes = match src {
                    crate::player::CoverSrc::Bytes(b) => Some(b.to_vec()),
                    crate::player::CoverSrc::Url(u) => mini_cover_client().get(&u).send().and_then(|r| r.bytes()).ok().map(|b| b.to_vec()),
                };
                let img = bytes
                    .and_then(|b| image::load_from_memory(&b).ok())
                    .map(|i| i.resize(160, 160, image::imageops::FilterType::Triangle).to_rgba8());
                shared.lock().unwrap_or_else(|e| e.into_inner()).art_ready = Some((k, img));
                ctx.request_repaint_of(egui::ViewportId::from_hash_of("chocola_mini_player"));
            });
        }
    }

    let mut action = CompactAction::None;
    if ctx.input(|i| i.viewport().close_requested()) {
        action = CompactAction::Close;
    }
    let tex = m.art.as_ref().map(|(_, t)| t.clone());
    let mut seek = None;
    egui::CentralPanel::default()
        .frame(
            egui::Frame::none()
                .fill(t().card)
                .stroke(egui::Stroke::new(1.0, t().border))
                .inner_margin(egui::Margin::same(14.0)),
        )
        .show(ctx, |ui| {
            // Drag the window by any empty spot.
            let bg = ui.interact(ui.max_rect().expand(14.0), egui::Id::new("mini_drag"), egui::Sense::click_and_drag());
            if bg.drag_started() {
                ctx.send_viewport_cmd(egui::ViewportCommand::StartDrag);
            }
            let (a, s) = compact_ui(ui, &np, tex.as_ref(), &mut m.seek_drag, true);
            if a != CompactAction::None {
                action = a;
            }
            seek = s;
        });
    if let (Some(n), Some(secs)) = (&np, seek) {
        crate::player::seek(n, secs);
    }
    if let Some(r) = ctx.input(|i| i.viewport().outer_rect) {
        if m.pos != Some(r.min) {
            m.pos = Some(r.min);
            m.pos_dirty = true;
        }
    }
    if m.pos_dirty && !ctx.input(|i| i.pointer.any_down()) {
        m.pos_dirty = false;
        save_mini_player(m.open, m.pos);
    }
    match action {
        CompactAction::Close => {
            m.open = false;
            save_mini_player(false, m.pos);
            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
            ctx.request_repaint_of(egui::ViewportId::ROOT);
        }
        CompactAction::OpenApp => {
            crate::win_util::focus_main_window();
            ctx.request_repaint_of(egui::ViewportId::ROOT);
        }
        _ => {}
    }
    // Progress moves, and track changes show up, without any input.
    let fast = np.as_ref().map_or(false, |n| n.track.playing) || m.seek_drag.is_some();
    ctx.request_repaint_after(Duration::from_millis(if fast { 200 } else { 1000 }));
}

/// Slim one-row player: cover, title/artist with a thin seek bar, and
/// transport. Used on short windows and in the mini player (`mini` adds
/// "back to Chocola" and close buttons). Returns the clicked action and a
/// seek target in seconds.
fn compact_ui(
    ui: &mut egui::Ui,
    np: &Option<crate::player::NowPlaying>,
    tex: Option<&egui::TextureHandle>,
    seek_drag: &mut Option<f32>,
    mini: bool,
) -> (CompactAction, Option<f64>) {
    let mut action = CompactAction::None;
    let mut seek = None;
    let art = 64.0;
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 14.0;
        let (rect, _) = ui.allocate_exact_size(egui::Vec2::splat(art), egui::Sense::hover());
        paint_cover(ui.painter(), rect, tex, 10.0);

        let side_w = 28.0 + 14.0;
        let transport_w = 2.0 * 34.0 + 48.0 + 2.0 * 8.0;
        let mid_w = (ui.available_width() - transport_w - side_w - 14.0).max(80.0);
        ui.allocate_ui_with_layout(egui::vec2(mid_w, art), egui::Layout::top_down(egui::Align::Min), |ui| {
            ui.set_width(mid_w);
            ui.spacing_mut().item_spacing.y = 2.0;
            let Some(n) = np else {
                ui.add_space(12.0);
                ui.label(egui::RichText::new("Nothing playing").size(15.0).strong().color(t().text));
                ui.label(label_dim("Play something in any music app."));
                return;
            };
            let tr = &n.track;
            ui.add(egui::Label::new(egui::RichText::new(&tr.title).size(15.0).strong().color(t().text)).truncate(true));
            let dur = tr.duration_s;
            let shown = seek_drag.map(|f| f as f64 * dur).unwrap_or(tr.position_s);
            let time = if dur > 0.0 {
                format!("{} / {}", fmt_secs_short(shown), fmt_secs_short(dur))
            } else {
                fmt_secs_short(shown)
            };
            ui.horizontal(|ui| {
                let tw = text_w(ui, &time, 11.5) + 4.0;
                ui.add_sized(
                    [ui.available_width() - tw - 8.0, 16.0],
                    egui::Label::new(egui::RichText::new(if mini { tr.artist.clone() } else { format!("{}  ·  {}", tr.artist, n.app) }).size(12.0).color(t().text_dim)).truncate(true),
                );
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    ui.label(egui::RichText::new(time).size(11.5).monospace().color(t().text_muted));
                });
            });
            ui.add_space(4.0);
            if dur > 0.0 {
                let frac = (tr.position_s / dur) as f32;
                if let Some(f) = seek_bar(ui, frac, seek_drag, true) {
                    seek = Some(f as f64 * dur);
                }
            }
        });

        ui.allocate_ui_with_layout(egui::vec2(transport_w, art), egui::Layout::left_to_right(egui::Align::Center), |ui| {
            ui.spacing_mut().item_spacing.x = 8.0;
            let Some(n) = np else { return };
            let tr = &n.track;
            let mut cmd = None;
            if round_button(ui, ICON_PREV, 17.0, false).on_hover_text("Previous").clicked() {
                cmd = Some(crate::player::Cmd::Prev);
            }
            if round_button(ui, if tr.playing { ICON_PAUSE } else { ICON_PLAY }, 24.0, true).clicked() {
                cmd = Some(crate::player::Cmd::TogglePlay);
            }
            if round_button(ui, ICON_NEXT, 17.0, false).on_hover_text("Next").clicked() {
                cmd = Some(crate::player::Cmd::Next);
            }
            if let Some(cmd) = cmd {
                crate::player::send(n.source, cmd, tr.playing);
            }
        });

        if mini {
            ui.allocate_ui_with_layout(egui::vec2(28.0, art), egui::Layout::top_down(egui::Align::Center), |ui| {
                ui.spacing_mut().item_spacing.y = 8.0;
                if mini_icon(ui, "\u{F0156}").on_hover_text("Close mini player").clicked() {
                    action = CompactAction::Close;
                }
                if mini_icon(ui, "\u{F0293}").on_hover_text("Back to Chocola").clicked() {
                    action = CompactAction::OpenApp;
                }
            });
        } else if mini_icon(ui, "\u{F03CC}").on_hover_text("Pop out a mini player").clicked() {
            action = CompactAction::PopOut;
        }
    });
    (action, seek)
}

#[derive(Clone, Copy, PartialEq)]
enum CompactAction {
    None,
    PopOut,
    Close,
    OpenApp,
}

fn mini_icon(ui: &mut egui::Ui, icon: &str) -> egui::Response {
    let (rect, resp) = ui.allocate_exact_size(egui::vec2(26.0, 26.0), egui::Sense::click());
    let resp = resp.on_hover_cursor(egui::CursorIcon::PointingHand);
    if resp.hovered() {
        ui.painter().circle_filled(rect.center(), 13.0, mix(t().card, t().text, 0.10));
    }
    let c = if resp.hovered() { t().text } else { t().text_muted };
    ui.painter().text(rect.center(), egui::Align2::CENTER_CENTER, icon, egui::FontId::proportional(14.0), c);
    resp
}

fn text_w(ui: &egui::Ui, s: &str, size: f32) -> f32 {
    ui.fonts(|f| f.layout_no_wrap(s.to_string(), egui::FontId::monospace(size), egui::Color32::WHITE).size().x)
}

const MINI_FILE: &str = "mini_player.txt";

/// "open x y" — whether the mini player was open, and where.
fn load_mini_player() -> (bool, Option<egui::Pos2>) {
    let Ok(s) = std::fs::read_to_string(crate::secrets::app_dir().join(MINI_FILE)) else { return (false, None) };
    let mut it = s.split_whitespace();
    let open = it.next() == Some("1");
    let pos = match (it.next().and_then(|v| v.parse().ok()), it.next().and_then(|v| v.parse().ok())) {
        (Some(x), Some(y)) => Some(egui::pos2(x, y)),
        _ => None,
    };
    (open, pos)
}

fn save_mini_player(open: bool, pos: Option<egui::Pos2>) {
    let dir = crate::secrets::app_dir();
    let _ = std::fs::create_dir_all(&dir);
    let p = pos.map_or(String::new(), |p| format!(" {:.0} {:.0}", p.x, p.y));
    let _ = std::fs::write(dir.join(MINI_FILE), format!("{}{}", if open { 1 } else { 0 }, p));
}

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
                    let key_edit = ui.add(
                        egui::TextEdit::singleline(&mut self.weather_api_key_input)
                            .password(true)
                            .hint_text("API key…")
                            .desired_width(ui.available_width()),
                    );
                    if key_edit.changed() {
                        crate::secrets::set(crate::secrets::WEATHER_API_KEY, &self.weather_api_key_input);
                    }
                    // Fetch with the new key once editing is done, not per keystroke.
                    if key_edit.lost_focus() && !self.weather_api_key_input.trim().is_empty() {
                        let _ = self.weather_refresh.send(());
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
                    ui.add_space(10.0);
                    if switch(ui, &mut self.rpc_show_private, "Show the world in invite-only instances").changed() {
                        crate::rich_presence::save_show_private(self.rpc_show_private);
                    }
                    ui.label(
                        egui::RichText::new("Off: Discord shows \"In a private world\" there. Your music and other worlds always show.")
                            .size(11.0)
                            .color(t().text_muted),
                    );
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
            ui.add_space(12.0);
            home_assistant::card(ui);
            ui.add_space(12.0);
            updates::card(ui);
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
                        if id != self.theme_id {
                            // Start from what is on screen, so re-clicking mid-fade stays smooth.
                            self.theme_fade = Some((t(), ui.input(|i| i.time)));
                        }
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
            let _ = tx.send(crate::rt::block_on(crate::rspotify::search_tracks(&q, 40)));
        });
    }

    fn music_page(&mut self, ui: &mut egui::Ui) {
        // Reactive backdrop: reserve its slot under everything, fill it once
        // the player has placed the cover (rings start there).
        // The central panel's area (what's left after the side/top panels);
        // the ui's own clip rect spans the whole window.
        let scene_area = ui.ctx().available_rect();
        let scene_painter = ui.painter().with_clip_rect(scene_area);
        let scene_slot = scene_painter.add(egui::Shape::Noop);
        self.scene.art = None; // set again by the player this frame
        self.music_page_content(ui);
        let np = self.now_playing();
        let playing = np.as_ref().map_or(false, |n| n.track.playing);
        let bins = if playing { crate::loopback::visualizer_spectrum() } else { [0.0; 32] };
        let now = ui.input(|i| i.time);
        let art = self.now_art.as_ref().filter(|_| np.is_some()).map(|a| (a.key.as_str(), &*a.rgba));
        if self.scene.update(now, &bins, art) {
            ui.ctx().request_repaint();
        }
        scene_painter.set(scene_slot, egui::Shape::Vec(self.scene.shapes(now, scene_area)));
    }

    fn music_page_content(&mut self, ui: &mut egui::Ui) {
        page_header(ui, MenuSection::Music, "What's playing in Spotify or any app, and your Spotify library.");
        let np = self.now_playing();
        if np.as_ref().map_or(false, |n| n.track.playing) || self.seek_drag.is_some() {
            ui.ctx().request_repaint(); // visualizer + progress
        }
        let w = ui.available_width();
        if w >= 640.0 {
            // Player across the top (never scrolls); library below, with the
            // chatbox in a side column when there's room. Short windows get
            // the slim player so the library keeps most of the height.
            if ui.available_height() < 560.0 {
                self.player_slim_card(ui, &np);
            } else {
                let art = (ui.available_height() * 0.24).clamp(120.0, 176.0);
                self.player_hero(ui, &np, art);
            }
            ui.add_space(16.0);
            if w >= 940.0 {
                let h = ui.available_height();
                let side = 300.0;
                ui.horizontal_top(|ui| {
                    ui.spacing_mut().item_spacing.x = 18.0;
                    let lib_w = ui.available_width() - side - 18.0;
                    ui.allocate_ui_with_layout(egui::vec2(lib_w, h), egui::Layout::top_down(egui::Align::Min), |ui| {
                        ui.set_width(lib_w);
                        self.library(ui, &np, None)
                    });
                    ui.allocate_ui_with_layout(egui::vec2(side, h), egui::Layout::top_down(egui::Align::Min), |ui| {
                        ui.set_width(side);
                        egui::ScrollArea::vertical().id_source("music_side").auto_shrink([false, false]).show(ui, |ui| {
                            self.chatbox_card(ui, &np);
                        });
                    });
                });
            } else {
                self.chatbox_strip(ui, &np);
                ui.add_space(14.0);
                self.library(ui, &np, None);
            }
        } else {
            egui::ScrollArea::vertical().id_source("music_narrow").auto_shrink([false, false]).show(ui, |ui| {
                self.player_card(ui, &np, 240.0);
                ui.add_space(12.0);
                self.chatbox_strip(ui, &np);
                ui.add_space(20.0);
                self.library(ui, &np, Some(440.0));
            });
        }
    }

    /// Big now-playing card: cover, track, seek, transport, visualizer, over
    /// a soft backdrop made from the cover's colours.
    fn player_card(&mut self, ui: &mut egui::Ui, np: &Option<crate::player::NowPlaying>, art_max: f32) {
        let bg = ui.painter().add(egui::Shape::Noop);
        let glow = ui.painter().add(egui::Shape::Noop);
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
                let rect = self.cover_halo(rect);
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

            self.player_seek(ui, n);
            self.player_transport(ui, n, true);
        });

        self.paint_player_backdrop(ui, bg, inner.response.rect, np.is_some());
        self.paint_card_glow(ui, glow, inner.response.rect);
    }

    fn player_seek(&mut self, ui: &mut egui::Ui, n: &crate::player::NowPlaying) {
        let tr = &n.track;
        let dur = tr.duration_s;
        let frac = if dur > 0.0 { (tr.position_s / dur) as f32 } else { 0.0 };
        // Streams/videos without a length get no bar, just elapsed time.
        let seek = if dur > 0.0 { seek_bar(ui, frac, &mut self.seek_drag, true) } else { None };
        if let Some(f) = seek {
            self.seek_to(n, f as f64 * dur);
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
    }

    fn seek_to(&mut self, n: &crate::player::NowPlaying, secs: f64) {
        {
            crate::player::seek(n, secs);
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
                    // (the local clock is moved by player::send)
                    self.media_polled_at = Instant::now();
                }
            }
        }
    }

    fn player_transport(&mut self, ui: &mut egui::Ui, n: &crate::player::NowPlaying, center: bool) {
        let tr = &n.track;
        // Transport (centred, or left-aligned in the wide player).
        let row_w = 44.0 * 2.0 + 60.0 + 2.0 * 20.0;
        ui.horizontal(|ui| {
            if center {
                ui.add_space(((ui.available_width() - row_w) / 2.0).max(0.0));
            }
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
    }

    /// Card colour, the cover stretched from a 5×5 copy (reads as a soft blur
    /// of its colours), then the card colour again so text keeps contrast.
    fn paint_player_backdrop(&self, ui: &egui::Ui, bg: egui::layers::ShapeIdx, rect: egui::Rect, has_np: bool) {
        let rounding = egui::Rounding::same(18.0);
        // A glassy card so the page's motion shows through (the veil below
        // still keeps text contrast).
        let glass = 0.6;
        let mut shapes = vec![
            egui::Shape::mesh(card_frame().shadow.tessellate(rect, rounding)),
            egui::Shape::rect_filled(rect, rounding, t().card.gamma_multiply(glass)),
        ];
        if let Some(art) = self.now_art.as_ref().filter(|_| has_np) {
            let light = t().is_light();
            let tint = if light { egui::Color32::WHITE } else { egui::Color32::from_gray(120) };
            let mut s = egui::epaint::RectShape::filled(rect, rounding, tint.gamma_multiply(glass));
            s.fill_texture_id = art.backdrop.id();
            s.uv = egui::Rect::from_min_max(egui::pos2(0.1, 0.1), egui::pos2(0.9, 0.9));
            shapes.push(s.into());
            let veil = t().card.gamma_multiply(if light { 0.72 } else { 0.45 });
            shapes.push(egui::Shape::rect_filled(rect, rounding, veil));
        }
        let edge = if has_np { self.scene.edge(t().border) } else { t().border };
        shapes.push(egui::Shape::rect_stroke(rect, rounding, egui::Stroke::new(1.0, edge)));
        ui.painter().set(bg, egui::Shape::Vec(shapes));
    }

    /// Remembers where the cover is (halo + beat rings start there) and
    /// returns it with a slight paint-only swell on the bass; layout keeps `rect`.
    fn cover_halo(&mut self, rect: egui::Rect) -> egui::Rect {
        self.scene.art = Some(rect);
        rect.expand(self.scene.pulse())
    }

    /// Fills a player card's glow slot (reserved right after its backdrop)
    /// with the halo and beat rings, clipped to the card.
    fn paint_card_glow(&self, ui: &egui::Ui, slot: egui::layers::ShapeIdx, card: egui::Rect) {
        let now = ui.input(|i| i.time);
        ui.painter().with_clip_rect(card.intersect(ui.clip_rect())).set(slot, egui::Shape::Vec(self.scene.card_layer(now)));
    }

    /// Wide player: cover on the left, track + seek + transport + visualizer
    /// on the right. Fixed height, so it never scrolls away.
    fn player_hero(&mut self, ui: &mut egui::Ui, np: &Option<crate::player::NowPlaying>, art: f32) {
        let bg = ui.painter().add(egui::Shape::Noop);
        let glow = ui.painter().add(egui::Shape::Noop);
        let inner = egui::Frame::none().inner_margin(egui::Margin::same(20.0)).show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal_top(|ui| {
                ui.spacing_mut().item_spacing.x = 22.0;
                let tex = self.now_art.as_ref().filter(|_| np.is_some()).map(|a| a.tex.clone());
                // Video thumbnails keep a 16:9 frame; album covers stay square.
                let aspect = tex.as_ref().map_or(1.0, |t| t.aspect_ratio());
                let size = if aspect > 1.15 { egui::vec2(art * 16.0 / 9.0, art) } else { egui::Vec2::splat(art) };
                let (rect, _) = ui.allocate_exact_size(size, egui::Sense::hover());
                let rect = self.cover_halo(rect);
                ui.painter().add(egui::Shape::mesh(
                    egui::epaint::Shadow {
                        offset: egui::vec2(0.0, 8.0),
                        blur: 24.0,
                        spread: 0.0,
                        color: egui::Color32::from_black_alpha(if t().is_light() { 50 } else { 120 }),
                    }
                    .tessellate(rect, 14.0),
                ));
                paint_cover(ui.painter(), rect, tex.as_ref(), 14.0);

                ui.vertical(|ui| {
                    ui.set_min_height(art);
                    let Some(n) = np else {
                        ui.add_space(art / 2.0 - 30.0);
                        ui.label(egui::RichText::new("Nothing playing").size(22.0).strong().color(t().text));
                        ui.add_space(4.0);
                        ui.label(label_dim("Play something in Spotify, YouTube, SoundCloud, or any music app."));
                        return;
                    };
                    let tr = &n.track;
                    ui.horizontal(|ui| {
                        let status = if tr.playing { "NOW PLAYING" } else { "PAUSED" };
                        ui.label(
                            egui::RichText::new(format!("{status}  ·  {}", n.app.to_uppercase()))
                                .size(11.5)
                                .strong()
                                .color(if tr.playing { t().accent } else { t().text_muted }),
                        );
                        // One right-to-left run for both: two separate runs
                        // each start at the right edge and draw over each other.
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            ui.spacing_mut().item_spacing.x = 10.0;
                            let label = if self.mini_is_open() { "\u{F05AD}  Close mini player" } else { "\u{F03CC}  Mini player" };
                            if ui.small_button(label).on_hover_text("A small always-on-top player you can drag anywhere").clicked() {
                                let open = !self.mini_is_open();
                                self.set_mini(open);
                            }
                            if let Some((service, url)) = n.link.as_ref().filter(|(s, _)| s != &n.app) {
                                if ui
                                    .add(
                                        egui::Label::new(egui::RichText::new(format!("Open on {service}")).size(11.5).color(t().text_muted))
                                            .truncate(true)
                                            .sense(egui::Sense::click()),
                                    )
                                    .on_hover_text(url.as_str())
                                    .on_hover_cursor(egui::CursorIcon::PointingHand)
                                    .clicked()
                                {
                                    ui.ctx().open_url(egui::OpenUrl::new_tab(url));
                                }
                            }
                        });
                    });
                    ui.add_space(2.0);
                    ui.add(egui::Label::new(egui::RichText::new(&tr.title).size(24.0).strong().color(t().text)).truncate(true));
                    let sub = if n.album.is_empty() || n.album == tr.title {
                        tr.artist.clone()
                    } else {
                        format!("{}  ·  {}", tr.artist, n.album)
                    };
                    ui.add(egui::Label::new(egui::RichText::new(sub).size(14.0).color(t().text_dim)).truncate(true));
                    ui.add_space((art - 168.0).max(0.0) * 0.5 + 10.0);
                    self.player_seek(ui, n);
                    ui.horizontal(|ui| {
                        self.player_transport(ui, n, false);
                    });
                });
            });
        });
        self.paint_player_backdrop(ui, bg, inner.response.rect, np.is_some());
        self.paint_card_glow(ui, glow, inner.response.rect);
    }

    /// The slim player in a card with the cover-tinted backdrop.
    fn player_slim_card(&mut self, ui: &mut egui::Ui, np: &Option<crate::player::NowPlaying>) {
        let bg = ui.painter().add(egui::Shape::Noop);
        let glow = ui.painter().add(egui::Shape::Noop);
        let inner = egui::Frame::none().inner_margin(egui::Margin::symmetric(16.0, 14.0)).show(ui, |ui| {
            ui.set_width(ui.available_width());
            self.player_compact(ui, np, false)
        });
        self.paint_player_backdrop(ui, bg, inner.response.rect, np.is_some());
        if np.is_some() {
            // compact_ui puts its 64 px cover at the frame's inner top-left.
            let art = egui::Rect::from_min_size(inner.response.rect.min + egui::vec2(16.0, 14.0), egui::Vec2::splat(64.0));
            self.scene.art = Some(art);
            self.paint_card_glow(ui, glow, inner.response.rect);
        }
        if inner.inner == CompactAction::PopOut {
            let open = !self.mini_is_open();
            self.set_mini(open);
        }
    }

    /// One-line chatbox control for layouts without a side column.
    fn chatbox_strip(&mut self, ui: &mut egui::Ui, np: &Option<crate::player::NowPlaying>) {
        card_frame().inner_margin(egui::Margin::symmetric(16.0, 10.0)).show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal(|ui| {
                if switch(ui, &mut self.chatbox.live, "Chatbox").changed() {
                    self.chatbox.save();
                }
                let preview = np.as_ref().map(|n| crate::chatbox::render(&self.chatbox.template, &n.track));
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if ui.button("\u{F03EB}").on_hover_text("Edit template").clicked() {
                        self.selected_section = MenuSection::Chatbox;
                    }
                    if ui.add_enabled(preview.is_some(), egui::Button::new("\u{F06A0}")).on_hover_text("Send once").clicked() {
                        if let Some(msg) = preview.clone() {
                            self.send_chatbox(msg, true);
                        }
                    }
                    let text = preview.filter(|p| !p.is_empty()).unwrap_or_else(|| "Nothing playing".into());
                    ui.add(egui::Label::new(egui::RichText::new(text.replace('\n', "  ")).size(12.5).color(t().text_dim)).truncate(true));
                });
            });
        });
    }

    /// Slim one-row player (see `compact_ui`) with this window's cover.
    fn player_compact(&mut self, ui: &mut egui::Ui, np: &Option<crate::player::NowPlaying>, mini: bool) -> CompactAction {
        let tex = self.now_art.as_ref().filter(|_| np.is_some()).map(|a| a.tex.clone());
        let (action, seek) = compact_ui(ui, np, tex.as_ref(), &mut self.seek_drag, mini);
        if let (Some(n), Some(secs)) = (np, seek) {
            self.seek_to(n, secs);
        }
        action
    }

    fn mini_is_open(&self) -> bool {
        self.mini.lock().map_or(false, |m| m.open)
    }

    fn set_mini(&mut self, open: bool) {
        let mut m = self.mini.lock().unwrap_or_else(|e| e.into_inner());
        m.open = open;
        save_mini_player(open, m.pos);
    }

    /// Always-on-top mini player you can drag anywhere. A deferred viewport
    /// with its own state, so it keeps playing, updating and taking clicks
    /// while the main window is minimised (eframe stops `update` then).
    fn mini_player(&mut self, ctx: &egui::Context) {
        let (open, pos) = {
            let m = self.mini.lock().unwrap_or_else(|e| e.into_inner());
            (m.open, m.pos)
        };
        if !open {
            return;
        }
        let mut builder = egui::ViewportBuilder::default()
            .with_title("Chocola · Now playing")
            .with_inner_size([480.0, 92.0])
            .with_resizable(true)
            .with_min_inner_size([300.0, 92.0])
            .with_max_inner_size([900.0, 92.0])
            .with_decorations(false)
            .with_always_on_top();
        if let Some(pos) = pos {
            builder = builder.with_position(pos);
        }
        let shared = self.mini.clone();
        ctx.show_viewport_deferred(egui::ViewportId::from_hash_of("chocola_mini_player"), builder, move |ctx, _class| {
            mini_player_ui(ctx, &shared);
        });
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
            let _ = tx.send(crate::rt::block_on(crate::rspotify::get_user_playlists()));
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
            let _ = tx.send(crate::rt::block_on(crate::rspotify::get_playlist_tracks(&id)));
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
                        let _ = crate::rt::block_on(crate::rspotify::init_spotify());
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
