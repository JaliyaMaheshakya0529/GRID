use eframe::egui::{
    self, Align2, Color32, FontFamily, FontId, Rect, RichText, Stroke, TextStyle, Vec2, vec2,
};

pub const BG: Color32 = Color32::from_rgb(19, 20, 23);
pub const PANEL: Color32 = Color32::from_rgb(26, 27, 31);
pub const CARD: Color32 = Color32::from_rgb(34, 36, 41);
pub const BORDER: Color32 = Color32::from_rgb(52, 54, 60);
pub const TEXT: Color32 = Color32::from_rgb(242, 241, 236);
pub const MUTED: Color32 = Color32::from_rgb(167, 169, 179);
pub const DANGER: Color32 = Color32::from_rgb(255, 175, 169);
pub const ACCENT: Color32 = Color32::from_rgb(232, 245, 163);

pub fn apply(ctx: &egui::Context) {
    let mut fonts = egui::FontDefinitions::default();
    if let Some(windows) = std::env::var_os("WINDIR") {
        for (alias, name) in [
            ("system-ui", "segoeui.ttf"),
            ("system-display", "seguisb.ttf"),
        ] {
            let path = std::path::PathBuf::from(&windows).join("Fonts").join(name);
            if let Ok(bytes) = std::fs::read(path) {
                fonts
                    .font_data
                    .insert(alias.into(), egui::FontData::from_owned(bytes).into());
                if alias == "system-ui" {
                    fonts
                        .families
                        .entry(FontFamily::Proportional)
                        .or_default()
                        .insert(0, alias.into());
                } else {
                    let mut family = fonts.families[&FontFamily::Proportional].clone();
                    family.insert(0, alias.into());
                    fonts
                        .families
                        .insert(FontFamily::Name("display".into()), family);
                }
            }
        }
    }
    if !fonts
        .families
        .contains_key(&FontFamily::Name("display".into()))
    {
        fonts.families.insert(
            FontFamily::Name("display".into()),
            fonts.families[&FontFamily::Proportional].clone(),
        );
    }
    ctx.set_fonts(fonts);
    let mut style = (*ctx.style()).clone();
    style
        .text_styles
        .insert(TextStyle::Body, FontId::proportional(14.0));
    style
        .text_styles
        .insert(TextStyle::Button, FontId::proportional(13.5));
    style
        .text_styles
        .insert(TextStyle::Heading, display_font(21.0));
    style.spacing.item_spacing = vec2(8.0, 8.0);
    style.spacing.button_padding = vec2(11.0, 4.0);
    style.spacing.interact_size.y = 30.0;
    let mut visuals = egui::Visuals::dark();
    visuals.panel_fill = BG;
    visuals.window_fill = PANEL;
    visuals.extreme_bg_color = Color32::from_rgb(20, 21, 25);
    visuals.window_stroke = Stroke::new(1.0_f32, BORDER);
    visuals.window_corner_radius = 12.into();
    visuals.selection.bg_fill = Color32::from_rgb(58, 66, 43);
    visuals.selection.stroke.color = ACCENT;
    visuals.override_text_color = None;
    visuals.widgets.noninteractive.fg_stroke.color = TEXT;
    for (widget, fill, text) in [
        (&mut visuals.widgets.inactive, CARD, TEXT),
        (
            &mut visuals.widgets.hovered,
            Color32::from_rgb(46, 49, 55),
            TEXT,
        ),
        (
            &mut visuals.widgets.active,
            Color32::from_rgb(56, 60, 65),
            ACCENT,
        ),
        (&mut visuals.widgets.open, CARD, TEXT),
    ] {
        widget.bg_fill = fill;
        widget.weak_bg_fill = fill;
        widget.fg_stroke.color = text;
        widget.bg_stroke = Stroke::new(1.0_f32, BORDER);
        widget.corner_radius = 7.into();
        widget.expansion = 0.0;
    }
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        SPI_GETCLIENTAREAANIMATION, SystemParametersInfoW,
    };
    let mut animations: i32 = 1;
    // Windows writes a single BOOL into this live stack slot.
    let preference_read = unsafe {
        SystemParametersInfoW(
            SPI_GETCLIENTAREAANIMATION,
            0,
            (&mut animations as *mut i32).cast(),
            0,
        ) != 0
    };
    style.animation_time = if preference_read && animations == 0 {
        0.0
    } else {
        0.15
    };
    style.visuals = visuals;
    ctx.set_style(style);
}

pub fn display_font(size: f32) -> FontId {
    FontId::new(size, FontFamily::Name("display".into()))
}

pub fn heading(text: impl Into<String>, size: f32) -> RichText {
    RichText::new(text).font(display_font(size)).color(TEXT)
}

pub fn primary(text: &str) -> egui::Button<'_> {
    egui::Button::new(RichText::new(text).font(display_font(13.5)).color(BG))
        .fill(ACCENT)
        .stroke(Stroke::NONE)
        .corner_radius(7)
        .min_size(vec2(0.0, 34.0))
}

pub fn label(ui: &mut egui::Ui, text: &str) {
    ui.label(RichText::new(text).font(display_font(11.0)).color(MUTED));
}

pub fn logo(painter: &egui::Painter, rect: Rect, fill: Color32) {
    painter.rect_filled(rect, 8, fill);
    let size = rect.width() * 0.15;
    for y in [-1.0, 1.0] {
        for x in [-1.0, 1.0] {
            let tile =
                Rect::from_center_size(rect.center() + vec2(x, y) * size * 0.8, Vec2::splat(size));
            painter.rect_filled(tile, 1, BG);
        }
    }
}

pub fn fit_line(
    painter: &egui::Painter,
    text: &str,
    font: FontId,
    tint: Color32,
    width: f32,
) -> std::sync::Arc<egui::Galley> {
    let mut job = egui::text::LayoutJob::simple(text.to_owned(), font, tint, width.max(1.0));
    job.wrap.max_rows = 1;
    job.wrap.break_anywhere = true;
    painter.layout_job(job)
}

pub fn asset_tint(ext: &str) -> Color32 {
    match ext {
        "png" | "jpg" | "jpeg" | "webp" | "svg" | "gif" | "bmp" | "tiff" => {
            Color32::from_rgb(193, 181, 244)
        }
        "blend" | "fbx" | "obj" | "glb" => Color32::from_rgb(248, 186, 137),
        "psd" | "psb" | "ai" | "aseprite" => Color32::from_rgb(158, 207, 247),
        "zip" | "rar" | "7z" | "tar" => Color32::from_rgb(230, 205, 133),
        _ => Color32::from_rgb(183, 204, 184),
    }
}

pub fn external_arrow(painter: &egui::Painter, center: egui::Pos2, size: f32, color: Color32) {
    let p = |x, y| center + vec2(x, y) * size;
    let stroke = Stroke::new(1.4_f32, color);
    painter.line_segment([p(-0.33, 0.33), p(0.33, -0.33)], stroke);
    painter.line_segment([p(-0.12, -0.33), p(0.33, -0.33)], stroke);
    painter.line_segment([p(0.33, -0.33), p(0.33, 0.12)], stroke);
}

pub fn file_symbol(painter: &egui::Painter, center: egui::Pos2, size: f32, color: Color32) {
    let p = |x, y| center + vec2(x, y) * size;
    let stroke = Stroke::new(1.2_f32, color);
    painter.add(egui::Shape::line(
        vec![
            p(-0.3, -0.4),
            p(0.08, -0.4),
            p(0.31, -0.17),
            p(0.31, 0.4),
            p(-0.3, 0.4),
            p(-0.3, -0.4),
        ],
        stroke,
    ));
    painter.add(egui::Shape::line(
        vec![p(0.08, -0.4), p(0.08, -0.17), p(0.31, -0.17)],
        stroke,
    ));
    painter.line_segment([p(-0.16, 0.03), p(0.16, 0.03)], stroke);
    painter.line_segment([p(-0.16, 0.18), p(0.08, 0.18)], stroke);
}

pub fn center_message(painter: &egui::Painter, rect: Rect, title: &str, detail: &str) {
    let at = rect.center();
    let icon = Rect::from_center_size(at - vec2(0.0, 51.0), vec2(52.0, 52.0));
    painter.rect(
        icon,
        12,
        CARD,
        Stroke::new(1.0_f32, BORDER),
        egui::StrokeKind::Inside,
    );
    file_symbol(painter, icon.center(), 23.0, ACCENT);
    painter.text(at, Align2::CENTER_CENTER, title, display_font(23.0), TEXT);
    painter.text(
        at + vec2(0.0, 30.0),
        Align2::CENTER_CENTER,
        detail,
        FontId::proportional(14.0),
        MUTED,
    );
}

pub fn app_icon() -> egui::IconData {
    let mut rgba = Vec::with_capacity(32 * 32 * 4);
    for y in 0_i32..32 {
        for x in 0_i32..32 {
            let dx = (x - x.clamp(7, 24)).abs();
            let dy = (y - y.clamp(7, 24)).abs();
            let tile = matches!(x, 8..=14 | 17..=23) && matches!(y, 8..=14 | 17..=23);
            let pixel = if dx * dx + dy * dy > 49 {
                [0, 0, 0, 0]
            } else if tile {
                [BG.r(), BG.g(), BG.b(), 255]
            } else {
                [ACCENT.r(), ACCENT.g(), ACCENT.b(), 255]
            };
            rgba.extend(pixel);
        }
    }
    egui::IconData {
        rgba,
        width: 32,
        height: 32,
    }
}

pub fn danger(text: &str) -> egui::Button<'_> {
    egui::Button::new(RichText::new(text).color(DANGER))
}

pub fn ease(ctx: &egui::Context, id: egui::Id, active: bool) -> f32 {
    let time = ctx.style().animation_time;
    if time == 0.0 {
        return if active { 1.0 } else { 0.0 };
    }
    ctx.animate_bool_with_time(id, active, time)
}
