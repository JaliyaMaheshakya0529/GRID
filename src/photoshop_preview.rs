use flate2::read::ZlibDecoder;
use image::{DynamicImage, Rgba, RgbaImage};
use std::{
    fs::File,
    io::{BufReader, Read, Seek, SeekFrom},
    path::Path,
};

#[cfg(test)]
fn load(path: &Path) -> Option<DynamicImage> {
    load_at(path, 320)
}

pub(super) fn load_at(path: &Path, resolution: u32) -> Option<DynamicImage> {
    load_document(path, resolution, false).or_else(|| load_document(path, resolution, true))
}

fn load_document(path: &Path, resolution: u32, embedded: bool) -> Option<DynamicImage> {
    let mut file = BufReader::new(File::open(path).ok()?);
    let length = file.get_ref().metadata().ok()?.len();
    let header = read::<26>(&mut file)?;
    if &header[..4] != b"8BPS" {
        return None;
    }
    let version = u16::from_be_bytes([header[4], header[5]]);
    if !matches!(version, 1 | 2) {
        return None;
    }
    let channels = u16::from_be_bytes([header[12], header[13]]) as usize;
    let height = u32::from_be_bytes(header[14..18].try_into().ok()?) as usize;
    let width = u32::from_be_bytes(header[18..22].try_into().ok()?) as usize;
    let depth = u16::from_be_bytes([header[22], header[23]]);
    let mode = u16::from_be_bytes([header[24], header[25]]);
    let color_data = u32::from_be_bytes(read(&mut file)?) as u64;
    let palette = if mode == 2 && color_data == 768 {
        Some(read::<768>(&mut file)?)
    } else {
        file.seek(SeekFrom::Current(color_data as i64)).ok()?;
        None
    };
    let resource_size = u32::from_be_bytes(read(&mut file)?) as u64;
    let resource_end = file.stream_position().ok()?.checked_add(resource_size)?;
    if resource_end > length {
        return None;
    }
    if embedded {
        return thumbnail(&mut file, resource_end);
    }
    file.seek(SeekFrom::Start(resource_end)).ok()?;
    let layer_bytes = if version == 1 {
        u32::from_be_bytes(read(&mut file)?) as u64
    } else {
        u64::from_be_bytes(read(&mut file)?)
    };
    let composite_offset = file.stream_position().ok()?.checked_add(layer_bytes)?;
    if composite_offset > length
        || !(1..=300_000).contains(&width)
        || !(1..=300_000).contains(&height)
    {
        return None;
    }
    let color_channels = match mode {
        1 | 2 => 1,
        3 => 3,
        4 => 4,
        _ => return None,
    };
    if !(color_channels..=56).contains(&channels) || !matches!(depth, 8 | 16) {
        return None;
    }
    file.seek(SeekFrom::Start(composite_offset)).ok()?;
    let compression = u16::from_be_bytes(read(&mut file)?);
    let sample_bytes = depth as usize / 8;
    let row_bytes = width * sample_bytes;
    let rows = color_channels * height;
    let mut offsets = Vec::new();
    if compression == 1 {
        offsets.reserve(rows + 1);
        let mut offset = file
            .stream_position()
            .ok()?
            .checked_add((channels * height * (version as usize * 2)) as u64)?;
        for _ in 0..rows {
            offsets.push(offset);
            let count = if version == 1 {
                u16::from_be_bytes(read(&mut file)?) as u64
            } else {
                u32::from_be_bytes(read(&mut file)?) as u64
            };
            offset = offset.checked_add(count)?;
            if offset > length {
                return None;
            }
        }
        offsets.push(offset);
    }
    let data_start = file.stream_position().ok()?;
    let resolution = resolution.clamp(1, 1024) as usize;
    let max_dimension = width.max(height).max(resolution);
    let output_width = (width * resolution / max_dimension).max(1);
    let output_height = (height * resolution / max_dimension).max(1);
    let mut samples = vec![[0; 4]; output_width * output_height];
    let mut row = vec![0; row_bytes];
    let mut packed = Vec::new();
    match compression {
        0 | 1 => {
            for channel in 0..color_channels {
                for y in 0..output_height {
                    let index = channel * height + sample_position(y, output_height, height);
                    if compression == 0 {
                        file.seek(SeekFrom::Start(
                            data_start.checked_add((index * row_bytes) as u64)?,
                        ))
                        .ok()?;
                        file.read_exact(&mut row).ok()?;
                    } else {
                        let size = usize::try_from(offsets[index + 1] - offsets[index]).ok()?;
                        if size > row_bytes * 2 + 128 {
                            return None;
                        }
                        packed.resize(size, 0);
                        file.seek(SeekFrom::Start(offsets[index])).ok()?;
                        file.read_exact(&mut packed).ok()?;
                        unpack_row(&packed, &mut row)?;
                    }
                    sample_row(
                        &row,
                        &mut samples[y * output_width..][..output_width],
                        channel,
                        width,
                        sample_bytes,
                    );
                }
            }
        }
        2 | 3 if rows.checked_mul(row_bytes)? <= 128 << 20 => {
            let mut decoded = ZlibDecoder::new(file.take(128 << 20));
            for channel in 0..color_channels {
                let mut y = 0;
                for source_y in 0..height {
                    decoded.read_exact(&mut row).ok()?;
                    if y == output_height || source_y != sample_position(y, output_height, height) {
                        continue;
                    }
                    if compression == 3 {
                        if depth == 8 {
                            for x in 1..row.len() {
                                row[x] = row[x].wrapping_add(row[x - 1]);
                            }
                        } else {
                            let mut previous = 0u16;
                            for word in row.chunks_exact_mut(2) {
                                previous =
                                    previous.wrapping_add(u16::from_be_bytes([word[0], word[1]]));
                                word.copy_from_slice(&previous.to_be_bytes());
                            }
                        }
                    }
                    sample_row(
                        &row,
                        &mut samples[y * output_width..][..output_width],
                        channel,
                        width,
                        sample_bytes,
                    );
                    y += 1;
                }
            }
        }
        _ => return None,
    }
    Some(
        RgbaImage::from_fn(output_width as u32, output_height as u32, |x, y| {
            let [a, b, c, d] = samples[y as usize * output_width + x as usize];
            let [r, g, b] = match mode {
                1 => [a; 3],
                2 => palette.as_ref().map_or([a; 3], |palette| {
                    let index = a as usize;
                    [palette[index], palette[256 + index], palette[512 + index]]
                }),
                4 => [a, b, c].map(|channel| (u16::from(channel) * u16::from(d) / 255) as u8),
                _ => [a, b, c],
            };
            Rgba([r, g, b, 255])
        })
        .into(),
    )
}

fn read<const N: usize>(file: &mut impl Read) -> Option<[u8; N]> {
    let mut value = [0; N];
    file.read_exact(&mut value).ok()?;
    Some(value)
}

fn thumbnail(file: &mut BufReader<File>, end: u64) -> Option<DynamicImage> {
    for _ in 0..8192 {
        if file.stream_position().ok()?.checked_add(12)? > end || &read::<4>(file)? != b"8BIM" {
            break;
        }
        let id = u16::from_be_bytes(read(file)?);
        let name_len = read::<1>(file)?[0] as i64;
        file.seek(SeekFrom::Current(name_len + (name_len + 1) % 2))
            .ok()?;
        let size = u32::from_be_bytes(read(file)?) as u64;
        let next = file.stream_position().ok()?.checked_add(size + size % 2)?;
        if next > end {
            break;
        }
        if matches!(id, 1033 | 1036) && (29..=4 << 20).contains(&size) {
            let header = read::<28>(file)?;
            if header[..4] == [0, 0, 0, 1] {
                let mut encoded = vec![0; size as usize - header.len()];
                file.read_exact(&mut encoded).ok()?;
                if let Some(image) =
                    super::preview::decode_embedded(&encoded, Some(image::ImageFormat::Jpeg))
                {
                    if id == 1033 {
                        let mut bgr = image.into_rgb8();
                        for pixel in bgr.pixels_mut() {
                            pixel.0.swap(0, 2);
                        }
                        return Some(bgr.into());
                    }
                    return Some(image);
                }
            }
        }
        file.seek(SeekFrom::Start(next)).ok()?;
    }
    None
}

fn sample_position(index: usize, output: usize, input: usize) -> usize {
    (2 * index + 1) * input / (2 * output)
}

fn sample_row(row: &[u8], output: &mut [[u8; 4]], channel: usize, width: usize, stride: usize) {
    let count = output.len();
    for (x, pixel) in output.iter_mut().enumerate() {
        pixel[channel] = row[sample_position(x, count, width) * stride];
    }
}

fn unpack_row(packed: &[u8], row: &mut [u8]) -> Option<()> {
    let mut remaining = row;
    let mut bytes = packed.iter().copied();
    while !remaining.is_empty() {
        match bytes.next()? as i8 {
            -128 => {}
            count @ 0..=127 => {
                let (output, rest) = remaining.split_at_mut_checked(count as usize + 1)?;
                for value in output {
                    *value = bytes.next()?;
                }
                remaining = rest;
            }
            count => {
                let (output, rest) =
                    remaining.split_at_mut_checked((1 - i16::from(count)) as usize)?;
                output.fill(bytes.next()?);
                remaining = rest;
            }
        }
    }
    Some(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    fn document(version: u16) -> Vec<u8> {
        let mut bytes = b"8BPS".to_vec();
        bytes.extend(version.to_be_bytes());
        bytes.extend([0; 6]);
        bytes.extend(3u16.to_be_bytes());
        bytes.extend(1u32.to_be_bytes());
        bytes.extend(2u32.to_be_bytes());
        bytes.extend(8u16.to_be_bytes());
        bytes.extend(3u16.to_be_bytes());
        bytes.extend([0; 4]); // Color mode data.
        bytes
    }

    #[test]
    fn renders_psd_and_psb_without_embedded_thumbnail() {
        let temp = tempfile::tempdir().unwrap();
        let pixels = [255, 0, 0, 255, 0, 0];
        for (version, compression) in [(1, 0), (1, 1), (2, 1), (2, 2), (1, 3)] {
            let path = temp
                .path()
                .join(if version == 1 { "test.psd" } else { "test.psb" });
            let mut bytes = document(version);
            bytes.extend([0; 4]);
            bytes.extend(vec![0; version as usize * 4]);
            bytes.extend((compression as u16).to_be_bytes());
            match compression {
                0 => bytes.extend(pixels),
                1 => {
                    for _ in 0..3 {
                        if version == 1 {
                            bytes.extend(3u16.to_be_bytes());
                        } else {
                            bytes.extend(3u32.to_be_bytes());
                        }
                    }
                    for pair in pixels.chunks_exact(2) {
                        bytes.push(1);
                        bytes.extend(pair);
                    }
                }
                _ => {
                    let mut encoder =
                        flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::fast());
                    let input = if compression == 3 {
                        [255, 1, 0, 255, 0, 0]
                    } else {
                        pixels
                    };
                    encoder.write_all(&input).unwrap();
                    bytes.extend(encoder.finish().unwrap());
                }
            }
            std::fs::write(&path, bytes).unwrap();
            let image = load(&path).unwrap().into_rgba8();
            assert_eq!(image.into_raw(), [255, 0, 0, 255, 0, 255, 0, 255]);
        }
    }

    #[test]
    fn decodes_photoshop_thumbnail_and_rejects_truncation() {
        let mut jpeg = Vec::new();
        image::codecs::jpeg::JpegEncoder::new(&mut jpeg)
            .encode(&[240, 30, 40], 1, 1, image::ExtendedColorType::Rgb8)
            .unwrap();
        let mut resource = b"8BIM".to_vec();
        resource.extend(1036u16.to_be_bytes());
        resource.extend([0, 0]);
        resource.extend(((28 + jpeg.len()) as u32).to_be_bytes());
        resource.extend(1u32.to_be_bytes());
        resource.extend([0; 24]);
        resource.extend(jpeg);
        if resource.len() % 2 == 1 {
            resource.push(0);
        }
        let mut bytes = document(1);
        bytes.extend((resource.len() as u32).to_be_bytes());
        bytes.extend(resource);
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("thumbnail.psd");
        std::fs::write(&path, &bytes).unwrap();
        let image = load(&path).unwrap().into_rgb8();
        assert_eq!(image.dimensions(), (1, 1));
        assert!(image.get_pixel(0, 0)[0] > 220);
        bytes.pop();
        std::fs::write(&path, bytes).unwrap();
        assert!(load(&path).is_none());
    }
}
