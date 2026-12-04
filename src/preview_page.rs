use image::DynamicImage;
use std::fmt::Write;

pub(super) const INK: [u8; 3] = [32, 38, 48];
pub(super) const MUTED: [u8; 3] = [101, 114, 132];
pub(super) const WHITE: [u8; 3] = [255; 3];

#[derive(Clone, Copy)]
pub(super) struct Style<'a> {
    pub font: &'a str,
    pub size: f32,
    pub color: [u8; 3],
    pub bold: bool,
    pub italic: bool,
    pub underline: bool,
    pub strike: bool,
}

impl Default for Style<'_> {
    fn default() -> Self {
        Self {
            font: "Arial",
            size: 16.0,
            color: INK,
            bold: false,
            italic: false,
            underline: false,
            strike: false,
        }
    }
}

impl Style<'_> {
    pub(super) fn width(self, text: &str) -> f32 {
        let monospace = matches!(self.font, "Consolas" | "monospace");
        text.chars()
            .map(|character| {
                if character.len_utf8() >= 3 {
                    0.94
                } else if monospace {
                    0.55
                } else {
                    match character {
                        ' ' | 'i' | 'l' | 'I' | '.' | ',' | '!' | ':' | ';' | '\'' => 0.27,
                        'm' | 'w' | 'M' | 'W' | '@' => 0.84,
                        'A'..='Z' => 0.67,
                        _ => 0.53,
                    }
                }
            })
            .sum::<f32>()
            * self.size
    }
}

pub(super) struct Page {
    svg: String,
}

impl Page {
    pub(super) fn new(width: f32, height: f32, background: [u8; 3]) -> Self {
        let mut page = Self {
            svg: format!(
                "<svg xmlns='http://www.w3.org/2000/svg' width='{width}' height='{height}'>"
            ),
        };
        page.rect([0.0, 0.0, width, height], background);
        page
    }

    pub(super) fn rect(&mut self, [x, y, width, height]: [f32; 4], color: [u8; 3]) {
        let [r, g, b] = color;
        let _ = write!(
            self.svg,
            "<rect x='{x}' y='{y}' width='{width}' height='{height}' fill='#{r:02x}{g:02x}{b:02x}'/>"
        );
    }

    pub(super) fn ellipse(&mut self, [x, y, w, h]: [f32; 4], [r, g, b]: [u8; 3]) {
        let (rx, ry) = (w / 2.0, h / 2.0);
        let (cx, cy) = (x + rx, y + ry);
        let _ = write!(
            self.svg,
            "<ellipse cx='{cx}' cy='{cy}' rx='{rx}' ry='{ry}' fill='#{r:02x}{g:02x}{b:02x}'/>"
        );
    }

    pub(super) fn clipped(&mut self, [x, y, w, h]: [f32; 4], draw: impl FnOnce(&mut Self)) {
        let id = self.svg.len();
        let _ = write!(
            self.svg,
            "<clipPath id='c{id}'><rect x='{x}' y='{y}' width='{w}' height='{h}'/></clipPath><g clip-path='url(#c{id})'>"
        );
        draw(self);
        self.svg.push_str("</g>");
    }

    pub(super) fn image(&mut self, [x, y, w, h]: [f32; 4], mime: &str, encoded: &str) {
        if self.svg.len() + encoded.len() > 8 << 20 {
            return;
        }
        let _ = write!(
            self.svg,
            "<image x='{x}' y='{y}' width='{w}' height='{h}' xmlns:xlink='http://www.w3.org/1999/xlink' xlink:href='data:{mime};base64,{encoded}'/>"
        );
    }

    pub(super) fn line(&mut self, x: f32, baseline: f32, style: Style<'_>, text: &str) {
        self.line_spans(x, baseline, &[(text.to_owned(), style)]);
    }

    fn line_spans(&mut self, x: f32, baseline: f32, spans: &[(String, Style<'_>)]) {
        let _ = write!(
            self.svg,
            "<text x='{x}' y='{baseline}' xml:space='preserve'>"
        );
        for (text, style) in spans {
            let [r, g, b] = style.color;
            let size = style.size;
            let weight = if style.bold { "bold" } else { "normal" };
            let slant = if style.italic { "italic" } else { "normal" };
            let decoration = match (style.underline, style.strike) {
                (true, true) => "underline line-through",
                (true, false) => "underline",
                (false, true) => "line-through",
                _ => "none",
            };
            let _ = write!(
                self.svg,
                "<tspan fill='#{r:02x}{g:02x}{b:02x}' font-size='{size}' font-weight='{weight}' font-style='{slant}' text-decoration='{decoration}' font-family='"
            );
            xml(&mut self.svg, style.font);
            self.svg.push_str(", sans-serif'>");
            xml(&mut self.svg, text);
            self.svg.push_str("</tspan>");
        }
        self.svg.push_str("</text>");
    }

    pub(super) fn paragraph<'a>(
        &mut self,
        [x, mut y, width, bottom]: [f32; 4],
        spans: &[(String, Style<'a>)],
        size: f32,
        alignment: f32,
    ) -> f32 {
        let mut row = Vec::new();
        let mut row_width = 0.0;
        let mut height = size;
        let mut next_line = |page: &mut Self,
                             row: &mut Vec<(String, Style<'a>)>,
                             row_width: &mut f32,
                             height: &mut f32| {
            if y + *height <= bottom {
                page.line_spans(
                    x + (width - *row_width).max(0.0) * alignment,
                    y + *height,
                    row,
                );
            }
            y += *height * 1.26;
            row.clear();
            *row_width = 0.0;
            *height = size;
            y < bottom
        };
        for (text, style) in spans {
            for (index, line) in text.split('\n').enumerate() {
                if index > 0 && !next_line(self, &mut row, &mut row_width, &mut height) {
                    return y;
                }
                for chunk in line.split_inclusive(char::is_whitespace) {
                    let chunk_width = style.width(chunk);
                    if row_width > 0.0
                        && row_width + chunk_width > width
                        && !next_line(self, &mut row, &mut row_width, &mut height)
                    {
                        return y;
                    }
                    row.push((chunk.to_owned(), *style));
                    row_width += chunk_width;
                    height = height.max(style.size);
                }
            }
        }
        next_line(self, &mut row, &mut row_width, &mut height);
        y
    }

    pub(super) fn finish(mut self, resolution: u32) -> Option<DynamicImage> {
        self.svg.push_str("</svg>");
        super::preview::render_svg(self.svg.as_bytes(), resolution)
    }
}

fn xml(output: &mut String, value: &str) {
    for character in value.chars() {
        match character {
            '\u{fffe}' | '\u{ffff}' => output.push('�'),
            '<' => output.push_str("&lt;"),
            '>' => output.push_str("&gt;"),
            '&' => output.push_str("&amp;"),
            '\'' => output.push_str("&apos;"),
            '"' => output.push_str("&quot;"),
            c if !c.is_control() || matches!(c, '\n' | '\r' | '\t') => output.push(c),
            _ => {}
        }
    }
}
