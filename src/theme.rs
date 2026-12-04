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
            focus: Color32::from_rgb(97, 193, 255),
            background: Color32::from_rgb(16, 16, 17),
            panel: Color32::from_rgb(24, 24, 25),
            card: Color32::from_rgb(36, 36, 38),
            border: Color32::from_rgb(51, 51, 53),
            text: Color32::from_rgb(213, 212, 214),
            muted: Color32::from_rgb(160, 159, 163),
            accent: Color32::from_rgb(211, 207, 216),
            accent_text: Color32::from_rgb(21, 21, 22),
            danger: Color32::from_rgb(255, 175, 169),
            input: Color32::from_rgb(21, 21, 22),
            hover: Color32::from_rgb(40, 40, 43),
            pressed: Color32::from_rgb(57, 56, 60),
            selection: Color32::from_rgb(57, 55, 62),
            project_selection: Color32::from_rgb(44, 43, 46),
            grid_dot: Color32::from_rgb(45, 45, 48),
            wire: Color32::from_rgb(119, 116, 129),
            card_hover: Color32::from_rgb(46, 45, 50),
            card_label: Color32::from_rgba_unmultiplied(22, 22, 24, 238),
            body_size: 14.0,
            button_size: 13.5,
            heading_size: 21.0,
            gap: 8.0,
            button_radius: 7.0,
            window_radius: 12.0,
            rail_width: 48.0,
            sidebar_width: 320.0,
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
                focus: Color32::from_rgb(0, 86, 201),
                background: Color32::from_rgb(244, 246, 250),
                panel: Color32::from_rgb(255, 255, 255),
                card: Color32::from_rgb(238, 241, 246),
                border: Color32::from_rgb(196, 204, 216),
                text: Color32::from_rgb(25, 34, 49),
                muted: Color32::from_rgb(83, 97, 118),
                accent: Color32::from_rgb(41, 61, 101),
                accent_text: Color32::from_rgb(255, 255, 255),
                danger: Color32::from_rgb(173, 32, 55),
                input: Color32::from_rgb(247, 249, 252),
                hover: Color32::from_rgb(226, 232, 242),
                pressed: Color32::from_rgb(205, 216, 235),
                selection: Color32::from_rgb(198, 218, 249),
                project_selection: Color32::from_rgb(220, 231, 249),
                grid_dot: Color32::from_rgb(211, 218, 229),
                wire: Color32::from_rgb(89, 108, 138),
                card_hover: Color32::from_rgb(228, 235, 246),
                card_label: Color32::from_rgb(255, 255, 255),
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
