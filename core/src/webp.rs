use crate::{Error, Result, Size, input::exif_orientation};

pub(crate) fn is_webp(bytes: &[u8]) -> bool {
    bytes.starts_with(b"RIFF") && bytes.get(8..12) == Some(b"WEBP")
}

pub(crate) struct Header<'a> {
    pub size: Option<Size>,
    pub orientation: u8,
    pub icc: Option<&'a [u8]>,
}

/// Validate RIFF boundaries and the supported static chunk profile. In strict
/// output mode unknown chunks are forbidden and the bitstream must be lossless.
pub(crate) fn header(bytes: &[u8], strict_output: bool) -> Result<Header<'_>> {
    if !is_webp(bytes) {
        return Err(Error::InvalidImage);
    }
    let length = u32::from_le_bytes(bytes[4..8].try_into().unwrap()) as usize;
    if length.checked_add(8) != Some(bytes.len()) {
        return Err(Error::InvalidImage);
    }
    let mut rest = &bytes[12..];
    let mut icc = None;
    let mut exif = None;
    let mut xmp = false;
    let mut alpha = false;
    let mut x_flags = None;
    let mut size = None;
    let mut image = None;
    let mut frame_alpha = false;
    let mut first = true;
    while !rest.is_empty() {
        let header = rest.get(..8).ok_or(Error::InvalidImage)?;
        let length = u32::from_le_bytes(header[4..8].try_into().unwrap()) as usize;
        let end = 8_usize.checked_add(length).ok_or(Error::InvalidImage)?;
        let body = rest.get(8..end).ok_or(Error::InvalidImage)?;
        rest = rest.get(end..).ok_or(Error::InvalidImage)?;
        if !length.is_multiple_of(2) {
            if rest.first() != Some(&0) {
                return Err(Error::InvalidImage);
            }
            rest = &rest[1..];
        }
        match &header[..4] {
            b"VP8X" => {
                if !first || body.len() != 10 || body[0] & 0xc1 != 0 || body[1..4] != [0; 3] {
                    return Err(Error::InvalidImage);
                }
                if body[0] & 2 != 0 {
                    return Err(Error::UnsupportedImage);
                }
                let read = |start: usize| {
                    u32::from_le_bytes([body[start], body[start + 1], body[start + 2], 0]) + 1
                };
                size = Some(
                    Size {
                        width: read(4),
                        height: read(7),
                    }
                    .bounded()?,
                );
                x_flags = Some(body[0]);
            }
            b"ANIM" | b"ANMF" => return Err(Error::UnsupportedImage),
            b"ICCP" => {
                if icc.is_some() || x_flags.is_none() || alpha || image.is_some() || body.is_empty()
                {
                    return Err(Error::InvalidColorProfile);
                }
                if body.len() > super::input::ICC_LIMIT {
                    return Err(Error::ResourceLimit);
                }
                icc = Some(body);
            }
            b"ALPH" => {
                if strict_output || alpha || x_flags.is_none() || image.is_some() || body.is_empty()
                {
                    return Err(Error::InvalidImage);
                }
                alpha = true;
            }
            b"VP8 " | b"VP8L" => {
                let lossless = &header[..4] == b"VP8L";
                if image.is_some() || (alpha && lossless) || (strict_output && !lossless) {
                    return Err(Error::InvalidImage);
                }
                let frame = if lossless {
                    if body.len() < 5 || body[0] != 0x2f {
                        return Err(Error::InvalidImage);
                    }
                    let flags = u32::from_le_bytes(body[1..5].try_into().unwrap());
                    if flags >> 29 != 0 {
                        return Err(Error::UnsupportedImage);
                    }
                    frame_alpha = flags & (1 << 28) != 0;
                    Size {
                        width: (flags & 0x3fff) + 1,
                        height: ((flags >> 14) & 0x3fff) + 1,
                    }
                } else {
                    if body.len() < 10 || body[0] & 1 != 0 || body[3..6] != [0x9d, 0x01, 0x2a] {
                        return Err(Error::InvalidImage);
                    }
                    Size {
                        width: u32::from(u16::from_le_bytes([body[6], body[7]]) & 0x3fff),
                        height: u32::from(u16::from_le_bytes([body[8], body[9]]) & 0x3fff),
                    }
                }
                .bounded()?;
                if size.is_some_and(|canvas| canvas != frame) {
                    return Err(Error::InvalidImage);
                }
                image = Some(frame);
            }
            b"EXIF" => {
                if strict_output || x_flags.is_none() || exif.is_some() {
                    return Err(Error::InvalidOrientation);
                }
                if body.len() > super::input::ICC_LIMIT {
                    return Err(Error::ResourceLimit);
                }
                exif = Some(exif_orientation(
                    body.strip_prefix(b"Exif\0\0").unwrap_or(body),
                )?);
            }
            b"XMP " => {
                if strict_output || x_flags.is_none() || xmp {
                    return Err(Error::InvalidImage);
                }
                xmp = true;
            }
            _ if strict_output => return Err(Error::InvalidImage),
            _ => {}
        }
        first = false;
    }
    let image = image.ok_or(Error::InvalidImage)?;
    if strict_output && (x_flags.is_none() || icc.is_none()) {
        return Err(Error::InvalidImage);
    }
    if let Some(flags) = x_flags {
        let actual = (if icc.is_some() { 0x20 } else { 0 })
            | (if alpha || frame_alpha { 0x10 } else { 0 })
            | (if exif.is_some() { 8 } else { 0 })
            | (if xmp { 4 } else { 0 });
        // The VP8L alpha-use hint can be set when the encoder included an
        // alpha channel whose samples are all opaque. Only enforce fixed-file
        // metadata bits and the alpha requirement for separate ALPH chunks.
        if flags & 0x2c != actual & 0x2c || (alpha && flags & 0x10 == 0) {
            return Err(Error::InvalidImage);
        }
    }
    Ok(Header {
        size: Some(image),
        orientation: exif.unwrap_or(1),
        icc,
    })
}
