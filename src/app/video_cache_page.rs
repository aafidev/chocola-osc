//! Downloader → VRChat video cache: switch + status, storage with an age
//! limit, who played what (from the VRChat log), and the saved library.

use super::*;
use crate::video_cache::{Event, Video};

/// "Keep videos" choices, in days (0 = forever).
const KEEP_CHOICES: [(u32, &str); 5] = [(7, "1 week"), (30, "30 days"), (90, "3 months"), (365, "1 year"), (0, "Forever")];
/// Library rows (fixed height, so long libraries scroll cheaply).
const ROW_H: f32 = 48.0;

fn now_unix() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0)
}

fn size_text(bytes: u64) -> String {
    match bytes {
        b if b >= 1000 << 20 => format!("{:.1} GB", b as f64 / (1u64 << 30) as f64),
        b if b >= 1 << 20 => format!("{:.0} MB", b as f64 / (1u64 << 20) as f64),
        b => format!("{} KB", b >> 10),
    }
}

fn duration_text(secs: u64) -> String {
    match secs {
        0 => String::new(),
        s if s >= 3600 => format!("{}:{:02}:{:02}", s / 3600, s / 60 % 60, s % 60),
        s => format!("{}:{:02}", s / 60, s % 60),
    }
}

fn ago(at: u64) -> String {
    match social::ago_short(now_unix().saturating_sub(at) as i64).as_str() {
        "now" => "just now".to_string(),
        a => format!("{a} ago"),
    }
}

fn short_url(url: &str) -> &str {
    url.trim_start_matches("https://").trim_start_matches("http://").trim_start_matches("www.")
}

/// Avatar, two text lines, and right-aligned controls: the one row shape
/// both lists use.
fn person_row(
    ui: &mut egui::Ui,
    tex: Option<&egui::TextureHandle>,
    initial: &str,
    title: &str,
    sub: &str,
    hover: &str,
    trailing: impl FnOnce(&mut egui::Ui),
) {
    ui.horizontal(|ui| {
        ui.set_height(ROW_H - 8.0);
        let (rect, _) = ui.allocate_exact_size(egui::vec2(34.0, 34.0), egui::Sense::hover());
        social::avatar(ui, rect.center(), 17.0, tex, initial, None);
        ui.add_space(4.0);
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            trailing(ui);
            ui.with_layout(egui::Layout::top_down(egui::Align::Min), |ui| {
                ui.add_space(3.0);
                ui.add(egui::Label::new(egui::RichText::new(title).size(13.5).color(t().text).strong()).truncate(true))
                    .on_hover_text(hover);
                ui.add(egui::Label::new(egui::RichText::new(sub).size(12.0).color(t().text_dim)).truncate(true));
            });
        });
    });
}

impl AppMonitor {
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

    /// "You" for the signed-in VRChat user, else the display name.
    fn who(&self, name: &str) -> String {
        if !name.is_empty() && name == self.vrchat_vrc_display_name { "You".into() } else { name.into() }
    }

    /// Avatar texture + initial for a requester ("" = unknown).
    fn requester_face(&mut self, name: &str) -> (Option<egui::TextureHandle>, String) {
        if name.is_empty() {
            return (None, "\u{F0567}".into());
        }
        (self.person_image(name), name.chars().next().map(|c| c.to_uppercase().to_string()).unwrap_or_default())
    }

    /// The saved library, re-read every few seconds (not every frame).
    fn cached_library(&mut self, ui: &egui::Ui, dir: &std::path::Path) -> Vec<Video> {
        let now = ui.input(|i| i.time);
        if self.video_cache_library.as_ref().map_or(true, |(at, _)| now - at > 5.0) {
            self.video_cache_library = Some((now, crate::video_cache::library(dir)));
        }
        self.video_cache_library.as_ref().map(|(_, v)| v.clone()).unwrap_or_default()
    }

    pub(super) fn video_cache_page(&mut self, ui: &mut egui::Ui) {
        self.video_cache_card(ui);
        let Some(dir) = self.video_cache_settings.folder().filter(|_| self.video_cache_settings.enabled) else { return };
        let library = self.cached_library(ui, &dir);
        ui.add_space(12.0);
        self.storage_card(ui, &dir, &library);
        if !self.video_cache_log.is_empty() {
            ui.add_space(12.0);
            self.activity_card(ui, &library);
        }
        ui.add_space(12.0);
        self.library_card(ui, &dir, &library);
    }

    /// One switch to start saving the videos VRChat worlds play, then the
    /// hook status and the folder.
    fn video_cache_card(&mut self, ui: &mut egui::Ui) {
        card_frame().show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.label(overline("VRCHAT VIDEO CACHE"));
            ui.add_space(8.0);
            let mut enabled = self.video_cache_settings.enabled;
            if switch(ui, &mut enabled, "Cache videos that play in VRChat").changed() {
                self.video_cache_settings.enabled = enabled;
                self.video_cache_settings.save();
                self.video_cache_library = None;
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
                    (_, State::Active) if yt_dlp.is_none() => (
                        t().text_muted,
                        "Saved videos play, but saving new ones needs yt-dlp (winget install yt-dlp, then restart Chocola).".to_string(),
                    ),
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
                        self.video_cache_library = None;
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
        });
    }

    /// Space used, the "keep videos" age limit, and clean-up buttons.
    fn storage_card(&mut self, ui: &mut egui::Ui, dir: &std::path::Path, library: &[Video]) {
        let note_id = egui::Id::new("video_cache_storage_note");
        let confirm_id = egui::Id::new("video_cache_clear_confirm");
        card_frame().show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.label(overline("STORAGE"));
            ui.add_space(6.0);
            let total: u64 = library.iter().map(|v| v.bytes).sum();
            ui.horizontal(|ui| {
                ui.label(egui::RichText::new(size_text(total)).size(24.0).strong().color(t().text));
                let videos = if library.len() == 1 { "1 video".to_string() } else { format!("{} videos", library.len()) };
                ui.label(egui::RichText::new(videos).size(13.0).color(t().text_dim));
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    // Two clicks within 4 s, so one stray click can't empty the cache.
                    let now = ui.input(|i| i.time);
                    let armed = ui.data(|d| d.get_temp::<f64>(confirm_id)).is_some_and(|at| now - at < 4.0);
                    let label = if armed { format!("Delete all {} videos?", library.len()) } else { "Clear all".to_string() };
                    let button = egui::Button::new(egui::RichText::new(label).color(if armed { t().chrome } else { t().text }));
                    let button = if armed { button.fill(egui::Color32::from_rgb(214, 76, 76)) } else { button };
                    if ui.add_enabled(!library.is_empty(), button).on_hover_cursor(egui::CursorIcon::PointingHand).clicked() {
                        if armed {
                            let (n, bytes) = crate::video_cache::purge(dir, 0);
                            ui.data_mut(|d| {
                                d.remove::<f64>(confirm_id);
                                d.insert_temp(note_id, format!("Deleted {n} videos, {} freed.", size_text(bytes)));
                            });
                            self.video_cache_library = None;
                        } else {
                            ui.data_mut(|d| d.insert_temp(confirm_id, now));
                        }
                    }
                    if armed {
                        ui.ctx().request_repaint_after(std::time::Duration::from_millis(500));
                    }
                });
            });
            ui.add_space(10.0);
            ui.horizontal_wrapped(|ui| {
                ui.label(egui::RichText::new("Keep videos").size(13.0).color(t().text));
                ui.add_space(6.0);
                for (days, label) in KEEP_CHOICES {
                    if chip(ui, label, self.video_cache_settings.keep_days == days).clicked() {
                        self.video_cache_settings.keep_days = days;
                        self.video_cache_settings.save();
                    }
                }
            });
            ui.add_space(4.0);
            let keep = self.video_cache_settings.keep_days;
            if keep == 0 {
                ui.label(label_dim("Nothing is deleted automatically."));
            } else {
                let cutoff = now_unix().saturating_sub(u64::from(keep) * 86_400);
                let old: Vec<&Video> = library.iter().filter(|v| v.last_used < cutoff).collect();
                let mut text = format!("Videos nobody has played in {} are deleted automatically.", KEEP_CHOICES.iter().find(|c| c.0 == keep).map_or("a while", |c| c.1));
                if !old.is_empty() {
                    let bytes: u64 = old.iter().map(|v| v.bytes).sum();
                    text += &format!(" {} ({}) are past that now.", if old.len() == 1 { "1 video".to_string() } else { format!("{} videos", old.len()) }, size_text(bytes));
                }
                ui.horizontal_wrapped(|ui| {
                    ui.label(label_dim(text));
                    if !old.is_empty() && ui.small_button("Clean up now").on_hover_cursor(egui::CursorIcon::PointingHand).clicked() {
                        let (n, bytes) = crate::video_cache::purge(dir, keep);
                        ui.data_mut(|d| d.insert_temp(note_id, format!("Deleted {n} videos, {} freed.", size_text(bytes))));
                        self.video_cache_library = None;
                    }
                });
            }
            if let Some(note) = ui.data(|d| d.get_temp::<String>(note_id)) {
                ui.label(egui::RichText::new(note).size(12.5).color(t().accent));
            }
        });
    }

    /// Live feed: what just played or saved, and who queued it.
    fn activity_card(&mut self, ui: &mut egui::Ui, library: &[Video]) {
        let titles: std::collections::HashMap<&str, &Video> = library.iter().map(|v| (v.key.as_str(), v)).collect();
        let log = self.video_cache_log.clone();
        card_frame().show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.label(overline("RECENT"));
            ui.add_space(4.0);
            for (i, (at, ev)) in log.iter().take(6).enumerate() {
                if i > 0 {
                    ui.separator();
                }
                let (url, status, color, hover) = match ev {
                    Event::Queued { url } => (url, "Saving…", t().text_dim, String::new()),
                    Event::Cached { url, .. } => (url, "Saved", t().accent, String::new()),
                    Event::Served { url, .. } => (url, "From your PC", t().accent, String::new()),
                    Event::Failed { url, reason } => (url, "Not saved", t().text_muted, reason.clone()),
                };
                let file = match ev {
                    Event::Cached { path, .. } | Event::Served { path, .. } => Some(path.clone()),
                    _ => None,
                };
                let key = crate::video_cache::cache_key(url);
                let saved = titles.get(key.as_str());
                let title = saved.map(|v| v.meta.title.clone()).filter(|t| !t.is_empty()).unwrap_or_else(|| short_url(url).to_string());
                let asked = crate::video_cache::requester(url);
                let name = asked.as_ref().map(|r| r.user.clone()).unwrap_or_default();
                let mut sub = vec![if name.is_empty() { "Requester not shown by this world".to_string() } else { format!("Requested by {}", self.who(&name)) }];
                if let Some(world) = asked.as_ref().map(|r| r.world.clone()).filter(|w| !w.is_empty()) {
                    sub.push(world);
                }
                sub.push(ago(*at));
                let (tex, initial) = self.requester_face(&name);
                person_row(ui, tex.as_ref(), &initial, &title, &sub.join("  ·  "), url, |ui| {
                    if let Some(file) = &file {
                        if ui.small_button("\u{F040A}").on_hover_text("Play the saved file").clicked() {
                            let _ = open::that(file);
                        }
                    }
                    let p = pill(ui, status, color);
                    if !hover.is_empty() {
                        p.on_hover_text(&hover);
                    }
                });
            }
        });
    }

    /// Everything saved, newest first, with a filter and per-video delete.
    fn library_card(&mut self, ui: &mut egui::Ui, dir: &std::path::Path, library: &[Video]) {
        let filter_id = egui::Id::new("video_cache_filter");
        card_frame().show(ui, |ui| {
            ui.set_width(ui.available_width());
            let mut filter = ui.data(|d| d.get_temp::<String>(filter_id)).unwrap_or_default();
            ui.horizontal(|ui| {
                ui.label(overline(format!("LIBRARY  ·  {}", library.len())));
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if ui.add(egui::TextEdit::singleline(&mut filter).hint_text("\u{F0349}  Filter").desired_width(200.0)).on_hover_text("Title, channel, person or world").changed() {
                        ui.data_mut(|d| d.insert_temp(filter_id, filter.clone()));
                    }
                });
            });
            ui.add_space(6.0);
            if library.is_empty() {
                ui.label(label_dim("Nothing saved yet. Videos appear here after they first play in VRChat."));
                return;
            }
            let needle = filter.trim().to_lowercase();
            let shown: Vec<&Video> = library
                .iter()
                .filter(|v| {
                    needle.is_empty()
                        || [&v.meta.title, &v.meta.channel, &v.meta.requested_by, &v.meta.world, &v.meta.url].iter().any(|f| f.to_lowercase().contains(&needle))
                })
                .collect();
            let mut delete = None;
            egui::ScrollArea::vertical().id_source("video_cache_library").max_height(ROW_H * 8.0).auto_shrink([false, true]).show_rows(
                ui,
                ROW_H,
                shown.len(),
                |ui, rows| {
                    for v in &shown[rows] {
                        let m = &v.meta;
                        let title = if m.title.is_empty() { short_url(&m.url).to_string() } else { m.title.clone() };
                        let title = if title.is_empty() { v.key.clone() } else { title };
                        let mut sub = Vec::new();
                        if !m.requested_by.is_empty() {
                            sub.push(format!("by {}", self.who(&m.requested_by)));
                        }
                        if !m.world.is_empty() {
                            sub.push(m.world.clone());
                        }
                        if !m.channel.is_empty() {
                            sub.push(m.channel.clone());
                        }
                        let length = duration_text(m.duration_secs);
                        if !length.is_empty() {
                            sub.push(length);
                        }
                        sub.push(size_text(v.bytes));
                        sub.push(if m.last_played > 0 { format!("played {}", ago(m.last_played)) } else { format!("saved {}", ago(v.last_used)) });
                        let mut hover = m.url.clone();
                        if m.plays > 0 {
                            hover += &format!("\nPlayed from your PC {} time{}", m.plays, if m.plays == 1 { "" } else { "s" });
                        }
                        let (tex, initial) = self.requester_face(&m.requested_by);
                        person_row(ui, tex.as_ref(), &initial, &title, &sub.join("  ·  "), &hover, |ui| {
                            if ui.small_button("\u{F0A7A}").on_hover_text("Delete from the cache").clicked() {
                                delete = Some(v.key.clone());
                            }
                            if crate::ytdl::check_url(&m.url).is_ok() && m.url.starts_with("https://") && ui.small_button("\u{F03CC}").on_hover_text("Open the original link").clicked() {
                                let _ = open::that(&m.url);
                            }
                            if ui.small_button("\u{F040A}").on_hover_text("Play the saved file").clicked() {
                                let _ = open::that(&v.path);
                            }
                        });
                    }
                },
            );
            if let Some(key) = delete {
                if let Err(e) = crate::video_cache::remove(dir, &key) {
                    eprintln!("[VideoCache] Couldn't delete {key}: {e}");
                }
                self.video_cache_library = None;
            }
        });
    }
}
