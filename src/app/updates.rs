//! Update UI: the Settings card and the sidebar notice.
//! The work happens in `crate::updater`.

use super::{card_frame, label_dim, overline, t, MenuSection};
use crate::updater::{self, Status};
use eframe::egui;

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
                    let btn = egui::Button::new(egui::RichText::new(format!("\u{F06B0}  Restart and update to {version}")).color(t().chrome))
                        .fill(t().accent);
                    if ui.add(btn).on_hover_cursor(egui::CursorIcon::PointingHand).clicked() {
                        install(ui);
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

/// Sidebar pill above Settings while an update waits; opens Settings.
pub fn sidebar_notice(ui: &mut egui::Ui, current: &mut MenuSection) {
    let Status::Ready { version, .. } = updater::status() else { return };
    let btn = egui::Button::new(egui::RichText::new(format!("\u{F06B0}  Update {version} ready")).size(12.5).color(t().accent_light))
        .fill(t().accent_dim)
        .rounding(egui::Rounding::same(8.0));
    if ui.add(btn).on_hover_text("Open Settings to restart and update").on_hover_cursor(egui::CursorIcon::PointingHand).clicked() {
        *current = MenuSection::Settings;
    }
    ui.add_space(4.0);
}

fn install(ui: &egui::Ui) {
    // The helper waits for this process to exit before running the MSI.
    if updater::install_and_restart() {
        ui.ctx().send_viewport_cmd(egui::ViewportCommand::Close);
    }
}
