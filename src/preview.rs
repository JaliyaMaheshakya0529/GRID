use image::{DynamicImage, RgbaImage};
use std::{io::Read, path::Path};
use windows::{
    Win32::{
        Graphics::Gdi::*,
        System::{Com::*, WinRT::*},
        UI::Shell::*,
    },
    core::HSTRING,
};

fn raster(path: &Path) -> Option<DynamicImage> {
    let mut reader = image::ImageReader::open(path)
        .ok()?
        .with_guessed_format()
        .ok()?;
    let mut limits = image::Limits::default();
    limits.max_image_width = Some(12000);
    limits.max_image_height = Some(12000);
    limits.max_alloc = Some(128 << 20);
    reader.limits(limits);
    reader.decode().ok()
}

fn pdf(path: &Path) -> Option<DynamicImage> {
    use windows::{
        Data::Pdf::*,
        Foundation::IAsyncOperation,
        Storage::{StorageFile, Streams::*},
    };
    struct Apartment;
    impl Drop for Apartment {
        fn drop(&mut self) {
            unsafe { RoUninitialize() }
        }
    }
    unsafe { RoInitialize(RO_INIT_MULTITHREADED).ok()? };
    let _apartment = Apartment;

    fn wait<T: windows::core::RuntimeType + 'static>(operation: IAsyncOperation<T>) -> Option<T> {
        let result = operation.get();
        let _ = operation.Close();
        result.ok()
    }

    let file = wait(StorageFile::GetFileFromPathAsync(&HSTRING::from(path.as_os_str())).ok()?)?;
    let doc = wait(PdfDocument::LoadFromFileAsync(&file).ok()?)?;
    let page = doc.GetPage(0).ok()?;
    let options = PdfPageRenderOptions::new().ok()?;
    let size = page.Size().ok()?;
    if size.Width > size.Height {
        options.SetDestinationWidth(320).ok()?;
    } else {
        options.SetDestinationHeight(320).ok()?;
    }
    let stream = InMemoryRandomAccessStream::new().ok()?;
    let render = page
        .RenderWithOptionsToStreamAsync(&stream, &options)
        .ok()?;
    let rendered = render.get();
    let _ = render.Close();
    rendered.ok()?;
    page.Close().ok()?;
    let len = stream.Size().ok()?.min(1 << 20) as u32;
    let input = stream.GetInputStreamAt(0).ok()?;
    let reader = DataReader::CreateDataReader(&input).ok()?;
    let loaded = reader.LoadAsync(len).ok()?;
    let length = loaded.get();
    let _ = loaded.Close();
    let mut bytes = vec![0; length.ok()? as usize];
    reader.ReadBytes(&mut bytes).ok()?;
    let _ = reader.Close();
    let _ = stream.Close();
    image::load_from_memory(&bytes).ok()
}

fn shell(path: &Path) -> Option<DynamicImage> {
    // GRID caches the generated image itself. Force extraction from the current file.
    unsafe {
        let item: IShellItem =
            SHCreateItemFromParsingName(&HSTRING::from(path.as_os_str()), None).ok()?;
        let cache: IThumbnailCache =
            CoCreateInstance(&LocalThumbnailCache, None, CLSCTX_INPROC_SERVER).ok()?;
        let mut shared = None;
        cache
            .GetThumbnail(
                &item,
                320,
                WTS_FORCEEXTRACTION,
                Some(&mut shared),
                None,
                None,
            )
            .ok()?;
        let shared = shared?;
        let bitmap = shared.GetSharedBitmap().ok()?;
        let dc = CreateCompatibleDC(None);
        let result = (|| {
            let mut meta = BITMAP::default();
            if GetObjectW(
                bitmap,
                std::mem::size_of::<BITMAP>() as i32,
                Some((&mut meta as *mut BITMAP).cast()),
            ) == 0
            {
                return None;
            }
            let (w, h) = (meta.bmWidth, meta.bmHeight);
            if !(1..=1024).contains(&w) || !(1..=1024).contains(&h) {
                return None;
            }
            let mut info = BITMAPINFO::default();
            info.bmiHeader = BITMAPINFOHEADER {
                biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: w,
                biHeight: -h,
                biPlanes: 1,
                biBitCount: 32,
                ..Default::default()
            };
            let mut pixels = vec![0u8; (w * h * 4) as usize];
            if GetDIBits(
                dc,
                bitmap,
                0,
                h as u32,
                Some(pixels.as_mut_ptr().cast()),
                &mut info,
                DIB_RGB_COLORS,
            ) != h
            {
                return None;
            }
            for p in pixels.chunks_exact_mut(4) {
                p.swap(0, 2);
                p[3] = 255;
            }
            Some(RgbaImage::from_raw(w as u32, h as u32, pixels)?.into())
        })();
        let _ = DeleteDC(dc);
        result
    }
}

fn excerpt(bytes: &[u8]) -> String {
    if bytes.is_empty() {
        return "Empty file".into();
    }
    let text = if bytes.starts_with(&[255, 254]) || bytes.starts_with(&[254, 255]) {
        let words: Vec<_> = bytes[2..]
            .chunks_exact(2)
            .map(|b| {
                if bytes[0] == 255 {
                    u16::from_le_bytes([b[0], b[1]])
                } else {
                    u16::from_be_bytes([b[0], b[1]])
                }
            })
            .collect();
        String::from_utf16_lossy(&words)
    } else {
        String::from_utf8_lossy(bytes)
            .trim_start_matches('\u{feff}')
            .to_string()
    };
    if !text
        .trim_end_matches('�')
        .chars()
        .any(|c| c == '�' || (c.is_control() && !c.is_whitespace()))
        && !text.trim_matches('�').is_empty()
    {
        let text = text.trim();
        if text.is_empty() {
            return "Whitespace".into();
        }
        return text
            .replace("\r\n", "\n")
            .replace('\r', "\n")
            .replace('\t', "  ");
    }
    let mut out = String::from("HEX · File bytes");
    for row in bytes.chunks(10).take(7) {
        out.push('\n');
        for byte in row {
            use std::fmt::Write;
            let _ = write!(out, "{byte:02X} ");
        }
    }
    out
}

fn page(text: &str) -> DynamicImage {
    use ab_glyph::{Font, FontRef, point};
    let font = FontRef::try_from_slice(epaint_default_fonts::HACK_REGULAR).unwrap();
    let mut img = RgbaImage::from_pixel(320, 144, image::Rgba([35, 42, 55, 255]));
    let (mut x, mut y) = (12., 19.);
    for c in text.chars() {
        if c == '\n' || x > 300. {
            x = 12.;
            y += 17.;
        }
        if y > 139. {
            break;
        }
        if c == '\n' {
            continue;
        }
        if let Some(g) =
            font.outline_glyph(font.glyph_id(c).with_scale_and_position(17., point(x, y)))
        {
            let min = g.px_bounds().min;
            g.draw(|i, j, a| {
                if let Some(p) = img.get_pixel_mut_checked(
                    (min.x as i32 + i as i32) as u32,
                    (min.y as i32 + j as i32) as u32,
                ) {
                    for (v, target) in p.0.iter_mut().zip(if y == 19. {
                        [138., 213., 255.]
                    } else {
                        [226., 233., 245.]
                    }) {
                        *v = (*v as f32 * (1. - a) + target * a) as u8;
                    }
                }
            });
        }
        x += 9.;
    }
    img.into()
}

fn text_page(path: &Path) -> Option<DynamicImage> {
    let mut bytes = Vec::new();
    std::fs::File::open(path)
        .ok()?
        .take(4096)
        .read_to_end(&mut bytes)
        .ok()?;
    Some(page(&excerpt(&bytes)))
}

pub fn render(path: &Path, width: u32, height: u32) -> Option<RgbaImage> {
    let extension = crate::storage::extension(path);
    let image = if matches!(
        extension.as_str(),
        "txt" | "md" | "log" | "csv" | "json" | "toml" | "yaml" | "yml"
    ) {
        text_page(path)
    } else {
        raster(path)
            .or_else(|| if extension == "pdf" { pdf(path) } else { None })
            .or_else(|| unsafe {
                CoInitializeEx(None, COINIT_MULTITHREADED).ok()?;
                let result = shell(path);
                CoUninitialize();
                result
            })
            .or_else(|| {
                if matches!(
                    extension.as_str(),
                    "png"
                        | "jpeg"
                        | "jpg"
                        | "gif"
                        | "webp"
                        | "tiff"
                        | "tif"
                        | "bmp"
                        | "ico"
                        | "pdf"
                ) {
                    return None;
                }
                text_page(path)
            })
    }?;
    if image.width() <= width && image.height() <= height {
        Some(image.into_rgba8())
    } else {
        Some(image.thumbnail(width, height).into_rgba8())
    }
}

#[test]
fn previews_content_without_relying_on_extension() {
    assert_eq!(excerpt(b"hello\r\nworld"), "hello\nworld");
    assert_eq!(excerpt(&[255, 254, 65, 0]), "A");
    assert!(excerpt(&[0, 255]).contains("00 FF"));
    assert_eq!(excerpt(&[]), "Empty file");
    assert_ne!(page("A").to_rgba8(), page("B").to_rgba8());
}
pub fn paint(
    p: &eframe::egui::Painter,
    r: eframe::egui::Rect,
    t: &eframe::egui::TextureHandle,
    fade: f32,
    hover: f32,
) {
    use eframe::egui::*;
    let s = t.size_vec2();
    let scale = (r.width() / s.x).min(r.height() / s.y) * (0.97 + 0.03 * hover);
    p.image(
        t.id(),
        Rect::from_center_size(r.center(), s * scale),
        Rect::from_min_max(Pos2::ZERO, pos2(1., 1.)),
        Color32::WHITE.gamma_multiply(fade),
    );
}
pub fn peek(ui: &mut eframe::egui::Ui, t: &eframe::egui::TextureHandle) {
    let s = t.size_vec2();
    ui.image((t.id(), s * (300. / s.x).min(200. / s.y)));
}

#[test]
#[ignore = "Requires the Windows Shell image thumbnail provider"]
fn shell_extracts_a_fresh_thumbnail_after_an_overwrite() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("test.png");
    RgbaImage::from_pixel(480, 320, image::Rgba([230, 10, 20, 255]))
        .save(&path)
        .unwrap();
    let extract = || {
        let image = unsafe {
            CoInitializeEx(None, COINIT_MULTITHREADED).ok().unwrap();
            let image = shell(&path);
            CoUninitialize();
            image
        };
        image
            .expect("Windows Shell returned a thumbnail")
            .into_rgba8()
    };
    let before = extract();
    RgbaImage::from_pixel(480, 320, image::Rgba([10, 20, 230, 255]))
        .save(&path)
        .unwrap();
    let after = extract();
    let before = before.get_pixel(before.width() / 2, before.height() / 2);
    let after = after.get_pixel(after.width() / 2, after.height() / 2);
    assert!(before[0] > before[2]);
    assert!(after[0] < after[2]);
}

#[test]
fn pdf_first_page() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("test.pdf");
    let mut pdf_data = String::from("%PDF-1.4\n");
    let mut offsets = vec![];
    for (i, obj) in [
        "<< /Type /Catalog /Pages 2 0 R >>",
        "<< /Type /Pages /Kids [3 0 R] /Count 1 >>",
        "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 100 200] /Resources << >> >>",
    ]
    .iter()
    .enumerate()
    {
        offsets.push(pdf_data.len());
        pdf_data.push_str(&format!("{} 0 obj\n{obj}\nendobj\n", i + 1));
    }
    let start = pdf_data.len();
    pdf_data.push_str("xref\n0 4\n0000000000 65535 f \n");
    for n in offsets {
        pdf_data.push_str(&format!("{n:010} 00000 n \n"));
    }
    pdf_data.push_str(&format!(
        "trailer\n<< /Size 4 /Root 1 0 R >>\nstartxref\n{start}\n%%EOF"
    ));
    std::fs::write(&path, pdf_data).unwrap();
    assert_eq!(render(&path, 320, 200).unwrap().dimensions(), (100, 200));
}
