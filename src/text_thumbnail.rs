use super::preview_page::{MUTED, Page, Style, WHITE};
use image::DynamicImage;
use pulldown_cmark::{Event, Options, Parser, Tag, TagEnd};
use std::{fs::File, io::Read, path::Path};

const LIMIT: u64 = 32 << 10;
const MONOSPACE: Style<'static> = Style {
    font: "Consolas",
    size: 16.0,
    color: [37, 44, 54],
    bold: false,
    italic: false,
    underline: false,
    strike: false,
};
const LINK: [u8; 3] = [28, 90, 170];

pub(super) fn render(path: &Path, markdown: bool, resolution: u32) -> Option<DynamicImage> {
    let mut bytes = Vec::new();
    File::open(path)
        .ok()?
        .take(LIMIT)
        .read_to_end(&mut bytes)
        .ok()?;
    let text = decode(&bytes)?;
    let text = text.replace("\r\n", "\n").replace('\r', "\n");
    if markdown {
        markdown_page(&text, resolution)
    } else {
        plain_page(&text, resolution)
    }
}

fn decode(bytes: &[u8]) -> Option<String> {
    let text = match bytes {
        [0xff, 0xfe, rest @ ..] | [0xfe, 0xff, rest @ ..] => {
            let little = bytes[0] == 0xff;
            let words: Vec<_> = rest
                .chunks_exact(2)
                .map(|pair| {
                    let pair = [pair[0], pair[1]];
                    if little {
                        u16::from_le_bytes(pair)
                    } else {
                        u16::from_be_bytes(pair)
                    }
                })
                .collect();
            String::from_utf16_lossy(&words)
        }
        bytes => {
            let bytes = bytes.strip_prefix(&[0xef, 0xbb, 0xbf]).unwrap_or(bytes);
            match std::str::from_utf8(bytes) {
                Ok(text) => text.to_owned(),
                Err(error) if error.error_len().is_none() && bytes.len() >= LIMIT as usize - 3 => {
                    String::from_utf8_lossy(&bytes[..error.valid_up_to()]).into_owned()
                }
                Err(_) => {
                    const WINDOWS_1252: [char; 32] = [
                        '€', '\u{81}', '‚', 'ƒ', '„', '…', '†', '‡', 'ˆ', '‰', 'Š', '‹', 'Œ',
                        '\u{8d}', 'Ž', '\u{8f}', '\u{90}', '‘', '’', '“', '”', '•', '–', '—', '˜',
                        '™', 'š', '›', 'œ', '\u{9d}', 'ž', 'Ÿ',
                    ];
                    bytes
                        .iter()
                        .map(|&byte| match byte {
                            0x80..=0x9f => WINDOWS_1252[usize::from(byte - 0x80)],
                            _ => char::from(byte),
                        })
                        .collect()
                }
            }
        }
    };
    (!text.chars().any(|c| c.is_control() && !c.is_whitespace())).then_some(text)
}

fn plain_page(text: &str, resolution: u32) -> Option<DynamicImage> {
    let columns = if resolution >= 768 { 82 } else { 52 };
    let rows = if resolution >= 768 { 30 } else { 14 };
    let width = columns as f32 * 8.8 + 32.0;
    let height = rows as f32 * 20.0 + 26.0;
    let mut page = Page::new(width, height, [248, 249, 251]);
    let mut row = 0;
    for line in text.split('\n') {
        let mut expanded = String::new();
        let mut column = 0;
        for character in line.chars().take(columns * rows) {
            if character == '\t' {
                let spaces = 4 - column % 4;
                expanded.extend(std::iter::repeat_n(' ', spaces));
                column += spaces;
            } else {
                expanded.push(character);
                column += 1;
            }
        }
        for chunk in expanded.chars().collect::<Vec<_>>().chunks(columns) {
            if row == rows {
                break;
            }
            let line: String = chunk.iter().collect();
            page.line(16.0, 23.0 + row as f32 * 20.0, MONOSPACE, &line);
            row += 1;
        }
        row += usize::from(expanded.is_empty());
        if row >= rows {
            break;
        }
    }
    page.finish(resolution)
}

fn markdown_page(text: &str, resolution: u32) -> Option<DynamicImage> {
    let width = if resolution >= 768 { 672.0 } else { 480.0 };
    let height = if resolution >= 768 { 620.0 } else { 342.0 };
    let mut page = Page::new(width, height, WHITE);
    let mut style = Style::default();
    let mut styles = Vec::new();
    let mut spans = Vec::new();
    let mut lists = Vec::<Option<u64>>::new();
    let mut table = Vec::new();
    let mut columns = 0;
    let mut quote = 0;
    let mut y = 22.0;
    let options =
        Options::ENABLE_TABLES | Options::ENABLE_TASKLISTS | Options::ENABLE_STRIKETHROUGH;
    let mut code = false;

    for event in Parser::new_ext(text, options) {
        if y >= height - 12.0 {
            break;
        }
        let inset = (22.0 + quote as f32 * 12.0 + lists.len().saturating_sub(1) as f32 * 16.0)
            .min(width / 2.0);
        let available = width - inset - 22.0;
        match event {
            Event::Start(tag) => {
                styles.push(style);
                match tag {
                    Tag::Heading { level, .. } => {
                        style.size = (34.0 - level as u8 as f32 * 4.0).max(16.0);
                        style.bold = true;
                    }
                    Tag::Strong | Tag::TableHead => style.bold = true,
                    Tag::Emphasis => style.italic = true,
                    Tag::Strikethrough => style.strike = true,
                    Tag::Link { .. } => {
                        style.color = LINK;
                        style.underline = true;
                    }
                    Tag::CodeBlock(_) => {
                        style = MONOSPACE;
                        code = true;
                    }
                    Tag::BlockQuote(_) => {
                        quote += 1;
                        style.color = MUTED;
                    }
                    Tag::List(start) => lists.push(start),
                    Tag::Item => {
                        let marker = match lists.last_mut() {
                            Some(Some(number)) => {
                                let marker = format!("{number}. ");
                                *number = number.saturating_add(1);
                                marker
                            }
                            _ => "• ".to_owned(),
                        };
                        spans.push((marker, style));
                    }
                    Tag::Table(alignments) => columns = alignments.len(),
                    _ => {}
                }
            }
            Event::End(tag) => {
                match tag {
                    TagEnd::Paragraph | TagEnd::Heading(_) | TagEnd::Item | TagEnd::CodeBlock
                        if !spans.is_empty() =>
                    {
                        if code {
                            if let Some((text, _)) = spans.last_mut() {
                                text.truncate(text.trim_end_matches('\n').len());
                            }
                            let lines = spans
                                .iter()
                                .map(|(text, _)| text.lines().count())
                                .sum::<usize>();
                            page.rect(
                                [
                                    inset,
                                    y,
                                    available,
                                    (lines as f32 * 20.2 + 8.0).min(height - y),
                                ],
                                [242, 244, 247],
                            );
                        }
                        let top = y;
                        page.clipped([inset, y, available, height - y], |page| {
                            let padding = if code { 6.0 } else { 0.0 };
                            y = page.paragraph(
                                [
                                    inset + padding,
                                    y + padding,
                                    available - 2.0 * padding,
                                    height - 10.0,
                                ],
                                &spans,
                                style.size,
                                0.0,
                            );
                        });
                        if quote > 0 {
                            page.rect(
                                [inset - 8.0, top, 3.0, (y - top).min(height - top)],
                                [197, 205, 216],
                            );
                        }
                        spans.clear();
                        y += if tag == TagEnd::Item { 2.0 } else { 8.0 };
                    }
                    TagEnd::List(_) => {
                        lists.pop();
                    }
                    TagEnd::BlockQuote(_) => quote -= 1,
                    TagEnd::TableCell => table.push(std::mem::take(&mut spans)),
                    TagEnd::TableHead | TagEnd::TableRow if columns > 0 => {
                        let cell_width = available / columns as f32;
                        for (i, cell) in table.drain(..).enumerate() {
                            let x = inset + i as f32 * cell_width;
                            page.rect(
                                [x, y, cell_width - 1.0, 25.0],
                                if tag == TagEnd::TableHead {
                                    [223, 231, 240]
                                } else {
                                    [242, 245, 248]
                                },
                            );
                            page.clipped([x + 5.0, y, (cell_width - 9.0).max(0.0), 25.0], |page| {
                                page.paragraph(
                                    [x + 5.0, y + 1.0, cell_width, y + 25.0],
                                    &cell,
                                    style.size,
                                    0.0,
                                );
                            });
                        }
                        y += 26.0;
                    }
                    TagEnd::Table => y += 8.0,
                    _ => {}
                }
                if tag == TagEnd::CodeBlock {
                    code = false;
                }
                style = styles.pop().unwrap_or_default();
            }
            Event::Text(text) => spans.push((text.into_string(), style)),
            Event::Code(text) => spans.push((
                text.into_string(),
                Style {
                    color: LINK,
                    ..MONOSPACE
                },
            )),
            Event::SoftBreak => spans.push((" ".into(), style)),
            Event::HardBreak => spans.push(("\n".into(), style)),
            Event::TaskListMarker(checked) => {
                spans.pop();
                spans.push(((if checked { "☑ " } else { "☐ " }).into(), style));
            }
            Event::Rule => {
                page.rect([inset, y + 5.0, available, 1.0], [205, 212, 221]);
                y += 15.0;
            }
            _ => {}
        }
    }
    page.finish(resolution)
}
