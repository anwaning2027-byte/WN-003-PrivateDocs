use crate::{CancelToken, Error, Result, Watermark, pixels};
use ab_glyph_rasterizer::{Point, Rasterizer, point};
use image::RgbaImage;
use skrifa::{
    FontRef, GlyphId, MetadataProvider,
    instance::{LocationRef, Size},
    outline::{DrawSettings, OutlinePen},
};
use std::sync::OnceLock;

// Fixed, licensed K2 fixture font. The eventual shipped glyph repertoire is verified separately.
const FONT: &[u8] = include_bytes!("../assets/WanningK1ProbeSans-Regular.ttf");
static SHAPER: OnceLock<Option<harfrust::Font>> = OnceLock::new();
const MARGIN: u32 = 4;

pub(super) fn validate(mark: &Watermark) -> Result<()> {
    if !(8..=96).contains(&mark.size_px)
        || mark.opacity == 0
        || !(1..=48).contains(&mark.text.chars().count())
        || mark.text.trim().is_empty()
        || mark.text.chars().any(char::is_control)
    {
        return Err(Error::InvalidPlan);
    }
    let face = FontRef::new(FONT).map_err(|_| Error::Internal)?;
    if mark
        .text
        .chars()
        .any(|c| face.charmap().map(c).is_none_or(|g| g.to_u32() == 0))
    {
        return Err(Error::MissingGlyph);
    }
    Ok(())
}

pub(super) fn apply(image: &mut RgbaImage, mark: &Watermark, cancel: &CancelToken) -> Result<()> {
    let face = FontRef::new(FONT).map_err(|_| Error::Internal)?;
    let font = SHAPER
        .get_or_init(|| harfrust::Font::new(FONT, 0))
        .as_ref()
        .ok_or(Error::Internal)?;
    let shaper = harfrust::ShaperFont::new(font).with_scale(i32::from(mark.size_px) * 64);
    let mut buffer = harfrust::Buffer::new();
    buffer.push_str(&mark.text);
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

    let left = bounds[0].floor() - 1.0;
    let top = bounds[1].floor() - 1.0;
    let width = (bounds[2].ceil() + 1.0 - left) as u32;
    let height = (bounds[3].ceil() + 1.0 - top) as u32;
    if width.saturating_add(2 * MARGIN) > image.width()
        || height.saturating_add(2 * MARGIN) > image.height()
    {
        return Err(Error::WatermarkDoesNotFit);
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
    cancel.check()?;
    let opacity = f32::from(mark.opacity) / 255.0;
    raster.for_each_pixel_2d(|x, y, coverage| {
        if coverage > 0.0 {
            pixels::over(
                image.get_pixel_mut(x + MARGIN, y + MARGIN),
                mark.color,
                coverage.min(1.0) * opacity,
            );
        }
    });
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
