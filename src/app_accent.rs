use super::{Color32, Path, design, storage};
use std::{
    collections::HashMap,
    time::{Duration, Instant},
};
use windows::{
    Win32::{
        Graphics::Gdi::{DeleteObject, HBITMAP},
        UI::{
            Shell::*,
            WindowsAndMessaging::{DestroyIcon, GetIconInfo, HICON, ICONINFO},
        },
    },
    core::{PCWSTR, PWSTR},
};

pub(super) struct AppAccents {
    colors: HashMap<String, Color32>,
    icons: HashMap<String, Option<super::egui::TextureHandle>>,
    refresh_at: Instant,
}

impl Default for AppAccents {
    fn default() -> Self {
        Self {
            colors: HashMap::new(),
            icons: HashMap::new(),
            refresh_at: Instant::now(),
        }
    }
}

impl AppAccents {
    pub(super) fn icon(
        &mut self,
        ctx: &super::egui::Context,
        extension: &str,
    ) -> Option<&super::egui::TextureHandle> {
        self.icons
            .entry(extension.to_owned())
            .or_insert_with(|| {
                let image = associated_icon(extension)?;
                let pixels = super::egui::ColorImage::from_rgba_unmultiplied(
                    [image.width() as usize, image.height() as usize],
                    image.as_raw(),
                );
                Some(ctx.load_texture(format!("app-icon-{extension}"), pixels, Default::default()))
            })
            .as_ref()
    }

    pub(super) fn get(&mut self, path: &Path) -> Color32 {
        let now = Instant::now();
        if now >= self.refresh_at || self.colors.len() >= 512 {
            self.colors.clear();
            self.icons.clear();
            self.refresh_at = now + Duration::from_secs(15);
        }
        let extension = storage::extension(path);
        if extension.is_empty() {
            return design::asset_tint("");
        }
        if let Some(&color) = self.colors.get(&extension) {
            return color;
        }
        let color = association_color(&extension).unwrap_or_else(|| design::asset_tint(&extension));
        self.colors.insert(extension, color);
        color
    }
}

fn association(extension: &str, kind: ASSOCSTR) -> Option<String> {
    let association: Vec<u16> = format!(".{extension}").encode_utf16().chain([0]).collect();

    let mut buffer = [0u16; 1024];
    let mut length = buffer.len() as u32;
    unsafe {
        AssocQueryStringW(
            ASSOCF_NONE,
            kind,
            PCWSTR(association.as_ptr()),
            PCWSTR::null(),
            PWSTR(buffer.as_mut_ptr()),
            &mut length,
        )
        .ok()
        .ok()?;
    }
    let value = String::from_utf16_lossy(&buffer[..buffer.iter().position(|&unit| unit == 0)?]);
    (!value.is_empty()).then_some(value)
}

pub(super) fn associated_icon(extension: &str) -> Option<image::RgbaImage> {
    association(extension, ASSOCSTR_EXECUTABLE)
        .as_deref()
        .and_then(executable_icon)
        .or_else(|| {
            let location = association(extension, ASSOCSTR_DEFAULTICON)?;
            let (file, index) = location
                .rsplit_once(',')
                .and_then(|(file, index)| Some((file, index.trim().parse::<i32>().ok()?)))
                .unwrap_or((&location, 0));
            icon_resource(file.trim().trim_matches('"'), index)
        })
}

fn association_color(extension: &str) -> Option<Color32> {
    let executable = association(extension, ASSOCSTR_EXECUTABLE);
    let name = executable
        .as_deref()
        .and_then(|path| Path::new(path).file_stem())
        .and_then(|name| name.to_str());
    if let Some(color) = name.and_then(brand_color) {
        return Some(color);
    }
    if let Some(color) = association(extension, ASSOCSTR_FRIENDLYAPPNAME)
        .as_deref()
        .and_then(brand_color)
    {
        return Some(color);
    }
    executable
        .as_deref()
        .and_then(executable_icon)
        .as_ref()
        .and_then(palette_color)
}

pub(super) fn brand_color(name: &str) -> Option<Color32> {
    let name = name.to_ascii_lowercase();
    let rgb = match name.as_str() {
        "winword" | "word" | "microsoft word" => [98, 158, 255],
        "excel" | "microsoft excel" => [75, 198, 132],
        "powerpnt" | "powerpoint" | "microsoft powerpoint" => [245, 131, 100],
        "msaccess" | "access" | "microsoft access" => [238, 111, 131],
        "outlook" | "microsoft outlook" => [76, 175, 253],
        "onenote" | "microsoft onenote" => [198, 131, 239],
        "visio" | "microsoft visio" => [111, 151, 255],
        "photoshop" | "adobe photoshop" => [49, 168, 255],
        "illustrator" | "adobe illustrator" => [255, 154, 0],
        "afterfx" | "adobe after effects" | "after effects" => [153, 153, 255],
        "adobe premiere pro" | "premiere pro" => [173, 153, 255],
        "indesign" | "adobe indesign" => [255, 93, 143],
        "lightroom" | "adobe lightroom" | "adobe lightroom classic" => [74, 193, 255],
        "acrobat" | "acrord32" | "adobe acrobat" => [248, 104, 101],
        "blender" => [251, 153, 58],
        "code" | "visual studio code" => [73, 174, 246],
        "devenv" | "microsoft visual studio" => [186, 133, 245],
        "msedge" | "microsoft edge" => [62, 201, 191],
        _ => return None,
    };
    Some(Color32::from_rgb(rgb[0], rgb[1], rgb[2]))
}

fn executable_icon(executable: &str) -> Option<image::RgbaImage> {
    icon_resource(executable, 0)
}

fn icon_resource(file: &str, index: i32) -> Option<image::RgbaImage> {
    let path: Vec<u16> = file.encode_utf16().chain([0]).collect();
    unsafe {
        let mut icon = HICON::default();
        if ExtractIconExW(PCWSTR(path.as_ptr()), index, Some(&mut icon), None, 1) != 1
            || icon.0 == 0
        {
            return None;
        }
        let mut info = ICONINFO::default();
        let obtained = GetIconInfo(icon, &mut info).is_ok();
        let _ = DestroyIcon(icon);
        if !obtained {
            return None;
        }
        let image = super::preview::bitmap_pixels(info.hbmColor, true);
        for bitmap in [info.hbmColor, info.hbmMask] {
            if bitmap != HBITMAP::default() {
                let _ = DeleteObject(bitmap);
            }
        }
        image
    }
}

fn palette_color(image: &image::RgbaImage) -> Option<Color32> {
    let mut buckets = [([0u32; 3], 0u32); 512];
    for pixel in image.pixels() {
        let [r, g, b, alpha] = pixel.0;
        let brightest = r.max(g).max(b);
        let darkest = r.min(g).min(b);
        if alpha < 160 || brightest < 70 || brightest - darkest < 30 {
            continue;
        }
        let index = ((r as usize / 32) << 6) | ((g as usize / 32) << 3) | (b as usize / 32);
        let weight = u32::from(brightest - darkest);
        let (sum, votes) = &mut buckets[index];
        for (total, channel) in sum.iter_mut().zip([r, g, b]) {
            *total += u32::from(channel) * weight;
        }
        *votes += weight;
    }
    let (sum, votes) = buckets.into_iter().max_by_key(|(_, votes)| *votes)?;
    if votes == 0 {
        return None;
    }
    let [r, g, b] = sum.map(|channel| (channel / votes) as u8);
    Some(Color32::from_rgb(r, g, b).lerp_to_gamma(Color32::WHITE, 0.20))
}

#[test]
fn accents_follow_app_identity_and_ignore_gray_icon_backgrounds() {
    assert_ne!(brand_color("WINWORD"), brand_color("EXCEL"));
    assert_eq!(brand_color("Code"), brand_color("Visual Studio Code"));
    let mut icon = image::RgbaImage::from_pixel(8, 8, image::Rgba([240, 240, 240, 255]));
    icon.put_pixel(1, 1, image::Rgba([30, 140, 240, 255]));
    icon.put_pixel(2, 2, image::Rgba([250, 0, 0, 0]));
    let color = palette_color(&icon).unwrap();
    assert!(color.b() > color.g() && color.g() > color.r());
}
