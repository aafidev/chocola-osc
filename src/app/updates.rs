//! Update UI: the "update ready" dialog with the changelog, the Settings
//! card and the sidebar notice. The work happens in `crate::updater`.

use super::{card_frame, label_dim, overline, t};
use crate::updater::{self, Status};
use eframe::egui;
use egui_commonmark::{CommonMarkCache, CommonMarkViewer};
use std::cell::RefCell;

#[derive(Default)]
struct Ui {
    /// Version whose dialog was closed with "Later" this session. A newer
    /// release, or the next launch, asks again.
    dismissed: Option<String>,
    notes: CommonMarkCache,
}

thread_local! {
    static UI: RefCell<Ui> = RefCell::new(Ui::default());
}

fn reopen() {
    UI.with(|u| u.borrow_mut().dismissed = None);
}

/// Shown over the whole app as soon as an update is downloaded and
/// verified: version, release notes, and Restart and update / Later.
pub fn prompt(ctx: &egui::Context) {
    let Status::Ready { version, notes, .. } = updater::status() else { return };
    if UI.with(|u| u.borrow().dismissed.as_deref() == Some(version.as_str())) {
        return;
    }
    let screen = ctx.screen_rect();
    let mut later = ctx.input(|i| i.key_pressed(egui::Key::Escape));
    let mut install_now = false;

    // Dim the app and swallow clicks behind the dialog.
    egui::Area::new(egui::Id::new("update_prompt_dim"))
        .order(egui::Order::Middle)
        .fixed_pos(screen.min)
        .show(ctx, |ui| {
            ui.painter().rect_filled(screen, 0.0, egui::Color32::from_black_alpha(150));
            ui.allocate_rect(screen, egui::Sense::click());
        });

    egui::Area::new(egui::Id::new("update_prompt"))
        .order(egui::Order::Foreground)
        .anchor(egui::Align2::CENTER_CENTER, egui::Vec2::ZERO)
        .show(ctx, |ui| {
            card_frame().inner_margin(egui::Margin::same(22.0)).show(ui, |ui| {
                ui.set_width((screen.width() - 64.0).clamp(280.0, 520.0));
                ui.label(overline("UPDATE READY"));
                ui.add_space(6.0);
                ui.label(egui::RichText::new(format!("Chocola {version}")).size(22.0).strong().color(t().text));
                ui.label(label_dim(concat!(
                    "Downloaded and verified. You're on ",
                    env!("CARGO_PKG_VERSION"),
                    "; your settings carry over."
                )));
                ui.add_space(12.0);
                ui.separator();
                ui.add_space(8.0);
                egui::ScrollArea::vertical()
                    .max_height((screen.height() - 330.0).clamp(120.0, 380.0))
                    .auto_shrink([false, true])
                    .show(ui, |ui| {
                        if notes.trim().is_empty() {
                            ui.label(label_dim("This release has no notes."));
                        } else {
                            UI.with(|u| {
                                CommonMarkViewer::new("update_notes").show(ui, &mut u.borrow_mut().notes, &notes);
                            });
                        }
                    });
                ui.add_space(14.0);
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    let btn = egui::Button::new(egui::RichText::new("\u{F06B0}  Restart and update").color(t().chrome))
                        .fill(t().accent);
                    if ui.add(btn).on_hover_cursor(egui::CursorIcon::PointingHand).clicked() {
                        install_now = true;
                    }
                    if ui.button("Later").on_hover_cursor(egui::CursorIcon::PointingHand).clicked() {
                        later = true;
                    }
                });
            });
        });

    if install_now {
        install(ctx);
    } else if later {
        UI.with(|u| u.borrow_mut().dismissed = Some(version));
    }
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
                Status::Ready { version, .. } => {
                    let btn = egui::Button::new(egui::RichText::new(format!("\u{F06B0}  See what's new in {version}")).color(t().chrome))
                        .fill(t().accent);
                    if ui.add(btn).on_hover_cursor(egui::CursorIcon::PointingHand).clicked() {
                        reopen();
                    }
                }
                Status::Checking | Status::Downloading(_) => {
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
            Status::Downloading(v) => (format!("Downloading Chocola {v}…"), t().text_dim),
            Status::Ready { version, .. } => (
                format!("Chocola {version} is downloaded and verified. It installs when you restart."),
                t().accent_light,
            ),
            Status::Failed(e) => (e.clone(), t().text_muted),
        };
        ui.label(egui::RichText::new(text).size(13.0).color(color));
        ui.add_space(2.0);
        ui.label(label_dim("Chocola checks at launch and every few hours, and only installs releases signed with its key."));
    });
}

/// Sidebar pill above Settings while an update waits; reopens the dialog.
pub fn sidebar_notice(ui: &mut egui::Ui) {
    let Status::Ready { version, .. } = updater::status() else { return };
    let btn = egui::Button::new(egui::RichText::new(format!("\u{F06B0}  Update {version} ready")).size(12.5).color(t().accent_light))
        .fill(t().accent_dim)
        .rounding(egui::Rounding::same(8.0));
    if ui.add(btn).on_hover_text("See what's new and update").on_hover_cursor(egui::CursorIcon::PointingHand).clicked() {
        reopen();
    }
    ui.add_space(4.0);
}

fn install(ctx: &egui::Context) {
    // The helper waits for this process to exit before running the MSI.
    // On failure the status (and the Settings card) says why.
    if updater::install_and_restart() {
        ctx.send_viewport_cmd(egui::ViewportCommand::Close);
    }
}
