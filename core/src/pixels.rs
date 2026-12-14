use crate::{CancelToken, Rect, Result, Size};
use image::{Rgba, RgbaImage};
use std::sync::LazyLock;

static LINEAR: LazyLock<[f32; 256]> = LazyLock::new(|| {
    std::array::from_fn(|v| {
        let c = v as f32 / 255.0;
        if c <= 0.04045 {
            c / 12.92
        } else {
            ((c + 0.055) / 1.055).powf(2.4)
        }
    })
});

fn encode(c: f32) -> u8 {
    let c = c.clamp(0.0, 1.0);
    let s = if c <= 0.0031308 {
        c * 12.92
    } else {
        1.055 * c.powf(1.0 / 2.4) - 0.055
    };
    (s * 255.0).round() as u8
}

fn premul(pixel: [u8; 4]) -> [f32; 4] {
    let alpha = f32::from(pixel[3]) / 255.0;
    [
        LINEAR[pixel[0] as usize] * alpha,
        LINEAR[pixel[1] as usize] * alpha,
        LINEAR[pixel[2] as usize] * alpha,
        alpha,
    ]
}

fn straight(pixel: [f32; 4]) -> [u8; 4] {
    let alpha = pixel[3].clamp(0.0, 1.0);
    let quantized = (alpha * 255.0).round() as u8;
    if quantized == 0 {
        return [0; 4];
    }
    [
        encode(pixel[0] / alpha),
        encode(pixel[1] / alpha),
        encode(pixel[2] / alpha),
        quantized,
    ]
}

pub(super) fn clear_hidden(image: &mut RgbaImage) {
    for p in image.pixels_mut() {
        if p[3] == 0 {
            *p = Rgba([0; 4]);
        }
    }
}

pub(super) fn cover(image: &mut RgbaImage, rect: Rect, cancel: &CancelToken) -> Result<()> {
    for y in rect.top..rect.bottom {
        cancel.check()?;
        for x in rect.left..rect.right {
            image.put_pixel(x, y, Rgba([0, 0, 0, 255]));
        }
    }
    Ok(())
}

fn sample_axis(at: u32, output: u32, source: u32) -> (u32, u32, f32) {
    let position = (((f64::from(at) + 0.5) * f64::from(source) / f64::from(output)) - 0.5)
        .clamp(0.0, f64::from(source - 1));
    let first = position.floor() as u32;
    (first, (first + 1).min(source - 1), position.fract() as f32)
}

pub(super) fn resize(source: &RgbaImage, size: Size, cancel: &CancelToken) -> Result<RgbaImage> {
    let horizontal: Vec<_> = (0..size.width)
        .map(|x| sample_axis(x, size.width, source.width()))
        .collect();
    let mut result = RgbaImage::new(size.width, size.height);
    for y in 0..size.height {
        cancel.check()?;
        let (y0, y1, fy) = sample_axis(y, size.height, source.height());
        for (x, &(x0, x1, fx)) in horizontal.iter().enumerate() {
            let a = premul(source.get_pixel(x0, y0).0);
            let b = premul(source.get_pixel(x1, y0).0);
            let c = premul(source.get_pixel(x0, y1).0);
            let d = premul(source.get_pixel(x1, y1).0);
            let value = std::array::from_fn(|i| {
                let top = a[i] * (1.0 - fx) + b[i] * fx;
                let bottom = c[i] * (1.0 - fx) + d[i] * fx;
                top * (1.0 - fy) + bottom * fy
            });
            result.put_pixel(x as u32, y, Rgba(straight(value)));
        }
    }
    Ok(result)
}

pub(super) fn over(pixel: &mut Rgba<u8>, color: [u8; 3], alpha: f32) {
    if alpha <= 0.0 {
        return;
    }
    let dst = premul(pixel.0);
    let inv = 1.0 - alpha;
    let result = std::array::from_fn(|i| {
        if i == 3 {
            alpha + dst[i] * inv
        } else {
            LINEAR[color[i] as usize] * alpha + dst[i] * inv
        }
    });
    *pixel = Rgba(straight(result));
}
