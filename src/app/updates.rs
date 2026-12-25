//! Update UI: the status bar along the bottom of the content area, the
//! Settings card and the sidebar notice. The work happens in `crate::updater`.
//!
//! The bar slides in while an update downloads, offers it when it's ready
//! (with the release notes one click away), animates while it installs, and
//! after the restart says what was updated.

use super::{card_frame, label_dim, overline, t};
use crate::updater::{self, Status};
use eframe::egui;
use egui_commonmark::{CommonMarkCache, CommonMarkViewer};
use std::cell::RefCell;

const BAR_HEIGHT: f32 = 46.0;
const NOTES_HEIGHT: f32 = 280.0;

/// What the bar shows; kept after it hides so it can slide out.
#[derive(Clone, PartialEq)]
enum Bar {
    Downloading { version: String, progress: f32 },
    Ready { version: String, notes: String },
    Installing { version: String },
    Restarting,
    Updated { version: String, notes: String },
}

#[derive(Default)]
struct State {
    /// Version the user closed the bar for this session ("ready" or
    /// "updated"). A newer release, or the next launch, shows it again.
    dismissed: Option<String>,
    notes_open: bool,
    last: Option<Bar>,
    notes: CommonMarkCache,
}

thread_local! {
    static STATE: RefCell<State> = RefCell::new(State::default());
}

fn current_bar(dismissed: Option<&str>) -> Option<Bar> {
    let open = |v: &str| dismissed != Some(v);
    match updater::status() {
        Status::Downloading { version, progress } => Some(Bar::Downloading { version, progress }),
        Status::Ready { version, notes, .. } if open(&version) => Some(Bar::Ready { version, notes }),
        Status::Installing { version } => Some(Bar::Installing { version }),
        Status::Restarting => Some(Bar::Restarting),
        _ => updater::just_updated()
            .filter(|(v, _)| open(v))
            .map(|(version, notes)| Bar::Updated { version, notes }),
    }
}

/// Call before the central panel so the bar takes its space at the bottom.
pub fn bar(ctx: &egui::Context) {
    if matches!(updater::status(), Status::Restarting) {
        // The installer is waiting for this process to exit.
        ctx.send_viewport_cmd(egui::ViewportCommand::Close);
    }
    let (now, notes_open) = STATE.with(|s| {
        let mut s = s.borrow_mut();
        let now = current_bar(s.dismissed.as_deref());
        if now.is_some() {
            s.last = now.clone();
        }
        (now, s.notes_open)
    });
    let shown = ctx.animate_bool_with_time(egui::Id::new("update_bar"), now.is_some(), 0.25);
    let Some(bar) = now.or_else(|| STATE.with(|s| s.borrow().last.clone())) else { return };
    if shown <= 0.0 {
        return;
    }
    let has_notes = matches!(&bar, Bar::Ready { notes, .. } | Bar::Updated { notes, .. } if !notes.trim().is_empty());
    let notes_t = ctx.animate_bool_with_time(egui::Id::new("update_notes"), notes_open && has_notes, 0.22);
    let ease = |x: f32| 1.0 - (1.0 - x).powi(3);
    let height = (BAR_HEIGHT + NOTES_HEIGHT * ease(notes_t)) * ease(shown);

    egui::TopBottomPanel::bottom("update_bar")
        .exact_height(height)
        .resizable(false)
        .show_separator_line(false)
        .frame(egui::Frame::none().fill(t().chrome).stroke(egui::Stroke::new(1.0, t().border)))
        .show(ctx, |ui| {
            ui.set_clip_rect(ui.max_rect());
            let full = ui.max_rect();
            // The bar row sits at the top of the panel; notes open below it
            // and the panel grows upwards, so the row slides up with them.
            let row = egui::Rect::from_min_size(full.min, egui::vec2(full.width(), BAR_HEIGHT));
            row_ui(ui, row, &bar, has_notes, notes_open);
            if notes_t > 0.0 {
                let area = egui::Rect::from_min_max(egui::pos2(full.left(), row.bottom()), full.max);
                notes_ui(ui, area, &bar, notes_t);
            }
            if matches!(bar, Bar::Downloading { .. } | Bar::Installing { .. } | Bar::Restarting) {
                ui.ctx().request_repaint();
            }
        });
}

fn row_ui(ui: &mut egui::Ui, row: egui::Rect, bar: &Bar, has_notes: bool, notes_open: bool) {
    let time = ui.input(|i| i.time) as f32;
    // Activity line along the top edge: real progress while downloading,
    // a moving sweep while installing.
    let line = egui::Rect::from_min_size(row.min, egui::vec2(row.width(), 2.0));
    let p = ui.painter_at(row);
    match bar {
        Bar::Downloading { progress, .. } => {
            let shown = ui.ctx().animate_value_with_time(egui::Id::new("update_progress"), *progress, 0.3);
            p.rect_filled(line, 0.0, t().accent_dim);
            p.rect_filled(egui::Rect::from_min_size(line.min, egui::vec2(line.width() * shown, 2.0)), 0.0, t().accent);
        }
        Bar::Installing { .. } | Bar::Restarting => {
            let w = line.width() * 0.3;
            let x = ((time * 0.7).fract() * 1.3 - 0.3) * line.width();
            p.rect_filled(line, 0.0, t().accent_dim);
            let seg = egui::Rect::from_min_size(egui::pos2(line.left() + x, line.top()), egui::vec2(w, 2.0));
            p.rect_filled(seg.intersect(line), 0.0, t().accent);
        }
        _ => {}
    }

    let mut child = ui.child_ui(row.shrink2(egui::vec2(18.0, 0.0)), egui::Layout::left_to_right(egui::Align::Center));
    let ui = &mut child;
    let (icon, title, detail) = match bar {
        Bar::Downloading { version, progress } => (
            None,
            format!("Downloading Chocola {version}"),
            format!("{:.0}%", progress * 100.0),
        ),
        Bar::Ready { version, .. } => (
            Some("\u{F06B0}"),
            format!("Chocola {version} is ready"),
            "Downloaded and verified".to_string(),
        ),
        Bar::Installing { version } => (None, format!("Installing Chocola {version}"), "Approve the Windows prompt to continue".to_string()),
        Bar::Restarting => (None, "Updating".to_string(), "Chocola will be right back".to_string()),
        Bar::Updated { version, .. } => (Some("\u{F05E0}"), format!("Updated to Chocola {version}"), "Your settings carried over".to_string()),
    };
    match icon {
        Some(icon) => {
            ui.label(egui::RichText::new(icon).size(17.0).color(t().accent));
        }
        None => {
            ui.add(egui::Spinner::new().size(15.0).color(t().accent));
        }
    }
    ui.add_space(4.0);
    ui.label(egui::RichText::new(title).size(14.0).strong().color(t().text));
    ui.label(egui::RichText::new(detail).size(12.5).color(t().text_muted));

    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
        let version = match bar {
            Bar::Ready { version, .. } | Bar::Updated { version, .. } => Some(version.clone()),
            _ => None,
        };
        if let Some(version) = &version {
            let close = egui::Button::new(egui::RichText::new("\u{F0156}").size(14.0).color(t().text_muted)).frame(false);
            if ui.add(close).on_hover_text("Hide").on_hover_cursor(egui::CursorIcon::PointingHand).clicked() {
                STATE.with(|s| {
                    let mut s = s.borrow_mut();
                    s.dismissed = Some(version.clone());
                    s.notes_open = false;
                });
            }
            ui.add_space(6.0);
        }
        if matches!(bar, Bar::Ready { .. }) {
            let btn = egui::Button::new(egui::RichText::new("Restart and update").size(13.0).strong().color(t().chrome))
                .fill(t().accent)
                .rounding(egui::Rounding::same(8.0))
                .min_size(egui::vec2(0.0, 28.0));
            if ui.add(btn).on_hover_cursor(egui::CursorIcon::PointingHand).clicked() {
                updater::install_and_restart();
            }
            ui.add_space(4.0);
        }
        if has_notes {
            let chevron = if notes_open { "\u{F0140}" } else { "\u{F0143}" };
            let label = egui::RichText::new(format!("What's new  {chevron}")).size(13.0).color(t().accent_light);
            if ui.add(egui::Button::new(label).frame(false)).on_hover_cursor(egui::CursorIcon::PointingHand).clicked() {
                STATE.with(|s| {
                    let mut s = s.borrow_mut();
                    s.notes_open = !s.notes_open;
                });
            }
        }
    });
}

fn notes_ui(ui: &mut egui::Ui, area: egui::Rect, bar: &Bar, open: f32) {
    let (Bar::Ready { notes, .. } | Bar::Updated { notes, .. }) = bar else { return };
    ui.painter().hline(area.x_range(), area.top(), egui::Stroke::new(1.0, t().border));
    let inner = area.shrink2(egui::vec2(22.0, 12.0));
    let mut child = ui.child_ui(inner, egui::Layout::top_down(egui::Align::Min));
    child.set_opacity(open);
    egui::ScrollArea::vertical()
        .id_source("update_notes_scroll")
        .max_height(NOTES_HEIGHT - 24.0)
        .auto_shrink([false, false])
        .show(&mut child, |ui| {
            // Keep text clear of the scrollbar.
            ui.set_max_width(ui.available_width() - 14.0);
            STATE.with(|s| {
                CommonMarkViewer::new("update_notes").show(ui, &mut s.borrow_mut().notes, notes);
            });
        });
}

/// Settings → Updates.
pub fn card(ui: &mut egui::Ui) {
    let status = updater::status();
    card_frame().show(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.label(overline("UPDATES"));
        ui.add_space(8.0);
        ui.horizontal(|ui| {
            ui.label(egui::RichText::new(concat!("Chocola ", env!("CARGO_PKG_VERSION"))).color(t().text));
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| match &status {
                Status::Ready { .. } => {
                    let btn = egui::Button::new(egui::RichText::new("\u{F06B0}  Restart and update").color(t().chrome)).fill(t().accent);
                    if ui.add(btn).on_hover_cursor(egui::CursorIcon::PointingHand).clicked() {
                        updater::install_and_restart();
                    }
                }
                Status::Checking | Status::Downloading { .. } | Status::Installing { .. } | Status::Restarting => {
                    ui.spinner();
                }
                _ => {
                    if ui.button("\u{F0450}  Check now").on_hover_cursor(egui::CursorIcon::PointingHand).clicked() {
                        updater::check_now();
                    }
                }
            });
        });
        ui.add_space(4.0);
        let (text, color) = match &status {
            Status::Idle | Status::Checking => ("Checking for updates…".to_string(), t().text_dim),
            Status::UpToDate => ("You're on the latest version.".to_string(), t().text_dim),
            Status::Downloading { version, progress } => (format!("Downloading Chocola {version}… {:.0}%", progress * 100.0), t().text_dim),
            Status::Ready { version, .. } => (
                format!("Chocola {version} is downloaded and verified. It installs when you restart."),
                t().accent_light,
            ),
            Status::Installing { .. } => ("Approve the Windows prompt to install.".to_string(), t().accent_light),
            Status::Restarting => ("Restarting to update…".to_string(), t().accent_light),
            Status::Failed(e) => (e.clone(), t().text_muted),
        };
        ui.label(egui::RichText::new(text).size(13.0).color(color));
        ui.add_space(2.0);
        ui.label(label_dim("Chocola checks at launch and every few hours, and only installs releases signed with its key."));
    });
}

/// Sidebar pill while an update waits and its bar was hidden; brings it back.
pub fn sidebar_notice(ui: &mut egui::Ui) {
    let Status::Ready { version, .. } = updater::status() else { return };
    if STATE.with(|s| s.borrow().dismissed.as_deref() != Some(version.as_str())) {
        return;
    }
    let btn = egui::Button::new(egui::RichText::new(format!("\u{F06B0}  Update {version} ready")).size(12.5).color(t().accent_light))
        .fill(t().accent_dim)
        .rounding(egui::Rounding::same(8.0));
    if ui.add(btn).on_hover_text("Show the update bar").on_hover_cursor(egui::CursorIcon::PointingHand).clicked() {
        STATE.with(|s| s.borrow_mut().dismissed = None);
    }
    ui.add_space(4.0);
}
