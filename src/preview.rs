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
    let reader = image::ImageReader::open(path)
        .ok()?
        .with_guessed_format()
        .ok()?;
    decode(reader, 12000)
}

fn decode(
    mut reader: image::ImageReader<impl std::io::BufRead + std::io::Seek>,
    dimension: u32,
) -> Option<DynamicImage> {
    let mut limits = image::Limits::default();
    limits.max_image_width = Some(dimension);
    limits.max_image_height = Some(dimension);
    limits.max_alloc = Some(128 << 20);
    reader.limits(limits.clone());
    use image::ImageDecoder;
    let mut decoder = reader.into_decoder().ok()?;
    let orientation = decoder.orientation().ok();
    limits.reserve(decoder.total_bytes()).ok()?;
    decoder.set_limits(limits).ok()?;
    let mut image = DynamicImage::from_decoder(decoder).ok()?;
    if let Some(orientation) = orientation {
        image.apply_orientation(orientation);
    }
    Some(image)
}

pub(super) fn decode_embedded(
    bytes: &[u8],
    format: Option<image::ImageFormat>,
) -> Option<DynamicImage> {
    let mut reader = image::ImageReader::new(std::io::Cursor::new(bytes));
    if let Some(format) = format {
        reader.set_format(format);
    } else {
        reader = reader.with_guessed_format().ok()?;
        if !matches!(
            reader.format()?,
            image::ImageFormat::Png
                | image::ImageFormat::Jpeg
                | image::ImageFormat::WebP
                | image::ImageFormat::Bmp
        ) {
            return None;
        }
    }
    decode(reader, 4096)
}

enum PackagePreview {
    Image(DynamicImage),
    Excerpt(String),
}

fn zip_preview(path: &Path, extension: &str) -> Option<PackagePreview> {
    let names: &[&str] = match extension {
        "kra" | "ora" => &["preview.png", "Thumbnails/thumbnail.png", "mergedimage.png"],
        "odt" | "ods" | "odp" | "odg" => &["Thumbnails/thumbnail.png"],
        "idml" | "xd" | "mogrt" => &["thumbnail.png", "thumb.png", "preview.png"],
        extension if super::document_preview::office_format(extension) => &[
            "docProps/thumbnail.jpeg",
            "docProps/thumbnail.png",
            "docProps/thumbnail.jpg",
            "Metadata/Thumbnail.png",
            "Metadata/thumbnail.png",
        ],
        "zip" | "cbz" => &[],
        _ => return None,
    };
    let file = std::fs::File::open(path).ok()?;
    let mut archive = zip::ZipArchive::new(file).ok()?;
    let max = 16 << 20;
    let cover = if extension == "cbz" {
        archive
            .file_names()
            .filter(|name| {
                let extension = crate::storage::extension(Path::new(name));
                matches!(extension.as_str(), "jpg" | "jpeg" | "png" | "webp")
                    && !name.starts_with("__MACOSX/")
            })
            .min()
            .map(str::to_owned)
    } else {
        None
    };
    for name in names.iter().copied().chain(cover.as_deref()) {
        let Ok(entry) = archive.by_name(name) else {
            continue;
        };
        if entry.size() > max {
            continue;
        }
        let mut bytes = Vec::new();
        if entry.take(max + 1).read_to_end(&mut bytes).is_ok()
            && bytes.len() as u64 <= max
            && let Some(image) = decode_embedded(&bytes, None)
        {
            return Some(PackagePreview::Image(image));
        }
    }
    if extension != "zip" {
        return super::document_preview::package_excerpt(&mut archive, extension)
            .map(PackagePreview::Excerpt);
    }
    let mut contents = format!("ZIP · {} entries", archive.len());
    let mut listed = 0;
    for index in 0..archive.len() {
        let Ok(entry) = archive.by_index_raw(index) else {
            continue;
        };
        if entry.is_file() {
            contents.push('\n');
            contents.extend(entry.name().chars().filter(|c| !c.is_control()).take(30));
            listed += 1;
            if listed == 6 {
                break;
            }
        }
    }
    Some(PackagePreview::Excerpt(contents))
}

fn svg(path: &Path, resolution: u32) -> Option<DynamicImage> {
    let file = std::fs::File::open(path).ok()?;
    let mut input: Box<dyn Read> = if crate::storage::extension(path) == "svgz" {
        Box::new(flate2::read::GzDecoder::new(file))
    } else {
        Box::new(file)
    };
    let max = 4 << 20;
    let mut bytes = Vec::new();
    input.by_ref().take(max + 1).read_to_end(&mut bytes).ok()?;
    if bytes.len() as u64 > max || bytes.starts_with(&[0x1f, 0x8b]) {
        return None;
    }
    render_svg(&bytes, resolution)
}

pub(super) fn render_svg(bytes: &[u8], resolution: u32) -> Option<DynamicImage> {
    use resvg::{tiny_skia, usvg};
    static FONTS: std::sync::OnceLock<std::sync::Arc<usvg::fontdb::Database>> =
        std::sync::OnceLock::new();
    let mut options = usvg::Options {
        fontdb: FONTS
            .get_or_init(|| {
                let mut fonts = usvg::fontdb::Database::new();
                fonts.load_font_data(epaint_default_fonts::UBUNTU_LIGHT.to_vec());
                fonts.load_font_data(epaint_default_fonts::HACK_REGULAR.to_vec());
                if let Some(windows) = std::env::var_os("WINDIR") {
                    let directory = std::path::PathBuf::from(windows).join("Fonts");
                    for name in [
                        "arial.ttf",
                        "arialbd.ttf",
                        "ariali.ttf",
                        "arialbi.ttf",
                        "segoeui.ttf",
                        "times.ttf",
                        "timesbd.ttf",
                        "consola.ttf",
                        "calibri.ttf",
                        "calibrib.ttf",
                        "calibrii.ttf",
                        "calibriz.ttf",
                        "iskpota.ttf",
                        "nirmala.ttf",
                        "nirmalab.ttf",
                    ] {
                        if let Ok(file) = std::fs::File::open(directory.join(name)) {
                            let mut font = Vec::new();
                            if file.take((4 << 20) + 1).read_to_end(&mut font).is_ok()
                                && font.len() <= 4 << 20
                            {
                                fonts.load_font_data(font);
                            }
                        }
                    }
                }
                fonts.set_sans_serif_family("Ubuntu");
                fonts.set_serif_family("Times New Roman");
                fonts.set_monospace_family("Hack");
                std::sync::Arc::new(fonts)
            })
            .clone(),
        ..Default::default()
    };
    options.image_href_resolver.resolve_string = Box::new(|_, _| None);
    let resolve_data = usvg::ImageHrefResolver::default_data_resolver();
    options.image_href_resolver.resolve_data = Box::new(move |_, data, options| {
        let reader = image::ImageReader::new(std::io::Cursor::new(data.as_slice()))
            .with_guessed_format()
            .ok()?;
        let format = reader.format()?;
        let mime = match format {
            image::ImageFormat::Png => "image/png",
            image::ImageFormat::Jpeg => "image/jpeg",
            image::ImageFormat::Gif => "image/gif",
            image::ImageFormat::WebP => "image/webp",
            _ => return None,
        };
        let (width, height) = reader.into_dimensions().ok()?;
        if width > 4096 || height > 4096 || u64::from(width) * u64::from(height) > 4_194_304 {
            return None;
        }
        resolve_data(mime, data, options)
    });
    let tree = usvg::Tree::from_data(bytes, &options).ok()?;
    let size = tree.size();
    let scale = (resolution as f32 / size.width().max(size.height())).min(16.);
    let width = (size.width() * scale).ceil().max(1.) as u32;
    let height = (size.height() * scale).ceil().max(1.) as u32;
    let mut pixmap = tiny_skia::Pixmap::new(width, height)?;
    resvg::render(
        &tree,
        tiny_skia::Transform::from_scale(scale, scale),
        &mut pixmap.as_mut(),
    );
    let mut pixels = pixmap.take();
    for pixel in pixels.chunks_exact_mut(4) {
        let alpha = u16::from(pixel[3]);
        if alpha != 0 && alpha != 255 {
            for color in &mut pixel[..3] {
                *color = ((u16::from(*color) * 255 + alpha / 2) / alpha).min(255) as u8;
            }
        }
    }
    Some(RgbaImage::from_raw(width, height, pixels)?.into())
}

const PDF_LIMIT: u32 = 8 << 20;

// Some Windows PDF providers hang during process teardown. Keep that runtime
// out of Grid, and frame the bitmap so reading it never depends on pipe EOF.
fn pdf(path: &Path, resolution: u32) -> Option<DynamicImage> {
    use std::{
        os::windows::process::CommandExt,
        process::{Command, Stdio},
        sync::mpsc,
        time::Duration,
    };
    let mut command = Command::new(std::env::current_exe().ok()?);
    command
        .creation_flags(windows_sys::Win32::System::Threading::CREATE_NO_WINDOW)
        .env("GRID_PDF_PATH", path)
        .env("GRID_PDF_SIZE", resolution.to_string())
        .stdin(Stdio::null());
    #[cfg(not(test))]
    command
        .arg("--grid-pdf-helper")
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    // The test harness owns main and writes its progress to stdout.
    #[cfg(test)]
    command
        .args(["--exact", "preview::pdf_first_page"])
        .stdout(Stdio::null())
        .stderr(Stdio::piped());
    let mut child = command.spawn().ok()?;
    #[cfg(not(test))]
    let mut pipe = child.stdout.take()?;
    #[cfg(test)]
    let mut pipe = child.stderr.take()?;
    let (tx, rx) = mpsc::channel();
    let reader = std::thread::Builder::new().spawn(move || {
        let mut header = [0; 4];
        if pipe.read_exact(&mut header).is_ok() {
            let size = u32::from_le_bytes(header);
            if (1..=PDF_LIMIT).contains(&size) {
                let mut bytes = vec![0; size as usize];
                if pipe.read_exact(&mut bytes).is_ok() {
                    let _ = tx.send(bytes);
                }
            }
        }
    });
    let bytes = rx.recv_timeout(Duration::from_secs(15)).ok();
    // The read-only helper has released its document before sending the bitmap.
    // Reap it even if it failed, timed out, or got stuck exiting.
    let _ = child.kill();
    let _ = child.wait();
    if let Ok(reader) = reader {
        let _ = reader.join();
    }
    decode(
        image::ImageReader::new(std::io::Cursor::new(bytes?))
            .with_guessed_format()
            .ok()?,
        2048,
    )
}

pub(super) fn pdf_helper(mut output: impl std::io::Write) {
    let bytes = std::env::var_os("GRID_PDF_PATH")
        .and_then(|path| {
            let size = std::env::var("GRID_PDF_SIZE").ok()?.parse::<u32>().ok()?;
            pdf_bitmap(Path::new(&path), size.clamp(1, 1024))
        })
        .unwrap_or_default();
    if output
        .write_all(&(bytes.len() as u32).to_le_bytes())
        .is_ok()
    {
        let _ = output.write_all(&bytes);
        let _ = output.flush();
    }
}

fn pdf_bitmap(path: &Path, resolution: u32) -> Option<Vec<u8>> {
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
        options.SetDestinationWidth(resolution).ok()?;
    } else {
        options.SetDestinationHeight(resolution).ok()?;
    }
    let stream = InMemoryRandomAccessStream::new().ok()?;
    let render = page
        .RenderWithOptionsToStreamAsync(&stream, &options)
        .ok()?;
    let rendered = render.get();
    let _ = render.Close();
    rendered.ok()?;
    page.Close().ok()?;
    let len = stream.Size().ok()?;
    if len > u64::from(PDF_LIMIT) {
        return None;
    }
    let len = len as u32;
    let input = stream.GetInputStreamAt(0).ok()?;
    let reader = DataReader::CreateDataReader(&input).ok()?;
    let loaded = reader.LoadAsync(len).ok()?;
    let length = loaded.get();
    let _ = loaded.Close();
    let mut bytes = vec![0; length.ok()? as usize];
    reader.ReadBytes(&mut bytes).ok()?;
    let _ = reader.Close();
    let _ = stream.Close();
    Some(bytes)
}

fn shell(path: &Path, resolution: u32) -> Option<DynamicImage> {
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
                resolution.clamp(32, 1024),
                WTS_FORCEEXTRACTION,
                Some(&mut shared),
                None,
                None,
            )
            .ok()?;
        let shared = shared?;
        let bitmap = shared.GetSharedBitmap().ok()?;
        bitmap_pixels(bitmap, shared.GetFormat().ok() == Some(WTSAT_ARGB)).map(Into::into)
    }
}

pub(super) fn bitmap_pixels(bitmap: HBITMAP, alpha: bool) -> Option<RgbaImage> {
    unsafe {
        if bitmap == HBITMAP::default() {
            return None;
        }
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
                if !alpha {
                    p[3] = 255;
                } else if p[3] > 0 && p[3] < 255 {
                    let alpha = u16::from(p[3]);
                    for channel in &mut p[..3] {
                        *channel = ((u16::from(*channel) * 255 + alpha / 2) / alpha).min(255) as u8;
                    }
                }
            }
            RgbaImage::from_raw(w as u32, h as u32, pixels)
        })();
        let _ = DeleteDC(dc);
        result
    }
}

fn excerpt(bytes: &[u8]) -> Option<String> {
    if bytes.is_empty() {
        return Some("Empty file".into());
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
            return Some("Whitespace".into());
        }
        return Some(
            text.replace("\r\n", "\n")
                .replace('\r', "\n")
                .replace('\t', "  "),
        );
    }
    None
}

pub(super) fn page(text: &str) -> DynamicImage {
    text_image(text, 1.0, 7)
}

fn text_image(text: &str, scale: f32, lines: u32) -> DynamicImage {
    use ab_glyph::{Font, FontRef, point};
    let font = FontRef::try_from_slice(epaint_default_fonts::HACK_REGULAR).unwrap();
    let mut img = RgbaImage::from_pixel(
        (320. * scale) as u32,
        ((25. + lines as f32 * 17.) * scale) as u32,
        image::Rgba([35, 42, 55, 255]),
    );
    let (mut x, mut y) = (12., 19.);
    for c in text.chars() {
        if c == '\n' || x > 300. {
            x = 12.;
            y += 17.;
        }
        if y > 20. + (lines - 1) as f32 * 17. {
            break;
        }
        if c == '\n' {
            continue;
        }
        if let Some(g) = font.outline_glyph(
            font.glyph_id(c)
                .with_scale_and_position(17. * scale, point(x * scale, y * scale)),
        ) {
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

fn format_page(extension: &str) -> DynamicImage {
    if let Some(icon) = crate::app_accent::associated_icon(extension) {
        return DynamicImage::ImageRgba8(icon);
    }
    use ab_glyph::{Font, FontRef, point};
    let (label, accent) = match extension {
        "blend" => ("BLEND", [250, 177, 115]),
        "ai" => ("AI", [255, 186, 114]),
        "zip" | "7z" | "rar" | "gz" | "tar" => ("ARCHIVE", [237, 210, 126]),
        _ => ("FILE", [167, 202, 235]),
    };
    let mut image = RgbaImage::from_pixel(320, 144, image::Rgba([30, 34, 43, 255]));
    // A folded document silhouette with an archive zipper where applicable.
    for y in 27..117 {
        for x in 34..101 {
            if x + 27 < 101 || y >= 51 || x - 74 <= y - 27 {
                let shade = if x >= 74 && y < 51 { 185 } else { 255 };
                let zipper = label == "ARCHIVE" && (63..72).contains(&x) && y < 93 && y % 8 < 4;
                let color = if zipper {
                    [60, 54, 41]
                } else {
                    accent.map(|c| (c as u16 * shade / 255) as u8)
                };
                image.put_pixel(x, y, image::Rgba([color[0], color[1], color[2], 255]));
            }
        }
    }
    let format = extension.chars().take(9).collect::<String>().to_uppercase();
    let text = if format.is_empty() { label } else { &format };
    let font = FontRef::try_from_slice(epaint_default_fonts::HACK_REGULAR).unwrap();
    for (index, c) in text.chars().take(9).enumerate() {
        if let Some(glyph) = font.outline_glyph(
            font.glyph_id(c)
                .with_scale_and_position(30., point(120. + index as f32 * 18., 82.)),
        ) {
            let min = glyph.px_bounds().min;
            glyph.draw(|x, y, alpha| {
                if let Some(pixel) = image.get_pixel_mut_checked(
                    (x as i32 + min.x as i32) as u32,
                    (y as i32 + min.y as i32) as u32,
                ) {
                    for (channel, target) in pixel.0.iter_mut().zip(accent) {
                        *channel = (*channel as f32 * (1. - alpha) + target as f32 * alpha) as u8;
                    }
                }
            });
        }
    }
    image.into()
}

fn text_page(path: &Path, extension: &str, resolution: u32) -> Option<DynamicImage> {
    let mut bytes = Vec::new();
    std::fs::File::open(path)
        .ok()?
        .take(4096)
        .read_to_end(&mut bytes)
        .ok()?;
    if matches!(
        extension,
        "blend" | "ai" | "zip" | "7z" | "rar" | "gz" | "tar"
    ) {
        return Some(format_page(extension));
    }
    Some(excerpt(&bytes).map_or_else(
        || format_page(extension),
        |text| {
            if resolution >= 768 {
                text_image(&text, 2.5, 16)
            } else {
                page(&text)
            }
        },
    ))
}

fn pdf_backed(path: &Path) -> bool {
    let mut magic = [0; 5];
    std::fs::File::open(path)
        .and_then(|mut file| file.read_exact(&mut magic))
        .is_ok()
        && &magic == b"%PDF-"
}

pub fn render(path: &Path, width: u32, height: u32) -> Option<RgbaImage> {
    let extension = crate::storage::extension(path);
    let resolution = width.max(height).max(320);
    let styled = matches!(extension.as_str(), "txt" | "md");
    let office = super::office_thumbnail::supported(&extension);
    let image = if styled {
        super::text_thumbnail::render(path, extension == "md", resolution)
    } else if source_text(path, &extension) {
        text_page(path, &extension, resolution)
    } else {
        let mut package_excerpt = None;
        let camera = matches!(
            extension.as_str(),
            "dng" | "cr2" | "nef" | "nrw" | "arw" | "orf" | "rw2"
        );
        camera
            .then(|| super::document_preview::camera_preview(path))
            .flatten()
            .or_else(|| raster(path))
            .or_else(|| match extension.as_str() {
                "psd" | "psb" | "psdt" | "pdd" => {
                    super::photoshop_preview::load_at(path, resolution)
                }
                "svg" | "svgz" => svg(path, resolution),
                _ => match zip_preview(path, &extension) {
                    Some(PackagePreview::Image(image)) => Some(image),
                    Some(PackagePreview::Excerpt(excerpt)) => {
                        package_excerpt = Some(excerpt);
                        None
                    }
                    None => None,
                },
            })
            .or_else(|| super::document_preview::adobe_preview(path, &extension))
            .or_else(|| {
                if extension == "pdf"
                    || matches!(extension.as_str(), "ai" | "ait") && pdf_backed(path)
                {
                    pdf(path, resolution)
                } else {
                    None
                }
            })
            .or_else(|| unsafe {
                CoInitializeEx(None, COINIT_MULTITHREADED).ok()?;
                let result = shell(path, resolution);
                CoUninitialize();
                result
            })
            .or_else(|| super::office_thumbnail::render(path, &extension, resolution))
            .or_else(|| package_excerpt.map(|excerpt| page(&excerpt)))
            .or_else(|| {
                if matches!(extension.as_str(), "mdb" | "accdb") {
                    super::document_preview::access_excerpt(path).map(|excerpt| page(&excerpt))
                } else {
                    None
                }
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
                text_page(path, &extension, resolution)
            })
    }?;
    if image.width() <= width && image.height() <= height {
        Some(image.into_rgba8())
    } else if styled || office {
        Some(
            image
                .resize(width, height, image::imageops::FilterType::Lanczos3)
                .into_rgba8(),
        )
    } else {
        Some(image.thumbnail(width, height).into_rgba8())
    }
}

pub(super) fn source_text(path: &Path, extension: &str) -> bool {
    matches!(
        extension,
        "txt"
            | "md"
            | "mdx"
            | "rst"
            | "log"
            | "csv"
            | "tsv"
            | "ini"
            | "cfg"
            | "env"
            | "json"
            | "jsonc"
            | "toml"
            | "yaml"
            | "yml"
            | "xml"
            | "xaml"
            | "xsl"
            | "htm"
            | "html"
            | "css"
            | "scss"
            | "sass"
            | "less"
            | "vue"
            | "svelte"
            | "js"
            | "jsx"
            | "jsxinc"
            | "mjs"
            | "cjs"
            | "ts"
            | "tsx"
            | "mts"
            | "cts"
            | "rs"
            | "py"
            | "pyw"
            | "go"
            | "java"
            | "kt"
            | "kts"
            | "cs"
            | "fs"
            | "fsx"
            | "vb"
            | "c"
            | "h"
            | "cpp"
            | "cxx"
            | "cc"
            | "hpp"
            | "swift"
            | "m"
            | "mm"
            | "dart"
            | "rb"
            | "php"
            | "pl"
            | "lua"
            | "zig"
            | "sql"
            | "sh"
            | "bash"
            | "zsh"
            | "fish"
            | "bat"
            | "cmd"
            | "ps1"
            | "psm1"
            | "psd1"
            | "sln"
            | "slnx"
            | "csproj"
            | "vcxproj"
            | "rsproj"
            | "ipynb"
            | "srt"
            | "vtt"
            | "cube"
            | "mogrtxml"
    ) || path
        .file_name()
        .and_then(|name| name.to_str())
        .is_some_and(|name| {
            [
                "Dockerfile",
                "Containerfile",
                "Makefile",
                "CMakeLists.txt",
                ".gitignore",
                ".gitattributes",
                ".editorconfig",
                ".env",
            ]
            .iter()
            .any(|known| name.eq_ignore_ascii_case(known))
        })
}

#[test]
fn previews_content_without_relying_on_extension() {
    assert_eq!(excerpt(b"hello\r\nworld").as_deref(), Some("hello\nworld"));
    assert_eq!(excerpt(&[255, 254, 65, 0]).as_deref(), Some("A"));
    assert_eq!(excerpt(&[0, 255]), None);
    assert_eq!(excerpt(&[]).as_deref(), Some("Empty file"));
    assert_ne!(page("A").to_rgba8(), page("B").to_rgba8());
}

#[test]
fn previews_code_as_source_text() -> std::io::Result<()> {
    let dir = tempfile::tempdir()?;
    for (name, code) in [
        ("index.html", "<script>console.log('source')</script>"),
        ("main.css", ".card { padding: 1rem; }"),
        ("main.rs", "fn main() {}"),
    ] {
        let path = dir.path().join(name);
        std::fs::write(&path, code)?;
        assert_eq!(render(&path, 320, 200).unwrap(), page(code).into_rgba8());
    }
    Ok(())
}

#[test]
fn text_and_markdown_thumbnails_preserve_their_layout() -> std::io::Result<()> {
    let directory = tempfile::tempdir()?;
    let text = directory.path().join("notes.txt");
    std::fs::write(&text, "A\r\n\r\n\tB")?;
    let image = render(&text, 800, 600).unwrap();
    let ink_left = |rows: std::ops::Range<u32>| {
        (0..image.width()).find(|&x| {
            rows.clone().any(|y| {
                let pixel = image.get_pixel(x, y);
                pixel[3] > 225 && pixel[0] < 150
            })
        })
    };
    assert!(ink_left(0..30).unwrap() + 18 < ink_left(43..75).unwrap());
    assert_eq!(ink_left(30..40), None);

    let markdown = directory.path().join("notes.md");
    std::fs::write(
        &markdown,
        "# Heading\n\n[Reference](https://example.com)\n\n| A | B |\n| --- | --- |\n| 1 | 2 |",
    )?;
    let image = render(&markdown, 640, 420).unwrap();
    assert!(image.pixels().any(|p| p[2] > 135 && p[0] < 100));
    assert!(image.pixels().any(|p| p.0 == [223, 231, 240, 255]));
    Ok(())
}

#[test]
fn high_resolution_preview_keeps_vector_detail() -> std::io::Result<()> {
    let dir = tempfile::tempdir()?;
    let file = dir.path().join("large.svg");
    std::fs::write(
        &file,
        r#"<svg xmlns="http://www.w3.org/2000/svg" width="1200" height="600"><rect width="1200" height="600" fill="red"/></svg>"#,
    )?;
    let quick = render(&file, 1024, 768).unwrap();
    assert_eq!(quick.dimensions(), (1024, 512));
    assert_eq!(quick.get_pixel(500, 250).0, [255, 0, 0, 255]);
    Ok(())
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

#[test]
fn renders_embedded_design_document_and_svg_previews() {
    use image::ImageEncoder;
    use std::io::Write;
    let temp = tempfile::tempdir().unwrap();
    let mut png = Vec::new();
    image::codecs::png::PngEncoder::new(&mut png)
        .write_image(&[32, 128, 220, 255], 1, 1, image::ExtendedColorType::Rgba8)
        .unwrap();
    for (filename, entry) in [
        ("design.kra", "preview.png"),
        ("design.ora", "mergedimage.png"),
        ("document.odt", "Thumbnails/thumbnail.png"),
        ("slides.pptx", "docProps/thumbnail.png"),
        ("comic.cbz", "01.png"),
    ] {
        let path = temp.path().join(filename);
        let mut archive = zip::ZipWriter::new(std::fs::File::create(&path).unwrap());
        archive
            .start_file(entry, zip::write::SimpleFileOptions::default())
            .unwrap();
        archive.write_all(&png).unwrap();
        archive.finish().unwrap();
        assert_eq!(
            render(&path, 80, 46).unwrap().into_raw(),
            [32, 128, 220, 255]
        );
    }
    let file = temp.path().join("thumbnail.svg");
    std::fs::write(&file, r#"<svg xmlns="http://www.w3.org/2000/svg" width="64" height="32"><rect width="64" height="32" fill="red" fill-opacity="0.5"/></svg>"#).unwrap();
    let pixel = *render(&file, 80, 46).unwrap().get_pixel(20, 20);
    assert_eq!(pixel.0, [255, 0, 0, 128]);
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
            let image = shell(&path, 320);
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
    if std::env::var_os("GRID_PDF_PATH").is_some() {
        pdf_helper(std::io::stderr().lock());
        return;
    }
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
    assert!(pdf(&path, 320).is_some());
    assert_eq!(render(&path, 320, 200).unwrap().dimensions(), (100, 200));
}
