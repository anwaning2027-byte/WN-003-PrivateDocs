use crate::{
    CancelToken, Error, OutputFormat, Rect, Result, Size, input, pixels,
    plan::{Encoding, PngEffort},
};
use image::{
    ExtendedColorType, ImageEncoder, ImageFormat, Rgba, RgbaImage,
    codecs::{jpeg::JpegEncoder, webp::WebPEncoder},
};
use std::io::{self, Cursor, Write};

const MAX_OUTPUT_BYTES: usize = 24 * 1024 * 1024;
pub(super) const SRGB: &[u8] = include_bytes!("../assets/sRGB-v2-micro.icc");

pub(super) struct Limited<'a> {
    pub(super) data: Vec<u8>,
    pub(super) overflow: bool,
    limit: usize,
    cancel: &'a CancelToken,
}
impl<'a> Limited<'a> {
    pub(super) fn new(limit: usize, cancel: &'a CancelToken) -> Self {
        Self {
            data: Vec::new(),
            overflow: false,
            limit,
            cancel,
        }
    }
}
impl Write for Limited<'_> {
    fn write(&mut self, data: &[u8]) -> io::Result<usize> {
        if self.cancel.check().is_err() {
            return Err(io::Error::other("cancelled"));
        }
        if self.data.len().saturating_add(data.len()) > self.limit {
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

fn png_encode(
    image: &RgbaImage,
    effort: PngEffort,
    out: impl Write,
) -> std::result::Result<(), png::EncodingError> {
    let mut encoder = png::Encoder::new(out, image.width(), image.height());
    encoder.set_color(png::ColorType::Rgba);
    encoder.set_depth(png::BitDepth::Eight);
    encoder.set_source_srgb(png::SrgbRenderingIntent::RelativeColorimetric);
    encoder.set_compression(match effort {
        PngEffort::Fast => png::Compression::Fast,
        PngEffort::Balanced => png::Compression::Balanced,
        PngEffort::Best => png::Compression::High,
    });
    let mut writer = encoder.write_header()?;
    writer.write_image_data(image.as_raw())?;
    writer.finish()
}

fn jpeg_encode(
    image: &RgbaImage,
    quality: u8,
    matte: [u8; 3],
    out: impl Write,
    cancel: &CancelToken,
) -> Result<()> {
    let mut rgb = Vec::with_capacity(image.as_raw().len() / 4 * 3);
    for row in image.rows() {
        cancel.check()?;
        for pixel in row {
            let mut dst = Rgba([matte[0], matte[1], matte[2], 255]);
            pixels::over(
                &mut dst,
                [pixel[0], pixel[1], pixel[2]],
                f32::from(pixel[3]) / 255.0,
            );
            rgb.extend_from_slice(&dst.0[..3]);
        }
    }
    let mut encoder = JpegEncoder::new_with_quality(out, quality);
    encoder
        .set_icc_profile(SRGB.to_vec())
        .map_err(|_| Error::OutputEncoding)?;
    encoder
        .write_image(&rgb, image.width(), image.height(), ExtendedColorType::Rgb8)
        .map_err(|_| Error::OutputEncoding)
}

pub(super) fn encode(
    image: &RgbaImage,
    encoding: Encoding,
    cancel: &CancelToken,
) -> Result<Vec<u8>> {
    cancel.check()?;
    let mut sink = Limited::new(MAX_OUTPUT_BYTES, cancel);
    let encoded = match encoding {
        Encoding::Png { effort } => {
            png_encode(image, effort, &mut sink).map_err(|_| Error::OutputEncoding)
        }
        Encoding::Jpeg { quality, matte } => jpeg_encode(image, quality, matte, &mut sink, cancel),
        Encoding::Webp {} => {
            let mut encoder = WebPEncoder::new_lossless(&mut sink);
            encoder
                .set_icc_profile(SRGB.to_vec())
                .map_err(|_| Error::OutputEncoding)?;
            encoder
                .write_image(
                    image.as_raw(),
                    image.width(),
                    image.height(),
                    ExtendedColorType::Rgba8,
                )
                .map_err(|_| Error::OutputEncoding)
        }
    };
    cancel.check()?;
    if sink.overflow {
        return Err(Error::ResourceLimit);
    }
    encoded?;
    Ok(sink.data)
}

fn png_decode(bytes: &[u8], size: Size, cancel: &CancelToken) -> Result<RgbaImage> {
    let mut phase = 0;
    for item in input::chunks(bytes).map_err(|_| Error::OutputValidation)? {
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
    let mut decoder = png::Decoder::new(Cursor::new(bytes));
    decoder.set_limits(png::Limits {
        bytes: crate::MAX_PIXELS as usize * 8,
    });
    let mut reader = decoder.read_info().map_err(|_| Error::OutputValidation)?;
    if reader.info().size() != (size.width, size.height) {
        return Err(Error::OutputValidation);
    }
    let mut pixels = vec![0; size.width as usize * size.height as usize * 4];
    let decoded = reader
        .next_frame(&mut pixels)
        .map_err(|_| Error::OutputValidation)?;
    if decoded.buffer_size() != pixels.len() {
        return Err(Error::OutputValidation);
    }
    RgbaImage::from_raw(size.width, size.height, pixels).ok_or(Error::OutputValidation)
}

pub(super) fn read(
    bytes: &[u8],
    format: OutputFormat,
    size: Size,
    cancel: &CancelToken,
) -> Result<RgbaImage> {
    cancel.check()?;
    if bytes.len() > MAX_OUTPUT_BYTES {
        return Err(Error::OutputValidation);
    }
    let kind = match format {
        OutputFormat::Png => return png_decode(bytes, size, cancel),
        OutputFormat::Jpeg => {
            if !bytes.starts_with(&[0xff, 0xd8]) {
                return Err(Error::OutputValidation);
            }
            let parsed = input::jpeg_header(bytes, true).map_err(|_| Error::OutputValidation)?;
            if parsed.size != size || parsed.icc.as_deref() != Some(SRGB) {
                return Err(Error::OutputValidation);
            }
            ImageFormat::Jpeg
        }
        OutputFormat::Webp => {
            let parsed = crate::webp::header(bytes, true).map_err(|_| Error::OutputValidation)?;
            if parsed.size != Some(size) || parsed.icc != Some(SRGB) {
                return Err(Error::OutputValidation);
            }
            ImageFormat::WebP
        }
    };
    let image = image::load_from_memory_with_format(bytes, kind)
        .map_err(|_| Error::OutputValidation)?
        .into_rgba8();
    if Size::from(&image) != size {
        return Err(Error::OutputValidation);
    }
    cancel.check()?;
    Ok(image)
}

pub(super) fn verify(
    bytes: &[u8],
    format: OutputFormat,
    expected: &RgbaImage,
    covered: &[Rect],
    cancel: &CancelToken,
) -> Result<()> {
    let decoded = read(bytes, format, Size::from(expected), cancel)?;
    if format != OutputFormat::Jpeg && decoded != *expected {
        return Err(Error::OutputValidation);
    }
    if decoded.pixels().any(|p| p[3] == 0 && p.0[..3] != [0; 3]) {
        return Err(Error::OutputValidation);
    }
    for rect in covered {
        for y in rect.top..rect.bottom {
            cancel.check()?;
            for x in rect.left..rect.right {
                if decoded.get_pixel(x, y)[3] != 255 {
                    return Err(Error::OutputValidation);
                }
            }
        }
    }
    Ok(())
}
