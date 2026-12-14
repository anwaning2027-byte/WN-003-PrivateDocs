use crate::{CancelToken, Error, Rect, Result, input::chunks};
use image::RgbaImage;
use std::io::{self, Cursor, Write};

const MAX_PNG_BYTES: usize = 24 * 1024 * 1024;

struct Limited<'a> {
    data: Vec<u8>,
    cancel: &'a CancelToken,
    overflow: bool,
}
impl Write for Limited<'_> {
    fn write(&mut self, data: &[u8]) -> io::Result<usize> {
        if self.cancel.check().is_err() {
            return Err(io::Error::other("cancelled"));
        }
        if self.data.len().saturating_add(data.len()) > MAX_PNG_BYTES {
            self.overflow = true;
            return Err(io::Error::other("output limit"));
        }
        self.data.extend(data);
        Ok(data.len())
    }
    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

pub(super) fn encode(image: &RgbaImage, cancel: &CancelToken) -> Result<Vec<u8>> {
    cancel.check()?;
    let mut sink = Limited {
        data: Vec::new(),
        cancel,
        overflow: false,
    };
    let encoded = (|| {
        let mut encoder = png::Encoder::new(&mut sink, image.width(), image.height());
        encoder.set_color(png::ColorType::Rgba);
        encoder.set_depth(png::BitDepth::Eight);
        encoder.set_source_srgb(png::SrgbRenderingIntent::RelativeColorimetric);
        let mut writer = encoder.write_header()?;
        writer.write_image_data(image.as_raw())?;
        writer.finish()
    })();
    cancel.check()?;
    if sink.overflow {
        return Err(Error::ResourceLimit);
    }
    encoded.map_err(|_| Error::OutputEncoding)?;
    Ok(sink.data)
}

pub(super) fn verify(
    png: &[u8],
    expected: &RgbaImage,
    covered: &[Rect],
    cancel: &CancelToken,
) -> Result<()> {
    if png.len() > MAX_PNG_BYTES {
        return Err(Error::OutputValidation);
    }
    let mut phase = 0;
    for item in chunks(png).map_err(|_| Error::OutputValidation)? {
        cancel.check()?;
        let (kind, bytes) = item.map_err(|_| Error::OutputValidation)?;
        phase = match (phase, &kind) {
            (0, b"IHDR") if bytes.len() == 13 && bytes[8..] == [8, 6, 0, 0, 0] => 1,
            (1, b"sRGB") if bytes == [1] => 2,
            (2 | 3, b"IDAT") => 3,
            (3, b"IEND") if bytes.is_empty() => 4,
            _ => return Err(Error::OutputValidation),
        };
    }
    if phase != 4 {
        return Err(Error::OutputValidation);
    }
    // Read the actual encoded bytes through the standalone decoder.
    let mut decoder = png::Decoder::new(Cursor::new(png));
    decoder.set_limits(png::Limits {
        bytes: crate::MAX_PIXELS as usize * 8,
    });
    let mut reader = decoder.read_info().map_err(|_| Error::OutputValidation)?;
    if reader.info().size() != expected.dimensions() {
        return Err(Error::OutputValidation);
    }
    let mut pixels = vec![0; expected.as_raw().len()];
    let decoded = reader
        .next_frame(&mut pixels)
        .map_err(|_| Error::OutputValidation)?;
    if decoded.buffer_size() != pixels.len() || pixels != *expected.as_raw() {
        return Err(Error::OutputValidation);
    }
    if pixels
        .chunks_exact(4)
        .any(|p| p[3] == 0 && p[..3] != [0; 3])
    {
        return Err(Error::OutputValidation);
    }
    let width = expected.width() as usize;
    for rect in covered {
        for y in rect.top..rect.bottom {
            cancel.check()?;
            for x in rect.left..rect.right {
                if pixels[(y as usize * width + x as usize) * 4 + 3] != 255 {
                    return Err(Error::OutputValidation);
                }
            }
        }
    }
    Ok(())
}
