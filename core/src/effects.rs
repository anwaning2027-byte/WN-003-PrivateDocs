use crate::{CancelToken, Error, Rect, Result, Size, plan::Effect};
use image::{Rgba, RgbaImage};

pub(super) fn region(
    image: &mut RgbaImage,
    rect: Rect,
    effect: Effect,
    cancel: &CancelToken,
) -> Result<()> {
    match effect {
        Effect::Solid { color } => cover(image, rect, color, cancel),
        Effect::Mosaic { block_px } => mosaic(image, rect, u32::from(block_px), cancel),
        Effect::Blur { radius_px } => blur(image, rect, usize::from(radius_px), cancel),
    }
}

pub(super) fn cover(
    image: &mut RgbaImage,
    rect: Rect,
    color: [u8; 3],
    cancel: &CancelToken,
) -> Result<()> {
    let [r, g, b] = color;
    for y in rect.top..rect.bottom {
        cancel.check()?;
        for x in rect.left..rect.right {
            image.put_pixel(x, y, Rgba([r, g, b, 255]));
        }
    }
    Ok(())
}

fn average(sum: [f64; 4], count: usize) -> [f32; 4] {
    sum.map(|v| (v / count as f64) as f32)
}

fn add(sum: &mut [f64; 4], values: [f32; 4], sign: f64) {
    for (total, value) in sum.iter_mut().zip(values) {
        *total += sign * f64::from(value);
    }
}

fn mosaic(image: &mut RgbaImage, rect: Rect, block: u32, cancel: &CancelToken) -> Result<()> {
    for y in (rect.top..rect.bottom).step_by(block as usize) {
        cancel.check()?;
        for x in (rect.left..rect.right).step_by(block as usize) {
            let (x1, y1) = ((x + block).min(rect.right), (y + block).min(rect.bottom));
            let mut sum = [0.0; 4];
            for row in y..y1 {
                for column in x..x1 {
                    add(
                        &mut sum,
                        super::pixels::premul(image.get_pixel(column, row).0),
                        1.0,
                    );
                }
            }
            let color = Rgba(super::pixels::straight(average(
                sum,
                ((x1 - x) * (y1 - y)) as usize,
            )));
            for row in y..y1 {
                for column in x..x1 {
                    image.put_pixel(column, row, color);
                }
            }
        }
    }
    Ok(())
}

/// Separable clipped box blur. Read only inside the selected rectangle and
/// keep one bounded scratch buffer; outside pixels are unchanged.
fn blur(image: &mut RgbaImage, rect: Rect, radius: usize, cancel: &CancelToken) -> Result<()> {
    let size = Size {
        width: rect.right - rect.left,
        height: rect.bottom - rect.top,
    }
    .bounded()?;
    let (width, height) = (size.width as usize, size.height as usize);
    let mut horizontal = Vec::new();
    horizontal
        .try_reserve_exact(width * height)
        .map_err(|_| Error::ResourceLimit)?;
    horizontal.resize(width * height, [0.0_f32; 4]);
    for y in 0..height {
        cancel.check()?;
        let source = |x: usize| {
            super::pixels::premul(image.get_pixel(rect.left + x as u32, rect.top + y as u32).0)
        };
        running(width, radius, source, |x, p| horizontal[y * width + x] = p);
    }
    // Iterate rows while keeping a running sum for every column. This preserves
    // row-major access during the vertical pass.
    let mut column_sums = vec![[0.0; 4]; width];
    for row in horizontal.chunks_exact(width).take(radius + 1) {
        for (sum, p) in column_sums.iter_mut().zip(row) {
            add(sum, *p, 1.0);
        }
    }
    for y in 0..height {
        cancel.check()?;
        let count = (y + radius + 1).min(height) - y.saturating_sub(radius);
        for (x, sum) in column_sums.iter_mut().enumerate() {
            let color = Rgba(super::pixels::straight(average(*sum, count)));
            image.put_pixel(rect.left + x as u32, rect.top + y as u32, color);
            if y >= radius {
                add(sum, horizontal[(y - radius) * width + x], -1.0);
            }
            if y + radius + 1 < height {
                add(sum, horizontal[(y + radius + 1) * width + x], 1.0);
            }
        }
    }
    Ok(())
}

fn running(
    length: usize,
    radius: usize,
    source: impl Fn(usize) -> [f32; 4],
    mut output: impl FnMut(usize, [f32; 4]),
) {
    let mut sum = [0.0; 4];
    for x in 0..(radius + 1).min(length) {
        add(&mut sum, source(x), 1.0);
    }
    for x in 0..length {
        let count = (x + radius + 1).min(length) - x.saturating_sub(radius);
        output(x, average(sum, count));
        if x >= radius {
            add(&mut sum, source(x - radius), -1.0);
        }
        if x + radius + 1 < length {
            add(&mut sum, source(x + radius + 1), 1.0);
        }
    }
}
