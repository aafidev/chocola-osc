//! Desktop type scale + widget metrics for the modern look.
//!
//! Applied every frame (style writes are cheap — only the first frame pays a
//! font rebuild). Sizes favor readability: body 15px, buttons 15px, headings
//! 22px (section headings carry their own 24px RichText).

use eframe::egui;

pub fn apply(ctx: &egui::Context) {
    let mut style = (*ctx.style()).clone();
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
        egui::FontId::proportional(15.0),
    );
    style.spacing.item_spacing = egui::vec2(10.0, 7.0);
    style.spacing.button_padding = egui::vec2(10.0, 5.0);
    style.spacing.window_margin = egui::Margin::same(14.0);
    style.spacing.menu_margin = egui::Margin::same(8.0);
    ctx.set_style(style);
}
