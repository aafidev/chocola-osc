use eframe::egui::Color32;

const THEME_FILE: &str = ".theme";

/// Named palettes the user can switch between in Appearance.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ThemeId {
    Chocola,
    Midnight,
    Sakura,
    Matcha,
    Claude,
}

impl ThemeId {
    pub const ALL: [ThemeId; 5] = [
        ThemeId::Chocola,
        ThemeId::Midnight,
        ThemeId::Sakura,
        ThemeId::Matcha,
        ThemeId::Claude,
    ];

    pub fn name(self) -> &'static str {
        match self {
            ThemeId::Chocola => "Chocola",
            ThemeId::Midnight => "Midnight",
            ThemeId::Sakura => "Sakura",
            ThemeId::Matcha => "Matcha",
            ThemeId::Claude => "Claude",
        }
    }

    pub fn blurb(self) -> &'static str {
        match self {
            ThemeId::Chocola => "Warm cocoa + rose — the house look",
            ThemeId::Midnight => "Deep navy + electric blue",
            ThemeId::Sakura => "Plum night + cherry blossom",
            ThemeId::Matcha => "Forest dark + sage",
            ThemeId::Claude => "Warm charcoal + terracotta",
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            ThemeId::Chocola => "chocola",
            ThemeId::Midnight => "midnight",
            ThemeId::Sakura => "sakura",
            ThemeId::Matcha => "matcha",
            ThemeId::Claude => "claude",
        }
    }

    pub fn from_key(s: &str) -> Self {
        match s.trim().to_ascii_lowercase().as_str() {
            "midnight" => ThemeId::Midnight,
            "sakura" => ThemeId::Sakura,
            "matcha" => ThemeId::Matcha,
            "claude" => ThemeId::Claude,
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
        }
    }
}

#[derive(Clone, Copy, Debug)]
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
    pub fn card_frame(&self) -> eframe::egui::Frame {
        eframe::egui::Frame::none()
            .fill(self.card)
            .rounding(eframe::egui::Rounding::same(12.0))
            .inner_margin(eframe::egui::Margin::same(16.0))
            .stroke(eframe::egui::Stroke::new(1.0, self.border))
    }

    pub fn apply_visuals(&self, ctx: &eframe::egui::Context) {
        let mut visuals = eframe::egui::Visuals::dark();
        visuals.window_fill = self.bg;
        visuals.panel_fill = self.bg;
        visuals.extreme_bg_color = self.chrome;
        visuals.faint_bg_color = self.card;
        visuals.window_rounding = eframe::egui::Rounding::same(12.0);
        visuals.window_stroke = eframe::egui::Stroke::new(1.0, self.border);
        visuals.menu_rounding = eframe::egui::Rounding::same(10.0);
        visuals.widgets.noninteractive.bg_fill = self.content;
        visuals.widgets.noninteractive.fg_stroke = eframe::egui::Stroke::new(1.0, self.text);
        visuals.widgets.noninteractive.bg_stroke = eframe::egui::Stroke::new(1.0, self.border);
        visuals.widgets.inactive.bg_fill = self.card;
        visuals.widgets.inactive.weak_bg_fill = self.card;
        visuals.widgets.inactive.fg_stroke = eframe::egui::Stroke::new(1.0, self.text_dim);
        visuals.widgets.hovered.bg_fill = self.accent_dim;
        visuals.widgets.hovered.weak_bg_fill = self.accent_dim;
        visuals.widgets.hovered.fg_stroke = eframe::egui::Stroke::new(1.0, self.text);
        visuals.widgets.active.bg_fill = self.accent;
        visuals.widgets.active.weak_bg_fill = self.accent;
        visuals.widgets.active.fg_stroke = eframe::egui::Stroke::new(1.0, self.chrome);
        visuals.selection.bg_fill = self.accent_dim;
        visuals.selection.stroke = eframe::egui::Stroke::new(1.0, self.accent_light);
        visuals.override_text_color = Some(self.text);
        ctx.set_visuals(visuals);
    }
}
