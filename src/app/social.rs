//! VRChat page: a VRCX-style social hub with Chocola's look — your presence,
//! a live activity feed, friend requests, people search, a sectioned friends
//! sidebar, and a profile dialog where friendships are managed.

use std::collections::{HashMap, HashSet, VecDeque};
use std::time::{Duration, Instant};

use eframe::egui;

use super::*;
use crate::vrchat_api::{
    FavoriteFriend, FeedEntry, FeedKind, FriendRequest, SocialAction, VRChatCommand, VRChatFriend, VRChatUserDetail,
    WorldInfo,
};

const FEED_CAP: usize = 3000;
const SIDEBAR_W: f32 = 330.0;
const ROW_H: f32 = 44.0;

const ICON_REFRESH: &str = "\u{F0450}";
const ICON_STAR: &str = "\u{F04CE}";
const ICON_STAR_OUTLINE: &str = "\u{F04D2}";
const ICON_DOTS: &str = "\u{F01D8}";
const ICON_ADD_USER: &str = "\u{F0014}";
const ICON_CLOSE: &str = "\u{F0156}";
const ICON_COPY: &str = "\u{F018F}";
const ICON_OPEN: &str = "\u{F03CC}";
const ICON_CHEVRON_DOWN: &str = "\u{F0140}";
const ICON_CHEVRON_RIGHT: &str = "\u{F0142}";

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Tab {
    Friends,
    Feed,
    Requests,
    Find,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum ProfileTab {
    Info,
    Activity,
}

pub(super) struct Profile {
    user_id: String,
    /// Shown while the full profile loads.
    preview_name: String,
    detail: Option<VRChatUserDetail>,
    tab: ProfileTab,
    note: String,
    confirm_unfriend: bool,
}

/// State for the VRChat page (data from the API worker + view state).
pub(super) struct Social {
    pub offline: Vec<VRChatFriend>,
    /// Newest first.
    pub feed: VecDeque<FeedEntry>,
    pub worlds: HashMap<String, WorldInfo>,
    /// user id → favourite record id
    pub favorites: HashMap<String, String>,
    pub requests: Vec<FriendRequest>,
    pub search_results: Vec<VRChatFriend>,
    search_query: String,
    search_due: Option<Instant>,
    searching: bool,
    /// Friend requests sent from search this session.
    requested: HashSet<String>,
    tab: Tab,
    feed_filter: Option<FeedKind>,
    feed_search: String,
    friend_search: String,
    collapsed: HashSet<String>,
    /// Bumped whenever friends, offline friends, worlds or favourites change.
    pub version: u64,
    /// Flattened sidebar, rebuilt only when its inputs change.
    sidebar: Option<(SidebarKey, std::rc::Rc<Vec<SideItem>>)>,
    pub profile: Option<Profile>,
    toast: Option<(Result<String, String>, Instant)>,
    image_wants: Vec<(String, String)>,
}

impl Default for Social {
    fn default() -> Self {
        Social {
            offline: Vec::new(),
            feed: VecDeque::new(),
            worlds: HashMap::new(),
            favorites: HashMap::new(),
            requests: Vec::new(),
            search_results: Vec::new(),
            search_query: String::new(),
            search_due: None,
            searching: false,
            requested: HashSet::new(),
            tab: Tab::Feed,
            feed_filter: None,
            feed_search: String::new(),
            friend_search: String::new(),
            collapsed: ["Offline".to_string()].into_iter().collect(),
            version: 0,
            sidebar: None,
            profile: None,
            toast: None,
            image_wants: Vec::new(),
        }
    }
}

impl Social {
    pub fn push_feed(&mut self, entries: Vec<FeedEntry>) {
        for e in entries {
            self.feed.push_front(e);
        }
        self.feed.truncate(FEED_CAP);
    }

    pub fn set_favorites(&mut self, favs: Vec<FavoriteFriend>) {
        self.favorites = favs.into_iter().map(|f| (f.user_id, f.id)).collect();
        self.version += 1;
    }

    pub fn set_toast(&mut self, r: Result<String, String>) {
        self.toast = Some((r, Instant::now()));
    }

    /// "The Black Cat · Friends+" / "Private" / "Website" / "Offline".
    fn place(&self, loc: &str) -> String {
        match loc {
            "" | "offline" => "Offline".into(),
            "private" => "Private".into(),
            "traveling" => "Loading…".into(),
            l => match crate::vrchat_api::world_id_of(l) {
                Some(id) => {
                    let kind = crate::vrchat_api::instance_type_from_location(l);
                    match self.worlds.get(id) {
                        Some(w) => format!("{} · {kind}", w.name),
                        None => format!("{kind} world"),
                    }
                }
                None => l.to_string(),
            },
        }
    }
}

fn kind_style(k: FeedKind) -> (&'static str, egui::Color32) {
    match k {
        FeedKind::Gps => ("Location", egui::Color32::from_rgb(90, 170, 255)),
        FeedKind::Online => ("Online", egui::Color32::from_rgb(80, 210, 120)),
        FeedKind::Offline => ("Offline", egui::Color32::from_rgb(140, 140, 150)),
        FeedKind::Status => ("Status", egui::Color32::from_rgb(255, 170, 60)),
        FeedKind::Avatar => ("Avatar", egui::Color32::from_rgb(180, 130, 255)),
        FeedKind::Bio => ("Bio", egui::Color32::from_rgb(255, 120, 170)),
    }
}

/// "just now", "5m", "3h", "2d" — compact age for lists.
pub(super) fn ago_short(secs: i64) -> String {
    match secs.max(0) {
        s if s < 60 => "now".into(),
        s if s < 3600 => format!("{}m", s / 60),
        s if s < 86_400 => format!("{}h", s / 3600),
        s if s < 86_400 * 365 => format!("{}d", s / 86_400),
        s => format!("{}y", s / (86_400 * 365)),
    }
}

/// "4 years, 2 months" / "3 hours, 12 minutes" — the two largest units.
fn duration_words(secs: i64) -> String {
    let s = secs.max(0);
    let units = [(31_536_000, "year"), (2_592_000, "month"), (86_400, "day"), (3600, "hour"), (60, "minute")];
    let mut parts = Vec::new();
    let mut rest = s;
    for (size, name) in units {
        if rest >= size {
            let n = rest / size;
            rest %= size;
            parts.push(format!("{n} {name}{}", if n == 1 { "" } else { "s" }));
            if parts.len() == 2 {
                break;
            }
        } else if !parts.is_empty() {
            break;
        }
    }
    if parts.is_empty() { "just now".into() } else { parts.join(", ") }
}

/// Seconds since an API timestamp ("2024-01-15T12:34:56.000Z" or "2021-10-01").
fn secs_since(ts: &str) -> Option<i64> {
    let now = chrono::Utc::now();
    let t = chrono::DateTime::parse_from_rfc3339(ts)
        .map(|t| t.with_timezone(&chrono::Utc))
        .ok()
        .or_else(|| {
            chrono::NaiveDate::parse_from_str(ts.get(..10)?, "%Y-%m-%d")
                .ok()
                .and_then(|d| d.and_hms_opt(0, 0, 0))
                .map(|d| d.and_utc())
        })?;
    Some((now - t).num_seconds())
}

/// Round avatar (image or initial) with a status ring.
pub(super) fn avatar(ui: &egui::Ui, center: egui::Pos2, radius: f32, tex: Option<&egui::TextureHandle>, initial: &str, ring: Option<egui::Color32>) {
    let p = ui.painter();
    let inner = if ring.is_some() { radius - 3.0 } else { radius };
    if let Some(c) = ring {
        p.circle_stroke(center, radius - 1.0, egui::Stroke::new(2.0, c));
    }
    let rect = egui::Rect::from_center_size(center, egui::Vec2::splat(inner * 2.0));
    match tex {
        Some(tex) => egui::Image::new(tex).rounding(egui::Rounding::same(inner)).paint_at(ui, rect),
        None => {
            p.circle_filled(center, inner, mix(t().card, t().text, 0.10));
            p.text(center, egui::Align2::CENTER_CENTER, initial, egui::FontId::proportional(inner * 0.9), t().text_dim);
        }
    }
}

fn initial_of(name: &str) -> String {
    name.chars().next().map(|c| c.to_string()).unwrap_or_else(|| "?".into())
}

/// Paint a pill at a position (for painter-drawn rows). Returns its width.
fn paint_pill(ui: &egui::Ui, left_center: egui::Pos2, text: &str, color: egui::Color32) -> f32 {
    let galley = ui.fonts(|f| f.layout_no_wrap(text.to_string(), egui::FontId::proportional(11.0), color));
    let rect = egui::Rect::from_min_size(
        egui::pos2(left_center.x, left_center.y - galley.size().y / 2.0 - 3.0),
        galley.size() + egui::vec2(12.0, 6.0),
    );
    ui.painter().rect_filled(rect, rect.height() / 2.0, color.gamma_multiply(0.16));
    ui.painter().galley(rect.center() - galley.size() / 2.0, galley, color);
    rect.width()
}

/// Everything the flattened sidebar depends on (see `Social::version`).
#[derive(PartialEq)]
struct SidebarKey {
    version: u64,
    search: String,
    collapsed: usize,
    online: usize,
    offline: usize,
    favorites: usize,
}

/// One entry in the flattened friends sidebar.
enum SideItem {
    Header { key: String, label: String, count: usize, sub: Option<String> },
    Friend { idx: usize, offline: bool, indent: bool },
}

impl AppMonitor {
    fn vrc(&self, cmd: VRChatCommand) {
        let _ = self.vrchat_vrc_cmd_sender.send(cmd);
    }

    fn social_action(&mut self, a: SocialAction) {
        self.vrc(VRChatCommand::Social(a));
    }

    /// Texture for `key`, queueing a download from `url` the first time.
    fn image(&mut self, key: &str, url: &str) -> Option<egui::TextureHandle> {
        if let Some(t) = self.vrchat_image_cache.get(key) {
            return Some(t.clone());
        }
        if !url.is_empty() && self.vrchat_image_pending.insert(key.to_string()) {
            self.social.image_wants.push((url.to_string(), key.to_string()));
        }
        None
    }

    fn friend_image(&mut self, f: &VRChatFriend) -> Option<egui::TextureHandle> {
        let (key, url) = (f.cache_key(), f.best_image_url().to_string());
        self.image(&key, &url)
    }

    /// Photo of a friend by VRChat display name (None for strangers).
    pub(super) fn person_image(&mut self, display_name: &str) -> Option<egui::TextureHandle> {
        let friend = self
            .vrchat_vrc_friends
            .iter()
            .chain(self.social.offline.iter())
            .find(|f| f.display_name == display_name)
            .cloned()?;
        self.friend_image(&friend)
    }

    fn world_image(&mut self, world_id: &str) -> Option<egui::TextureHandle> {
        let url = self.social.worlds.get(world_id)?.thumbnail_url.clone();
        self.image(&format!("world_{world_id}"), &url)
    }

    pub(super) fn open_profile(&mut self, user_id: &str, name: &str) {
        if user_id.is_empty() {
            return;
        }
        self.social.profile = Some(Profile {
            user_id: user_id.to_string(),
            preview_name: name.to_string(),
            detail: None,
            tab: ProfileTab::Info,
            note: String::new(),
            confirm_unfriend: false,
        });
        self.vrc(VRChatCommand::FetchUserDetail { user_id: user_id.to_string() });
    }

    /// A friend by id from the online or offline lists.
    fn find_friend(&self, id: &str) -> Option<&VRChatFriend> {
        self.vrchat_vrc_friends.iter().chain(self.social.offline.iter()).find(|f| f.id == id)
    }

    pub(super) fn vrchat_page(&mut self, ui: &mut egui::Ui) {
        // Dev aid: CHOCOLA_OPEN_PROFILE=<name> opens that friend's profile once.
        if let Some(want) = std::env::var("CHOCOLA_OPEN_PROFILE").ok().filter(|_| self.social.profile.is_none()) {
            let key = egui::Id::new("dev_open_profile_done");
            if !ui.data(|d| d.get_temp::<bool>(key)).unwrap_or(false) {
                if let Some(f) = self.vrchat_vrc_friends.iter().find(|f| f.display_name.eq_ignore_ascii_case(&want)).cloned() {
                    ui.data_mut(|d| d.insert_temp(key, true));
                    self.open_profile(&f.id, &f.display_name);
                }
            }
        }
        if !self.vrchat_vrc_logged_in {
            page_header(ui, MenuSection::VRChat, "Friends, activity and your presence.");
            self.vrchat_login(ui);
            return;
        }
        // Header: title, refresh / logout.
        ui.horizontal(|ui| {
            ui.label(section_heading(MenuSection::VRChat.title()));
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if ui.button("Log out").clicked() {
                    self.vrc(VRChatCommand::Logout);
                    self.vrchat_vrc_logged_in = false;
                    self.vrchat_vrc_friends.clear();
                    self.social.version += 1;
                    self.vrchat_vrc_display_name.clear();
                    self.vrchat_image_cache.clear();
                    self.vrchat_image_pending.clear();
                    self.social = Social::default();
                }
                if ui.button(format!("{ICON_REFRESH}  Refresh")).clicked() {
                    self.vrc(VRChatCommand::RefreshFriends);
                }
            });
        });
        ui.add_space(10.0);
        self.presence_card(ui);
        ui.add_space(14.0);

        let wide = ui.available_width() >= 860.0;
        let h = ui.available_height();
        if wide {
            ui.horizontal_top(|ui| {
                let main_w = ui.available_width() - SIDEBAR_W - 16.0;
                ui.allocate_ui_with_layout(egui::vec2(main_w, h), egui::Layout::top_down(egui::Align::Min), |ui| {
                    if self.social.tab == Tab::Friends {
                        self.social.tab = Tab::Feed;
                    }
                    self.main_tabs(ui, false);
                });
                ui.add_space(16.0);
                ui.allocate_ui_with_layout(egui::vec2(SIDEBAR_W, h), egui::Layout::top_down(egui::Align::Min), |ui| {
                    self.friends_sidebar(ui);
                });
            });
        } else {
            self.main_tabs(ui, true);
        }

        self.profile_dialog(ui.ctx());
        self.toast(ui.ctx());
        self.tick_user_search();
        if !self.social.image_wants.is_empty() {
            let batch = std::mem::take(&mut self.social.image_wants);
            self.vrc(VRChatCommand::FetchImages(batch));
        }
    }

    fn vrchat_login(&mut self, ui: &mut egui::Ui) {
        ui.vertical_centered(|ui| {
            ui.set_max_width(420.0);
            card_frame().show(ui, |ui| {
                ui.set_width(ui.available_width());
                if self.vrchat_vrc_needs_2fa {
                    ui.label(overline("TWO-FACTOR AUTHENTICATION"));
                    ui.add_space(8.0);
                    let hint = if self.vrchat_vrc_2fa_method == "emailOtp" { "Enter the code sent to your email." } else { "Enter the code from your authenticator app." };
                    ui.label(label_dim(hint));
                    ui.add_space(8.0);
                    let resp = ui.add(
                        egui::TextEdit::singleline(&mut self.vrchat_vrc_2fa_code)
                            .hint_text("6-digit code")
                            .desired_width(f32::INFINITY)
                            .margin(egui::vec2(10.0, 8.0)),
                    );
                    let enter = resp.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
                    ui.add_space(10.0);
                    ui.horizontal(|ui| {
                        if ui.button("Verify").clicked() || enter {
                            self.vrchat_vrc_login_status = "Verifying…".into();
                            self.vrc(VRChatCommand::Verify2FA {
                                code: self.vrchat_vrc_2fa_code.clone(),
                                method: self.vrchat_vrc_2fa_method.clone(),
                            });
                        }
                        if ui.button("Back").clicked() {
                            self.vrchat_vrc_needs_2fa = false;
                            self.vrchat_vrc_login_status.clear();
                            self.vrchat_vrc_2fa_code.clear();
                        }
                    });
                } else {
                    ui.label(overline("SIGN IN TO VRCHAT"));
                    ui.add_space(10.0);
                    ui.add(
                        egui::TextEdit::singleline(&mut self.vrchat_vrc_username)
                            .hint_text("Username or email")
                            .desired_width(f32::INFINITY)
                            .margin(egui::vec2(10.0, 8.0)),
                    );
                    ui.add_space(6.0);
                    let resp = ui.add(
                        egui::TextEdit::singleline(&mut self.vrchat_vrc_password)
                            .password(true)
                            .hint_text("Password")
                            .desired_width(f32::INFINITY)
                            .margin(egui::vec2(10.0, 8.0)),
                    );
                    let enter = resp.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
                    ui.add_space(10.0);
                    if ui.button("Sign in").clicked() || enter {
                        self.vrchat_vrc_login_status = "Signing in…".into();
                        let password = std::mem::take(&mut self.vrchat_vrc_password);
                        self.vrc(VRChatCommand::Login { username: self.vrchat_vrc_username.clone(), password });
                    }
                    ui.add_space(8.0);
                    ui.label(
                        egui::RichText::new("Your password is never stored. Only the VRChat session is kept, encrypted, so you stay signed in.")
                            .size(11.5)
                            .color(t().text_muted),
                    );
                }
                if !self.vrchat_vrc_login_status.is_empty() {
                    ui.add_space(8.0);
                    ui.label(label_dim(&self.vrchat_vrc_login_status));
                }
            });
        });
    }

    /// Your own status and current world, with the world's picture.
    fn presence_card(&mut self, ui: &mut egui::Ui) {
        let world_id = self.vrchat_world_id.clone();
        let tex = if world_id.is_empty() { None } else { self.world_image(&world_id) };
        let in_world = !world_id.is_empty();
        let frame = card_frame().inner_margin(egui::Margin::same(12.0));
        frame.show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal(|ui| {
                let (rect, _) = ui.allocate_exact_size(egui::vec2(112.0, 63.0), egui::Sense::hover());
                if in_world {
                    paint_cover(ui.painter(), rect, tex.as_ref(), 10.0);
                } else {
                    ui.painter().rect_filled(rect, 10.0, mix(t().card, t().text, 0.06));
                    ui.painter().text(rect.center(), egui::Align2::CENTER_CENTER, "\u{F0E5E}", egui::FontId::proportional(26.0), t().text_muted);
                }
                ui.add_space(8.0);
                ui.vertical(|ui| {
                    ui.add_space(4.0);
                    ui.horizontal(|ui| {
                        let color = status_color_for(&self.vrchat_status);
                        let (dot, _) = ui.allocate_exact_size(egui::vec2(10.0, 18.0), egui::Sense::hover());
                        ui.painter().circle_filled(dot.center(), 4.5, color);
                        ui.label(egui::RichText::new(&self.vrchat_vrc_display_name).size(16.0).strong().color(t().text));
                        if !self.vrchat_status_description.is_empty() {
                            ui.label(egui::RichText::new(&self.vrchat_status_description).size(13.0).color(t().text_dim));
                        }
                    });
                    let place = if in_world {
                        let mut s = self.vrchat_world.clone();
                        if !self.vrchat_instance_type.is_empty() {
                            s += &format!("  ·  {}", self.vrchat_instance_type);
                        }
                        if let Some(g) = self.vrchat_world_group_name.as_ref().filter(|g| !g.is_empty()) {
                            s += &format!("  ·  {g}");
                        }
                        if let Some((n, cap)) = self.vrchat_instance_users {
                            s += &format!("  ·  {n}/{cap}");
                        }
                        s
                    } else if self.vrchat_status == "active" || self.vrchat_current_location == "private" {
                        if self.vrchat_current_location == "private" { "In a private world".into() } else { "In VRChat".into() }
                    } else {
                        "Not in VRChat".into()
                    };
                    ui.add(egui::Label::new(egui::RichText::new(place).size(13.0).color(t().text_dim)).truncate(true));
                    if let Some(since) = self.vrchat_world_entered_at.filter(|_| in_world) {
                        let secs = unix_timestamp_now().saturating_sub(since) as i64;
                        ui.label(egui::RichText::new(format!("Here for {}", duration_words(secs))).size(11.5).color(t().text_muted));
                    }
                });
            });
        });
    }

    fn main_tabs(&mut self, ui: &mut egui::Ui, with_friends: bool) {
        let req = self.social.requests.len();
        ui.horizontal(|ui| {
            let mut tabs = vec![];
            if with_friends {
                tabs.push((Tab::Friends, "Friends".to_string()));
            }
            tabs.push((Tab::Feed, "Activity".to_string()));
            tabs.push((Tab::Requests, if req > 0 { format!("Requests  {req}") } else { "Requests".into() }));
            tabs.push((Tab::Find, format!("{ICON_ADD_USER}  Find people")));
            for (tab, label) in tabs {
                if chip(ui, &label, self.social.tab == tab).clicked() {
                    self.social.tab = tab;
                }
            }
        });
        ui.add_space(10.0);
        match self.social.tab {
            Tab::Friends => self.friends_sidebar(ui),
            Tab::Feed => self.feed_view(ui),
            Tab::Requests => self.requests_view(ui),
            Tab::Find => self.find_view(ui),
        }
    }

    // ── Activity feed ─────────────────────────────────────────────────────

    fn feed_view(&mut self, ui: &mut egui::Ui) {
        ui.horizontal_wrapped(|ui| {
            let kinds = [None, Some(FeedKind::Gps), Some(FeedKind::Online), Some(FeedKind::Offline), Some(FeedKind::Status), Some(FeedKind::Avatar), Some(FeedKind::Bio)];
            for k in kinds {
                let label = k.map_or("All", |k| kind_style(k).0);
                if chip(ui, label, self.social.feed_filter == k).clicked() {
                    self.social.feed_filter = k;
                }
            }
        });
        ui.add_space(8.0);
        ui.add(
            egui::TextEdit::singleline(&mut self.social.feed_search)
                .hint_text("\u{F0349}  Search activity")
                .desired_width(f32::INFINITY)
                .margin(egui::vec2(10.0, 7.0)),
        );
        ui.add_space(8.0);

        let needle = self.social.feed_search.trim().to_lowercase();
        let rows: Vec<usize> = (0..self.social.feed.len())
            .filter(|&i| {
                let e = &self.social.feed[i];
                self.social.feed_filter.map_or(true, |k| k == e.kind)
                    && (needle.is_empty()
                        || e.display_name.to_lowercase().contains(&needle)
                        || e.text.to_lowercase().contains(&needle)
                        || self.social.place(&e.location).to_lowercase().contains(&needle))
            })
            .collect();
        if rows.is_empty() {
            ui.add_space(40.0);
            ui.vertical_centered(|ui| {
                ui.label(egui::RichText::new("\u{F0E1E}").size(40.0).color(t().text_muted));
                ui.add_space(6.0);
                let (head, sub) = if self.social.feed.is_empty() {
                    ("No activity yet", "Friends joining worlds, coming online and changing status show up here while Chocola is open.")
                } else {
                    ("Nothing matches", "Try another filter.")
                };
                ui.label(egui::RichText::new(head).size(17.0).strong().color(t().text));
                ui.label(label_dim(sub));
            });
            return;
        }

        let today = chrono::Local::now().date_naive();
        let mut open: Option<(String, String)> = None;
        egui::ScrollArea::vertical().id_source("vrc_feed").auto_shrink([false, false]).show_rows(
            ui,
            ROW_H,
            rows.len(),
            |ui, range| {
                ui.spacing_mut().item_spacing.y = 0.0;
                for &i in &rows[range] {
                    let e = self.social.feed[i].clone();
                    let (rect, resp) = ui.allocate_exact_size(egui::vec2(ui.available_width(), ROW_H), egui::Sense::click());
                    let resp = resp.on_hover_cursor(egui::CursorIcon::PointingHand);
                    if resp.hovered() {
                        ui.painter().rect_filled(rect.shrink2(egui::vec2(0.0, 2.0)), 10.0, mix(t().card, t().text, 0.05));
                    }
                    ui.painter().hline(rect.x_range(), rect.bottom() - 0.5, egui::Stroke::new(1.0, t().border.gamma_multiply(0.5)));
                    let cy = rect.center().y;
                    let mut x = rect.left() + 10.0;
                    let time = if e.at.date_naive() == today { e.at.format("%H:%M").to_string() } else { e.at.format("%d/%m %H:%M").to_string() };
                    ui.painter().text(egui::pos2(x, cy), egui::Align2::LEFT_CENTER, time, egui::FontId::monospace(12.0), t().text_muted);
                    x += 92.0;
                    let (label, color) = kind_style(e.kind);
                    paint_pill(ui, egui::pos2(x, cy), label, color);
                    x += 74.0;
                    let friend = self.find_friend(&e.user_id).cloned();
                    let tex = friend.as_ref().and_then(|f| self.friend_image(f));
                    avatar(ui, egui::pos2(x + 13.0, cy), 13.0, tex.as_ref(), &initial_of(&e.display_name), None);
                    x += 34.0;
                    let name_w = 150.0f32.min((rect.right() - x) * 0.35);
                    paint_line(ui, egui::pos2(x, cy), &e.display_name, 13.5, t().text, name_w);
                    x += name_w + 12.0;
                    let room = rect.right() - 12.0 - x;
                    match e.kind {
                        FeedKind::Status => {
                            ui.painter().circle_filled(egui::pos2(x + 5.0, cy), 4.5, status_color_for(&e.status));
                            let txt = if e.text.is_empty() { e.status.clone() } else { e.text.clone() };
                            paint_line(ui, egui::pos2(x + 16.0, cy), &txt, 13.0, t().text_dim, room - 16.0);
                        }
                        FeedKind::Avatar => {
                            let tex = self.image(&format!("feedav_{}", e.text), &e.text);
                            let r = egui::Rect::from_min_size(egui::pos2(x, cy - 15.0), egui::vec2(30.0, 30.0));
                            paint_cover(ui.painter(), r, tex.as_ref(), 6.0);
                            paint_line(ui, egui::pos2(x + 40.0, cy), "Changed avatar", 13.0, t().text_dim, room - 40.0);
                        }
                        FeedKind::Bio => paint_line(ui, egui::pos2(x, cy), &e.text.replace('\n', "  "), 13.0, t().text_dim, room),
                        _ => {
                            let mut tx = x;
                            if let Some(wid) = crate::vrchat_api::world_id_of(&e.location).map(str::to_string) {
                                let tex = self.world_image(&wid);
                                let r = egui::Rect::from_min_size(egui::pos2(x, cy - 12.0), egui::vec2(42.0, 24.0));
                                paint_cover(ui.painter(), r, tex.as_ref(), 5.0);
                                tx += 52.0;
                            }
                            let place = self.social.place(&e.location);
                            paint_line(ui, egui::pos2(tx, cy), &place, 13.0, t().text_dim, rect.right() - 12.0 - tx);
                        }
                    }
                    if resp.clicked() {
                        open = Some((e.user_id.clone(), e.display_name.clone()));
                    }
                }
            },
        );
        if let Some((id, name)) = open {
            self.open_profile(&id, &name);
        }
    }

    // ── Friend requests ───────────────────────────────────────────────────

    fn requests_view(&mut self, ui: &mut egui::Ui) {
        if self.social.requests.is_empty() {
            ui.add_space(40.0);
            ui.vertical_centered(|ui| {
                ui.label(egui::RichText::new("\u{F0849}").size(40.0).color(t().text_muted));
                ui.add_space(6.0);
                ui.label(egui::RichText::new("No friend requests").size(17.0).strong().color(t().text));
                ui.label(label_dim("New requests appear here within a minute."));
            });
            return;
        }
        let requests = self.social.requests.clone();
        egui::ScrollArea::vertical().id_source("vrc_requests").auto_shrink([false, false]).show(ui, |ui| {
            for r in &requests {
                card_frame().inner_margin(egui::Margin::symmetric(14.0, 10.0)).show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    ui.horizontal(|ui| {
                        let (rect, resp) = ui.allocate_exact_size(egui::vec2(40.0, 40.0), egui::Sense::click());
                        avatar(ui, rect.center(), 20.0, None, &initial_of(&r.display_name), None);
                        ui.vertical(|ui| {
                            let name = ui.add(
                                egui::Label::new(egui::RichText::new(&r.display_name).size(14.5).strong().color(t().text))
                                    .sense(egui::Sense::click()),
                            );
                            let when = secs_since(&r.created_at).map(|s| format!("Sent {} ago", duration_words(s))).unwrap_or_default();
                            ui.label(egui::RichText::new(when).size(12.0).color(t().text_muted));
                            if name.on_hover_cursor(egui::CursorIcon::PointingHand).clicked() || resp.clicked() {
                                self.open_profile(&r.user_id, &r.display_name);
                            }
                        });
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            if ui.button("Decline").clicked() {
                                self.social.requests.retain(|x| x.id != r.id);
                                self.social_action(SocialAction::Decline { notification_id: r.id.clone() });
                            }
                            let accept = egui::Button::new(egui::RichText::new("Accept").color(on_accent())).fill(t().accent);
                            if ui.add(accept).clicked() {
                                self.social.requests.retain(|x| x.id != r.id);
                                self.social_action(SocialAction::Accept { notification_id: r.id.clone(), user_id: r.user_id.clone() });
                            }
                        });
                    });
                });
                ui.add_space(8.0);
            }
        });
    }

    // ── Find people ───────────────────────────────────────────────────────

    fn tick_user_search(&mut self) {
        let Some(due) = self.social.search_due else { return };
        if Instant::now() < due {
            return;
        }
        self.social.search_due = None;
        let q = self.social.search_query.trim().to_string();
        if q.len() >= 2 {
            self.social.searching = true;
            self.vrc(VRChatCommand::SearchUsers(q));
        }
    }

    fn find_view(&mut self, ui: &mut egui::Ui) {
        let resp = ui.add(
            egui::TextEdit::singleline(&mut self.social.search_query)
                .hint_text("\u{F0349}  Search VRChat users by name")
                .desired_width(f32::INFINITY)
                .margin(egui::vec2(10.0, 8.0)),
        );
        if resp.changed() {
            self.social.search_due = Some(Instant::now() + Duration::from_millis(500));
        }
        if resp.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) {
            self.social.search_due = Some(Instant::now());
        }
        ui.add_space(8.0);
        if self.social.searching {
            ui.horizontal(|ui| {
                ui.spinner();
                ui.label(label_dim("Searching…"));
            });
        }
        if self.social.search_results.is_empty() {
            if !self.social.searching {
                ui.add_space(32.0);
                ui.vertical_centered(|ui| {
                    ui.label(egui::RichText::new(ICON_ADD_USER).size(40.0).color(t().text_muted));
                    ui.add_space(6.0);
                    ui.label(egui::RichText::new("Add a friend").size(17.0).strong().color(t().text));
                    ui.label(label_dim("Search by display name, then send a request."));
                });
            }
            return;
        }
        let results = self.social.search_results.clone();
        let mut open = None;
        egui::ScrollArea::vertical().id_source("vrc_find").auto_shrink([false, false]).show_rows(ui, 56.0, results.len(), |ui, range| {
            for u in &results[range] {
                let tex = self.friend_image(u);
                let (rect, resp) = ui.allocate_exact_size(egui::vec2(ui.available_width(), 56.0), egui::Sense::click());
                if resp.hovered() {
                    ui.painter().rect_filled(rect.shrink2(egui::vec2(0.0, 2.0)), 10.0, mix(t().card, t().text, 0.05));
                }
                let cy = rect.center().y;
                avatar(ui, egui::pos2(rect.left() + 28.0, cy), 20.0, tex.as_ref(), &initial_of(&u.display_name), None);
                let x = rect.left() + 60.0;
                let trust = u.trust_rank();
                paint_line(ui, egui::pos2(x, cy - 9.0), &u.display_name, 14.0, t().text, rect.width() - 240.0);
                let sub = if u.status_description.is_empty() { trust.to_string() } else { format!("{trust}  ·  {}", u.status_description) };
                paint_line(ui, egui::pos2(x, cy + 10.0), &sub, 12.0, t().text_muted, rect.width() - 240.0);
                let btn = egui::Rect::from_min_size(egui::pos2(rect.right() - 130.0, cy - 15.0), egui::vec2(120.0, 30.0));
                let state = if u.display_name == self.vrchat_vrc_display_name {
                    Some("You")
                } else if u.is_friend {
                    Some("Friends")
                } else if self.social.requested.contains(&u.id) {
                    Some("Requested")
                } else {
                    None
                };
                match state {
                    Some(label) => {
                        ui.painter().text(btn.center(), egui::Align2::CENTER_CENTER, label, egui::FontId::proportional(13.0), t().text_muted);
                    }
                    None => {
                        let b = ui.put(btn, egui::Button::new(format!("{ICON_ADD_USER}  Add friend")));
                        if b.clicked() {
                            self.social.requested.insert(u.id.clone());
                            self.social_action(SocialAction::SendRequest(u.id.clone()));
                        }
                    }
                }
                if resp.clicked() {
                    open = Some((u.id.clone(), u.display_name.clone()));
                }
            }
        });
        if let Some((id, name)) = open {
            self.open_profile(&id, &name);
        }
    }

    pub(super) fn search_results_arrived(&mut self, results: Vec<VRChatFriend>) {
        self.social.searching = false;
        self.social.search_results = results;
    }

    // ── Friends sidebar ───────────────────────────────────────────────────

    fn friends_sidebar(&mut self, ui: &mut egui::Ui) {
        let in_game = self.vrchat_vrc_friends.iter().filter(|f| f.in_game()).count();
        let total = self.vrchat_vrc_friends.len() + self.social.offline.len();
        ui.horizontal(|ui| {
            ui.label(egui::RichText::new("Friends").size(16.0).strong().color(t().text));
            ui.label(egui::RichText::new(format!("{in_game} / {total}")).size(12.5).color(t().text_muted));
        });
        ui.add_space(6.0);
        ui.add(
            egui::TextEdit::singleline(&mut self.social.friend_search)
                .hint_text("\u{F0349}  Search friends or worlds")
                .desired_width(f32::INFINITY)
                .margin(egui::vec2(10.0, 7.0)),
        );
        ui.add_space(6.0);

        let items = self.sidebar_items();
        let mut toggle = None;
        let mut open = None;
        let mut ctx_action: Option<SocialAction> = None;
        egui::ScrollArea::vertical().id_source("vrc_friends").auto_shrink([false, false]).show_rows(ui, ROW_H, items.len(), |ui, range| {
            ui.spacing_mut().item_spacing.y = 0.0;
            for item in &items[range] {
                let (rect, resp) = ui.allocate_exact_size(egui::vec2(ui.available_width(), ROW_H), egui::Sense::click());
                let resp = resp.on_hover_cursor(egui::CursorIcon::PointingHand);
                match item {
                    SideItem::Header { key, label, count, sub } => {
                        let collapsed = self.social.collapsed.contains(key);
                        let cy = rect.bottom() - 14.0;
                        ui.painter().text(
                            egui::pos2(rect.left() + 4.0, cy),
                            egui::Align2::LEFT_CENTER,
                            if collapsed { ICON_CHEVRON_RIGHT } else { ICON_CHEVRON_DOWN },
                            egui::FontId::proportional(14.0),
                            t().text_muted,
                        );
                        let txt = format!("{label}  {count}");
                        let color = if sub.is_some() { t().text_dim } else { t().text_muted };
                        let size = if sub.is_some() { 12.5 } else { 11.5 };
                        let w = rect.width() - 30.0;
                        paint_line(ui, egui::pos2(rect.left() + 22.0, cy), &if sub.is_some() { label.clone() } else { txt.to_uppercase() }, size, color, w);
                        if let Some(sub) = sub {
                            let _ = sub;
                            let galley_w = ui.fonts(|f| f.layout_no_wrap(label.clone(), egui::FontId::proportional(size), color).size().x).min(w);
                            ui.painter().text(
                                egui::pos2(rect.left() + 22.0 + galley_w + 8.0, cy),
                                egui::Align2::LEFT_CENTER,
                                format!("{count}"),
                                egui::FontId::proportional(11.5),
                                t().text_muted,
                            );
                        }
                        if resp.clicked() {
                            toggle = Some(key.clone());
                        }
                    }
                    SideItem::Friend { idx, offline, indent } => {
                        let f = if *offline { self.social.offline[*idx].clone() } else { self.vrchat_vrc_friends[*idx].clone() };
                        if resp.hovered() {
                            ui.painter().rect_filled(rect.shrink2(egui::vec2(0.0, 2.0)), 10.0, mix(t().card, t().text, 0.06));
                        }
                        let x0 = rect.left() + if *indent { 18.0 } else { 6.0 };
                        let cy = rect.center().y;
                        let tex = self.friend_image(&f);
                        let c = egui::pos2(x0 + 16.0, cy);
                        avatar(ui, c, 16.0, tex.as_ref(), &f.initial(), None);
                        let dot = if *offline { t().text_muted } else if f.in_game() { status_color_for(&f.status) } else { egui::Color32::from_rgb(230, 180, 60) };
                        let dc = c + egui::vec2(11.0, 11.0);
                        ui.painter().circle_filled(dc, 5.5, t().bg);
                        ui.painter().circle_filled(dc, 4.0, dot);
                        let x = x0 + 42.0;
                        // Stars mark favourites outside their own section.
                        let fav = *indent && self.social.favorites.contains_key(&f.id);
                        let right_w = if fav { 22.0 } else { 6.0 };
                        let w = rect.right() - x - right_w;
                        let name_c = if *offline { t().text_dim } else { t().text };
                        paint_line(ui, egui::pos2(x, cy - 8.5), &f.display_name, 13.5, name_c, w);
                        let sub = if *offline {
                            secs_since(&f.last_login).map(|s| format!("Last seen {} ago", ago_short(s))).unwrap_or_else(|| "Offline".into())
                        } else if *indent {
                            if f.status_description.is_empty() { f.status.clone() } else { f.status_description.clone() }
                        } else if f.in_game() {
                            self.social.place(&f.location)
                        } else if f.status_description.is_empty() {
                            "On the website".into()
                        } else {
                            f.status_description.clone()
                        };
                        paint_line(ui, egui::pos2(x, cy + 9.5), &sub, 11.5, t().text_muted, w);
                        if fav {
                            ui.painter().text(egui::pos2(rect.right() - 12.0, cy), egui::Align2::CENTER_CENTER, ICON_STAR, egui::FontId::proportional(13.0), egui::Color32::from_rgb(255, 200, 70));
                        }
                        if resp.clicked() {
                            open = Some((f.id.clone(), f.display_name.clone()));
                        }
                        resp.context_menu(|ui| {
                            if ui.button("View profile").clicked() {
                                open = Some((f.id.clone(), f.display_name.clone()));
                                ui.close_menu();
                            }
                            if f.can_join() && ui.button("Join").clicked() {
                                let _ = open::that(f.join_url());
                                ui.close_menu();
                            }
                            if !*offline && !self.vrchat_current_location.is_empty() && self.vrchat_current_location.starts_with("wrld_") && ui.button("Invite to my instance").clicked() {
                                ctx_action = Some(SocialAction::Invite { user_id: f.id.clone(), location: self.vrchat_current_location.clone() });
                                ui.close_menu();
                            }
                            match self.social.favorites.get(&f.id) {
                                Some(fid) => {
                                    if ui.button("Remove from favourites").clicked() {
                                        ctx_action = Some(SocialAction::Unfavorite { favorite_id: fid.clone(), user_id: f.id.clone() });
                                        ui.close_menu();
                                    }
                                }
                                None => {
                                    if ui.button("Add to favourites").clicked() {
                                        ctx_action = Some(SocialAction::Favorite(f.id.clone()));
                                        ui.close_menu();
                                    }
                                }
                            }
                        });
                    }
                }
            }
        });
        if let Some(k) = toggle {
            if !self.social.collapsed.remove(&k) {
                self.social.collapsed.insert(k);
            }
        }
        if let Some((id, name)) = open {
            self.open_profile(&id, &name);
        }
        if let Some(a) = ctx_action {
            self.social_action(a);
        }
    }

    /// Favourites, friends together in the same instance, in game, on the
    /// website, offline — flattened so the list can be virtualised.
    fn sidebar_items(&mut self) -> std::rc::Rc<Vec<SideItem>> {
        let key = SidebarKey {
            version: self.social.version,
            search: self.social.friend_search.clone(),
            collapsed: self.social.collapsed.len(),
            online: self.vrchat_vrc_friends.len(),
            offline: self.social.offline.len(),
            favorites: self.social.favorites.len(),
        };
        if let Some((k, items)) = &self.social.sidebar {
            if *k == key {
                return items.clone();
            }
        }
        let items = std::rc::Rc::new(self.build_sidebar_items());
        self.social.sidebar = Some((key, items.clone()));
        items
    }

    fn build_sidebar_items(&self) -> Vec<SideItem> {
        let needle = self.social.friend_search.trim().to_lowercase();
        let matches = |f: &VRChatFriend| {
            needle.is_empty()
                || f.display_name.to_lowercase().contains(&needle)
                || f.status_description.to_lowercase().contains(&needle)
                || self.social.place(&f.location).to_lowercase().contains(&needle)
        };
        let online = &self.vrchat_vrc_friends;
        let by_name = |a: &usize, b: &usize| online[*a].display_name.to_lowercase().cmp(&online[*b].display_name.to_lowercase());
        let mut items = Vec::new();
        let section = |items: &mut Vec<SideItem>, key: &str, rows: Vec<SideItem>, collapsed: &HashSet<String>| {
            if rows.is_empty() {
                return;
            }
            items.push(SideItem::Header { key: key.into(), label: key.into(), count: rows.len(), sub: None });
            if !collapsed.contains(key) {
                items.extend(rows);
            }
        };
        let collapsed = &self.social.collapsed;

        // Favourites (online first).
        let mut favs: Vec<usize> = (0..online.len()).filter(|&i| self.social.favorites.contains_key(&online[i].id) && matches(&online[i])).collect();
        favs.sort_by(|a, b| online[*b].in_game().cmp(&online[*a].in_game()).then(by_name(a, b)));
        let mut fav_rows: Vec<SideItem> = favs.iter().map(|&idx| SideItem::Friend { idx, offline: false, indent: false }).collect();
        fav_rows.extend(
            (0..self.social.offline.len())
                .filter(|&i| self.social.favorites.contains_key(&self.social.offline[i].id) && matches(&self.social.offline[i]))
                .map(|idx| SideItem::Friend { idx, offline: true, indent: false }),
        );
        section(&mut items, "Favourites", fav_rows, collapsed);

        // Together: 2+ friends in the same instance.
        let mut by_loc: HashMap<&str, Vec<usize>> = HashMap::new();
        for (i, f) in online.iter().enumerate() {
            if f.location.starts_with("wrld_") && matches(f) {
                by_loc.entry(f.location.as_str()).or_default().push(i);
            }
        }
        let mut groups: Vec<(&str, Vec<usize>)> = by_loc.into_iter().filter(|(_, v)| v.len() >= 2).collect();
        groups.sort_by(|a, b| b.1.len().cmp(&a.1.len()).then(a.0.cmp(b.0)));
        let together: HashSet<usize> = groups.iter().flat_map(|(_, v)| v.iter().copied()).collect();
        if !groups.is_empty() {
            let n: usize = groups.iter().map(|g| g.1.len()).sum();
            items.push(SideItem::Header { key: "Together".into(), label: "Together".into(), count: n, sub: None });
            if !collapsed.contains("Together") {
                for (loc, mut members) in groups {
                    members.sort_by(by_name);
                    let key = format!("loc:{loc}");
                    items.push(SideItem::Header { key: key.clone(), label: self.social.place(loc), count: members.len(), sub: Some(String::new()) });
                    if !collapsed.contains(&key) {
                        items.extend(members.into_iter().map(|idx| SideItem::Friend { idx, offline: false, indent: true }));
                    }
                }
            }
        }

        let is_fav = |f: &VRChatFriend| self.social.favorites.contains_key(&f.id);
        let mut game: Vec<usize> = (0..online.len())
            .filter(|&i| online[i].in_game() && !together.contains(&i) && !is_fav(&online[i]) && matches(&online[i]))
            .collect();
        game.sort_by(|a, b| online[*a].status_priority().cmp(&online[*b].status_priority()).then(by_name(a, b)));
        section(&mut items, "In VRChat", game.into_iter().map(|idx| SideItem::Friend { idx, offline: false, indent: false }).collect(), collapsed);

        let mut web: Vec<usize> = (0..online.len()).filter(|&i| !online[i].in_game() && !is_fav(&online[i]) && matches(&online[i])).collect();
        web.sort_by(by_name);
        section(&mut items, "On the website", web.into_iter().map(|idx| SideItem::Friend { idx, offline: false, indent: false }).collect(), collapsed);

        let off = &self.social.offline;
        let mut offline: Vec<usize> = (0..off.len()).filter(|&i| !is_fav(&off[i]) && matches(&off[i])).collect();
        offline.sort_by(|a, b| off[*b].last_login.cmp(&off[*a].last_login));
        section(&mut items, "Offline", offline.into_iter().map(|idx| SideItem::Friend { idx, offline: true, indent: false }).collect(), collapsed);
        items
    }

    // ── Profile dialog ────────────────────────────────────────────────────

    pub(super) fn profile_arrived(&mut self, detail: VRChatUserDetail) {
        if let Some(p) = self.social.profile.as_mut().filter(|p| p.user_id == detail.id) {
            if p.detail.as_ref().map_or(true, |d| d.note == p.note) {
                p.note = detail.note.clone();
            }
            p.detail = Some(detail);
        }
    }

    fn profile_dialog(&mut self, ctx: &egui::Context) {
        let Some(user_id) = self.social.profile.as_ref().map(|p| p.user_id.clone()) else { return };
        // Dim everything behind the dialog; clicking outside closes it.
        let screen = ctx.screen_rect();
        let backdrop = egui::Area::new(egui::Id::new("profile_backdrop"))
            .order(egui::Order::PanelResizeLine)
            .fixed_pos(screen.min)
            .show(ctx, |ui| {
                let (rect, resp) = ui.allocate_exact_size(screen.size(), egui::Sense::click());
                ui.painter().rect_filled(rect, 0.0, egui::Color32::from_black_alpha(140));
                resp
            });
        let mut close = backdrop.inner.clicked() || ctx.input(|i| i.key_pressed(egui::Key::Escape));

        let w = (screen.width() - 80.0).clamp(420.0, 780.0);
        let h = (screen.height() - 80.0).clamp(360.0, 620.0);
        let mut actions: Vec<SocialAction> = Vec::new();
        egui::Window::new("profile")
            .id(egui::Id::new("vrc_profile_window"))
            .title_bar(false)
            .resizable(false)
            .collapsible(false)
            .fixed_size(egui::vec2(w, h))
            .anchor(egui::Align2::CENTER_CENTER, egui::Vec2::ZERO)
            .frame(
                egui::Frame::window(&ctx.style())
                    .fill(t().bg)
                    .rounding(egui::Rounding::same(18.0))
                    .inner_margin(egui::Margin::same(0.0))
                    .stroke(egui::Stroke::new(1.0, t().border))
                    .shadow(egui::epaint::Shadow {
                        offset: egui::vec2(0.0, 16.0),
                        blur: 48.0,
                        spread: 0.0,
                        color: egui::Color32::from_black_alpha(140),
                    }),
            )
            .show(ctx, |ui| {
                ui.set_width(w);
                ui.set_height(h);
                close |= self.profile_body(ui, &user_id, w, &mut actions);
            });
        for a in actions {
            self.social_action(a);
        }
        if close {
            self.social.profile = None;
        }
    }

    /// Returns true to close the dialog.
    fn profile_body(&mut self, ui: &mut egui::Ui, user_id: &str, w: f32, actions: &mut Vec<SocialAction>) -> bool {
        let mut close = false;
        let detail = self.social.profile.as_ref().and_then(|p| p.detail.clone());
        let preview = self.social.profile.as_ref().map(|p| p.preview_name.clone()).unwrap_or_default();
        let friend = self.find_friend(user_id).cloned();

        // Banner (their VRChat profile banner), with the profile picture over its edge.
        let banner_h = 150.0;
        let (banner, _) = ui.allocate_exact_size(egui::vec2(w, banner_h), egui::Sense::hover());
        let rounding = egui::Rounding { nw: 18.0, ne: 18.0, sw: 0.0, se: 0.0 };
        // Their chosen banner image, else their avatar picture; fetched large so it stays sharp.
        let banner_color = detail
            .as_ref()
            .filter(|d| d.banner_type == "color")
            .and_then(|d| u32::from_str_radix(d.banner_color.trim_start_matches('#'), 16).ok())
            .map(|c| egui::Color32::from_rgb((c >> 16) as u8, (c >> 8) as u8, c as u8));
        let avatar_tex = detail.as_ref().filter(|_| banner_color.is_none()).and_then(|d| {
            let url = if d.banner_url.is_empty() { d.avatar_image_url.clone() } else { d.banner_url.clone() };
            self.image(&format!("avatar_img_{}", d.id), &url)
        });
        match &avatar_tex {
            Some(tex) => {
                let [tw, th] = tex.size().map(|v| v.max(1) as f32);
                let v = (banner.height() / banner.width()) * (tw / th);
                let mut s = egui::epaint::RectShape::filled(banner, rounding, egui::Color32::WHITE);
                s.fill_texture_id = tex.id();
                // Custom banners are composed for a centred crop; avatar shots
                // keep the face, which sits in the upper third.
                let bias = if detail.as_ref().map_or(false, |d| !d.banner_url.is_empty()) { 0.5 } else { 0.3 };
                let v = v.min(1.0);
                s.uv = egui::Rect::from_min_max(egui::pos2(0.0, (1.0 - v) * bias), egui::pos2(1.0, (1.0 - v) * bias + v));
                ui.painter().add(s);
                ui.painter().rect_filled(banner, rounding, t().bg.gamma_multiply(0.35));
            }
            None => {
                // Colour banner (or nothing yet): tinted fill with a soft glow.
                let base = banner_color.map_or(mix(t().bg, t().accent, 0.18), |c| mix(t().bg, c, 0.75));
                ui.painter().rect_filled(banner, rounding, base);
                let glow = ui.painter().with_clip_rect(banner);
                glow.circle_filled(banner.right_top() + egui::vec2(-120.0, 10.0), 140.0, t().accent.gamma_multiply(0.10));
                glow.circle_filled(banner.left_bottom() + egui::vec2(200.0, 0.0), 110.0, t().accent_light.gamma_multiply(0.07));
            }
        }
        // Close button.
        let close_rect = egui::Rect::from_center_size(banner.right_top() + egui::vec2(-24.0, 24.0), egui::vec2(32.0, 32.0));
        let close_resp = ui.interact(close_rect, egui::Id::new("profile_close"), egui::Sense::click());
        ui.painter().circle_filled(close_rect.center(), 16.0, egui::Color32::from_black_alpha(if close_resp.hovered() { 170 } else { 110 }));
        ui.painter().text(close_rect.center(), egui::Align2::CENTER_CENTER, ICON_CLOSE, egui::FontId::proportional(18.0), egui::Color32::WHITE);
        if close_resp.clicked() {
            close = true;
        }

        let pic_tex = detail.as_ref().and_then(|d| {
            let url = d.profile_image_url().to_string();
            self.image(&format!("profile_{}", d.id), &url)
        });
        let pic_c = egui::pos2(banner.left() + 24.0 + 48.0, banner.bottom());
        ui.painter().circle_filled(pic_c, 52.0, t().bg);
        let status = detail.as_ref().map(|d| d.status.clone()).or(friend.as_ref().map(|f| f.status.clone())).unwrap_or_default();
        let name = detail.as_ref().map(|d| d.display_name.clone()).unwrap_or(preview);
        avatar(ui, pic_c, 48.0, pic_tex.as_ref(), &initial_of(&name), Some(status_color_for(&status)));

        egui::Frame::none().inner_margin(egui::Margin { left: 24.0, right: 24.0, top: 10.0, bottom: 18.0 }).show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.add_space(116.0);
                ui.vertical(|ui| {
                    ui.horizontal(|ui| {
                        ui.label(egui::RichText::new(&name).size(22.0).strong().color(t().text));
                        if let Some(p) = detail.as_ref().map(|d| d.pronouns.clone()).filter(|p| !p.is_empty()) {
                            ui.label(egui::RichText::new(p).size(13.0).color(t().text_muted));
                        }
                    });
                    if let Some(d) = &detail {
                        let line = if d.status_description.is_empty() { d.status.clone() } else { d.status_description.clone() };
                        ui.horizontal(|ui| {
                            let (dot, _) = ui.allocate_exact_size(egui::vec2(10.0, 16.0), egui::Sense::hover());
                            ui.painter().circle_filled(dot.center(), 4.0, status_color_for(&d.status));
                            ui.label(egui::RichText::new(line).size(13.0).color(t().text_dim));
                        });
                    }
                });
            });
            let Some(d) = detail.clone() else {
                ui.add_space(40.0);
                ui.vertical_centered(|ui| {
                    ui.spinner();
                    ui.label(label_dim("Loading profile…"));
                });
                return;
            };
            if d.display_name.starts_with("Error: ") {
                ui.add_space(20.0);
                ui.label(label_dim(&d.display_name));
                return;
            }
            ui.add_space(10.0);
            // Chips.
            ui.horizontal_wrapped(|ui| {
                let trust = d.trust_rank();
                pill(ui, trust, trust_rank_color(trust));
                let plat = d.platform_display();
                if !plat.is_empty() {
                    pill(ui, plat, t().text_dim);
                }
                for tag in d.tag_labels() {
                    pill(ui, &tag, if tag == "VRC+" { t().accent_light } else { t().text_dim });
                }
                let (rel, c) = if d.is_friend {
                    ("Friend", egui::Color32::from_rgb(80, 210, 120))
                } else if d.incoming_request {
                    ("Wants to be friends", egui::Color32::from_rgb(255, 170, 60))
                } else if d.outgoing_request {
                    ("Request sent", egui::Color32::from_rgb(90, 170, 255))
                } else {
                    ("Not friends", t().text_muted)
                };
                if !self.is_me(&d) {
                    pill(ui, rel, c);
                }
            });
            // VRChat profile badges (the icons shown on their profile).
            let badges: Vec<_> = d.badges.iter().filter(|b| !b.badge_image_url.is_empty()).cloned().collect();
            if !badges.is_empty() {
                ui.add_space(10.0);
                ui.horizontal_wrapped(|ui| {
                    ui.spacing_mut().item_spacing = egui::vec2(8.0, 8.0);
                    for b in &badges {
                        let tex = self.image(&format!("badge_{}", b.badge_id), &b.badge_image_url);
                        let (rect, resp) = ui.allocate_exact_size(egui::vec2(38.0, 38.0), egui::Sense::hover());
                        ui.painter().rect_filled(rect, 10.0, mix(t().card, t().text, 0.06));
                        if let Some(tex) = &tex {
                            egui::Image::new(tex).rounding(egui::Rounding::same(8.0)).paint_at(ui, rect.shrink(3.0));
                        }
                        let tip = if b.badge_description.is_empty() {
                            b.badge_name.clone()
                        } else {
                            format!("{}\n{}", b.badge_name, b.badge_description)
                        };
                        resp.on_hover_text(tip);
                    }
                });
            }
            ui.add_space(12.0);
            self.profile_actions(ui, &d, actions);
            ui.add_space(12.0);

            // Tabs.
            let tab = self.social.profile.as_ref().map(|p| p.tab).unwrap_or(ProfileTab::Info);
            ui.horizontal(|ui| {
                for (t_, label) in [(ProfileTab::Info, "Info"), (ProfileTab::Activity, "Activity")] {
                    if chip(ui, label, tab == t_).clicked() {
                        if let Some(p) = self.social.profile.as_mut() {
                            p.tab = t_;
                        }
                    }
                }
            });
            ui.add_space(10.0);
            egui::ScrollArea::vertical().id_source("profile_scroll").auto_shrink([false, false]).show(ui, |ui| match tab {
                ProfileTab::Info => self.profile_info(ui, &d, actions),
                ProfileTab::Activity => self.profile_activity(ui, &d.id),
            });
        });
        close
    }

    /// Display names are unique on VRChat.
    fn is_me(&self, d: &VRChatUserDetail) -> bool {
        d.display_name == self.vrchat_vrc_display_name
    }

    fn profile_actions(&mut self, ui: &mut egui::Ui, d: &VRChatUserDetail, actions: &mut Vec<SocialAction>) {
        let confirming = self.social.profile.as_ref().map_or(false, |p| p.confirm_unfriend);
        if confirming {
            ui.horizontal(|ui| {
                ui.label(egui::RichText::new(format!("Remove {} from your friends?", d.display_name)).size(14.0).color(t().text));
                let remove = egui::Button::new(egui::RichText::new("Remove").color(egui::Color32::WHITE)).fill(egui::Color32::from_rgb(200, 60, 80));
                if ui.add(remove).clicked() {
                    actions.push(SocialAction::Unfriend(d.id.clone()));
                    if let Some(p) = self.social.profile.as_mut() {
                        p.confirm_unfriend = false;
                    }
                }
                if ui.button("Cancel").clicked() {
                    if let Some(p) = self.social.profile.as_mut() {
                        p.confirm_unfriend = false;
                    }
                }
            });
            return;
        }
        let primary = |text: &str| egui::Button::new(egui::RichText::new(text).color(on_accent())).fill(t().accent);
        ui.horizontal_wrapped(|ui| {
            if d.can_join() && ui.add(primary("Join")).clicked() {
                let _ = open::that(d.join_url());
            }
            if d.is_friend {
                let my_loc = self.vrchat_current_location.clone();
                if my_loc.starts_with("wrld_") && d.is_online() && ui.button("Invite to my instance").clicked() {
                    actions.push(SocialAction::Invite { user_id: d.id.clone(), location: my_loc });
                }
                if crate::vrchat_api::in_game_location(&d.location) && d.location != "traveling" && ui.button("Request invite").clicked() {
                    actions.push(SocialAction::RequestInvite(d.id.clone()));
                }
                match self.social.favorites.get(&d.id).cloned() {
                    Some(fid) => {
                        if ui.button(format!("{ICON_STAR}  Favourite")).on_hover_text("Remove from favourites").clicked() {
                            actions.push(SocialAction::Unfavorite { favorite_id: fid, user_id: d.id.clone() });
                        }
                    }
                    None => {
                        if ui.button(format!("{ICON_STAR_OUTLINE}  Favourite")).clicked() {
                            actions.push(SocialAction::Favorite(d.id.clone()));
                        }
                    }
                }
            } else if d.incoming_request {
                if let Some(req) = self.social.requests.iter().find(|r| r.user_id == d.id).cloned() {
                    if ui.add(primary("Accept request")).clicked() {
                        self.social.requests.retain(|r| r.id != req.id);
                        actions.push(SocialAction::Accept { notification_id: req.id.clone(), user_id: d.id.clone() });
                    }
                    if ui.button("Decline").clicked() {
                        self.social.requests.retain(|r| r.id != req.id);
                        actions.push(SocialAction::Decline { notification_id: req.id });
                    }
                }
            } else if d.outgoing_request {
                if ui.button("Cancel request").clicked() {
                    actions.push(SocialAction::CancelRequest(d.id.clone()));
                }
            } else if !self.is_me(d) && ui.add(primary(&format!("{ICON_ADD_USER}  Add friend"))).clicked() {
                actions.push(SocialAction::SendRequest(d.id.clone()));
            }
            ui.menu_button(ICON_DOTS, |ui| {
                if ui.button(format!("{ICON_OPEN}  Open on vrchat.com")).clicked() {
                    let _ = open::that(format!("https://vrchat.com/home/user/{}", d.id));
                    ui.close_menu();
                }
                if ui.button(format!("{ICON_COPY}  Copy user ID")).clicked() {
                    ui.output_mut(|o| o.copied_text = d.id.clone());
                    ui.close_menu();
                }
                if d.is_friend {
                    ui.separator();
                    if ui.button(egui::RichText::new("Unfriend…").color(egui::Color32::from_rgb(230, 90, 100))).clicked() {
                        if let Some(p) = self.social.profile.as_mut() {
                            p.confirm_unfriend = true;
                        }
                        ui.close_menu();
                    }
                }
            });
        });
    }

    fn profile_info(&mut self, ui: &mut egui::Ui, d: &VRChatUserDetail, actions: &mut Vec<SocialAction>) {
        let half = (ui.available_width() - 14.0) / 2.0;
        ui.horizontal_top(|ui| {
            // Left: location, bio, note.
            ui.allocate_ui_with_layout(egui::vec2(half, 0.0), egui::Layout::top_down(egui::Align::Min), |ui| {
                card_frame().show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    ui.label(overline("LOCATION"));
                    ui.add_space(8.0);
                    match crate::vrchat_api::world_id_of(&d.location).map(str::to_string) {
                        Some(wid) => {
                            ui.horizontal(|ui| {
                                let tex = self.world_image(&wid);
                                let (r, _) = ui.allocate_exact_size(egui::vec2(96.0, 54.0), egui::Sense::hover());
                                paint_cover(ui.painter(), r, tex.as_ref(), 8.0);
                                ui.vertical(|ui| {
                                    let name = self.social.worlds.get(&wid).map(|w| w.name.clone()).unwrap_or_else(|| "Loading world…".into());
                                    ui.add(egui::Label::new(egui::RichText::new(name).size(14.0).strong().color(t().text)).truncate(true));
                                    ui.label(egui::RichText::new(d.instance_type()).size(12.0).color(t().text_muted));
                                });
                            });
                        }
                        None => {
                            let txt = match d.location.as_str() {
                                "private" => "In a private world".to_string(),
                                "traveling" => "Loading into a world".to_string(),
                                _ if d.state == "active" => "On the website".to_string(),
                                _ => "Offline".to_string(),
                            };
                            ui.label(label_dim(txt));
                        }
                    }
                });
                if !d.bio.trim().is_empty() {
                    ui.add_space(10.0);
                    card_frame().show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        ui.label(overline("BIO"));
                        ui.add_space(6.0);
                        ui.add(egui::Label::new(egui::RichText::new(d.bio.trim()).size(13.5).color(t().text)).wrap(true));
                    });
                }
                ui.add_space(10.0);
                card_frame().show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    ui.label(overline("NOTE  ·  only you can see this"));
                    ui.add_space(6.0);
                    if let Some(p) = self.social.profile.as_mut() {
                        ui.add(egui::TextEdit::multiline(&mut p.note).desired_rows(2).desired_width(f32::INFINITY).hint_text("Add a note…"));
                        if p.note != d.note {
                            ui.add_space(6.0);
                            if ui.button("Save note").clicked() {
                                actions.push(SocialAction::Note { user_id: d.id.clone(), note: p.note.clone() });
                            }
                        }
                    }
                });
            });
            ui.add_space(14.0);
            // Right: facts.
            ui.allocate_ui_with_layout(egui::vec2(half, 0.0), egui::Layout::top_down(egui::Align::Min), |ui| {
                card_frame().show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    ui.label(overline("INFO"));
                    ui.add_space(6.0);
                    egui::Grid::new("profile_facts").num_columns(2).spacing([14.0, 7.0]).show(ui, |ui| {
                        let mut row = |k: &str, v: String| {
                            ui.label(egui::RichText::new(k).size(12.5).color(t().text_muted));
                            ui.add(egui::Label::new(egui::RichText::new(v).size(13.0).color(t().text)).truncate(true));
                            ui.end_row();
                        };
                        if !d.is_online() {
                            if let Some(s) = secs_since(&d.last_login) {
                                row("Last online", format!("{} ago", duration_words(s)));
                            }
                        } else if let Some(s) = secs_since(&d.last_activity) {
                            row("Last active", format!("{} ago", duration_words(s)));
                        }
                        if let Some(s) = secs_since(&d.date_joined) {
                            row("Joined", format!("{} ago", duration_words(s)));
                        }
                        let plat = d.platform_display();
                        if !plat.is_empty() {
                            row("Platform", plat.to_string());
                        }
                        if let Some(home) = crate::vrchat_api::world_id_of(&d.home_location) {
                            if let Some(w) = self.social.worlds.get(home) {
                                row("Home world", w.name.clone());
                            }
                        }
                        if let Some(g) = d.represented_group.as_ref().filter(|g| !g.name.is_empty()) {
                            row("Group", g.name.clone());
                        }
                    });
                    ui.add_space(8.0);
                    ui.horizontal(|ui| {
                        ui.label(egui::RichText::new(&d.id).size(11.0).monospace().color(t().text_muted));
                        if ui.small_button(ICON_COPY).on_hover_text("Copy user ID").clicked() {
                            ui.output_mut(|o| o.copied_text = d.id.clone());
                        }
                    });
                });
            });
        });
    }

    fn profile_activity(&mut self, ui: &mut egui::Ui, user_id: &str) {
        let entries: Vec<FeedEntry> = self.social.feed.iter().filter(|e| e.user_id == user_id).take(200).cloned().collect();
        if entries.is_empty() {
            ui.add_space(20.0);
            ui.label(label_dim("No activity seen this session."));
            return;
        }
        for e in entries {
            ui.horizontal(|ui| {
                ui.label(egui::RichText::new(e.at.format("%d/%m %H:%M").to_string()).size(12.0).monospace().color(t().text_muted));
                let (label, color) = kind_style(e.kind);
                pill(ui, label, color);
                let txt = match e.kind {
                    FeedKind::Status | FeedKind::Bio => e.text.clone(),
                    FeedKind::Avatar => "Changed avatar".into(),
                    _ => self.social.place(&e.location),
                };
                ui.add(egui::Label::new(egui::RichText::new(txt).size(13.0).color(t().text_dim)).truncate(true));
            });
            ui.add_space(4.0);
        }
    }

    fn toast(&mut self, ctx: &egui::Context) {
        let Some((msg, at)) = self.social.toast.clone() else { return };
        if at.elapsed() > Duration::from_secs(4) {
            self.social.toast = None;
            return;
        }
        ctx.request_repaint_after(Duration::from_millis(200));
        let (text, color) = match &msg {
            Ok(m) => (m.clone(), egui::Color32::from_rgb(80, 210, 120)),
            Err(e) => (format!("Couldn't do that: {e}"), egui::Color32::from_rgb(230, 90, 100)),
        };
        egui::Area::new(egui::Id::new("vrc_toast"))
            .order(egui::Order::Tooltip)
            .anchor(egui::Align2::CENTER_BOTTOM, egui::vec2(0.0, -24.0))
            .show(ctx, |ui| {
                egui::Frame::none()
                    .fill(t().card)
                    .stroke(egui::Stroke::new(1.0, color.gamma_multiply(0.6)))
                    .rounding(egui::Rounding::same(12.0))
                    .inner_margin(egui::Margin::symmetric(16.0, 10.0))
                    .shadow(card_frame().shadow)
                    .show(ui, |ui| {
                        ui.horizontal(|ui| {
                            let (dot, _) = ui.allocate_exact_size(egui::vec2(10.0, 16.0), egui::Sense::hover());
                            ui.painter().circle_filled(dot.center(), 4.0, color);
                            ui.label(egui::RichText::new(text).size(13.5).color(t().text));
                        });
                    });
            });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn durations_read_naturally() {
        assert_eq!(duration_words(30), "just now");
        assert_eq!(duration_words(3 * 3600 + 12 * 60), "3 hours, 12 minutes");
        assert_eq!(duration_words(4 * 31_536_000 + 2 * 2_592_000 + 5 * 86_400), "4 years, 2 months");
        assert_eq!(duration_words(86_400 + 30), "1 day");
        assert_eq!(ago_short(7200), "2h");
    }

    #[test]
    fn parses_vrchat_timestamps() {
        assert!(secs_since("2024-01-15T12:34:56.000Z").unwrap() > 0);
        assert!(secs_since("2021-10-01").unwrap() > 86_400 * 365);
        assert!(secs_since("").is_none());
    }
}
