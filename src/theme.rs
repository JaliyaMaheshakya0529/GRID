use eframe::egui::Color32;
use std::{fs, io, path::Path};

macro_rules! theme {
    (colors { $($color:ident => $color_name:literal : $color_default:literal),* $(,)? }
     lengths { $($length:ident => $length_name:literal : $length_default:literal, $min:literal ..= $max:literal);* $(;)? }) => {
        pub const STYLESHEET: &str = concat!(
            "/* Edit these values, then choose View → Theme → Reload theme in GRID. */\n",
            ":root {\n",
            $("  ", $color_name, ": ", $color_default, ";\n",)*
            $("  ", $length_name, ": ", $length_default, ";\n",)*
            "}\n",
        );

        #[derive(Clone, Copy)]
        pub struct Theme {
            $(pub $color: Color32,)*
            $(pub $length: f32,)*
        }

        impl Theme {
            fn parse(css: &str, fallback: Option<Self>) -> Result<Self, String> {
                let mut properties = declarations(css)?;
                let theme = Self {
                    $($color: read_property(&mut properties, $color_name, fallback.map(|theme| theme.$color), parse_color)?,)*
                    $($length: read_property(&mut properties, $length_name, fallback.map(|theme| theme.$length),
                        |value| parse_length(value, $min..=$max))?,)*
                };
                if let Some((name, _)) = properties.first() {
                    return Err(format!("Unknown property {name}."));
                }
                Ok(theme)
            }
        }
    };
}

theme! {
    colors {
        background => "--background": "#101011",
        panel => "--panel": "#181819",
        card => "--card": "#242426",
        border => "--border": "#333335",
        text => "--text": "#d5d4d6",
        muted => "--muted": "#a09fa3",
        accent => "--accent": "#d3cfd8",
        accent_text => "--accent-text": "#151516",
        danger => "--danger": "#ffafa9",
        input => "--input": "#151516",
        hover => "--hover": "#28282b",
        pressed => "--pressed": "#39383c",
        selection => "--selection": "#39373e",
        project_selection => "--project-selection": "#2c2b2e",
        grid_dot => "--grid-dot": "#2d2d30",
        wire => "--wire": "#777481",
        card_hover => "--card-hover": "#2e2d32",
        card_label => "--card-label": "#161618ee",
    }
    lengths {
        body_size => "--body-size": "14px", 10.0..=24.0;
        button_size => "--button-size": "13.5px", 10.0..=24.0;
        heading_size => "--heading-size": "21px", 14.0..=32.0;
        gap => "--gap": "8px", 0.0..=16.0;
        button_radius => "--button-radius": "7px", 0.0..=24.0;
        window_radius => "--window-radius": "12px", 0.0..=32.0;
        rail_width => "--rail-width": "48px", 46.0..=64.0;
        sidebar_width => "--sidebar-width": "254px", 190.0..=320.0;
        canvas_radius => "--canvas-radius": "13px", 0.0..=24.0;
        grid_spacing => "--grid-spacing": "23px", 14.0..=42.0;
    }
}

impl Default for Theme {
    fn default() -> Self {
        Self::parse(STYLESHEET, None).expect("The bundled GRID stylesheet must be valid")
    }
}

impl Theme {
    pub fn load(path: &Path) -> Result<Self, String> {
        match fs::read_to_string(path) {
            Ok(css) => Self::parse(&css, Some(Self::default())),
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(Self::default()),
            Err(error) => Err(error.to_string()),
        }
    }
}

fn declarations(css: &str) -> Result<Vec<(String, String)>, String> {
    let mut rest = css.trim_start_matches('\u{feff}');
    let mut css = String::new();
    while let Some((before, after)) = rest.split_once("/*") {
        css.push_str(before);
        css.push(' ');
        rest = after
            .split_once("*/")
            .ok_or("Close the CSS comment with */.")?
            .1;
    }
    css.push_str(rest);
    let block = css
        .trim()
        .strip_prefix(":root")
        .and_then(|body| body.trim_start().strip_prefix('{'))
        .and_then(|body| body.strip_suffix('}'))
        .ok_or("Use a single :root { ... } block.")?;
    block
        .split(';')
        .map(str::trim)
        .filter(|line| !line.is_empty())
        .map(|line| {
            let (name, value) = line
                .split_once(':')
                .ok_or("Expected a property and value.")?;
            Ok((name.trim().to_owned(), value.trim().to_owned()))
        })
        .collect()
}

fn read_property<T>(
    declarations: &mut Vec<(String, String)>,
    name: &str,
    fallback: Option<T>,
    parse: impl Fn(&str) -> Option<T>,
) -> Result<T, String> {
    let mut value = fallback;
    for (_, declaration) in declarations.extract_if(.., |(key, _)| key == name) {
        value = Some(
            parse(&declaration)
                .ok_or_else(|| format!("Invalid value for {name}: {declaration}"))?,
        );
    }
    value.ok_or_else(|| format!("Missing property {name}."))
}

fn parse_color(value: &str) -> Option<Color32> {
    let hex = value.strip_prefix('#')?;
    if !hex.bytes().all(|byte| byte.is_ascii_hexdigit()) {
        return None;
    }
    let number = u32::from_str_radix(hex, 16).ok()?;
    let [_, red, green, blue] = number.to_be_bytes();
    match hex.len() {
        3 => Some(Color32::from_rgb(
            (green & 15) * 17,
            (blue >> 4) * 17,
            (blue & 15) * 17,
        )),
        6 => Some(Color32::from_rgb(red, green, blue)),
        8 => {
            let [red, green, blue, alpha] = number.to_be_bytes();
            Some(Color32::from_rgba_unmultiplied(red, green, blue, alpha))
        }
        _ => None,
    }
}

fn parse_length(value: &str, range: std::ops::RangeInclusive<f32>) -> Option<f32> {
    let number = if value == "0" {
        0.0
    } else {
        value.strip_suffix("px")?.parse().ok()?
    };
    range.contains(&number).then_some(number)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn accepts_css_overrides_and_keeps_defaults_for_omitted_properties() {
        let base = Theme::default();
        let theme = Theme::parse(
            ":root { /* color */ --accent: #abc; --card: #00000080; --gap: 12px }",
            Some(base),
        )
        .unwrap();
        assert_eq!(theme.accent, Color32::from_rgb(0xaa, 0xbb, 0xcc));
        assert_eq!(theme.card.a(), 128);
        assert_eq!(theme.gap, 12.0);
        assert_eq!(theme.body_size, base.body_size);
        assert!(Theme::parse(":root { --accent: pink }", Some(base)).is_err());
        assert!(Theme::parse(":root { --gap: -1px }", Some(base)).is_err());
    }
}
