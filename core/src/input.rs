use crate::{Error, MAX_EDGE, MAX_INPUT_BYTES, MAX_PIXELS, Result, Size, pixels};
use image::{
    DynamicImage, ImageDecoder, ImageFormat, ImageReader, Limits, RgbaImage, metadata::Orientation,
};
use moxcms::{ColorProfile, Layout, TransformOptions};
use std::io::Cursor;

pub(super) const PNG_SIGNATURE: &[u8] = b"\x89PNG\r\n\x1a\n";
pub(crate) const ICC_LIMIT: usize = 64 * 1024;
const STANDARD_CHRM: [u32; 8] = [31270, 32900, 64000, 33000, 30000, 60000, 15000, 6000];

pub(super) fn chunks(data: &[u8]) -> Result<impl Iterator<Item = Result<([u8; 4], &[u8])>>> {
    let mut rest = data
        .strip_prefix(PNG_SIGNATURE)
        .ok_or(Error::InvalidImage)?;
    Ok(std::iter::from_fn(move || {
        if rest.is_empty() {
            return None;
        }
        let entry = (|| {
            let size = u32::from_be_bytes(rest.get(..4)?.try_into().ok()?) as usize;
            let end = 8_usize.checked_add(size)?;
            let record = rest.get(..end.checked_add(4)?)?;
            let kind = record[4..8].try_into().ok()?;
            let contents = &record[8..end];
            let stored = u32::from_be_bytes(record[end..].try_into().ok()?);
            if crc32fast::hash(&record[4..end]) != stored {
                return None;
            }
            rest = &rest[record.len()..];
            Some((kind, contents))
        })();
        if entry.is_none() {
            rest = &[];
        }
        Some(entry.ok_or(Error::InvalidImage))
    }))
}

struct PngHeader {
    size: Size,
    orientation: u8,
    icc: Option<Vec<u8>>,
}

fn png_header(data: &[u8]) -> Result<PngHeader> {
    let mut chunks = chunks(data)?;
    let (tag, header) = chunks.next().ok_or(Error::InvalidImage)??;
    if &tag != b"IHDR" || header.len() != 13 {
        return Err(Error::InvalidImage);
    }
    let size = Size {
        width: u32::from_be_bytes(header[..4].try_into().unwrap()),
        height: u32::from_be_bytes(header[4..8].try_into().unwrap()),
    }
    .bounded()?;
    if header[8] == 16 {
        return Err(Error::UnsupportedImage);
    }
    let mut icc = None;
    let mut srgb = false;
    let mut seen_gamma = false;
    let mut seen_chroma = false;
    let mut unsupported_color = false;
    let mut exif = None;
    let mut has_data = false;
    let mut ended = false;
    for entry in chunks {
        let (tag, bytes) = entry?;
        if ended {
            return Err(Error::InvalidImage);
        }
        match &tag {
            b"IHDR" => return Err(Error::InvalidImage),
            b"acTL" | b"fcTL" | b"fdAT" => return Err(Error::UnsupportedImage),
            b"IDAT" => has_data = true,
            b"IEND" => {
                if !bytes.is_empty() {
                    return Err(Error::InvalidImage);
                }
                ended = true;
            }
            b"iCCP" => {
                if icc.is_some() || srgb || has_data || bytes.is_empty() {
                    return Err(Error::InvalidColorProfile);
                }
                if bytes.len() > ICC_LIMIT {
                    return Err(Error::ResourceLimit);
                }
                icc = Some(inflate_profile(bytes)?);
            }
            b"sRGB" => {
                if srgb || icc.is_some() || has_data || bytes.len() != 1 || bytes[0] > 3 {
                    return Err(Error::InvalidColorProfile);
                }
                srgb = true;
            }
            b"gAMA" => {
                if has_data || seen_gamma || bytes.len() != 4 || bytes == [0; 4] {
                    return Err(Error::InvalidColorProfile);
                }
                seen_gamma = true;
                unsupported_color |= bytes != 45455_u32.to_be_bytes();
            }
            b"cHRM" => {
                if has_data || seen_chroma || bytes.len() != 32 {
                    return Err(Error::InvalidColorProfile);
                }
                seen_chroma = true;
                unsupported_color |= bytes
                    .chunks_exact(4)
                    .zip(STANDARD_CHRM)
                    .any(|(actual, expected)| actual != expected.to_be_bytes());
            }
            b"cICP" | b"mDCV" | b"cLLI" => return Err(Error::UnsupportedColorProfile),
            b"eXIf" => {
                if exif.is_some() {
                    return Err(Error::InvalidOrientation);
                }
                if bytes.len() > ICC_LIMIT {
                    return Err(Error::ResourceLimit);
                }
                exif = Some(exif_orientation(bytes)?);
            }
            _ => {}
        }
    }
    if !has_data || !ended {
        return Err(Error::InvalidImage);
    }
    if unsupported_color && icc.is_none() {
        return Err(if srgb {
            Error::InvalidColorProfile
        } else {
            Error::UnsupportedColorProfile
        });
    }
    Ok(PngHeader {
        size,
        orientation: exif.unwrap_or(1),
        icc,
    })
}

fn inflate_profile(chunk: &[u8]) -> Result<Vec<u8>> {
    let end = chunk
        .iter()
        .position(|&byte| byte == 0)
        .ok_or(Error::InvalidColorProfile)?;
    if !(1..=79).contains(&end) || chunk.get(end + 1) != Some(&0) {
        return Err(Error::InvalidColorProfile);
    }
    let compressed = chunk.get(end + 2..).ok_or(Error::InvalidColorProfile)?;
    fdeflate::decompress_to_vec_bounded(compressed, ICC_LIMIT).map_err(|error| match error {
        fdeflate::BoundedDecompressionError::OutputTooLarge { .. } => Error::ResourceLimit,
        _ => Error::InvalidColorProfile,
    })
}
pub(crate) struct JpegHeader {
    pub(crate) size: Size,
    orientation: u8,
    pub(crate) icc: Option<Vec<u8>>,
}

pub(crate) fn jpeg_header(data: &[u8], strict_output: bool) -> Result<JpegHeader> {
    let mut at = 2;
    let mut image = None;
    let mut orientation = None;
    let mut icc_parts: Vec<Option<&[u8]>> = Vec::new();
    let mut saw_scan = false;
    loop {
        if data.get(at) != Some(&0xff) {
            return Err(Error::InvalidImage);
        }
        while data.get(at) == Some(&0xff) {
            at += 1;
        }
        let marker = *data.get(at).ok_or(Error::InvalidImage)?;
        at += 1;
        if marker == 0xd9 {
            if !saw_scan || at != data.len() {
                return Err(Error::InvalidImage);
            }
            break;
        }
        if matches!(marker, 0 | 1 | 0xd0..=0xd8) {
            return Err(Error::InvalidImage);
        }
        let count = u16::from_be_bytes(
            data.get(at..at + 2)
                .ok_or(Error::InvalidImage)?
                .try_into()
                .unwrap(),
        ) as usize;
        if count < 2 {
            return Err(Error::InvalidImage);
        }
        let part = data.get(at + 2..at + count).ok_or(Error::InvalidImage)?;
        at += count;
        if strict_output {
            match marker {
                0xe0 if part.len() == 14 && part.starts_with(b"JFIF\0") && part[12..] == [0, 0] => {
                }
                0xe2 if part.starts_with(b"ICC_PROFILE\0") => {}
                0xe0..=0xef | 0xfe => return Err(Error::InvalidImage),
                _ => {}
            }
        }
        match marker {
            0xc0..=0xc3 | 0xc5..=0xc7 | 0xc9..=0xcb | 0xcd..=0xcf => {
                if !matches!(marker, 0xc0..=0xc2) {
                    return Err(Error::UnsupportedImage);
                }
                if part.len() < 6 || image.is_some() {
                    return Err(Error::InvalidImage);
                }
                if part[0] != 8 || !matches!(part[5], 1 | 3) {
                    return Err(Error::UnsupportedImage);
                }
                image = Some(
                    Size {
                        height: u32::from(u16::from_be_bytes([part[1], part[2]])),
                        width: u32::from(u16::from_be_bytes([part[3], part[4]])),
                    }
                    .bounded()?,
                );
            }
            0xe1 if part.starts_with(b"Exif\0\0") => {
                if orientation.is_some() {
                    return Err(Error::InvalidOrientation);
                }
                orientation = Some(exif_orientation(&part[6..])?);
            }
            0xe2 if part.starts_with(b"ICC_PROFILE\0") => {
                let header = part.get(12..14).ok_or(Error::InvalidColorProfile)?;
                let index = usize::from(header[0]);
                let count = usize::from(header[1]);
                if index == 0 || index > count {
                    return Err(Error::InvalidColorProfile);
                }
                if icc_parts.is_empty() {
                    icc_parts.resize(count, None);
                }
                if icc_parts.len() != count || icc_parts[index - 1].is_some() {
                    return Err(Error::InvalidColorProfile);
                }
                icc_parts[index - 1] = Some(&part[14..]);
            }
            0xda => {
                if image.is_none() {
                    return Err(Error::InvalidImage);
                }
                saw_scan = true;
                loop {
                    let offset = data
                        .get(at..)
                        .and_then(|b| b.iter().position(|&v| v == 0xff))
                        .ok_or(Error::InvalidImage)?;
                    at += offset;
                    let first = at;
                    while data.get(at) == Some(&0xff) {
                        at += 1;
                    }
                    match data.get(at).copied().ok_or(Error::InvalidImage)? {
                        0 | 0xd0..=0xd7 => at += 1,
                        _ => {
                            at = first;
                            break;
                        }
                    }
                }
            }
            _ => {}
        }
    }
    let icc = if icc_parts.is_empty() {
        None
    } else {
        let mut profile = Vec::new();
        for part in icc_parts {
            let bytes = part.ok_or(Error::InvalidColorProfile)?;
            if profile.len() + bytes.len() > ICC_LIMIT {
                return Err(Error::ResourceLimit);
            }
            profile.extend(bytes);
        }
        Some(profile)
    };
    Ok(JpegHeader {
        size: image.ok_or(Error::InvalidImage)?,
        orientation: orientation.unwrap_or(1),
        icc,
    })
}

pub(crate) fn exif_orientation(data: &[u8]) -> Result<u8> {
    let little = match data.get(..2) {
        Some(b"II") => true,
        Some(b"MM") => false,
        _ => return Err(Error::InvalidOrientation),
    };
    let u16_at = |offset: usize| -> Option<u16> {
        let b = data.get(offset..offset.checked_add(2)?)?.try_into().ok()?;
        Some(if little {
            u16::from_le_bytes(b)
        } else {
            u16::from_be_bytes(b)
        })
    };
    let u32_at = |offset: usize| -> Option<u32> {
        let b = data.get(offset..offset.checked_add(4)?)?.try_into().ok()?;
        Some(if little {
            u32::from_le_bytes(b)
        } else {
            u32::from_be_bytes(b)
        })
    };
    if u16_at(2) != Some(42) {
        return Err(Error::InvalidOrientation);
    }
    let start = u32_at(4).ok_or(Error::InvalidOrientation)? as usize;
    if start < 8 {
        return Err(Error::InvalidOrientation);
    }
    let count = usize::from(u16_at(start).ok_or(Error::InvalidOrientation)?);
    let first = start.checked_add(2).ok_or(Error::InvalidOrientation)?;
    let end = first
        .checked_add(count * 12)
        .ok_or(Error::InvalidOrientation)?;
    if u32_at(end).is_none() {
        return Err(Error::InvalidOrientation);
    }
    let mut orientation = None;
    for i in 0..count {
        let entry = first + i * 12;
        if u16_at(entry) != Some(0x112) {
            continue;
        }
        let value = u16_at(entry + 8).ok_or(Error::InvalidOrientation)?;
        if u16_at(entry + 2) != Some(3)
            || u32_at(entry + 4) != Some(1)
            || value > 8
            || orientation.is_some()
        {
            return Err(Error::InvalidOrientation);
        }
        orientation = Some(value as u8);
    }
    // Undefined orientation (0) uses the same default as an absent tag.
    Ok(orientation.unwrap_or(1).max(1))
}

pub(super) fn color(image: &mut RgbaImage, profile: &[u8]) -> Result<()> {
    if profile.len() > ICC_LIMIT {
        return Err(Error::ResourceLimit);
    }
    let size = profile.get(..4).ok_or(Error::InvalidColorProfile)?;
    if profile.len() < 132
        || u32::from_be_bytes(size.try_into().unwrap()) as usize != profile.len()
        || profile.get(36..40) != Some(b"acsp")
    {
        return Err(Error::InvalidColorProfile);
    }
    if profile.get(16..20) != Some(b"RGB ") {
        return Err(Error::UnsupportedColorProfile);
    }
    // Restrict the supported K2 profiles to RGB display matrix/TRC.
    let count = u32::from_be_bytes(profile[128..132].try_into().unwrap()) as usize;
    if count > 64 || 132 + count * 12 > profile.len() {
        return Err(Error::InvalidColorProfile);
    }
    let mut required = [false; 6];
    for entry in profile[132..132 + count * 12].chunks_exact(12) {
        let offset = u32::from_be_bytes(entry[4..8].try_into().unwrap()) as usize;
        let size = u32::from_be_bytes(entry[8..12].try_into().unwrap()) as usize;
        if offset < 132 + count * 12
            || size < 8
            || offset
                .checked_add(size)
                .is_none_or(|end| end > profile.len())
        {
            return Err(Error::InvalidColorProfile);
        }
        if entry.starts_with(b"A2B")
            || entry.starts_with(b"B2A")
            || entry.starts_with(b"D2B")
            || entry.starts_with(b"B2D")
        {
            return Err(Error::UnsupportedColorProfile);
        }
        if let Some(index) = [b"rXYZ", b"gXYZ", b"bXYZ", b"rTRC", b"gTRC", b"bTRC"]
            .iter()
            .position(|tag| &entry[..4] == *tag)
        {
            if required[index] {
                return Err(Error::InvalidColorProfile);
            }
            required[index] = true;
        }
    }
    if !required.iter().all(|value| *value) {
        return Err(Error::UnsupportedColorProfile);
    }
    let source = ColorProfile::new_from_slice(profile).map_err(|_| Error::InvalidColorProfile)?;
    let destination = ColorProfile::new_srgb();
    let transform = source
        .create_transform_8bit(
            Layout::Rgb,
            &destination,
            Layout::Rgb,
            TransformOptions::default(),
        )
        .map_err(|_| Error::UnsupportedColorProfile)?;
    let width = image.width() as usize;
    let mut rgb = vec![0; width * 3];
    let mut converted = rgb.clone();
    for row in image.as_mut().chunks_exact_mut(width * 4) {
        for (pixel, target) in row.chunks_exact(4).zip(rgb.chunks_exact_mut(3)) {
            target.copy_from_slice(&pixel[..3]);
        }
        transform
            .transform(&rgb, &mut converted)
            .map_err(|_| Error::InvalidColorProfile)?;
        for (pixel, values) in row.chunks_exact_mut(4).zip(converted.chunks_exact(3)) {
            pixel[..3].copy_from_slice(values);
        }
    }
    Ok(())
}

pub(super) fn normalize(bytes: &[u8]) -> Result<RgbaImage> {
    normalize_admitted(bytes, |_| Ok(()))
}

pub(super) fn normalize_admitted(
    bytes: &[u8],
    admit: impl FnOnce(Size) -> Result<()>,
) -> Result<RgbaImage> {
    if bytes.len() > MAX_INPUT_BYTES {
        return Err(Error::ResourceLimit);
    }
    let (format, size, exif, profile) = if bytes.starts_with(PNG_SIGNATURE) {
        let parsed = png_header(bytes)?;
        (
            ImageFormat::Png,
            parsed.size,
            parsed.orientation,
            parsed.icc,
        )
    } else if bytes.starts_with(&[0xff, 0xd8]) {
        let parsed = jpeg_header(bytes, false)?;
        (
            ImageFormat::Jpeg,
            parsed.size,
            parsed.orientation,
            parsed.icc,
        )
    } else if crate::webp::is_webp(bytes) {
        let parsed = crate::webp::header(bytes, false)?;
        (
            ImageFormat::WebP,
            parsed.size.ok_or(Error::InvalidImage)?,
            parsed.orientation,
            parsed.icc.map(<[u8]>::to_vec),
        )
    } else {
        return Err(Error::UnsupportedFormat);
    };
    let orientation = Orientation::from_exif(exif).ok_or(Error::InvalidOrientation)?;
    let oriented = if (5..=8).contains(&exif) {
        Size {
            width: size.height,
            height: size.width,
        }
    } else {
        size
    };
    admit(oriented)?;
    let mut reader = ImageReader::with_format(Cursor::new(bytes), format);
    let mut limits = Limits::default();
    limits.max_image_width = Some(MAX_EDGE);
    limits.max_image_height = Some(MAX_EDGE);
    limits.max_alloc = Some(MAX_PIXELS * 8);
    reader.limits(limits);
    let decoder = reader.into_decoder().map_err(decode_error)?;
    if decoder.dimensions() != (size.width, size.height) {
        return Err(Error::InvalidImage);
    }
    let mut source = DynamicImage::from_decoder(decoder).map_err(decode_error)?;
    source.apply_orientation(orientation);
    let mut image = source.into_rgba8();
    if let Some(profile) = profile {
        color(&mut image, &profile)?;
    }
    pixels::clear_hidden(&mut image);
    Ok(image)
}

fn decode_error(error: image::ImageError) -> Error {
    if matches!(error, image::ImageError::Limits(_)) {
        Error::ResourceLimit
    } else {
        Error::InvalidImage
    }
}
