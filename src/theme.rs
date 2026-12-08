use eframe::egui::Color32;

#[derive(Clone, Copy, Default, PartialEq, Eq, Debug, serde::Serialize, serde::Deserialize)]
pub enum Mode {
    #[default]
    Dark,
    Light,
}

#[derive(Clone, Copy)]
pub struct Theme {
    pub mode: Mode,
    pub focus: Color32,
    pub background: Color32,
    pub panel: Color32,
    pub card: Color32,
    pub border: Color32,
    pub text: Color32,
    pub muted: Color32,
    pub accent: Color32,
    pub accent_text: Color32,
    pub danger: Color32,
    pub input: Color32,
    pub hover: Color32,
    pub pressed: Color32,
    pub selection: Color32,
    pub project_selection: Color32,
    pub grid_dot: Color32,
    pub wire: Color32,
    pub card_hover: Color32,
    pub body_size: f32,
    pub button_size: f32,
    pub heading_size: f32,
    pub gap: f32,
    pub button_radius: f32,
    pub window_radius: f32,
    pub rail_width: f32,
    pub sidebar_width: f32,
    pub canvas_radius: f32,
    pub grid_spacing: f32,
}

impl Default for Theme {
    fn default() -> Self {
        Self {
            mode: Mode::Dark,
            focus: Color32::WHITE,
            background: Color32::from_gray(26),
            panel: Color32::from_gray(33),
            card: Color32::from_gray(44),
            border: Color32::from_gray(65),
            text: Color32::from_gray(242),
            muted: Color32::from_gray(182),
            accent: Color32::BLACK,
            accent_text: Color32::WHITE,
            danger: Color32::from_rgb(255, 175, 169),
            input: Color32::from_gray(27),
            hover: Color32::from_gray(52),
            pressed: Color32::from_gray(67),
            selection: Color32::from_gray(76),
            project_selection: Color32::from_gray(65),
            grid_dot: Color32::from_gray(61),
            wire: Color32::from_gray(161),
            card_hover: Color32::from_gray(52),
            body_size: 14.5,
            button_size: 13.5,
            heading_size: 21.0,
            gap: 8.0,
            button_radius: 7.0,
            window_radius: 12.0,
            rail_width: 48.0,
            sidebar_width: 216.0,
            canvas_radius: 4.0,
            grid_spacing: 28.0,
        }
    }
}

impl Theme {
    pub fn new(mode: Mode) -> Self {
        match mode {
            Mode::Dark => Self::default(),
            Mode::Light => Self {
                mode,
                focus: Color32::from_gray(112),
                background: Color32::from_gray(247),
                panel: Color32::from_gray(255),
                card: Color32::from_gray(255),
                border: Color32::from_gray(220),
                text: Color32::from_gray(34),
                muted: Color32::from_gray(97),
                accent: Color32::BLACK,
                accent_text: Color32::WHITE,
                danger: Color32::from_rgb(173, 32, 55),
                input: Color32::from_gray(246),
                hover: Color32::from_gray(240),
                pressed: Color32::from_gray(229),
                selection: Color32::from_gray(233),
                project_selection: Color32::from_gray(240),
                grid_dot: Color32::from_gray(212),
                wire: Color32::from_gray(119),
                card_hover: Color32::from_gray(251),
                ..Self::default()
            },
        }
    }

    pub fn with_accent(mut self, rgb: [u8; 3]) -> Self {
        fn luminance(color: Color32) -> f32 {
            let linear = |byte: u8| {
                let v = f32::from(byte) / 255.;
                if v <= 0.04045 { v / 12.92 } else { ((v + 0.055) / 1.055).powf(2.4) }
            };
            0.2126 * linear(color.r()) + 0.7152 * linear(color.g()) + 0.0722 * linear(color.b())
        }
        self.accent = Color32::from_rgb(rgb[0], rgb[1], rgb[2]);
        let lum = luminance(self.accent);
        self.accent_text = if (lum + 0.05) / 0.05 > 1.05 / (lum + 0.05) { Color32::BLACK } else { Color32::WHITE };
        let ink = if self.mode == Mode::Dark { Color32::WHITE } else { Color32::BLACK };
        let surface = luminance(self.panel);
        self.focus = if rgb == [0; 3] { ink } else {
            (0..=20).map(|n| self.accent.lerp_to_gamma(ink, n as f32 / 20.))
                .find(|c| { let l = luminance(*c); (l.max(surface)+0.05)/(l.min(surface)+0.05) >= 4.5 }).unwrap_or(ink)
        };
        self.selection = self.panel.lerp_to_gamma(self.focus, 0.20);
        self.project_selection = self.panel.lerp_to_gamma(self.focus, 0.14);
        self
    }

    pub fn file_color(self, tint: Color32) -> Color32 {
        match self.mode {
            Mode::Dark => tint,
            Mode::Light => tint.lerp_to_gamma(self.text, 0.65),
        }
    }
}
