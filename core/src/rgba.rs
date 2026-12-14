use crate::{Error, Result, Session, Size, pixels};
use image::{DynamicImage, RgbaImage, metadata::Orientation};

pub const MAX_RGBA_INPUT_BYTES: usize = 20 * 1024 * 1024;
pub const MAX_ICC_INPUT_BYTES: usize = crate::input::ICC_LIMIT;

#[derive(Clone, Copy)]
pub enum Alpha {
    Straight,
    /// RGBA8 values premultiplied in the encoded color space.
    Premultiplied,
}

/// Use orientation 1 or omit the profile only when the pixels are already
/// oriented or are known to be in sRGB, respectively.
pub struct RgbaInput<'a> {
    pub pixels: &'a [u8],
    pub size: Size,
    pub row_stride: usize,
    pub orientation: u8,
    pub alpha: Alpha,
    pub icc: Option<&'a [u8]>,
}

impl Session {
    pub fn open_rgba(input: RgbaInput<'_>) -> Result<Self> {
        let size = input.size.bounded()?;
        let orientation =
            Orientation::from_exif(input.orientation).ok_or(Error::InvalidOrientation)?;
        let row_bytes = size.width as usize * 4;
        let height = size.height as usize;
        let last_pixel = input
            .row_stride
            .checked_mul(height - 1)
            .and_then(|offset| offset.checked_add(row_bytes))
            .ok_or(Error::ResourceLimit)?;
        if input.pixels.len() > MAX_RGBA_INPUT_BYTES {
            return Err(Error::ResourceLimit);
        }
        if input.row_stride < row_bytes || input.pixels.len() < last_pixel {
            return Err(Error::InvalidImage);
        }
        let mut rgba = Vec::with_capacity(row_bytes * height);
        for row in input.pixels[..last_pixel].chunks(input.row_stride) {
            rgba.extend_from_slice(&row[..row_bytes]);
        }
        if let Alpha::Premultiplied = input.alpha {
            for pixel in rgba.chunks_exact_mut(4) {
                let alpha = u32::from(pixel[3]);
                if alpha == 0 {
                    continue;
                }
                for channel in &mut pixel[..3] {
                    if u32::from(*channel) > alpha {
                        return Err(Error::InvalidImage);
                    }
                    *channel = ((u32::from(*channel) * 255 + alpha / 2) / alpha) as u8;
                }
            }
        }
        let image = RgbaImage::from_raw(size.width, size.height, rgba).ok_or(Error::Internal)?;
        let mut image = DynamicImage::ImageRgba8(image);
        image.apply_orientation(orientation);
        let mut image = image.into_rgba8();
        if let Some(icc) = input.icc {
            crate::input::color(&mut image, icc)?;
        }
        pixels::clear_hidden(&mut image);
        Ok(Self {
            image,
            source_id: crate::revision()?,
        })
    }
}
