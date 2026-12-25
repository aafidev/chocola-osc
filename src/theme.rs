use eframe::egui::Color32;

const THEME_FILE: &str = ".theme";

/// Named palettes the user can switch between in Appearance.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum ThemeId {
    #[default]
    Chocola,
    Midnight,
    Sakura,
    Matcha,
    Claude,
    Ink,
    Aurora,
    Graphite,
    Paper,
}

impl ThemeId {
    pub const ALL: [ThemeId; 9] = [
        ThemeId::Chocola,
        ThemeId::Midnight,
        ThemeId::Sakura,
        ThemeId::Matcha,
        ThemeId::Claude,
        ThemeId::Ink,
        ThemeId::Aurora,
        ThemeId::Graphite,
        ThemeId::Paper,
    ];

    pub fn name(self) -> &'static str {
        match self {
            ThemeId::Chocola => "Chocola",
            ThemeId::Midnight => "Midnight",
            ThemeId::Sakura => "Sakura",
            ThemeId::Matcha => "Matcha",
            ThemeId::Claude => "Claude",
            ThemeId::Ink => "Ink",
            ThemeId::Aurora => "Aurora",
            ThemeId::Graphite => "Graphite",
            ThemeId::Paper => "Paper",
        }
    }

    pub fn blurb(self) -> &'static str {
        match self {
            ThemeId::Chocola => "Warm cocoa + rose — the house look",
            ThemeId::Midnight => "Deep navy + electric blue",
            ThemeId::Sakura => "Plum night + cherry blossom",
            ThemeId::Matcha => "Forest dark + sage",
            ThemeId::Claude => "Warm charcoal + terracotta",
            ThemeId::Ink => "Near-black + steel blue",
            ThemeId::Aurora => "Deep teal + cyan",
            ThemeId::Graphite => "Neutral gray — easiest to scan",
            ThemeId::Paper => "Daylight paper",
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            ThemeId::Chocola => "chocola",
            ThemeId::Midnight => "midnight",
            ThemeId::Sakura => "sakura",
            ThemeId::Matcha => "matcha",
            ThemeId::Claude => "claude",
            ThemeId::Ink => "ink",
            ThemeId::Aurora => "aurora",
            ThemeId::Graphite => "graphite",
            ThemeId::Paper => "paper",
        }
    }

    pub fn from_key(s: &str) -> Self {
        match s.trim().to_ascii_lowercase().as_str() {
            "midnight" => ThemeId::Midnight,
            "sakura" => ThemeId::Sakura,
            "matcha" => ThemeId::Matcha,
            "claude" => ThemeId::Claude,
            "ink" => ThemeId::Ink,
            "aurora" => ThemeId::Aurora,
            "graphite" => ThemeId::Graphite,
            "paper" => ThemeId::Paper,
            _ => ThemeId::Chocola,
        }
    }

    pub fn load_saved() -> Self {
        let path = crate::secrets::app_dir().join("theme.txt");
        std::fs::read_to_string(&path)
            .ok()
            .or_else(|| std::fs::read_to_string(THEME_FILE).ok())
            .map(|s| ThemeId::from_key(&s))
            .unwrap_or(ThemeId::Chocola)
    }

    pub fn save(self) {
        let dir = crate::secrets::app_dir();
        let _ = std::fs::create_dir_all(&dir);
        let _ = std::fs::write(dir.join("theme.txt"), self.as_str());
    }

    pub fn colors(self) -> Theme {
        match self {
            ThemeId::Chocola => Theme {
                bg: rgb(28, 20, 18),
                chrome: rgb(20, 14, 13),
                content: rgb(32, 23, 21),
                card: rgb(52, 36, 32),
                accent: rgb(232, 140, 160),
                accent_light: rgb(255, 186, 196),
                accent_dim: rgb(96, 48, 58),
                text: rgb(250, 240, 232),
                text_dim: rgb(186, 158, 148),
                text_muted: rgb(122, 96, 90),
                border: rgb(82, 56, 50),
            },
            ThemeId::Midnight => Theme {
                bg: rgb(20, 20, 35),
                chrome: rgb(13, 13, 24),
                content: rgb(18, 18, 32),
                card: rgb(32, 32, 55),
                accent: rgb(100, 160, 255),
                accent_light: rgb(140, 185, 255),
                accent_dim: rgb(38, 78, 170),
                text: rgb(230, 230, 250),
                text_dim: rgb(140, 150, 190),
                text_muted: rgb(75, 85, 130),
                border: rgb(50, 50, 80),
            },
            ThemeId::Sakura => Theme {
                bg: rgb(26, 16, 26),
                chrome: rgb(18, 12, 20),
                content: rgb(30, 18, 28),
                card: rgb(52, 28, 46),
                accent: rgb(255, 130, 178),
                accent_light: rgb(255, 176, 204),
                accent_dim: rgb(110, 42, 78),
                text: rgb(255, 236, 244),
                text_dim: rgb(196, 150, 174),
                text_muted: rgb(130, 90, 112),
                border: rgb(92, 48, 74),
            },
            ThemeId::Matcha => Theme {
                bg: rgb(16, 24, 20),
                chrome: rgb(12, 18, 15),
                content: rgb(18, 28, 22),
                card: rgb(28, 46, 36),
                accent: rgb(142, 196, 128),
                accent_light: rgb(180, 220, 164),
                accent_dim: rgb(36, 78, 48),
                text: rgb(232, 244, 232),
                text_dim: rgb(148, 176, 154),
                text_muted: rgb(90, 118, 98),
                border: rgb(48, 74, 56),
            },
            ThemeId::Claude => Theme {
                bg: rgb(28, 26, 24),
                chrome: rgb(20, 19, 17),
                content: rgb(32, 30, 27),
                card: rgb(44, 41, 37),
                accent: rgb(217, 119, 87),
                accent_light: rgb(232, 156, 122),
                accent_dim: rgb(96, 52, 38),
                text: rgb(237, 232, 224),
                text_dim: rgb(168, 160, 148),
                text_muted: rgb(112, 106, 96),
                border: rgb(68, 62, 54),
            },
            ThemeId::Ink => Theme {
                bg: rgb(12, 14, 18),
                chrome: rgb(8, 10, 14),
                content: rgb(16, 18, 24),
                card: rgb(26, 30, 38),
                accent: rgb(126, 168, 220),
                accent_light: rgb(168, 198, 236),
                accent_dim: rgb(36, 58, 88),
                text: rgb(232, 236, 242),
                text_dim: rgb(156, 166, 182),
                text_muted: rgb(98, 108, 124),
                border: rgb(42, 48, 60),
            },
            ThemeId::Aurora => Theme {
                bg: rgb(8, 18, 20),
                chrome: rgb(6, 14, 16),
                content: rgb(12, 24, 26),
                card: rgb(18, 36, 38),
                accent: rgb(64, 210, 196),
                accent_light: rgb(140, 232, 220),
                accent_dim: rgb(18, 72, 68),
                text: rgb(226, 244, 240),
                text_dim: rgb(140, 176, 170),
                text_muted: rgb(86, 118, 114),
                border: rgb(32, 64, 62),
            },
            ThemeId::Graphite => Theme {
                bg: rgb(22, 22, 24),
                chrome: rgb(16, 16, 18),
                content: rgb(28, 28, 30),
                card: rgb(38, 38, 42),
                accent: rgb(210, 210, 216),
                accent_light: rgb(236, 236, 240),
                accent_dim: rgb(58, 58, 64),
                text: rgb(236, 236, 238),
                text_dim: rgb(168, 168, 174),
                text_muted: rgb(112, 112, 118),
                border: rgb(58, 58, 64),
            },
            ThemeId::Paper => Theme {
                bg: rgb(244, 241, 236),
                chrome: rgb(255, 252, 248),
                content: rgb(250, 247, 242),
                card: rgb(255, 255, 255),
                accent: rgb(168, 64, 84),
                accent_light: rgb(132, 40, 60),
                accent_dim: rgb(255, 226, 230),
                text: rgb(32, 28, 26),
                text_dim: rgb(82, 74, 68),
                text_muted: rgb(128, 118, 110),
                border: rgb(220, 212, 204),
            },
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Theme {
    pub bg: Color32,
    pub chrome: Color32,
    pub content: Color32,
    pub card: Color32,
    pub accent: Color32,
    pub accent_light: Color32,
    pub accent_dim: Color32,
    pub text: Color32,
    pub text_dim: Color32,
    pub text_muted: Color32,
    pub border: Color32,
}

const fn rgb(r: u8, g: u8, b: u8) -> Color32 {
    Color32::from_rgb(r, g, b)
}

impl Theme {
    /// Blend every colour from `self` toward `to` (`t` 0..=1), for theme fades.
    pub fn lerp(&self, to: &Theme, t: f32) -> Theme {
        let mix = |a: Color32, b: Color32| {
            let ch = |x: u8, y: u8| eframe::egui::lerp(x as f32..=y as f32, t).round() as u8;
            Color32::from_rgba_unmultiplied(ch(a.r(), b.r()), ch(a.g(), b.g()), ch(a.b(), b.b()), ch(a.a(), b.a()))
        };
        Theme {
            bg: mix(self.bg, to.bg),
            chrome: mix(self.chrome, to.chrome),
            content: mix(self.content, to.content),
            card: mix(self.card, to.card),
            accent: mix(self.accent, to.accent),
            accent_light: mix(self.accent_light, to.accent_light),
            accent_dim: mix(self.accent_dim, to.accent_dim),
            text: mix(self.text, to.text),
            text_dim: mix(self.text_dim, to.text_dim),
            text_muted: mix(self.text_muted, to.text_muted),
            border: mix(self.border, to.border),
        }
    }

    pub fn card_frame(&self) -> eframe::egui::Frame {
        eframe::egui::Frame::none()
            .fill(self.card)
            .rounding(eframe::egui::Rounding::same(14.0))
            .inner_margin(eframe::egui::Margin::same(16.0))
            .stroke(eframe::egui::Stroke::new(1.0, self.border))
            .shadow(eframe::epaint::Shadow {
                offset: eframe::egui::vec2(0.0, 2.0),
                blur: 12.0,
                spread: 0.0,
                color: Color32::from_black_alpha(if self.is_light() { 18 } else { 48 }),
            })
    }

    pub fn is_light(&self) -> bool {
        let c = self.bg;
        (c.r() as u32 * 299 + c.g() as u32 * 587 + c.b() as u32 * 114) / 1000 > 140
    }

    /// Match the native Windows 11 title bar to the palette (caption, text,
    /// border, dark mode). Older Windows ignores the colour attributes.
    #[cfg(windows)]
    pub fn apply_titlebar(&self, frame: &eframe::Frame) {
        use raw_window_handle::{HasWindowHandle, RawWindowHandle};
        use windows::Win32::Foundation::HWND;
        use windows::Win32::Graphics::Dwm::{
            DwmSetWindowAttribute, DWMWA_BORDER_COLOR, DWMWA_CAPTION_COLOR,
            DWMWA_TEXT_COLOR, DWMWA_USE_IMMERSIVE_DARK_MODE,
        };
        let Ok(handle) = frame.window_handle() else { return };
        let RawWindowHandle::Win32(w) = handle.as_raw() else { return };
        let hwnd = HWND(w.hwnd.get());
        let colorref = |c: Color32| c.r() as u32 | (c.g() as u32) << 8 | (c.b() as u32) << 16;
        let dark: i32 = if self.is_light() { 0 } else { 1 };
        let caption = colorref(self.chrome);
        let text = colorref(self.text);
        let border = colorref(self.border);
        let size = std::mem::size_of::<u32>() as u32;
        unsafe {
            let _ = DwmSetWindowAttribute(hwnd, DWMWA_USE_IMMERSIVE_DARK_MODE, &dark as *const _ as _, size);
            let _ = DwmSetWindowAttribute(hwnd, DWMWA_CAPTION_COLOR, &caption as *const _ as _, size);
            let _ = DwmSetWindowAttribute(hwnd, DWMWA_TEXT_COLOR, &text as *const _ as _, size);
            let _ = DwmSetWindowAttribute(hwnd, DWMWA_BORDER_COLOR, &border as *const _ as _, size);
        }
    }

    pub fn apply_visuals(&self, ctx: &eframe::egui::Context) {
        use eframe::egui::{Rounding, Stroke, Visuals};
        let mut visuals = if self.is_light() { Visuals::light() } else { Visuals::dark() };
        visuals.window_fill = self.bg;
        visuals.panel_fill = self.bg;
        visuals.extreme_bg_color = self.chrome;
        visuals.faint_bg_color = self.card;
        visuals.window_rounding = Rounding::same(14.0);
        visuals.window_stroke = Stroke::new(1.0, self.border);
        visuals.window_shadow = eframe::epaint::Shadow {
            offset: eframe::egui::vec2(0.0, 12.0),
            blur: 32.0,
            spread: 0.0,
            color: eframe::egui::Color32::from_black_alpha(if self.is_light() { 40 } else { 110 }),
        };
        visuals.popup_shadow = visuals.window_shadow;
        visuals.menu_rounding = Rounding::same(10.0);
        visuals.hyperlink_color = self.accent_light;
        visuals.selection.bg_fill = self.accent_dim;
        visuals.selection.stroke = Stroke::new(1.0, self.accent);
        visuals.slider_trailing_fill = true;
        visuals.interact_cursor = Some(eframe::egui::CursorIcon::PointingHand);

        let round = Rounding::same(8.0);
        let widget = |fill, weak, fg, stroke_w: f32, stroke_c, expansion: f32| {
            eframe::egui::style::WidgetVisuals {
                bg_fill: fill,
                weak_bg_fill: weak,
                bg_stroke: Stroke::new(stroke_w, stroke_c),
                rounding: round,
                fg_stroke: Stroke::new(1.0, fg),
                expansion,
            }
        };
        visuals.widgets.noninteractive = widget(
            self.content,
            self.content,
            self.text,
            1.0,
            self.border,
            0.0,
        );
        // bg_fill paints slider rails / checkbox wells: must contrast with the
        // card they sit on. Buttons use weak_bg_fill.
        visuals.widgets.inactive = widget(
            self.border,
            self.card,
            self.text_dim,
            1.0,
            self.border,
            0.0,
        );
        visuals.widgets.hovered = widget(
            self.accent_dim,
            self.accent_dim,
            self.text,
            1.0,
            self.accent,
            0.5,
        );
        visuals.widgets.active = widget(
            self.accent,
            self.accent,
            self.chrome,
            0.0,
            self.accent,
            0.0,
        );
        visuals.widgets.open = visuals.widgets.hovered;
        visuals.override_text_color = Some(self.text);
        ctx.set_visuals(visuals);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lerp_hits_both_ends_and_midpoint() {
        let (a, b) = (ThemeId::ALL[0].colors(), ThemeId::ALL[1].colors());
        assert_eq!(a.lerp(&b, 0.0), a);
        assert_eq!(a.lerp(&b, 1.0), b);
        let mid = a.lerp(&b, 0.5).bg;
        let between = |x: u8, y: u8, m: u8| x.min(y) <= m && m <= x.max(y);
        assert!(between(a.bg.r(), b.bg.r(), mid.r()) && between(a.bg.g(), b.bg.g(), mid.g()));
    }
}
