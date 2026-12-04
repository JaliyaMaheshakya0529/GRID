use super::{
    document_preview::{
        cell_value, first_sheet, first_slide, parse, part, related_part, related_part_of_type,
    },
    preview_page::{INK, MUTED, Page, Style, WHITE},
};
use base64::Engine;
use image::DynamicImage;
use roxmltree::Node;
use std::{fs::File, io::Read, path::Path};

type Archive = zip::ZipArchive<File>;
type Xml<'a> = Node<'a, 'a>;

pub(super) fn supported(extension: &str) -> bool {
    matches!(
        extension,
        "docx"
            | "docm"
            | "dotx"
            | "dotm"
            | "xlsx"
            | "xlsm"
            | "xltx"
            | "xltm"
            | "xlam"
            | "pptx"
            | "pptm"
            | "potx"
            | "potm"
            | "ppsx"
            | "ppsm"
    )
}

pub(super) fn render(path: &Path, extension: &str, resolution: u32) -> Option<DynamicImage> {
    if !supported(extension) {
        return None;
    }
    let mut zip = Archive::new(File::open(path).ok()?).ok()?;
    let page = match &extension[..1] {
        "d" => word(&mut zip),
        "x" => spreadsheet(&mut zip),
        _ => slides(&mut zip),
    }?;
    page.finish(resolution)
}

fn child<'a>(node: Xml<'a>, name: &str) -> Option<Xml<'a>> {
    node.children().find(|child| child.has_tag_name(name))
}

fn attr<'a>(node: Option<Xml<'a>>, name: &str) -> Option<&'a str> {
    node?
        .attributes()
        .find(|a| a.name() == name)
        .map(|a| a.value())
}

fn number(node: Option<Xml<'_>>, name: &str) -> Option<f32> {
    attr(node, name)?
        .parse::<f32>()
        .ok()
        .filter(|n| n.is_finite())
}

fn rgb(value: &str) -> Option<[u8; 3]> {
    if !matches!(value.len(), 6 | 8) || !value.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    let color = u32::from_str_radix(value, 16).ok()?.to_be_bytes();
    Some([color[1], color[2], color[3]])
}

fn flag(node: Option<Xml<'_>>) -> bool {
    node.is_some() && !matches!(attr(node, "val"), Some("0" | "false" | "off"))
}

fn text<'a>(node: Xml<'a>) -> impl Iterator<Item = &'a str> {
    node.descendants()
        .filter(|n| n.has_tag_name("t"))
        .filter_map(|n| n.text())
}

fn align(value: Option<&str>) -> f32 {
    match value {
        Some("center" | "ctr") => 0.5,
        Some("right" | "r" | "end") => 1.0,
        _ => 0.0,
    }
}

fn add_picture(
    page: &mut Page,
    archive: &mut Archive,
    source: &str,
    picture: Xml<'_>,
    rect: [f32; 4],
) -> Option<()> {
    let (directory, filename) = source.rsplit_once('/')?;
    let id = attr(Some(picture), "embed")?;
    let path = related_part(archive, directory, filename, id)?;
    let file = archive.by_name(&path).ok()?;
    const LIMIT: u64 = 3 << 20;
    if file.size() > LIMIT {
        return None;
    }
    let mut data = Vec::new();
    file.take(LIMIT + 1).read_to_end(&mut data).ok()?;
    if data.len() as u64 > LIMIT {
        return None;
    }
    let mime = match image::guess_format(&data).ok()? {
        image::ImageFormat::Png => "image/png",
        image::ImageFormat::Jpeg => "image/jpeg",
        image::ImageFormat::Gif => "image/gif",
        image::ImageFormat::WebP => "image/webp",
        _ => return None,
    };
    page.image(
        rect,
        mime,
        &base64::engine::general_purpose::STANDARD.encode(data),
    );
    Some(())
}

fn word(archive: &mut Archive) -> Option<Page> {
    const SOURCE: &str = "word/document.xml";
    let xml = part(archive, SOURCE)?;
    let doc = parse(&xml)?;
    let body = doc.descendants().find(|n| n.has_tag_name("body"))?;
    let section = child(body, "sectPr");
    let size = section.and_then(|n| child(n, "pgSz"));
    let margin = section.and_then(|n| child(n, "pgMar"));
    let width = (number(size, "w").unwrap_or(11906.0) / 20.0).clamp(260.0, 1200.0);
    let height = (number(size, "h").unwrap_or(16838.0) / 20.0).clamp(260.0, 1450.0);
    let left = (number(margin, "left").unwrap_or(1440.0) / 20.0).clamp(0.0, width * 0.3);
    let right = (number(margin, "right").unwrap_or(1440.0) / 20.0).clamp(0.0, width * 0.3);
    let bottom =
        height - (number(margin, "bottom").unwrap_or(1440.0) / 20.0).clamp(0.0, height * 0.3);
    let mut y = (number(margin, "top").unwrap_or(1440.0) / 20.0).clamp(0.0, height * 0.3);
    let mut page = Page::new(width, height, WHITE);
    let styles = part(archive, "word/styles.xml");
    let styles = styles.as_deref().and_then(parse);
    let default = Style {
        font: "Calibri",
        size: 11.0,
        ..Style::default()
    };
    let default = word_style(
        default,
        styles.as_ref().and_then(|doc| {
            doc.descendants()
                .find(|n| n.has_tag_name("rPrDefault"))
                .and_then(|n| child(n, "rPr"))
        }),
    );
    let available = width - left - right;
    for block in body.children().filter(Node::is_element).take(256) {
        if y >= bottom {
            break;
        }
        match block.tag_name().name() {
            "p" => {
                let properties = child(block, "pPr");
                if flag(properties.and_then(|n| child(n, "pageBreakBefore"))) && y > height * 0.3 {
                    break;
                }
                let style_id = attr(properties.and_then(|n| child(n, "pStyle")), "val");
                let inherit = styles.as_ref().and_then(|doc| {
                    let id = style_id?;
                    doc.root_element()
                        .children()
                        .find(|n| n.has_tag_name("style") && attr(Some(*n), "styleId") == Some(id))
                });
                let mut style = word_style(default, inherit.and_then(|n| child(n, "rPr")));
                if inherit.is_none()
                    && style_id.is_some_and(|id| id == "Title" || id.starts_with("Heading"))
                {
                    style.bold = true;
                    style.size = if style_id == Some("Heading1") {
                        20.0
                    } else {
                        16.0
                    };
                }
                let alignment = align(
                    attr(properties.and_then(|n| child(n, "jc")), "val").or_else(|| {
                        attr(
                            inherit
                                .and_then(|n| child(n, "pPr"))
                                .and_then(|n| child(n, "jc")),
                            "val",
                        )
                    }),
                );
                let spacing = properties.and_then(|n| child(n, "spacing"));
                y += (number(spacing, "before").unwrap_or(0.0) / 20.0).clamp(0.0, 100.0);
                let mut spans = Vec::new();
                let mut page_break = false;
                for run in block.descendants().filter(|n| n.has_tag_name("r")) {
                    let style = word_style(style, child(run, "rPr"));
                    for element in run.children().filter(Node::is_element) {
                        match element.tag_name().name() {
                            "t" => {
                                spans.push((element.text().unwrap_or_default().to_owned(), style))
                            }
                            "tab" => spans.push(("    ".into(), style)),
                            "br" if attr(Some(element), "type") == Some("page") => {
                                page_break = true;
                                break;
                            }
                            "br" | "cr" => spans.push(("\n".into(), style)),
                            "drawing" => {
                                if !spans.is_empty() {
                                    y = page.paragraph(
                                        [left, y, available, bottom],
                                        &spans,
                                        style.size,
                                        alignment,
                                    );
                                    spans.clear();
                                }
                                let extent =
                                    element.descendants().find(|n| n.has_tag_name("extent"));
                                let w = (number(extent, "cx").unwrap_or(0.0) / 12700.0)
                                    .clamp(0.0, available);
                                let h = (number(extent, "cy").unwrap_or(0.0) / 12700.0)
                                    .clamp(0.0, (bottom - y).max(0.0));
                                if w > 0.0
                                    && h > 0.0
                                    && let Some(blip) =
                                        element.descendants().find(|n| n.has_tag_name("blip"))
                                    && add_picture(
                                        &mut page,
                                        archive,
                                        SOURCE,
                                        blip,
                                        [left + (available - w) * alignment, y, w, h],
                                    )
                                    .is_some()
                                {
                                    y += h;
                                }
                            }
                            _ => {}
                        }
                    }
                    if page_break || y >= bottom {
                        break;
                    }
                }
                y = page.paragraph([left, y, available, bottom], &spans, style.size, alignment);
                y += (number(spacing, "after").unwrap_or(80.0) / 20.0).clamp(0.0, 100.0);
                if page_break {
                    break;
                }
            }
            "tbl" => {
                for row in block.children().filter(|n| n.has_tag_name("tr")).take(32) {
                    if y + 22.0 > bottom {
                        break;
                    }
                    let cells: Vec<_> = row
                        .children()
                        .filter(|n| n.has_tag_name("tc"))
                        .take(16)
                        .collect();
                    let w = available / cells.len().max(1) as f32;
                    for (i, cell) in cells.into_iter().enumerate() {
                        let x = left + i as f32 * w;
                        let shade = attr(child(cell, "tcPr").and_then(|n| child(n, "shd")), "fill")
                            .and_then(rgb)
                            .unwrap_or(WHITE);
                        page.rect([x, y, w, 22.0], [206, 213, 220]);
                        page.rect([x + 0.5, y + 0.5, w - 1.0, 21.0], shade);
                        page.clipped([x + 3.0, y, w - 6.0, 22.0], |page| {
                            page.line(x + 3.0, y + 15.0, default, &text(cell).collect::<String>());
                        });
                    }
                    y += 22.0;
                }
            }
            _ => {}
        }
    }
    Some(page)
}

fn word_style<'a>(mut style: Style<'a>, properties: Option<Xml<'a>>) -> Style<'a> {
    if let Some(p) = properties {
        style.font = attr(child(p, "rFonts"), "ascii").unwrap_or(style.font);
        style.size =
            (number(child(p, "sz"), "val").unwrap_or(style.size * 2.0) / 2.0).clamp(5.0, 100.0);
        style.color = attr(child(p, "color"), "val")
            .and_then(rgb)
            .unwrap_or(style.color);
        if let Some(bold) = child(p, "b") {
            style.bold = flag(Some(bold));
        }
        if let Some(italic) = child(p, "i") {
            style.italic = flag(Some(italic));
        }
        style.underline |= child(p, "u").is_some() && attr(child(p, "u"), "val") != Some("none");
        style.strike |= flag(child(p, "strike"));
    }
    style
}

fn spreadsheet(archive: &mut Archive) -> Option<Page> {
    const W: f32 = 640.0;
    const H: f32 = 392.0;
    const GRID: [u8; 3] = [217, 224, 222];
    const HEAD: [u8; 3] = [236, 242, 238];
    let (name, path) = first_sheet(archive);
    let xml = part(archive, &path)?;
    let document = parse(&xml)?;
    let root = document.root_element();
    let style_xml = part(archive, "xl/styles.xml");
    let styles = style_xml.as_deref().and_then(parse);
    let style_nodes = |name| {
        styles
            .as_ref()
            .and_then(|doc| child(doc.root_element(), name))
            .into_iter()
            .flat_map(|node| node.children().filter(Node::is_element))
            .collect::<Vec<_>>()
    };
    let formats = style_nodes("cellXfs");
    let fonts = style_nodes("fonts");
    let fills = style_nodes("fills");
    let shared_xml = part(archive, "xl/sharedStrings.xml");
    let shared_doc = shared_xml.as_deref().and_then(parse);
    let shared: Vec<_> = shared_doc
        .iter()
        .flat_map(|doc| {
            doc.root_element()
                .children()
                .filter(|n| n.has_tag_name("si"))
        })
        .collect();
    let data = child(root, "sheetData")?;
    let first = data
        .children()
        .find(|row| row.children().any(|n| n.has_tag_name("c")));
    let first_row = (number(first, "r").unwrap_or(1.0) as usize)
        .saturating_sub(3)
        .max(1);
    let view = root.descendants().find(|n| n.has_tag_name("sheetView"));
    let show_grid = attr(view, "showGridLines") != Some("0");
    let mut page = Page::new(W, H, WHITE);
    let mut columns = Vec::new();
    let mut x = 32.0;
    let column_defs = child(root, "cols")
        .into_iter()
        .flat_map(|n| n.children().filter(|n| n.has_tag_name("col")))
        .take(256)
        .collect::<Vec<_>>();
    page.rect([0.0, 0.0, W, 23.0], HEAD);
    page.rect([0.0, 0.0, x, H], HEAD);
    for column in 1..=128 {
        let opts = column_defs.iter().copied().find(|n| {
            (number(Some(*n), "min").unwrap_or(0.0) as usize
                ..=number(Some(*n), "max").unwrap_or(0.0) as usize)
                .contains(&column)
        });
        if attr(opts, "hidden") == Some("1") {
            columns.push(None);
            continue;
        }
        let w = (number(opts, "width").unwrap_or(11.5) * 7.0 + 5.0).clamp(16.0, W);
        let labels = b"ABCDEFGHIJKLMNOPQRSTUVWXYZ";
        let mut label = String::new();
        if column > 26 {
            label.push(char::from(labels[(column - 1) / 26 - 1]));
        }
        label.push(char::from(labels[(column - 1) % 26]));
        page.line(
            x + w / 2.0 - 6.0,
            16.0,
            Style {
                size: 11.0,
                color: MUTED,
                ..Style::default()
            },
            &label,
        );
        if show_grid {
            page.rect([x - 1.0, 0.0, 1.0, H], GRID);
        }
        columns.push(Some((x, w)));
        x += w;
        if x >= W {
            break;
        }
    }
    let mut records = data.children().filter(|n| n.has_tag_name("row")).peekable();
    let mut y = 23.0;
    for row in first_row..first_row.saturating_add(256) {
        if y >= H - 24.0 {
            break;
        }
        while records
            .peek()
            .is_some_and(|n| number(Some(*n), "r").is_some_and(|r| (r as usize) < row))
        {
            records.next();
        }
        let record = records
            .peek()
            .is_some_and(|n| number(Some(*n), "r").is_none_or(|r| r as usize == row))
            .then(|| records.next())
            .flatten();
        if attr(record, "hidden") == Some("1") {
            continue;
        }
        let h = (number(record, "ht").unwrap_or(15.0) * 1.333).clamp(14.0, 92.0);
        page.line(
            5.0,
            y + 14.0,
            Style {
                size: 11.0,
                color: MUTED,
                ..Style::default()
            },
            &row.to_string(),
        );
        if show_grid {
            page.rect([0.0, y - 1.0, W, 1.0], GRID);
        }
        for (i, cell) in record
            .into_iter()
            .flat_map(|n| n.children().filter(|n| n.has_tag_name("c")))
            .take(512)
            .enumerate()
        {
            let column = attr(Some(cell), "r").and_then(column_index).unwrap_or(i);
            let Some((x, w)) = columns.get(column).copied().flatten() else {
                continue;
            };
            let xf = attr(Some(cell), "s")
                .and_then(|s| s.parse::<usize>().ok())
                .and_then(|i| formats.get(i))
                .copied();
            let font = attr(xf, "fontId")
                .and_then(|s| s.parse::<usize>().ok())
                .and_then(|i| fonts.get(i))
                .copied();
            let fill = attr(xf, "fillId")
                .and_then(|s| s.parse::<usize>().ok())
                .and_then(|i| fills.get(i))
                .copied();
            if let Some(color) = fill
                .and_then(|f| child(f, "patternFill"))
                .and_then(|p| child(p, "fgColor"))
                .and_then(|n| attr(Some(n), "rgb"))
                .and_then(rgb)
            {
                page.rect([x, y, w - 1.0, h - 1.0], color);
            }
            let mut style = Style {
                font: "Calibri",
                size: 14.0,
                ..Style::default()
            };
            if let Some(font) = font {
                style.font = attr(child(font, "name"), "val").unwrap_or(style.font);
                style.size =
                    (number(child(font, "sz"), "val").unwrap_or(11.0) * 1.333).clamp(7.0, 36.0);
                style.color = attr(child(font, "color"), "rgb")
                    .and_then(rgb)
                    .unwrap_or(INK);
                style.bold = flag(child(font, "b"));
                style.italic = flag(child(font, "i"));
                style.underline = flag(child(font, "u"));
            }
            let mut value = cell_value(cell, &shared);
            let numeric = matches!(attr(Some(cell), "t"), None | Some("n"));
            if numeric && let Ok(n) = value.parse::<f64>() {
                value = match attr(xf, "numFmtId") {
                    Some("1" | "3") => format!("{n:.0}"),
                    Some("2" | "4") => format!("{n:.2}"),
                    Some("9") => format!("{:.0}%", n * 100.0),
                    Some("10") => format!("{:.2}%", n * 100.0),
                    _ => value,
                };
            }
            let placement = attr(xf.and_then(|n| child(n, "alignment")), "horizontal");
            let alignment = if placement.is_none() && numeric {
                1.0
            } else {
                align(placement)
            };
            let baseline = y + (h + style.size) / 2.0 - 1.0;
            page.clipped([x + 3.0, y, (w - 6.0).max(0.0), h], |page| {
                let inset = (w - 6.0 - style.width(&value)).max(0.0) * alignment;
                page.line(x + 3.0 + inset, baseline, style, &value);
            });
        }
        y += h;
    }
    page.rect([0.0, H - 24.0, W, 24.0], HEAD);
    page.rect([32.0, H - 2.0, 116.0, 2.0], [34, 119, 76]);
    page.line(
        40.0,
        H - 7.0,
        Style {
            size: 12.0,
            bold: true,
            color: [22, 89, 58],
            ..Style::default()
        },
        &name,
    );
    Some(page)
}

fn column_index(cell: &str) -> Option<usize> {
    cell.bytes()
        .take_while(u8::is_ascii_uppercase)
        .try_fold(0usize, |col, byte| {
            col.checked_mul(26)?
                .checked_add(usize::from(byte - b'A') + 1)
        })?
        .checked_sub(1)
}

fn slides(archive: &mut Archive) -> Option<Page> {
    let deck_xml = part(archive, "ppt/presentation.xml");
    let deck = deck_xml.as_deref().and_then(parse);
    let dimensions = deck
        .as_ref()
        .and_then(|doc| child(doc.root_element(), "sldSz"));
    let cx = number(dimensions, "cx").unwrap_or(12_192_000.0).max(1.0);
    let cy = number(dimensions, "cy").unwrap_or(6_858_000.0).max(1.0);
    let width = 768.0;
    let height = (width * cy / cx).clamp(240.0, 1024.0);
    let source = first_slide(archive);
    let xml = part(archive, &source)?;
    let document = parse(&xml)?;
    let canvas = child(document.root_element(), "cSld")?;
    let tree = child(canvas, "spTree")?;
    let layout_path = related_part_of_type(archive, &source, "slideLayout");
    let master_path = layout_path
        .as_deref()
        .and_then(|path| related_part_of_type(archive, path, "slideMaster"));
    let layout_xml = layout_path.as_deref().and_then(|path| part(archive, path));
    let master_xml = master_path.as_deref().and_then(|path| part(archive, path));
    let layout = layout_xml.as_deref().and_then(parse);
    let master = master_xml.as_deref().and_then(parse);
    let theme_path = master_path
        .as_deref()
        .and_then(|path| related_part_of_type(archive, path, "theme"));
    let theme_xml = part(
        archive,
        theme_path.as_deref().unwrap_or("ppt/theme/theme1.xml"),
    );
    let theme = theme_xml.as_deref().and_then(parse);
    let colors = theme
        .as_ref()
        .and_then(|doc| doc.descendants().find(|n| n.has_tag_name("clrScheme")));
    let inherited = [&layout, &master]
        .into_iter()
        .filter_map(|doc| child(doc.as_ref()?.root_element(), "cSld"))
        .collect::<Vec<_>>();
    let background = std::iter::once(canvas)
        .chain(inherited.iter().copied())
        .find_map(|slide| {
            let props = child(child(slide, "bg")?, "bgPr")?;
            slide_color(child(props, "solidFill"), colors)
        })
        .unwrap_or(WHITE);
    let default_text = slide_color_from_theme("dk1", colors).unwrap_or_else(|| {
        if background.iter().map(|&c| u16::from(c)).sum::<u16>() < 275 {
            WHITE
        } else {
            INK
        }
    });
    let mut page = Page::new(width, height, background);
    for (i, shape) in tree
        .children()
        .filter(|n| matches!(n.tag_name().name(), "sp" | "pic" | "cxnSp"))
        .take(128)
        .enumerate()
    {
        let properties = child(shape, "spPr");
        let placeholder = shape.descendants().find(|n| n.has_tag_name("ph"));
        let transform = properties.and_then(|p| child(p, "xfrm")).or_else(|| {
            let placeholder = placeholder?;
            inherited
                .iter()
                .find_map(|&canvas| placeholder_transform(canvas, placeholder))
        });
        let offset = transform.and_then(|t| child(t, "off"));
        let extent = transform.and_then(|t| child(t, "ext"));
        let [x, y, w, h] = if transform.is_some() {
            [
                number(offset, "x").unwrap_or(0.0) / cx * width,
                number(offset, "y").unwrap_or(0.0) / cy * height,
                number(extent, "cx").unwrap_or(cx) / cx * width,
                number(extent, "cy").unwrap_or(cy) / cy * height,
            ]
        } else {
            [
                width * 0.08,
                height * (0.08 + 0.21 * i as f32),
                width * 0.84,
                height * 0.29,
            ]
        };
        let [x, y, w, h] = [
            x.clamp(-width * 4.0, width * 4.0),
            y.clamp(-height * 4.0, height * 4.0),
            w.min(width * 8.0),
            h.min(height * 8.0),
        ];
        if w <= 0.0 || h <= 0.0 || x >= width || y >= height || x + w <= 0.0 || y + h <= 0.0 {
            continue;
        }
        if let Some(color) = slide_color(properties.and_then(|p| child(p, "solidFill")), colors) {
            if attr(properties.and_then(|p| child(p, "prstGeom")), "prst") == Some("ellipse") {
                page.ellipse([x, y, w, h], color);
            } else {
                page.rect([x, y, w, h], color);
            }
        }
        if shape.has_tag_name("pic") {
            if let Some(blip) = shape.descendants().find(|n| n.has_tag_name("blip")) {
                add_picture(&mut page, archive, &source, blip, [x, y, w, h]);
            }
            continue;
        }
        if let Some(body) = child(shape, "txBody") {
            let title = matches!(attr(placeholder, "type"), Some("title" | "ctrTitle"));
            let base = Style {
                size: if title { 32.0 } else { 20.0 },
                font: "Calibri",
                color: default_text,
                bold: title,
                ..Style::default()
            };
            let mut top = y + 4.0;
            page.clipped([x, y, w, h], |page| {
                for paragraph in body.children().filter(|n| n.has_tag_name("p")).take(32) {
                    if top >= y + h {
                        break;
                    }
                    let properties = child(paragraph, "pPr");
                    let style = slide_style(
                        base,
                        properties.and_then(|n| child(n, "defRPr")),
                        colors,
                        width / cx,
                    );
                    let alignment = align(attr(properties, "algn"));
                    let mut spans = Vec::new();
                    if properties.and_then(|n| child(n, "buChar")).is_some() {
                        spans.push(("• ".into(), style));
                    }
                    for run in paragraph
                        .children()
                        .filter(|n| matches!(n.tag_name().name(), "r" | "fld" | "br"))
                    {
                        let style = slide_style(style, child(run, "rPr"), colors, width / cx);
                        let value = if run.has_tag_name("br") {
                            "\n".into()
                        } else {
                            text(run).collect()
                        };
                        spans.push((value, style));
                    }
                    top = page.paragraph(
                        [x + 5.0, top, (w - 10.0).max(0.0), y + h],
                        &spans,
                        style.size,
                        alignment,
                    );
                }
            });
        }
    }
    Some(page)
}

fn placeholder_transform<'a>(canvas: Xml<'a>, placeholder: Xml<'_>) -> Option<Xml<'a>> {
    let kind = attr(Some(placeholder), "type").unwrap_or("obj");
    let index = attr(Some(placeholder), "idx").unwrap_or("0");
    child(canvas, "spTree")?.children().find_map(|shape| {
        let candidate = shape.descendants().find(|n| n.has_tag_name("ph"))?;
        let same = if index == "0" {
            attr(Some(candidate), "type").unwrap_or("obj") == kind
        } else {
            attr(Some(candidate), "idx") == Some(index)
        };
        same.then(|| child(child(shape, "spPr")?, "xfrm")).flatten()
    })
}

fn slide_style<'a>(
    mut style: Style<'a>,
    props: Option<Xml<'a>>,
    theme: Option<Xml<'_>>,
    scale: f32,
) -> Style<'a> {
    if let Some(p) = props {
        style.font = attr(child(p, "latin"), "typeface")
            .filter(|font| !font.starts_with('+'))
            .unwrap_or(style.font);
        style.size = number(Some(p), "sz")
            .map(|n| (n * 127.0 * scale).clamp(6.0, 160.0))
            .unwrap_or(style.size);
        style.color = slide_color(child(p, "solidFill"), theme).unwrap_or(style.color);
        style.bold = attr(Some(p), "b").map_or(style.bold, |v| v == "1");
        style.italic = attr(Some(p), "i").map_or(style.italic, |v| v == "1");
        style.underline = attr(Some(p), "u").map_or(style.underline, |v| v != "none");
    }
    style
}

fn slide_color(fill: Option<Xml<'_>>, theme: Option<Xml<'_>>) -> Option<[u8; 3]> {
    let fill = fill?;
    if let Some(value) =
        attr(child(fill, "srgbClr"), "val").or_else(|| attr(child(fill, "sysClr"), "lastClr"))
    {
        return rgb(value);
    }
    let name = match attr(child(fill, "schemeClr"), "val")? {
        "bg1" => "lt1",
        "bg2" => "lt2",
        "tx1" => "dk1",
        "tx2" => "dk2",
        name => name,
    };
    slide_color_from_theme(name, theme)
}

fn slide_color_from_theme(name: &str, theme: Option<Xml<'_>>) -> Option<[u8; 3]> {
    let color = child(theme?, name)?;
    attr(child(color, "srgbClr"), "val")
        .or_else(|| attr(child(color, "sysClr"), "lastClr"))
        .and_then(rgb)
}

#[test]
fn office_fallback_draws_word_formatting_excel_cells_and_slide_geometry() {
    use std::io::Write;

    let directory = tempfile::tempdir().unwrap();
    let image = |extension: &str, parts: &[(&str, &str)]| {
        let path = directory.path().join(format!("sample.{extension}"));
        let mut zip = zip::ZipWriter::new(File::create(&path).unwrap());
        for &(name, xml) in parts {
            zip.start_file(name, zip::write::SimpleFileOptions::default())
                .unwrap();
            zip.write_all(xml.as_bytes()).unwrap();
        }
        zip.finish().unwrap();
        render(&path, extension, 640).unwrap().into_rgba8()
    };

    let word = image(
        "docx",
        &[(
            "word/document.xml",
            r#"
        <document><body><p><r><rPr><sz val="48"/><b/><color val="C43127"/></rPr>
        <t>Document heading</t></r></p><sectPr><pgSz w="12240" h="15840"/></sectPr>
        </body></document>"#,
        )],
    );
    assert_eq!(word.height(), 640);
    assert!(word.width() < word.height());
    assert!(
        word.pixels()
            .any(|p| p[0] > 170 && p[1] < 100 && p[2] < 100)
    );

    let sheet = image(
        "xlsx",
        &[
            (
                "xl/worksheets/sheet1.xml",
                r#"<worksheet><sheetData><row r="1">
        <c r="B1" t="inlineStr" s="0"><is><t>Revenue</t></is></c>
        </row></sheetData></worksheet>"#,
            ),
            (
                "xl/styles.xml",
                r#"<styleSheet><fills><fill><patternFill patternType="solid">
        <fgColor rgb="FF45B576"/></patternFill></fill></fills>
        <cellXfs><xf fillId="0"/></cellXfs></styleSheet>"#,
            ),
        ],
    );
    assert_eq!(sheet.get_pixel(140, 28).0, [69, 181, 118, 255]);
    assert_eq!(sheet.get_pixel(72, 28).0, [255; 4]);

    let slide = image(
        "pptx",
        &[
            (
                "ppt/presentation.xml",
                r#"<presentation><sldSz cx="1000000" cy="1000000"/></presentation>"#,
            ),
            (
                "ppt/slides/slide1.xml",
                r#"<sld><cSld><bg><bgPr><solidFill><srgbClr val="163B61"/>
        </solidFill></bgPr></bg><spTree><sp><spPr><xfrm><off x="250000" y="250000"/>
        <ext cx="500000" cy="500000"/></xfrm><solidFill><srgbClr val="DC943C"/>
        </solidFill></spPr></sp></spTree></cSld></sld>"#,
            ),
        ],
    );
    assert_eq!(slide.dimensions(), (640, 640));
    assert_eq!(slide.get_pixel(20, 20).0, [22, 59, 97, 255]);
    assert_eq!(slide.get_pixel(320, 320).0, [220, 148, 60, 255]);
}
