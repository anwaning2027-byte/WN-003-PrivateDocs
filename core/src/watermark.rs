use crate::{
    CancelToken, Error, Result, WatermarkDesign, WatermarkPlacement, WatermarkStyle, pixels,
};
use ab_glyph_rasterizer::{Point, Rasterizer, point};
use image::RgbaImage;
use skrifa::{
    FontRef, GlyphId, MetadataProvider,
    instance::{LocationRef, Size},
    outline::{DrawSettings, OutlinePen},
};
use std::sync::OnceLock;

// Fixed OFL font. Unsupported glyphs are reported rather than replaced silently.
const FONT: &[u8] = include_bytes!("../assets/WanningK1ProbeSans-Regular.ttf");
static SHAPER: OnceLock<Option<harfrust::Font>> = OnceLock::new();
const MARGIN: u32 = 4;

pub(super) fn validate(mark: &WatermarkDesign) -> Result<()> {
    let text = mark.text()?;
    if !(8..=96).contains(&mark.size_px)
        || mark.opacity == 0
        || !(1..=48).contains(&text.chars().count())
    {
        return Err(Error::InvalidPlan);
    }
    let face = FontRef::new(FONT).map_err(|_| Error::Internal)?;
    let charmap = face.charmap();
    if text
        .chars()
        .any(|c| charmap.map(c).is_none_or(|g| g.to_u32() == 0))
    {
        return Err(Error::MissingGlyph);
    }
    Ok(())
}

struct Mask {
    width: u32,
    height: u32,
    coverage: Vec<f32>,
}
impl Mask {
    fn at(&self, x: i32, y: i32) -> f32 {
        if x < 0 || y < 0 || x as u32 >= self.width || y as u32 >= self.height {
            return 0.0;
        }
        self.coverage[y as usize * self.width as usize + x as usize]
    }

    fn sample(&self, x: f32, y: f32) -> f32 {
        let left = x.floor() as i32;
        let top = y.floor() as i32;
        let dx = x - left as f32;
        let dy = y - top as f32;
        let a = self.at(left, top) * (1.0 - dx) + self.at(left + 1, top) * dx;
        let b = self.at(left, top + 1) * (1.0 - dx) + self.at(left + 1, top + 1) * dx;
        a * (1.0 - dy) + b * dy
    }
}

fn rasterize(mark: &WatermarkDesign, cancel: &CancelToken) -> Result<Mask> {
    let face = FontRef::new(FONT).map_err(|_| Error::Internal)?;
    let font = SHAPER
        .get_or_init(|| harfrust::Font::new(FONT, 0))
        .as_ref()
        .ok_or(Error::Internal)?;
    let shaper = harfrust::ShaperFont::new(font).with_scale(i32::from(mark.size_px) * 64);
    let mut buffer = harfrust::Buffer::new();
    buffer.push_str(&mark.text()?);
    buffer.set_language("zh-CN".parse().ok());
    buffer.guess_segment_properties();
    harfrust::shape(&shaper, &mut buffer, harfrust::ShapeOptions::default())
        .map_err(|_| Error::Internal)?;

    let size = Size::new(f32::from(mark.size_px));
    let metrics = face.glyph_metrics(size, LocationRef::default());
    let mut advance = 0.0;
    let mut bounds = [
        f32::INFINITY,
        f32::INFINITY,
        f32::NEG_INFINITY,
        f32::NEG_INFINITY,
    ];
    let mut positions = Vec::new();
    for (glyph, pos) in buffer.glyph_infos().iter().zip(buffer.glyph_positions()) {
        let id = GlyphId::new(glyph.glyph_id);
        if id.to_u32() == 0 {
            return Err(Error::MissingGlyph);
        }
        let x = advance + pos.x_offset as f32 / 64.0;
        let y = -(pos.y_offset as f32 / 64.0);
        if let Some(b) = metrics.bounds(id)
            && b.x_min < b.x_max
            && b.y_min < b.y_max
        {
            bounds[0] = bounds[0].min(x + b.x_min);
            bounds[1] = bounds[1].min(y - b.y_max);
            bounds[2] = bounds[2].max(x + b.x_max);
            bounds[3] = bounds[3].max(y - b.y_min);
            positions.push((id, x, y));
        }
        advance += pos.x_advance as f32 / 64.0;
    }
    if positions.is_empty() {
        return Err(Error::MissingGlyph);
    }
    let padding = if mark.style == WatermarkStyle::Regular && mark.angle_degrees == 0 {
        1.0
    } else {
        2.0
    };
    let left = bounds[0].floor() - padding;
    let top = bounds[1].floor() - padding;
    let width = (bounds[2].ceil() + padding - left) as u32;
    let height = (bounds[3].ceil() + padding - top) as u32;
    // Bound the mask independently for tall, narrow output images.
    if u64::from(width) * u64::from(height) > crate::MAX_PIXELS {
        return Err(Error::ResourceLimit);
    }
    let mut raster = Rasterizer::new(width as usize, height as usize);
    let outlines = face.outline_glyphs();
    for (id, x, y) in positions {
        cancel.check()?;
        let mut pen = Pen {
            raster: &mut raster,
            origin: point(x - left, y - top),
            first: point(0.0, 0.0),
            current: point(0.0, 0.0),
        };
        outlines
            .get(id)
            .ok_or(Error::MissingGlyph)?
            .draw(
                DrawSettings::unhinted(size, LocationRef::default()),
                &mut pen,
            )
            .map_err(|_| Error::Internal)?;
    }
    let mut coverage = vec![0.0; width as usize * height as usize];
    raster.for_each_pixel_2d(|x, y, a| {
        coverage[y as usize * width as usize + x as usize] = a.clamp(0.0, 1.0)
    });
    let mut mask = Mask {
        width,
        height,
        coverage,
    };
    if mark.style == WatermarkStyle::Emphasis {
        let mut emphasized = mask.coverage.clone();
        for y in 0..height as i32 {
            cancel.check()?;
            for x in 0..width as i32 {
                emphasized[y as usize * width as usize + x as usize] = [
                    mask.at(x, y),
                    mask.at(x - 1, y) * 0.78,
                    mask.at(x + 1, y) * 0.78,
                    mask.at(x, y - 1) * 0.78,
                    mask.at(x, y + 1) * 0.78,
                ]
                .into_iter()
                .fold(0.0, f32::max);
            }
        }
        mask.coverage = emphasized;
    }
    Ok(mask)
}

pub(super) fn apply(
    image: &mut RgbaImage,
    mark: &WatermarkDesign,
    cancel: &CancelToken,
) -> Result<()> {
    let mask = rasterize(mark, cancel)?;
    let sw = mask.width as f32;
    let sh = mask.height as f32;
    let (sin, cos) = match mark.angle_degrees {
        0 => (0.0, 1.0),
        90 => (1.0, 0.0),
        -90 => (-1.0, 0.0),
        -180 | 180 => (0.0, -1.0),
        value => f32::from(value).to_radians().sin_cos(),
    };
    let width = (cos.abs() * sw + sin.abs() * sh).ceil() as u32;
    let height = (sin.abs() * sw + cos.abs() * sh).ceil() as u32;
    if width + 2 * MARGIN > image.width() || height + 2 * MARGIN > image.height() {
        return Err(Error::WatermarkDoesNotFit);
    }
    let opacity = f32::from(mark.opacity) / 255.0;
    let left = if mark.placement == WatermarkPlacement::Center {
        (image.width() - width) / 2
    } else {
        MARGIN
    };
    let top = if mark.placement == WatermarkPlacement::Center {
        (image.height() - height) / 2
    } else {
        MARGIN
    };
    let gap = u32::from(mark.gap_px.unwrap_or(36));
    let (end_x, end_y) = if mark.placement == WatermarkPlacement::Tile {
        image.dimensions()
    } else {
        (left + width, top + height)
    };
    for y in top..end_y {
        cancel.check()?;
        let local_y = (y - top) % (height + gap);
        if local_y >= height {
            continue;
        }
        for x in left..end_x {
            let local_x = (x - left) % (width + gap);
            if local_x >= width {
                continue;
            }
            let dx = local_x as f32 + 0.5 - width as f32 / 2.0;
            let dy = local_y as f32 + 0.5 - height as f32 / 2.0;
            let alpha = mask.sample(
                dx * cos + dy * sin + sw / 2.0 - 0.5,
                -dx * sin + dy * cos + sh / 2.0 - 0.5,
            ) * opacity;
            if alpha > 0.0 {
                pixels::over(image.get_pixel_mut(x, y), mark.color, alpha);
            }
        }
    }
    Ok(())
}
struct Pen<'a> {
    raster: &'a mut Rasterizer,
    origin: Point,
    first: Point,
    current: Point,
}
impl Pen<'_> {
    fn at(&self, x: f32, y: f32) -> Point {
        point(self.origin.x + x, self.origin.y - y)
    }
}
impl OutlinePen for Pen<'_> {
    fn move_to(&mut self, x: f32, y: f32) {
        self.first = self.at(x, y);
        self.current = self.first;
    }
    fn line_to(&mut self, x: f32, y: f32) {
        let end = self.at(x, y);
        self.raster.draw_line(self.current, end);
        self.current = end;
    }
    fn quad_to(&mut self, cx: f32, cy: f32, x: f32, y: f32) {
        let end = self.at(x, y);
        self.raster.draw_quad(self.current, self.at(cx, cy), end);
        self.current = end;
    }
    fn curve_to(&mut self, ax: f32, ay: f32, bx: f32, by: f32, x: f32, y: f32) {
        let end = self.at(x, y);
        self.raster
            .draw_cubic(self.current, self.at(ax, ay), self.at(bx, by), end);
        self.current = end;
    }
    fn close(&mut self) {
        self.raster.draw_line(self.current, self.first);
        self.current = self.first;
    }
}
