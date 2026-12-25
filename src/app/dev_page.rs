//! Developer page (dev builds only). Ctrl+Shift+D opens it; an allowed
//! VRChat account gates every tool on it. See `crate::dev::account`.

use super::{card_frame, label_dim, overline, page_header, pill, t, MenuSection};
use crate::dev::account;
use eframe::egui;

const BAD: egui::Color32 = egui::Color32::from_rgb(226, 109, 90);

pub fn page(ui: &mut egui::Ui, current: &mut MenuSection) {
    if account::signed_in() {
        tools(ui);
    } else {
        gate(ui, current);
    }
}

/// Locked: explain what unlocks it without saying who is allowed.
fn gate(ui: &mut egui::Ui, current: &mut MenuSection) {
    page_header(ui, MenuSection::Developer, "Developer tools. Unlocked by an allowed VRChat account.");
    card_frame().show(ui, |ui| {
        ui.set_width(ui.available_width().min(520.0));
        ui.label(overline("LOCKED"));
        ui.add_space(8.0);
        if !account::allowlist_configured() {
            ui.label(label_dim("This build has no developer allowlist, so the tools stay locked."));
        } else if !account::vrchat_signed_in() {
            ui.label(label_dim("Sign in to VRChat in Chocola to unlock developer tools."));
            ui.add_space(10.0);
            if ui
                .add(egui::Button::new(egui::RichText::new("󰡉  Open VRChat").color(t().chrome)).fill(t().accent))
                .clicked()
            {
                *current = MenuSection::VRChat;
            }
        } else {
            ui.label(egui::RichText::new("This VRChat account doesn't have developer access.").color(BAD));
            // The hash of *your own* id, so you can allow a second account
            // without digging through logs. It reveals nothing about others.
            if let Some(id) = crate::vrchat_api::current_user_id() {
                ui.add_space(10.0);
                ui.label(egui::RichText::new("Access ID").size(12.0).color(t().text_muted));
                let h = account::id_hash(&id);
                ui.horizontal(|ui| {
                    ui.label(egui::RichText::new(&h[..16]).monospace().size(12.5).color(t().text_dim));
                    if ui.small_button("Copy").clicked() {
                        ui.output_mut(|o| o.copied_text = h.clone());
                    }
                });
            }
        }
    });
}

fn tools(ui: &mut egui::Ui) {
    ui.horizontal(|ui| {
        ui.label(super::section_heading(MenuSection::Developer.title()));
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            pill(ui, "󰀄  Developer access", t().accent);
        });
    });
    ui.add_space(2.0);
    ui.label(label_dim("Hidden tools. Signing out of VRChat in Chocola locks this page again."));
    ui.add_space(16.0);

    card_frame().show(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.label(overline("HIDDEN TOOLS"));
        ui.add_space(8.0);
        ui.label(label_dim("Nothing here right now. New dev-only tools show up on this page."));
    });
}
