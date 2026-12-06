//! Shader Audio page: drive the avatar's audio-reactive shader from what
//! you're listening to. A hero card (on/off, status, live spectrum), the
//! source picker and VRChat link side by side, then how it responds.

use std::sync::atomic::Ordering;
use std::time::Duration;

use eframe::egui;

use super::*;
use crate::loopback::{self, State};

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
/// Below this content width, side-by-side groups stack into one column.
const TWO_COLUMN_MIN: f32 = 820.0;
/// Gap between cards.
const CARD_GAP: f32 = 16.0;

pub(super) fn page(ui: &mut egui::Ui) {
    page_header(ui, MenuSection::ShaderAudio, "Makes your avatar's shader react to the music you're playing.");
    // Meters are live; ~30 fps is plenty and cheap.
    ui.ctx().request_repaint_after(Duration::from_millis(33));

    egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
        hero(ui);
        ui.add_space(CARD_GAP);
        if ui.available_width() >= TWO_COLUMN_MIN {
            ui.spacing_mut().item_spacing.x = CARD_GAP;
            card_row(ui, "shader_row", 2, |i, ui| if i == 0 { source(ui) } else { vrchat(ui) });
        } else {
            card(ui, source);
            ui.add_space(CARD_GAP);
            card(ui, vrchat);
        }
        ui.add_space(CARD_GAP);
        card(ui, response);
        ui.add_space(CARD_GAP);
    });
}

/// Full-width card.
fn card(ui: &mut egui::Ui, add: impl FnOnce(&mut egui::Ui)) {
    card_frame().show(ui, |ui| {
        ui.set_width(ui.available_width());
        add(ui);
    });
}

/// On/off, status, live spectrum, output level, and the fix when it's quiet.
fn hero(ui: &mut egui::Ui) {
    let st = loopback::status();
    let th = t();
    card_frame().show(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.horizontal(|ui| {
            let mut on = loopback::ENABLED.load(Ordering::Relaxed);
            if switch(ui, &mut on, "Drive my avatar").changed() {
                loopback::set_enabled(on);
            }
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                let (text, color) = match st.state {
                    State::Live => ("●  Live", live()),
                    State::Silent => ("●  No signal", warn()),
                    State::Error => ("●  Error", bad()),
                    State::Off => ("Off", th.text_muted),
                };
                pill(ui, text, color);
            });
        });
        ui.add_space(16.0);
        spectrum(ui, &loopback::spectrum(), st.state);
        ui.add_space(14.0);

        // Source on the left, big output level on the right.
        let level = loopback::current_level();
        ui.horizontal(|ui| {
            ui.vertical(|ui| {
                ui.label(overline("LISTENING TO"));
                ui.add_space(2.0);
                let src = if st.source.is_empty() { "Nothing yet".to_string() } else { st.source.clone() };
                ui.scope(|ui| {
                    ui.set_max_width((ui.available_width() - 120.0).max(80.0));
                    let text = egui::RichText::new(format!("{}  {}", MenuSection::ShaderAudio.icon(), src)).size(15.0).color(th.text);
                    ui.add(egui::Label::new(text).truncate(true));
                });
            });
            ui.with_layout(egui::Layout::top_down(egui::Align::Max), |ui| {
                ui.label(overline("OUTPUT"));
                ui.label(
                    egui::RichText::new(format!("{:.0}%", level * 100.0))
                        .size(22.0)
                        .strong()
                        .color(if st.state == State::Live { th.text } else { th.text_muted }),
                );
            });
        });
        ui.add_space(8.0);
        progress_line(ui, level);

        // The callout slot is always the same size while capturing, so signal
        // coming and going never shifts anything below this card.
        if st.state != State::Off {
            ui.add_space(14.0);
            let show = matches!(st.state, State::Silent | State::Error) && !st.detail.is_empty();
            let (rect, _) = ui.allocate_exact_size(
                egui::vec2(ui.available_width(), CALLOUT_H),
                egui::Sense::hover(),
            );
            if show {
                callout(ui, rect, &st);
            }
        }
    });
}

/// Tinted strip that says what's wrong and offers the fix as a button.
/// Painted into a fixed rect — one content line, whatever the state — so the
/// hero card never changes size when the signal comes and goes.
const CALLOUT_H: f32 = 50.0;

fn callout(ui: &mut egui::Ui, rect: egui::Rect, st: &loopback::Status) {
    let color = if st.state == State::Error { bad() } else { warn() };
    let on_device = !loopback::get_device_id().is_empty();
    ui.painter_at(rect).rect(
        rect.shrink(0.5),
        10.0,
        color.gamma_multiply(0.10),
        egui::Stroke::new(1.0, color.gamma_multiply(0.35)),
    );

    let icon_x = rect.left() + 14.0;
    ui.painter_at(rect).text(
        egui::pos2(icon_x, rect.center().y),
        egui::Align2::LEFT_CENTER,
        "\u{F0026}",
        egui::FontId::proportional(18.0),
        color,
    );

    // The button owns the right edge; the message truncates to one line.
    let right = if on_device { rect.right() - 120.0 } else { rect.right() - 12.0 };
    let text_left = icon_x + 26.0;
    if right - text_left > 40.0 {
        let label = egui::Rect::from_min_max(
            egui::pos2(text_left, rect.center().y - 10.0),
            egui::pos2(right, rect.center().y + 10.0),
        );
        ui.put(
            label,
            egui::Label::new(egui::RichText::new(&st.detail).size(13.0).color(t().text))
                .truncate(true)
                .selectable(false),
        );
    }
    if on_device {
        let btn_rect = egui::Rect::from_min_max(
            egui::pos2(rect.right() - 108.0, rect.center().y - 15.0),
            egui::pos2(rect.right() - 12.0, rect.center().y + 15.0),
        );
        let btn = egui::Button::new(egui::RichText::new("Use Auto").strong().color(t().chrome))
            .fill(t().accent)
            .rounding(8.0);
        if ui.put(btn_rect, btn)
            .on_hover_cursor(egui::CursorIcon::PointingHand)
            .clicked()
        {
            loopback::set_device_id("");
        }
    }
}

/// Mirrored bars around a centre line with a soft reflection. With no
/// signal the bars breathe gently so the card never looks dead.
fn spectrum(ui: &mut egui::Ui, bins: &[f32; 32], state: State) {
    let th = t();
    let h = 88.0;
    let (rect, _) = ui.allocate_exact_size(egui::vec2(ui.available_width(), h), egui::Sense::hover());
    let painter = ui.painter_at(rect);
    let time = ui.input(|i| i.time) as f32;
    let idle = bins.iter().all(|v| *v < 0.02);
    let gap = 4.0;
    let n = bins.len() as f32;
    let bar_w = ((rect.width() - gap * (n - 1.0)) / n).max(2.0);
    let mid = rect.top() + h * 0.62;
    let up = mid - rect.top();
    let down = rect.bottom() - mid;
    for (i, &v) in bins.iter().enumerate() {
        let (v, color) = match state {
            State::Off => (0.04, th.border),
            _ if idle => {
                // A slow wave travelling across a bell-shaped envelope.
                let envelope = (std::f32::consts::PI * (i as f32 + 0.5) / n).sin();
                let wave = 0.5 + 0.5 * (time * 2.2 - i as f32 * 0.35).sin();
                (0.06 + 0.26 * envelope * wave, th.accent.gamma_multiply(0.4))
            }
            _ => {
                let v = v.clamp(0.0, 1.0);
                (v.max(0.04), mix(th.accent, th.accent_light, v))
            }
        };
        let x = rect.left() + i as f32 * (bar_w + gap);
        let r = (bar_w / 2.0).min(4.0);
        let top = egui::Rect::from_min_max(egui::pos2(x, mid - v * up), egui::pos2(x + bar_w, mid - 1.0));
        painter.rect_filled(top, r, color);
        let reflection = egui::Rect::from_min_max(egui::pos2(x, mid + 1.0), egui::pos2(x + bar_w, mid + 1.0 + v * down * 0.8));
        painter.rect_filled(reflection, r, color.gamma_multiply(0.22));
    }
}

/// One choice in a radio-style list of large tiles.
fn option_tile(ui: &mut egui::Ui, selected: bool, title: &str, subtitle: &str) -> egui::Response {
    let th = t();
    let (rect, resp) = ui.allocate_exact_size(egui::vec2(ui.available_width(), 58.0), egui::Sense::click());
    let resp = resp.on_hover_cursor(egui::CursorIcon::PointingHand);
    let hover = ease(ui, resp.id.with("hover"), if resp.hovered() { 1.0 } else { 0.0 });
    let painter = ui.painter_at(rect);
    let fill = if selected { th.accent.gamma_multiply(0.14) } else { mix(th.card, th.border, 0.25 + hover * 0.35) };
    let stroke = if selected { th.accent } else { th.border };
    painter.rect(rect.shrink(0.5), 10.0, fill, egui::Stroke::new(if selected { 1.5 } else { 1.0 }, stroke));
    // Radio dot.
    let c = egui::pos2(rect.left() + 22.0, rect.center().y);
    painter.circle_stroke(c, 8.0, egui::Stroke::new(1.5, if selected { th.accent } else { th.text_muted }));
    if selected {
        painter.circle_filled(c, 4.5, th.accent);
    }
    let x = rect.left() + 42.0;
    painter.text(egui::pos2(x, rect.center().y - 9.0), egui::Align2::LEFT_CENTER, title, egui::FontId::proportional(14.5), th.text);
    painter.text(egui::pos2(x, rect.center().y + 10.0), egui::Align2::LEFT_CENTER, subtitle, egui::FontId::proportional(12.5), th.text_dim);
    resp
}

/// Where audio comes from: Auto, or one specific device.
fn source(ui: &mut egui::Ui) {
    ui.label(overline("SOURCE"));
    ui.add_space(8.0);
    let current = loopback::get_device_id();
    // "Pick a device" stays open while choosing, before any device is set.
    let manual_id = egui::Id::new("shader_source_manual");
    let mut manual = !current.is_empty() || ui.data(|d| d.get_temp(manual_id).unwrap_or(false));

    if option_tile(ui, !manual, "Auto", "Follows whatever app is playing music").clicked() {
        manual = false;
        if !current.is_empty() {
            loopback::set_device_id("");
        }
    }
    ui.add_space(8.0);
    if option_tile(ui, manual, "A specific device", "An output or a recording device").clicked() {
        manual = true;
    }
    ui.data_mut(|d| d.insert_temp(manual_id, manual));

    if manual {
        ui.add_space(10.0);
        let devices = loopback::devices();
        let device_label = |d: &loopback::AudioDevice| {
            if d.is_default { format!("{}  ·  default", d.name) } else { d.name.clone() }
        };
        let selected = if current.is_empty() {
            "Choose a device…".to_string()
        } else {
            devices.iter().find(|d| d.id == current).map(device_label).unwrap_or_else(|| "Unplugged — using Auto".into())
        };
        let mut pick = current.clone();
        // ComboBox width excludes the button's own padding.
        let width = ui.available_width() - 2.0 * ui.spacing().button_padding.x;
        egui::ComboBox::from_id_source("shader_source")
            .width(width)
            .height(360.0)
            .selected_text(selected)
            .show_ui(ui, |ui| {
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
        ui.add_space(6.0);
        let explain = if current.starts_with("C:") {
            "Recording devices are heard directly — handy for a Voicemeeter Out bus that carries only music."
        } else {
            "Outputs include everything playing on them — games and calls too."
        };
        ui.label(egui::RichText::new(explain).size(12.5).color(t().text_dim));
    }
}

/// Whether VRChat is receiving, and how to set the avatar up.
fn vrchat(ui: &mut egui::Ui) {
    ui.label(overline("VRCHAT"));
    ui.add_space(10.0);
    let echo = loopback::feedback_recent(4000);
    let (status, status_color) = if echo {
        ("●  Avatar is receiving", live())
    } else {
        ("●  Not connected", t().text_muted)
    };
    pill(ui, status, status_color);
    ui.add_space(8.0);
    // All five pills are always drawn — "—" until the avatar echoes — so the
    // page never shifts when the connection comes and goes.
    ui.horizontal_wrapped(|ui| {
        for key in ["ChocolaAmp", "Bass", "LowMid", "HighMid", "Treble"] {
            let label = match loopback::feedback_value(&format!("/avatar/parameters/{key}")) {
                Some(v) if echo => format!("{key} {v:.2}"),
                _ => format!("{key} —"),
            };
            let color = if echo { t().accent_light } else { t().text_muted };
            pill(ui, &label, color);
        }
    });
    ui.add_space(12.0);
    install_shader(ui);
    ui.add_space(6.0);
    egui::CollapsingHeader::new(egui::RichText::new("Avatar setup").size(13.0).color(t().text_dim))
        .id_source("shader_setup")
        .show(ui, |ui| {
            for line in [
                "1.  Turn on OSC in VRChat (Action Menu → Options → OSC → Enabled) and wear an avatar with the Chocola Audio connector.",
                "2.  Pick your avatar project with the button above, then press Install in Unity.",
                "3.  Unity → Tools → Aayuri → Chocola Audio Bridge → Install Connector, then upload.",
                "4.  In AudioLink worlds the world's music takes over; everywhere else Chocola drives it.",
                "5.  Sends ChocolaAmp, audioLink_amplitude/volume, Bass, LowMid, HighMid, Treble.",
            ] {
                ui.label(egui::RichText::new(line).size(12.5).color(t().text_dim));
            }
        });
}

/// Downloads the latest signed Perplexity shader + setup script and opens
/// Unity's import window for it.
fn install_shader(ui: &mut egui::Ui) {
    use crate::shader_package::{self, Status};
    let status = shader_package::status();
    let busy = matches!(status, Status::Busy(_));
    if busy {
        ui.ctx().request_repaint_after(Duration::from_millis(200));
    }
    ui.horizontal(|ui| {
        let label = if busy { "Installing…" } else { "Install in Unity" };
        let btn = egui::Button::new(egui::RichText::new(label).strong().color(t().chrome))
            .fill(t().accent)
            .rounding(8.0)
            .min_size(egui::vec2(132.0, 30.0));
        if ui
            .add_enabled(!busy, btn)
            .on_hover_text("Downloads the latest Perplexity shader and the Chocola Audio Bridge, checks they're signed, and opens Unity's import window.")
            .on_hover_cursor(egui::CursorIcon::PointingHand)
            .clicked()
        {
            shader_package::start();
        }
        ui.add_space(6.0);
        // The project the shader gets installed into. Picked once, then
        // remembered in %APPDATA%\Chocola\unity_project.txt.
        let project = shader_package::project();
        let pick_label = match &project {
            Some(p) => p
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_else(|| "project".to_string()),
            None => "Choose project…".to_string(),
        };
        let pick_tip = match &project {
            Some(_) => "Change which Unity project the shader installs into.",
            None => "Pick your avatar's Unity project; Chocola remembers it.",
        };
        if ui
            .add_enabled(
                !busy,
                egui::Button::new(egui::RichText::new(pick_label).size(12.5).color(t().chrome))
                    .rounding(8.0),
            )
            .on_hover_text(pick_tip)
            .on_hover_cursor(egui::CursorIcon::PointingHand)
            .clicked()
        {
            let mut dialog = rfd::FileDialog::new().set_title("Choose your avatar project");
            if let Some(parent) = project.as_ref().and_then(|p| p.parent()) {
                dialog = dialog.set_directory(parent);
            }
            if let Some(path) = dialog.pick_folder() {
                if let Err(e) = shader_package::set_project(&path) {
                    shader_package::set_status(Status::Failed(e));
                }
            }
        }
        let (text, color) = match &status {
            Status::Idle => ("Get the shader and setup script for your avatar project.".to_string(), t().text_dim),
            Status::Busy(m) => (m.clone(), t().text_dim),
            Status::Done(m) => (m.clone(), live()),
            Status::Failed(m) => (m.clone(), bad()),
        };
        ui.add(egui::Label::new(egui::RichText::new(text).size(12.5).color(color)).wrap(true));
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
        ui.spacing_mut().item_spacing = egui::vec2(8.0, 8.0);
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
    if ui.available_width() >= TWO_COLUMN_MIN - 40.0 {
        ui.columns(2, |cols| {
            // Gutter between the two groups.
            cols[0].set_max_width(cols[0].available_width() - 28.0);
            edited |= feel(&mut cols[0], &mut p);
            edited |= bands(&mut cols[1], &mut p, bands_now);
        });
    } else {
        edited |= feel(ui, &mut p);
        ui.add_space(14.0);
        edited |= bands(ui, &mut p, bands_now);
    }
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

/// Strength, attack and release sliders. True when one changed.
fn feel(ui: &mut egui::Ui, p: &mut loopback::AudioPreset) -> bool {
    ui.label(overline("FEEL"));
    ui.add_space(6.0);
    let mut edited = false;
    edited |= slider_row(ui, "Strength", "How hard the audio drives the shader.", egui::Slider::new(&mut p.gain, 1.0..=10.0).prefix("×").fixed_decimals(2), None);
    edited |= slider_row(ui, "Attack", "How fast it jumps on a beat.", egui::Slider::new(&mut p.attack_ms, 2.0..=200.0).logarithmic(true).suffix(" ms").fixed_decimals(0), None);
    edited |= slider_row(ui, "Release", "How slowly it fades back out.", egui::Slider::new(&mut p.release_ms, 40.0..=1000.0).logarithmic(true).suffix(" ms").fixed_decimals(0), None);
    edited
}

/// Per-band gain sliders with live meters. True when one changed.
fn bands(ui: &mut egui::Ui, p: &mut loopback::AudioPreset, now: [f32; 4]) -> bool {
    ui.label(overline("BANDS"));
    ui.add_space(6.0);
    let rows = [
        ("Bass", "Kick and bass, 20–150 Hz.", &mut p.bass),
        ("Low mid", "Body, 150–400 Hz.", &mut p.low_mid),
        ("High mid", "Vocals and leads, 400–1200 Hz.", &mut p.high_mid),
        ("Treble", "Hats and air, above 1.2 kHz.", &mut p.treble),
    ];
    let mut edited = false;
    for (b, (name, tip, v)) in rows.into_iter().enumerate() {
        edited |= slider_row(ui, name, tip, egui::Slider::new(v, 0.0..=2.0).prefix("×").fixed_decimals(2), Some(now[b]));
    }
    edited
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
            // Live meter of what this band sends; hidden while nothing plays.
            let (r, resp) = ui.allocate_exact_size(egui::vec2(36.0, 8.0), egui::Sense::hover());
            if v > 0.005 {
                resp.on_hover_text("What this band is sending right now");
                let painter = ui.painter_at(r);
                painter.rect_filled(r, 4.0, t().accent.gamma_multiply(0.22));
                let mut fill = r;
                fill.set_width(r.width() * v.clamp(0.0, 1.0));
                painter.rect_filled(fill, 3.0, t().accent);
            }
        }
        changed
    })
    .inner
}
