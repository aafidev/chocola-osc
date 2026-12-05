//! Shader Audio page: drive the avatar's audio-reactive shader from what
//! you're listening to. A hero card (on/off, status, live spectrum), the
//! source picker and VRChat link side by side, then how it responds.

use std::sync::atomic::Ordering;
use std::time::Duration;

use eframe::egui;

use super::*;
use crate::loopback::{self, State};

const AUTO_LABEL: &str = "Auto — what's playing";
/// Status colours, darker on light themes so they stay readable on white.
fn live() -> egui::Color32 {
    if t().is_light() { egui::Color32::from_rgb(30, 140, 70) } else { egui::Color32::from_rgb(80, 200, 120) }
}
fn warn() -> egui::Color32 {
    if t().is_light() { egui::Color32::from_rgb(160, 95, 0) } else { egui::Color32::from_rgb(230, 170, 70) }
}
fn bad() -> egui::Color32 {
    if t().is_light() { egui::Color32::from_rgb(190, 40, 40) } else { egui::Color32::from_rgb(230, 90, 90) }
}
/// Width of the label column in slider rows.
const LABEL_W: f32 = 74.0;

pub(super) fn page(ui: &mut egui::Ui) {
    page_header(ui, MenuSection::ShaderAudio, "Makes your avatar's shader react to the music you're playing.");
    // Meters are live; ~30 fps is plenty and cheap.
    ui.ctx().request_repaint_after(Duration::from_millis(33));

    egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
        hero(ui);
        ui.add_space(12.0);
        card_row(ui, "shader_row", 2, |i, ui| if i == 0 { source(ui) } else { vrchat(ui) });
        ui.add_space(12.0);
        card_frame().show(ui, |ui| {
            ui.set_width(ui.available_width());
            response(ui);
        });
    });
}

/// On/off, status, live spectrum and output level.
fn hero(ui: &mut egui::Ui) {
    let st = loopback::status();
    card_frame().show(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.horizontal(|ui| {
            let mut on = loopback::ENABLED.load(Ordering::Relaxed);
            if switch(ui, &mut on, "Drive my avatar").changed() {
                loopback::set_enabled(on);
            }
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                let (text, color) = match st.state {
                    State::Live => ("Live", live()),
                    State::Silent => ("Silent", warn()),
                    State::Error => ("Error", bad()),
                    State::Off => ("Off", t().text_muted),
                };
                pill(ui, text, color);
            });
        });
        ui.add_space(14.0);
        spectrum(ui, &loopback::spectrum(), st.state != State::Off);
        ui.add_space(10.0);

        let level = loopback::current_level();
        ui.horizontal(|ui| {
            let src = if st.source.is_empty() { "—".to_string() } else { format!("Listening to {}", st.source) };
            ui.scope(|ui| {
                ui.set_max_width(ui.available_width() - 110.0);
                ui.add(egui::Label::new(label_dim(src)).truncate(true));
            });
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                ui.label(egui::RichText::new(format!("{:.0}%", level * 100.0)).monospace().color(t().text_dim));
                ui.label(overline("OUTPUT"));
            });
        });
        ui.add_space(4.0);
        progress_line(ui, level);

        if st.state != State::Live && !st.detail.is_empty() {
            ui.add_space(10.0);
            let color = match st.state {
                State::Error => bad(),
                State::Silent => warn(),
                _ => t().text_dim,
            };
            ui.label(egui::RichText::new(st.detail).size(13.0).color(color));
        }
    });
}

/// 32 log-spaced bars filling the card width.
fn spectrum(ui: &mut egui::Ui, bins: &[f32; 32], on: bool) {
    let th = t();
    let h = 80.0;
    let (rect, _) = ui.allocate_exact_size(egui::vec2(ui.available_width(), h), egui::Sense::hover());
    let painter = ui.painter_at(rect);
    let gap = 3.0;
    let n = bins.len() as f32;
    let bar_w = ((rect.width() - gap * (n - 1.0)) / n).max(1.0);
    for (i, &v) in bins.iter().enumerate() {
        let v = if on { v.clamp(0.0, 1.0) } else { 0.0 };
        let bh = (v * h).max(3.0);
        let x = rect.left() + i as f32 * (bar_w + gap);
        let bar = egui::Rect::from_min_max(egui::pos2(x, rect.bottom() - bh), egui::pos2(x + bar_w, rect.bottom()));
        let color = if on { mix(th.accent, th.accent_light, v) } else { th.border };
        painter.rect_filled(bar, (bar_w / 2.0).min(3.0), color);
    }
    if bins.iter().all(|v| *v < 0.02) {
        let msg = if on { "Waiting for audio…" } else { "Off" };
        painter.text(rect.center(), egui::Align2::CENTER_CENTER, msg, egui::FontId::proportional(13.0), th.text_muted);
    }
}

/// Where audio comes from.
fn source(ui: &mut egui::Ui) {
    ui.label(overline("SOURCE"));
    ui.add_space(8.0);
    let current = loopback::get_device_id();
    let devices = loopback::devices();
    let device_label = |d: &loopback::AudioDevice| {
        if d.is_default { format!("{}  ·  default", d.name) } else { d.name.clone() }
    };
    let selected = if current.is_empty() {
        AUTO_LABEL.to_string()
    } else {
        devices.iter().find(|d| d.id == current).map(device_label).unwrap_or_else(|| "Unplugged device (using Auto)".into())
    };

    let mut pick = current.clone();
    // ComboBox width excludes the button's own padding.
    let width = ui.available_width() - 2.0 * ui.spacing().button_padding.x;
    egui::ComboBox::from_id_source("shader_source")
        .width(width)
        .selected_text(selected)
        .show_ui(ui, |ui| {
            ui.selectable_value(&mut pick, String::new(), AUTO_LABEL);
            for (header, capture) in [("OUTPUTS", false), ("RECORDING DEVICES", true)] {
                ui.add_space(6.0);
                ui.label(overline(header));
                for d in devices.iter().filter(|d| d.capture == capture) {
                    ui.selectable_value(&mut pick, d.id.clone(), device_label(d));
                }
            }
        });
    if pick != current {
        loopback::set_device_id(&pick);
    }

    ui.add_space(8.0);
    let explain = if current.is_empty() {
        "Follows the app that's playing music — Spotify, your browser, anything — on any output, Voicemeeter included."
    } else if current.starts_with("C:") {
        "Listens to this recording device directly. Use it for a Voicemeeter Out bus that carries only music."
    } else {
        "Everything playing on this output, games and calls included."
    };
    ui.label(egui::RichText::new(explain).size(13.0).color(t().text_dim));
}

/// Whether VRChat is receiving, and how to set the avatar up.
fn vrchat(ui: &mut egui::Ui) {
    ui.label(overline("VRCHAT"));
    ui.add_space(8.0);
    let echo = loopback::feedback_recent(4000);
    ui.horizontal(|ui| {
        let (dot, _) = ui.allocate_exact_size(egui::vec2(10.0, 10.0), egui::Sense::hover());
        ui.painter().circle_filled(dot.center(), 4.5, if echo { live() } else { t().text_muted });
        ui.label(egui::RichText::new(if echo { "Avatar is receiving" } else { "Not receiving" }).strong().color(t().text));
    });
    ui.add_space(4.0);
    if echo {
        ui.horizontal_wrapped(|ui| {
            for key in ["ChocolaAmp", "Bass", "LowMid", "HighMid", "Treble"] {
                if let Some(v) = loopback::feedback_value(&format!("/avatar/parameters/{key}")) {
                    pill(ui, &format!("{key} {v:.2}"), t().accent_light);
                }
            }
        });
    } else {
        ui.label(
            egui::RichText::new("Turn on OSC in VRChat (Action Menu → Options → OSC) and wear an avatar with the Chocola Audio connector.")
                .size(13.0)
                .color(t().text_dim),
        );
    }
    ui.add_space(6.0);
    egui::CollapsingHeader::new(egui::RichText::new("Avatar setup").size(13.0).color(t().text_dim))
        .id_source("shader_setup")
        .show(ui, |ui| {
            for line in [
                "1.  Unity → Tools → Aayuri → Chocola Audio Bridge → Install Connector, then upload.",
                "2.  In AudioLink worlds the world's music takes over; everywhere else Chocola drives it.",
                "3.  Sends ChocolaAmp, audioLink_amplitude/volume, Bass, LowMid, HighMid, Treble.",
            ] {
                ui.label(egui::RichText::new(line).size(12.5).color(t().text_dim));
            }
        });
}

/// Presets, Auto Tune and the sliders behind them.
fn response(ui: &mut egui::Ui) {
    ui.horizontal(|ui| {
        ui.label(overline("RESPONSE"));
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            let mut at = loopback::autotune_on();
            if switch(ui, &mut at, "Auto tune").on_hover_text("Learns the music and keeps every band well driven.").changed() {
                loopback::set_autotune(at);
            }
        });
    });
    ui.add_space(10.0);

    // Presets as chips; an edited, unsaved preset shows as its own chip.
    let mut p = loopback::current_preset();
    let names = loopback::preset_names();
    ui.horizontal_wrapped(|ui| {
        for n in &names {
            if chip(ui, n, *n == p.name).clicked() && *n != p.name {
                loopback::apply_preset_by_name(n);
            }
        }
        if !names.contains(&p.name) {
            chip(ui, &p.name, true);
        }
    });
    p = loopback::current_preset();
    ui.add_space(14.0);

    let bands_now = loopback::band_out();
    let mut edited = false;
    ui.columns(2, |cols| {
        let ui = &mut cols[0];
        // Gutter between the two groups.
        ui.set_max_width(ui.available_width() - 28.0);
        ui.label(overline("FEEL"));
        ui.add_space(6.0);
        edited |= slider_row(ui, "Strength", "How hard the audio drives the shader.", egui::Slider::new(&mut p.gain, 1.0..=10.0).prefix("×").fixed_decimals(2), None);
        edited |= slider_row(ui, "Attack", "How fast it jumps on a beat.", egui::Slider::new(&mut p.attack_ms, 2.0..=200.0).logarithmic(true).suffix(" ms").fixed_decimals(0), None);
        edited |= slider_row(ui, "Release", "How slowly it fades back out.", egui::Slider::new(&mut p.release_ms, 40.0..=1000.0).logarithmic(true).suffix(" ms").fixed_decimals(0), None);

        let ui = &mut cols[1];
        ui.label(overline("BANDS"));
        ui.add_space(6.0);
        let tips = ["Kick and bass, 20–150 Hz.", "Body, 150–400 Hz.", "Vocals and leads, 400–1200 Hz.", "Hats and air, above 1.2 kHz."];
        let values = [&mut p.bass, &mut p.low_mid, &mut p.high_mid, &mut p.treble];
        for (b, v) in values.into_iter().enumerate() {
            let name = ["Bass", "Low mid", "High mid", "Treble"][b];
            edited |= slider_row(ui, name, tips[b], egui::Slider::new(v, 0.0..=2.0).prefix("×").fixed_decimals(2), Some(bands_now[b]));
        }
    });
    if edited {
        loopback::edit_preset_values(&p);
    }

    if loopback::autotune_on() {
        ui.add_space(10.0);
        ui.horizontal(|ui| {
            let (g, m) = loopback::autotune_values();
            if loopback::autotune_locked() {
                pill(ui, "Tuned", live());
            } else {
                pill(ui, "Learning…", warn());
            }
            ui.label(label_dim(format!(
                "strength ×{m:.2} · bass ×{:.2} · low ×{:.2} · high ×{:.2} · treble ×{:.2}",
                g[0], g[1], g[2], g[3]
            )));
            if ui.button("Keep as preset").on_hover_text("Bake what Auto Tune learned into the sliders.").clicked() {
                loopback::bake_autotune();
            }
        });
    }

    ui.add_space(14.0);
    ui.separator();
    ui.add_space(6.0);
    // Save on the left, the destructive Delete parked at the far right.
    ui.horizontal(|ui| {
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            if loopback::is_user_preset(&p.name)
                && ui.button("Delete preset").on_hover_text(format!("Delete “{}”", p.name)).clicked()
            {
                loopback::delete_user_preset(&p.name);
            }
            ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                let mut name = loopback::get_save_name();
                let edit = egui::TextEdit::singleline(&mut name).hint_text("Name this preset").desired_width(200.0);
                if ui.add(edit).changed() {
                    loopback::set_save_name(&name);
                }
                let trimmed = name.trim().to_string();
                if ui.add_enabled(!trimmed.is_empty(), egui::Button::new("Save preset")).clicked() {
                    loopback::save_user_preset(&trimmed, &p);
                    loopback::set_save_name("");
                }
            });
        });
    });
}

/// Label, full-width slider, and optionally a live meter of what's sent.
fn slider_row(ui: &mut egui::Ui, label: &str, tip: &str, slider: egui::Slider, meter: Option<f32>) -> bool {
    ui.horizontal(|ui| {
        ui.allocate_ui_with_layout(egui::vec2(LABEL_W, 22.0), egui::Layout::left_to_right(egui::Align::Center), |ui| {
            ui.set_min_width(LABEL_W);
            ui.label(label_dim(label)).on_hover_text(tip);
        });
        let meter_w = if meter.is_some() { 44.0 } else { 0.0 };
        // Leave room for the slider's value box ("120 ms" + spacing) and the meter.
        ui.spacing_mut().slider_width = (ui.available_width() - 84.0 - meter_w).max(60.0);
        let changed = ui.add(slider).on_hover_text(tip).changed();
        if let Some(v) = meter {
            let (r, resp) = ui.allocate_exact_size(egui::vec2(36.0, 8.0), egui::Sense::hover());
            resp.on_hover_text("What this band is sending right now");
            let painter = ui.painter_at(r);
            painter.rect_filled(r, 4.0, t().accent.gamma_multiply(0.22));
            let mut fill = r;
            fill.set_width(r.width() * v.clamp(0.0, 1.0));
            painter.rect_filled(fill, 3.0, t().accent);
        }
        changed
    })
    .inner
}
