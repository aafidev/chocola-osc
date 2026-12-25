//! Settings → Home Assistant: VR battery sync and Chocola's automation
//! blueprints. The worker lives in `crate::ha_bridge`.

use super::{card_frame, label_dim, overline, pill, switch, t};
use eframe::egui;
use std::cell::RefCell;

#[derive(Default)]
struct Form {
    ha_url: Option<String>,
    ha_token: Option<String>,
}

thread_local! {
    static FORM: RefCell<Form> = RefCell::new(Form::default());
}

const GOOD: egui::Color32 = egui::Color32::from_rgb(92, 190, 120);
const WARN: egui::Color32 = egui::Color32::from_rgb(226, 170, 80);
const BAD: egui::Color32 = egui::Color32::from_rgb(226, 109, 90);

fn field(ui: &mut egui::Ui, value: &mut String, hint: &str, password: bool) -> egui::Response {
    ui.add(
        egui::TextEdit::singleline(value)
            .password(password)
            .hint_text(hint)
            .desired_width(320.0f32.min(ui.available_width())),
    )
}

pub fn card(ui: &mut egui::Ui) {
    FORM.with(|f| card_inner(ui, &mut f.borrow_mut()));
}

fn card_inner(ui: &mut egui::Ui, f: &mut Form) {
    card_frame().show(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.label(overline("HOME ASSISTANT · VR BATTERIES"));
        ui.add_space(8.0);
        ui.label(label_dim(
            "Sends controller and tracker battery levels to Home Assistant while SteamVR runs, \
             and marks the session as ended when SteamVR closes.",
        ));
        ui.add_space(10.0);

        let mut on = crate::ha_bridge::enabled();
        if switch(ui, &mut on, "Send battery levels to Home Assistant").changed() {
            crate::ha_bridge::set_enabled(on);
        }
        ui.add_space(12.0);

        let url = f.ha_url.get_or_insert_with(|| crate::secrets::get(crate::ha_bridge::HA_URL).unwrap_or_default());
        ui.label(egui::RichText::new("Home Assistant URL").size(12.5).color(t().text_dim));
        if field(ui, url, "http://homeassistant.local:8123", false).changed() {
            crate::secrets::set(crate::ha_bridge::HA_URL, url);
        }
        ui.add_space(6.0);
        let token = f.ha_token.get_or_insert_with(|| crate::secrets::get(crate::ha_bridge::HA_TOKEN).unwrap_or_default());
        ui.label(egui::RichText::new("Long-lived access token (stored encrypted)").size(12.5).color(t().text_dim));
        if field(ui, token, "Profile → Security → Long-lived access tokens", true).changed() {
            crate::secrets::set(crate::ha_bridge::HA_TOKEN, token);
        }
        ui.add_space(8.0);
        ui.horizontal(|ui| {
            if ui.button("󰖟  Test connection").clicked() {
                crate::ha_bridge::request_test();
            }
            if !crate::vr_overlay::enabled() && ui.button("󰹹  Connect to SteamVR").clicked() {
                crate::vr_overlay::set_enabled(true);
            }
        });
        ui.add_space(10.0);

        // Status line.
        let status = crate::ha_bridge::status();
        let session = crate::ha_bridge::session_active();
        ui.horizontal(|ui| {
            if session {
                pill(ui, "SteamVR session", GOOD);
            } else if crate::vr_overlay::enabled() {
                pill(ui, "Connecting…", WARN);
            } else {
                pill(ui, "SteamVR not connected", t().text_muted);
            }
            ui.label(label_dim(&status).size(13.0));
            if let Some(ago) = crate::ha_bridge::last_push_ago() {
                ui.label(egui::RichText::new(format!("· sent {} s ago", ago.as_secs())).size(12.5).color(t().text_muted));
            }
        });
        if !crate::vr_overlay::enabled() {
            ui.add_space(4.0);
            ui.label(label_dim("Battery levels are read through Chocola's SteamVR connection, so it needs to be on.").size(12.5));
        }

        // Blueprints.
        ui.add_space(14.0);
        ui.label(egui::RichText::new("Automation blueprints").size(13.5).strong().color(t().text));
        ui.add_space(2.0);
        ui.label(label_dim(
            "Ready-made automations: turn the charger off when every device is full, and turn it on \
             after a session if something is low. Install them, then create an automation from each.",
        ).size(12.5));
        ui.add_space(6.0);
        ui.horizontal(|ui| {
            if ui.button("󰁫  Install blueprints in Home Assistant").clicked() {
                crate::ha_bridge::request_install_blueprints();
            }
            if let Some(base) = crate::ha_bridge::base_url() {
                if ui.button("󰏌  Open Blueprints page").clicked() {
                    let _ = open::that(format!("{base}/config/blueprint/dashboard"));
                }
            }
        });

        // Devices.
        let devs = crate::ha_bridge::devices();
        if !devs.is_empty() {
            ui.add_space(12.0);
            for d in &devs {
                device_row(ui, d);
                ui.add_space(4.0);
            }
        }
        ui.ctx().request_repaint_after(std::time::Duration::from_secs(1));
    });
}

fn device_row(ui: &mut egui::Ui, d: &crate::ha_bridge::Device) {
    let th = t();
    ui.horizontal(|ui| {
        let icon = if d.is_tracker { "󰢷" } else { "󰊴" };
        ui.label(egui::RichText::new(icon).size(16.0).color(th.text_dim));
        ui.add_sized([170.0, 20.0], egui::Label::new(egui::RichText::new(&d.name).color(th.text)).truncate(true));
        let (rect, _) = ui.allocate_exact_size(egui::vec2(160.0, 8.0), egui::Sense::hover());
        let color = match d.pct {
            0..=20 => BAD,
            21..=50 => WARN,
            _ => GOOD,
        };
        ui.painter().rect_filled(rect, 4.0, th.border);
        let mut fill = rect;
        fill.set_width(rect.width() * d.pct as f32 / 100.0);
        ui.painter().rect_filled(fill, 4.0, color);
        ui.label(egui::RichText::new(format!("{:>3}%", d.pct)).monospace().color(th.text));
        if d.charging {
            ui.label(egui::RichText::new("󱐋 charging").size(12.5).color(GOOD));
        }
        if !d.model.is_empty() {
            ui.label(egui::RichText::new(&d.model).size(12.0).color(th.text_muted));
        }
    });
}
