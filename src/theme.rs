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
    pub card_label: Color32,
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
            focus: Color32::from_gray(171),
            background: Color32::from_gray(16),
            panel: Color32::from_gray(24),
            card: Color32::from_gray(36),
            border: Color32::from_gray(51),
            text: Color32::from_gray(213),
            muted: Color32::from_gray(160),
            accent: Color32::from_gray(209),
            accent_text: Color32::from_gray(21),
            danger: Color32::from_rgb(255, 175, 169),
            input: Color32::from_gray(21),
            hover: Color32::from_gray(40),
            pressed: Color32::from_gray(57),
            selection: Color32::from_gray(56),
            project_selection: Color32::from_gray(44),
            grid_dot: Color32::from_gray(45),
            wire: Color32::from_gray(118),
            card_hover: Color32::from_gray(46),
            card_label: Color32::from_rgba_unmultiplied(22, 22, 22, 238),
            body_size: 14.0,
            button_size: 13.5,
            heading_size: 21.0,
            gap: 8.0,
            button_radius: 7.0,
            window_radius: 12.0,
            rail_width: 48.0,
            sidebar_width: 264.0,
            canvas_radius: 12.0,
            grid_spacing: 23.0,
        }
    }
}

impl Theme {
    pub fn new(mode: Mode) -> Self {
        match mode {
            Mode::Dark => Self::default(),
            Mode::Light => Self {
                mode,
                focus: Color32::from_gray(73),
                background: Color32::from_gray(246),
                panel: Color32::from_gray(255),
                card: Color32::from_gray(241),
                border: Color32::from_gray(203),
                text: Color32::from_gray(33),
                muted: Color32::from_gray(95),
                accent: Color32::from_gray(59),
                accent_text: Color32::from_gray(255),
                danger: Color32::from_rgb(173, 32, 55),
                input: Color32::from_gray(249),
                hover: Color32::from_gray(231),
                pressed: Color32::from_gray(215),
                selection: Color32::from_gray(215),
                project_selection: Color32::from_gray(230),
                grid_dot: Color32::from_gray(217),
                wire: Color32::from_gray(106),
                card_hover: Color32::from_gray(234),
                card_label: Color32::from_gray(255),
                ..Self::default()
            },
        }
    }

    pub fn file_color(self, tint: Color32) -> Color32 {
        match self.mode {
            Mode::Dark => tint,
            Mode::Light => tint.lerp_to_gamma(self.text, 0.65),
        }
    }
}
