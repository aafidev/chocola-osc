//! Desktop type scale + widget metrics for the modern look.
//!
//! Applied every frame (style writes are cheap — only the first frame pays a
//! font rebuild). Sizes favor readability: body 15px, buttons 15px, headings
//! 22px (section headings carry their own 24px RichText).

use eframe::egui;

pub fn apply(ctx: &egui::Context) {
    let mut style = (*ctx.style()).clone();
    style.animation_time = 0.14;
    style.text_styles.insert(
        egui::TextStyle::Heading,
        egui::FontId::proportional(22.0),
    );
    style.text_styles.insert(
        egui::TextStyle::Body,
        egui::FontId::proportional(15.0),
    );
    style.text_styles.insert(
        egui::TextStyle::Button,
        egui::FontId::proportional(14.0),
    );
    style.text_styles.insert(
        egui::TextStyle::Small,
        egui::FontId::proportional(12.0),
    );
    style.spacing.item_spacing = egui::vec2(10.0, 8.0);
    style.spacing.button_padding = egui::vec2(12.0, 6.0);
    style.spacing.window_margin = egui::Margin::same(16.0);
    style.spacing.menu_margin = egui::Margin::same(8.0);
    style.spacing.interact_size = egui::vec2(40.0, 22.0);
    ctx.set_style(style);
}
