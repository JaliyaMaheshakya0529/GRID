use crate::theme::Theme;
use eframe::egui::emath::GuiRounding;
use eframe::egui::{
    self, Align2, Color32, FontFamily, FontId, Rect, RichText, Stroke, TextStyle, Vec2, vec2,
};

pub(super) fn paint_activity_bar(ui: &egui::Ui, bounds: Rect, color: Color32) {
    if !bounds.is_positive() {
        return;
    }
    let phase = if ui.style().animation_time > 0. {
        ui.ctx().request_repaint_after(std::time::Duration::from_millis(16));
        let time = ui.input(|input| input.time);
        ((1. - (time * std::f64::consts::PI).cos()) * 0.5) as f32
    } else {
        0.5
    };
    let width = (bounds.width() * 0.25).min(32.);
    let left = bounds.left() + (bounds.width() - width) * phase;
    let bar = Rect::from_min_size(egui::pos2(left, bounds.top()), vec2(width, bounds.height()));
    ui.painter().rect_filled(bar, 2, color);
}

#[test]
fn activity_bar_moves_both_ways_without_changing_width() {
    let ctx = egui::Context::default();
    let bounds = Rect::from_min_size(egui::pos2(20., 20.), vec2(160., 3.));
    let color = Color32::from_rgb(49, 135, 228);
    let draw = |time| {
        let output = ctx.run(egui::RawInput { time: Some(time), ..Default::default() }, |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| paint_activity_bar(ui, bounds, color));
        });
        output.shapes.iter().find_map(|shape| match &shape.shape {
            egui::Shape::Rect(shape) if shape.fill == color => Some(shape.rect),
            _ => None,
        }).unwrap()
    };
    let [start, middle, end, returning] = [0., 0.5, 1., 1.5].map(draw);
    assert_eq!(start.left(), bounds.left());
    assert_eq!(end.right(), bounds.right());
    assert!(start.left() < middle.left() && middle.left() < end.left());
    assert_eq!(returning, middle);
    assert_eq!(start.width(), end.width());
}

pub fn apply(theme: Theme, ctx: &egui::Context) {
    let mode = match theme.mode {
        crate::theme::Mode::Dark => egui::Theme::Dark,
        crate::theme::Mode::Light => egui::Theme::Light,
    };
    ctx.set_theme(mode);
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
        .insert(TextStyle::Body, FontId::proportional(theme.body_size));
    style
        .text_styles
        .insert(TextStyle::Button, FontId::proportional(theme.button_size));
    style
        .text_styles
        .insert(TextStyle::Heading, display_font(theme.heading_size));
    style.spacing.item_spacing = Vec2::splat(theme.gap);
    style.spacing.button_padding = vec2(11.0, 4.0);
    style.spacing.interact_size.y = 34.0;
    let mut visuals = match mode {
        egui::Theme::Dark => egui::Visuals::dark(),
        egui::Theme::Light => egui::Visuals::light(),
    };
    visuals.panel_fill = theme.background;
    visuals.window_fill = theme.panel;
    visuals.extreme_bg_color = theme.input;
    visuals.window_stroke = Stroke::new(1.0_f32, theme.border);
    visuals.window_corner_radius = (theme.window_radius.round() as u8).into();
    visuals.selection.bg_fill = theme.selection;
    visuals.selection.stroke.color = theme.focus;
    visuals.override_text_color = None;
    visuals.widgets.noninteractive.fg_stroke.color = theme.text;
    visuals.widgets.noninteractive.bg_stroke.color = theme.border;
    for (widget, fill, text) in [
        (&mut visuals.widgets.inactive, theme.card, theme.text),
        (&mut visuals.widgets.hovered, theme.hover, theme.text),
        (&mut visuals.widgets.active, theme.pressed, theme.focus),
        (&mut visuals.widgets.open, theme.card, theme.text),
    ] {
        widget.bg_fill = fill;
        widget.weak_bg_fill = fill;
        widget.fg_stroke.color = text;
        widget.bg_stroke = Stroke::new(1.0_f32, theme.border);
        widget.corner_radius = (theme.button_radius.round() as u8).into();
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
    visuals.hyperlink_color = theme.text;
    visuals.warn_fg_color = theme.text;
    visuals.error_fg_color = theme.danger;
    style.visuals = visuals;
    ctx.set_style(style);
}

pub fn display_font(size: f32) -> FontId {
    FontId::new(size, FontFamily::Name("display".into()))
}

pub fn heading(theme: Theme, text: impl Into<String>, size: f32) -> RichText {
    RichText::new(text)
        .font(display_font(size * theme.heading_size / 21.0))
        .color(theme.text)
}

fn action_size() -> egui::Vec2 {
    vec2(76.0, 34.0)
}

pub fn secondary(text: &str) -> egui::Button<'_> {
    egui::Button::new(text).min_size(action_size())
}

pub fn primary(theme: Theme, text: &str) -> egui::Button<'_> {
    egui::Button::new(
        RichText::new(text)
            .text_style(TextStyle::Button)
            .color(theme.accent_text),
    )
    .fill(theme.accent)
    .stroke(Stroke::new(1., theme.border))
    .corner_radius(theme.button_radius.round() as u8)
    .min_size(action_size())
}

#[derive(Clone, Copy)]
pub enum Icon {
    Sidebar,
    Back,
    Forward,
    Folder,
    File,
    NewFolder,
    PlusCircle,
    More,
    Open,
    Hide,
    Eye,
    EyeOff,
    Trash,
    Close,
    Stop,
    Minimize,
    Maximize,
    Restore,
}

pub fn chrome_button(
    ui: &mut egui::Ui,
    theme: Theme,
    icon: Icon,
    label: &str,
    selected: bool,
    enabled: bool,
) -> egui::Response {
    let (_, response) = ui
        .add_enabled_ui(enabled, |ui| {
            ui.allocate_exact_size(vec2(34.0, 34.0), egui::Sense::click())
        })
        .inner;
    response.widget_info(|| {
        egui::WidgetInfo::selected(egui::WidgetType::Button, enabled, selected, label)
    });
    paint_chrome_button(ui, theme, icon, &response, selected, enabled);
    response.on_hover_text(label)
}

pub fn paint_chrome_button(
    ui: &egui::Ui,
    theme: Theme,
    icon: Icon,
    response: &egui::Response,
    selected: bool,
    enabled: bool,
) {
    let rect = response.rect;
    let active = ease(ui.ctx(), response.id.with("selected"), selected);
    let hover = ease(
        ui.ctx(),
        response.id.with("hover"),
        response.hovered() || response.has_focus(),
    );
    let fill = theme
        .hover
        .gamma_multiply(hover)
        .lerp_to_gamma(theme.project_selection, active);
    ui.painter().rect_filled(rect, theme.button_radius, fill);
    let color = match (selected || response.hovered(), enabled) {
        (_, false) => theme.muted.gamma_multiply(0.48),
        (true, true) => theme.text,
        (false, true) => theme.muted,
    };
    chrome_icon(ui.painter(), rect, icon, color);
}

pub fn chrome_icon(painter: &egui::Painter, rect: Rect, icon: Icon, color: Color32) {
    let scale = (rect.width().min(rect.height()) / 22.0).clamp(0.8, 1.12);
    let center = rect.center().round_to_pixels(painter.pixels_per_point());
    let stroke = Stroke::new(1.55 * scale, color);
    let point = |(x, y)| center + vec2(x, y) * scale;
    let line = |points: &[(f32, f32)]| {
        let points: Vec<_> = points.iter().copied().map(point).collect();
        round_line(painter, &points, stroke);
    };
    match icon {
        Icon::Sidebar => {
            painter.rect_stroke(
                Rect::from_center_size(center, vec2(16.0, 16.0) * scale),
                3,
                stroke,
                egui::StrokeKind::Inside,
            );
            line(&[(-2.65, -7.0), (-2.65, 7.0)]);
        }
        Icon::Back => line(&[(2.5, -5.0), (-2.5, 0.0), (2.5, 5.0)]),
        Icon::Forward => line(&[(-2.5, -5.0), (2.5, 0.0), (-2.5, 5.0)]),
        Icon::Folder | Icon::NewFolder => {
            line(&[
                (-8.0, -5.8),
                (-2.4, -5.8),
                (0.0, -3.4),
                (8.0, -3.4),
                (8.0, 6.1),
                (-8.0, 6.1),
                (-8.0, -5.8),
            ]);
            if matches!(icon, Icon::NewFolder) {
                line(&[(-2.0, 2.0), (3.0, 2.0)]);
                line(&[(0.5, -0.5), (0.5, 4.5)]);
            }
        }
        Icon::PlusCircle => {
            painter.circle_stroke(center, 7.4 * scale, stroke);
            line(&[(-3.4, 0.0), (3.4, 0.0)]);
            line(&[(0.0, -3.4), (0.0, 3.4)]);
        }
        Icon::File => {
            line(&[
                (-6.6, -7.3),
                (1.6, -7.3),
                (6.6, -2.3),
                (6.6, 7.3),
                (-6.6, 7.3),
                (-6.6, -7.3),
            ]);
            line(&[(1.6, -7.3), (1.6, -2.3), (6.6, -2.3)]);
            line(&[(-3.0, 1.0), (2.5, 1.0)]);
            line(&[(-3.0, 4.0), (1.0, 4.0)]);
        }
        Icon::More => {
            for x in [-5.0, 0.0, 5.0] {
                painter.circle_filled(point((x, 0.0)), 1.25 * scale, color);
            }
        }
        Icon::Open => {
            line(&[(-6.0, -3.0), (-6.0, 6.0), (3.0, 6.0), (3.0, 2.5)]);
            line(&[(-1.5, 1.5), (6.0, -6.0), (0.5, -6.0)]);
            line(&[(6.0, -6.0), (6.0, -0.5)]);
        }
        Icon::Hide => {
            painter.circle_stroke(center, 6.5 * scale, stroke);
            line(&[(-2.5, 0.0), (2.5, 0.0)]);
        }
        Icon::Eye | Icon::EyeOff => {
            for y in [-7.0, 7.0] {
                painter.add(egui::epaint::CubicBezierShape::from_points_stroke(
                    [
                        point((-8.0, 0.0)),
                        point((-3.0, y)),
                        point((3.0, y)),
                        point((8.0, 0.0)),
                    ],
                    false,
                    Color32::TRANSPARENT,
                    stroke,
                ));
            }
            if matches!(icon, Icon::EyeOff) {
                line(&[(-7.0, 7.0), (7.0, -7.0)]);
            } else {
                painter.circle_stroke(center, 2.4 * scale, stroke);
            }
        }
        Icon::Trash => {
            line(&[(-7.0, -4.0), (7.0, -4.0)]);
            line(&[(-2.5, -6.5), (2.5, -6.5)]);
            line(&[
                (-5.0, -3.0),
                (-4.5, 5.0),
                (-3.5, 6.0),
                (3.5, 6.0),
                (4.5, 5.0),
                (5.0, -3.0),
            ]);
        }
        Icon::Stop => {
            painter.rect_filled(Rect::from_center_size(rect.center(), Vec2::splat(10.)), 2, color);
        }
        Icon::Close => {
            line(&[(-4.7, -4.7), (4.7, 4.7)]);
            line(&[(4.7, -4.7), (-4.7, 4.7)]);
        }
        Icon::Minimize => line(&[(-4.8, 0.0), (4.8, 0.0)]),
        Icon::Maximize => {
            painter.rect_stroke(
                Rect::from_min_max(point((-4.9, -4.9)), point((4.9, 4.9))),
                1,
                stroke,
                egui::StrokeKind::Inside,
            );
        }
        Icon::Restore => {
            line(&[
                (-2.0, -3.0),
                (-2.0, -5.8),
                (5.8, -5.8),
                (5.8, 2.0),
                (3.0, 2.0),
            ]);
            painter.rect_stroke(
                Rect::from_min_max(point((-5.8, -2.5)), point((2.5, 5.8))),
                1,
                stroke,
                egui::StrokeKind::Inside,
            );
        }
    }
}

fn round_line(painter: &egui::Painter, points: &[egui::Pos2], stroke: Stroke) {
    let closed = points.len() > 3 && points.first() == points.last();
    let count = points.len() - usize::from(closed);
    let mut path = Vec::with_capacity(count * 4 + 1);
    for (index, &vertex) in points[..count].iter().enumerate() {
        if !closed && (index == 0 || index + 1 == count) {
            path.push(vertex);
            continue;
        }
        let previous = points[(index + count - 1) % count];
        let next = points[(index + 1) % count];
        let trim = |neighbor| {
            let length = vertex.distance(neighbor);
            vertex.lerp(neighbor, (2.1 / length).min(0.44))
        };
        let start = trim(previous);
        let end = trim(next);
        for step in 0..=3 {
            let t = step as f32 / 3.0;
            path.push(start.lerp(vertex, t).lerp(vertex.lerp(end, t), t));
        }
    }
    if closed {
        path.push(path[0]);
    } else {
        painter.circle_filled(points[0], stroke.width / 2.0, stroke.color);
        painter.circle_filled(points[count - 1], stroke.width / 2.0, stroke.color);
    }
    painter.add(egui::Shape::line(path, stroke));
}

pub fn floating_frame(theme: Theme) -> egui::Frame {
    egui::Frame::new()
        .fill(theme.panel)
        .stroke(Stroke::new(1.0_f32, theme.border))
        .corner_radius(theme.window_radius.round() as u8)
        .inner_margin(egui::Margin::same(12))
        .shadow(egui::epaint::Shadow {
            offset: [0, 3],
            blur: 10,
            spread: 0,
            color: Color32::from_black_alpha(38),
        })
}

pub fn dialog_frame(theme: Theme) -> egui::Frame {
    floating_frame(theme).inner_margin(egui::Margin::same(18))
}

pub fn dialog_header(
    ui: &mut egui::Ui,
    theme: Theme,
    title: &str,
    close_label: &str,
    close_enabled: bool,
) -> egui::Response {
    let size = 34.0;
    let close = ui
        .allocate_ui_with_layout(
            vec2(ui.available_width(), size),
            egui::Layout::left_to_right(egui::Align::Center),
            |ui| {
                let title_width =
                    (ui.available_width() - size - ui.spacing().item_spacing.x).max(0.);
                ui.allocate_ui_with_layout(
                    vec2(title_width, size),
                    egui::Layout::left_to_right(egui::Align::Center),
                    |ui| {
                        ui.set_width(title_width);
                        ui.add(egui::Label::new(heading(theme, title, 22.0)).wrap());
                    },
                );
                chrome_button(ui, theme, Icon::Close, close_label, false, close_enabled)
            },
        )
        .inner;
    ui.add_space(4.0);
    close
}

pub fn menu_style(style: &mut egui::Style) {
    egui::containers::menu::menu_style(style);
    style.spacing.item_spacing = vec2(4.0, 2.0);
    style.spacing.button_padding = vec2(9.0, 3.0);
    style.spacing.interact_size.y = 32.0;
    style.spacing.menu_margin = egui::Margin::same(6);
}

pub fn text_field(
    ui: &mut egui::Ui,
    theme: Theme,
    value: &mut String,
    hint: &str,
) -> egui::Response {
    let id = crate::edit::prepare_field(ui, value.chars().count());
    let response = ui.add(
        egui::TextEdit::singleline(value)
            .id(id)
            .desired_width(f32::INFINITY)
            .min_size(vec2(0.0, 32.0))
            .margin(egui::Margin::symmetric(10, 6))
            .background_color(theme.input)
            .text_color(theme.text)
            .hint_text(RichText::new(hint).color(theme.muted)),
    );
    crate::edit::remember_field(&response);
    response
}

pub fn context_menu<T>(response: &egui::Response, contents: impl FnOnce(&mut egui::Ui) -> T) {
    let ctx = &response.ctx;
    let mut popup = egui::Popup::context_menu(response);
    let id = popup.get_id();
    let keyboard = egui::Id::new("keyboard-item-menu");
    if response.has_focus()
        && ctx.input_mut(|i| crate::keyboard::shortcut(i, egui::Modifiers::SHIFT, egui::Key::F10))
    {
        egui::Popup::open_id(ctx, id);
        ctx.data_mut(|d| d.insert_temp(keyboard, id));
        response.surrender_focus();
        ctx.memory_mut(|m| m.move_focus(egui::FocusDirection::Next));
    }
    let anchored = ctx.data(|d| d.get_temp::<egui::Id>(keyboard)) == Some(id);
    if anchored {
        popup = popup.at_position(response.rect.left_bottom());
    }
    action_popup(popup, contents);
    if anchored && !egui::Popup::is_id_open(ctx, id) {
        ctx.data_mut(|d| d.remove::<egui::Id>(keyboard));
        response.request_focus();
    }
}

pub fn button_menu<T>(response: &egui::Response, contents: impl FnOnce(&mut egui::Ui) -> T) {
    action_popup(
        egui::Popup::menu(response)
            .align(egui::RectAlign::BOTTOM_END)
            .gap(3.0),
        contents,
    );
}

fn action_popup<T>(popup: egui::Popup<'_>, contents: impl FnOnce(&mut egui::Ui) -> T) {
    popup.width(196.0).style(menu_style).show(|ui| {
        ui.set_width(196.0);
        contents(ui)
    });
}

pub fn menu_action(ui: &mut egui::Ui, theme: Theme, icon: Icon, label: &str) -> bool {
    let (rect, response) = ui.allocate_exact_size(
        vec2(ui.available_width().clamp(178.0, 196.0), 30.0),
        egui::Sense::click(),
    );
    response.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, true, label));
    let active = ease(
        ui.ctx(),
        response.id,
        response.hovered() || response.has_focus(),
    );
    let danger = matches!(icon, Icon::Trash | Icon::Hide);
    let color = if danger { theme.danger } else { theme.text };
    let icon_color = if danger { theme.danger } else { theme.muted };
    let painter = ui.painter();
    painter.rect_filled(
        rect,
        theme.button_radius.round() as u8,
        theme.hover.gamma_multiply(active),
    );
    chrome_icon(
        painter,
        Rect::from_center_size(rect.left_center() + vec2(18.0, 0.0), Vec2::splat(20.0)),
        icon,
        icon_color,
    );
    let galley = fit_line(
        painter,
        label,
        FontId::proportional(theme.button_size),
        color,
        rect.width() - 43.0,
    );
    painter.galley(
        rect.left_center() + vec2(35.0, -galley.size().y / 2.0),
        galley,
        color,
    );
    if response.clicked() {
        ui.close();
    }
    response.clicked()
}

pub fn canvas_background(theme: Theme, painter: &egui::Painter, rect: Rect, pan: Vec2, zoom: f32) {
    let radius = theme
        .canvas_radius
        .min(rect.width().min(rect.height()) / 2.0)
        .max(0.0);
    painter.rect_filled(rect, radius, theme.background);
    if rect.is_negative() || rect.area() == 0.0 {
        return;
    }
    let step = theme.grid_spacing * zoom.clamp(0.72, 1.8);
    let ctx = painter.ctx();
    let id = egui::Id::new("canvas-dot-texture");
    let texture = ctx
        .data(|data| data.get_temp::<egui::TextureHandle>(id))
        .unwrap_or_else(|| {
            let pixels = (0..32 * 32)
                .map(|index| {
                    let point = vec2((index % 32) as f32, (index / 32) as f32) - Vec2::splat(15.5);
                    let alpha = ((2.05 - point.length()) / 1.1).clamp(0.0, 1.0);
                    Color32::from_white_alpha((alpha * 255.0).round() as u8)
                })
                .collect();
            let texture = ctx.load_texture(
                "Canvas dot",
                egui::ColorImage::new([32, 32], pixels),
                egui::TextureOptions::LINEAR_REPEAT,
            );
            ctx.data_mut(|data| data.insert_temp(id, texture.clone()));
            texture
        });
    let mut mesh = egui::Mesh::with_texture(texture.id());
    let phase = vec2(
        (pan.x + 1.0).rem_euclid(step),
        (pan.y + 1.0).rem_euclid(step),
    );
    let vertex = |pos| egui::epaint::Vertex {
        pos,
        uv: ((pos - rect.min - phase) / step + Vec2::splat(0.5)).to_pos2(),
        color: theme.grid_dot,
    };
    mesh.vertices.push(vertex(rect.center()));
    let inner = rect.shrink(radius);
    for (corner, first_angle) in [
        (inner.right_top(), -std::f32::consts::FRAC_PI_2),
        (inner.right_bottom(), 0.0),
        (inner.left_bottom(), std::f32::consts::FRAC_PI_2),
        (inner.left_top(), std::f32::consts::PI),
    ] {
        for segment in 0..=4 {
            let angle = first_angle + std::f32::consts::FRAC_PI_2 * (segment as f32 / 4.0);
            mesh.vertices
                .push(vertex(corner + Vec2::angled(angle) * radius));
        }
    }
    for index in 1..mesh.vertices.len() as u32 {
        let next = if index + 1 == mesh.vertices.len() as u32 {
            1
        } else {
            index + 1
        };
        mesh.add_triangle(0, index, next);
    }
    painter.add(egui::Shape::mesh(mesh));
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
    job.wrap.overflow_character = Some('\u{2026}');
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
    round_line(painter, &[p(-0.33, 0.33), p(0.33, -0.33)], stroke);
    round_line(
        painter,
        &[p(-0.12, -0.33), p(0.33, -0.33), p(0.33, 0.12)],
        stroke,
    );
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

pub fn empty_canvas(
    ui: &mut egui::Ui,
    theme: Theme,
    canvas: Rect,
    scanning: bool,
    idle: bool,
) -> bool {
    if scanning {
        center_message(
            theme,
            ui.painter(),
            canvas,
            "Reading project files",
            "Files will appear here as the project loads.",
        );
        return false;
    }

    let center = canvas.center();
    let panel = Rect::from_center_size(center, vec2((canvas.width() - 24.).clamp(0., 342.), 210.));
    let icon = Rect::from_center_size(center - vec2(0., 64.), vec2(44., 44.));
    let painter = ui.painter();
    painter.rect(
        panel,
        16.,
        theme.panel,
        Stroke::new(1.0_f32, theme.border),
        egui::StrokeKind::Inside,
    );
    painter.rect_filled(icon, 12., theme.card_hover);
    chrome_icon(
        painter,
        Rect::from_center_size(icon.center(), vec2(24., 24.)),
        Icon::NewFolder,
        theme.focus,
    );
    painter.text(
        center - vec2(0., 21.),
        egui::Align2::CENTER_CENTER,
        if panel.width() < 210. { "Add files" } else { "Add your first files" },
        display_font(21.),
        theme.text,
    );
    painter.text(
        center + vec2(0., 12.),
        egui::Align2::CENTER_CENTER,
        if panel.width() < 225. { "Drop to move.\nRight-drag to copy." } else { "Drop files here to move them.\nRight-drag to copy or move." },
        display_font(13.),
        theme.muted,
    );
    let button = Rect::from_center_size(center + vec2(0., 56.), vec2(132., 36.));
    ui.put(button, |ui: &mut egui::Ui| {
        ui.add_enabled(idle, primary(theme, "Import files").min_size(button.size()))
    })
    .clicked()
}

pub fn center_message(
    theme: Theme,
    painter: &egui::Painter,
    rect: Rect,
    title: &str,
    detail: &str,
) {
    let at = rect.center();
    painter.text(
        at,
        Align2::CENTER_CENTER,
        title,
        display_font(17.0),
        theme.muted,
    );
    painter.text(
        at + vec2(0.0, 24.0),
        Align2::CENTER_CENTER,
        detail,
        FontId::proportional(theme.body_size - 1.0),
        theme.muted,
    );
}

pub fn app_icon(theme: Theme) -> egui::IconData {
    let mut rgba = Vec::with_capacity(32 * 32 * 4);
    for y in 0_i32..32 {
        for x in 0_i32..32 {
            let dx = (x - x.clamp(7, 24)).abs();
            let dy = (y - y.clamp(7, 24)).abs();
            let tile = matches!(x, 8..=14 | 17..=23) && matches!(y, 8..=14 | 17..=23);
            let pixel = if dx * dx + dy * dy > 49 {
                [0, 0, 0, 0]
            } else if tile {
                [
                    theme.background.r(),
                    theme.background.g(),
                    theme.background.b(),
                    255,
                ]
            } else {
                [theme.focus.r(), theme.focus.g(), theme.focus.b(), 255]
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

pub fn danger(theme: Theme, text: &str) -> egui::Button<'_> {
    egui::Button::new(RichText::new(text).color(theme.danger))
        .fill(theme.card.lerp_to_gamma(theme.danger, 0.16))
        .stroke(Stroke::NONE)
        .corner_radius(theme.button_radius.round() as u8)
        .min_size(action_size())
}

pub use crate::motion::ease;
