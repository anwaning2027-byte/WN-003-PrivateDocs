#![forbid(unsafe_code)]

//! Offline image and document processing core. Inputs and outputs are bytes; platform storage is outside the core.

mod effects;
mod input;
mod jobs;
mod output;
mod pdf;
mod pdf_readback;
mod pixels;
mod plan;
mod rgba;
pub use rgba::{Alpha, MAX_ICC_INPUT_BYTES, MAX_RGBA_INPUT_BYTES, RgbaInput};
mod watermark;
mod webp;

use image::RgbaImage;
pub use jobs::{
    BatchReport, BatchState, ItemOutcome, JobControl, JobLimits, JobPhase, JobProgress,
    MAX_JOB_ITEMS, MAX_PDF_BYTES, MAX_WORKING_BYTES, run_batch,
};
pub use pdf::{
    MAX_PDF_PLAN_BYTES, Orientation, PDF_PLAN_VERSION, Paper, PdfInfo, PdfLayout, PdfPage, PdfPlan,
    VerifiedPdf, render_pdf,
};
pub use plan::{
    EditHistory, Editor, Effect, Encoding, PngEffort, Region, SINGLE_IMAGE_VERSION,
    SingleImagePlan, SizeTarget, WatermarkDesign, WatermarkPlacement, WatermarkStyle,
};
use serde::{Deserialize, Serialize};
use std::borrow::Cow;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};

pub const PLAN_VERSION: u16 = 1;
pub const MAX_INPUT_BYTES: usize = 16 * 1024 * 1024;
pub const MAX_EDGE: u32 = 4096;
pub const MAX_PIXELS: u64 = 4 * 1024 * 1024;
pub const MAX_PLAN_BYTES: usize = 8 * 1024;
const MAX_REGIONS: usize = 32;
type SolidRegions = Vec<(Rect, [u8; 3])>;
static NEXT_ID: AtomicU64 = AtomicU64::new(1);

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Error {
    UnsupportedFormat,
    UnsupportedImage,
    InvalidImage,
    InvalidOrientation,
    InvalidColorProfile,
    UnsupportedColorProfile,
    ResourceLimit,
    InvalidPlan,
    UnsupportedPlanVersion,
    StaleJob,
    MissingGlyph,
    WatermarkDoesNotFit,
    Cancelled,
    OutputEncoding,
    OutputValidation,
    TargetAtRequestedSize,
    TargetNotReached,
    InputUnavailable,
    PublishFailed,
    WorkingMemoryLimit,
    OutputLimit,
    Internal,
}

impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{self:?}")
    }
}
impl std::error::Error for Error {}
pub type Result<T> = std::result::Result<T, Error>;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Size {
    pub width: u32,
    pub height: u32,
}
impl Size {
    fn bounded(self) -> Result<Self> {
        if self.width == 0 || self.height == 0 {
            return Err(Error::InvalidImage);
        }
        if self.width > MAX_EDGE
            || self.height > MAX_EDGE
            || u64::from(self.width) * u64::from(self.height) > MAX_PIXELS
        {
            return Err(Error::ResourceLimit);
        }
        Ok(self)
    }
}
impl From<&RgbaImage> for Size {
    fn from(image: &RgbaImage) -> Self {
        Self {
            width: image.width(),
            height: image.height(),
        }
    }
}

/// Left and top inclusive, right and bottom exclusive, in oriented source pixels.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Rect {
    pub left: u32,
    pub top: u32,
    pub right: u32,
    pub bottom: u32,
}
impl Rect {
    fn fits(self, size: Size) -> bool {
        self.left < self.right
            && self.top < self.bottom
            && self.right <= size.width
            && self.bottom <= size.height
    }
    fn project(self, from: Size, into: Size) -> Self {
        let floor = |value, target, source| {
            (u64::from(value) * u64::from(target) / u64::from(source)) as u32
        };
        let ceil = |value, target, source| {
            (u64::from(value) * u64::from(target)).div_ceil(u64::from(source)) as u32
        };
        Self {
            left: floor(self.left, into.width, from.width),
            top: floor(self.top, into.height, from.height),
            right: ceil(self.right, into.width, from.width),
            bottom: ceil(self.bottom, into.height, from.height),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Watermark {
    pub text: String,
    pub size_px: u16,
    pub color: [u8; 3],
    pub opacity: u8,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ProcessingPlan {
    pub version: u16,
    #[serde(default)]
    pub output_size: Option<Size>,
    #[serde(default)]
    pub redactions: Vec<Rect>,
    #[serde(default)]
    pub watermark: Option<Watermark>,
}
impl ProcessingPlan {
    pub fn from_json(bytes: &[u8]) -> Result<Self> {
        if bytes.len() > MAX_PLAN_BYTES {
            return Err(Error::ResourceLimit);
        }
        #[derive(Deserialize)]
        struct Version {
            version: u16,
        }
        let version = serde_json::from_slice::<Version>(bytes)
            .map_err(|_| Error::InvalidPlan)?
            .version;
        if version != PLAN_VERSION {
            return Err(Error::UnsupportedPlanVersion);
        }
        serde_json::from_slice(bytes).map_err(|_| Error::InvalidPlan)
    }
}

#[derive(Default)]
pub struct CancelToken(AtomicBool);
impl CancelToken {
    pub fn cancel(&self) {
        self.0.store(true, Ordering::Release);
    }
    pub fn is_cancelled(&self) -> bool {
        self.0.load(Ordering::Acquire)
    }
    fn check(&self) -> Result<()> {
        if self.is_cancelled() {
            Err(Error::Cancelled)
        } else {
            Ok(())
        }
    }
}

fn revision() -> Result<u64> {
    NEXT_ID
        .fetch_update(Ordering::Relaxed, Ordering::Relaxed, |id| id.checked_add(1))
        .map_err(|_| Error::Internal)
}

pub struct Job {
    source_id: u64,
    plan: SingleImagePlan,
    size: Size,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct ImageInfo {
    pub size: Size,
    pub format: OutputFormat,
    pub bytes: usize,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum OutputFormat {
    Png,
    Jpeg,
    Webp,
}

pub struct VerifiedImage {
    info: ImageInfo,
    encoding: Encoding,
    bytes: Vec<u8>,
}
impl VerifiedImage {
    pub fn info(&self) -> &ImageInfo {
        &self.info
    }
    pub fn encoding(&self) -> Encoding {
        self.encoding
    }
    pub fn bytes(&self) -> &[u8] {
        &self.bytes
    }
    pub fn into_bytes(self) -> Vec<u8> {
        self.bytes
    }
}

pub struct Comparison {
    pub before: Preview,
    pub after: Preview,
    pub output: VerifiedImage,
}

pub struct Preview {
    size: Size,
    rgba: RgbaImage,
    covered: Vec<Rect>,
}
impl Preview {
    pub fn size(&self) -> Size {
        self.size
    }
    pub fn rgba(&self) -> &[u8] {
        self.rgba.as_raw()
    }
    pub fn covered_regions(&self) -> &[Rect] {
        &self.covered
    }
}

/// Owns a normalized image snapshot. Neither opening nor replacing writes to the input.
pub struct Session {
    source_id: u64,
    image: RgbaImage,
}
impl Session {
    pub fn open(bytes: &[u8]) -> Result<Self> {
        Ok(Self {
            image: input::normalize(bytes)?,
            source_id: revision()?,
        })
    }

    /// A failed replacement preserves the preceding snapshot and its jobs.
    pub fn replace(&mut self, bytes: &[u8]) -> Result<()> {
        *self = Self::open(bytes)?;
        Ok(())
    }

    pub fn source_size(&self) -> Size {
        Size::from(&self.image)
    }

    /// Version-one plans retain their original lossless PNG behavior.
    pub fn prepare(&self, plan: ProcessingPlan) -> Result<Job> {
        if plan.version != PLAN_VERSION {
            return Err(Error::UnsupportedPlanVersion);
        }
        self.prepare_single(plan.into())
    }

    pub fn prepare_single(&self, plan: SingleImagePlan) -> Result<Job> {
        let size = plan.validate(self.source_size())?;
        Ok(Job {
            source_id: self.source_id,
            plan,
            size,
        })
    }

    fn check_source(&self, job: &Job, cancel: &CancelToken) -> Result<()> {
        if self.source_id != job.source_id {
            return Err(Error::StaleJob);
        }
        cancel.check()
    }

    /// Generate the same edit canvas used by both previews and size retries.
    /// Sensitive pixels are removed before any operation can sample them.
    fn edit(&self, job: &Job, cancel: &CancelToken) -> Result<RgbaImage> {
        self.check_source(job, cancel)?;
        let mut safe = self.image.clone();
        for (rect, color) in solids(&job.plan) {
            effects::cover(&mut safe, rect, color, cancel)?;
        }
        let mut soften = false;
        for region in &job.plan.regions {
            if !matches!(region.effect, Effect::Solid { .. }) {
                effects::region(&mut safe, region.rect, region.effect, cancel)?;
                soften = true;
            }
        }
        // Overlapping visual effects cannot soften or re-expose a solid redaction.
        if soften {
            for (rect, color) in solids(&job.plan) {
                effects::cover(&mut safe, rect, color, cancel)?;
            }
        }
        Ok(safe)
    }

    fn render(
        &self,
        safe: Cow<'_, RgbaImage>,
        job: &Job,
        size: Size,
        cancel: &CancelToken,
    ) -> Result<(RgbaImage, SolidRegions)> {
        cancel.check()?;
        let mut image = if self.source_size() == size {
            safe.into_owned()
        } else {
            let resized = pixels::resize(&safe, size, cancel)?;
            drop(safe);
            resized
        };
        let covered: Vec<_> = solids(&job.plan)
            .map(|(rect, color)| (rect.project(self.source_size(), size), color))
            .collect();
        for &(rect, color) in &covered {
            effects::cover(&mut image, rect, color, cancel)?;
        }
        if let Some(mark) = &job.plan.watermark {
            watermark::apply(&mut image, mark, cancel)?;
        }
        Ok((image, covered))
    }

    /// Editing preview. For JPEG or a target-size search, preview the selected
    /// encoding's decoded pixels rather than an estimate of the chosen size.
    pub fn preview(&self, job: &Job, max_edge: u32, cancel: &CancelToken) -> Result<Preview> {
        check_preview_edge(max_edge)?;
        if job.plan.target.is_some() || matches!(job.plan.encoding, Encoding::Jpeg { .. }) {
            let result = self.export(job, cancel)?;
            return self.preview_result(job, &result, max_edge, cancel);
        }
        let edited = self.edit(job, cancel)?;
        let (image, covered) = self.render(Cow::Owned(edited), job, job.size, cancel)?;
        thumbnail(image, covered, max_edge, true, cancel)
    }

    /// Compare the normalized source and the actual export at the same viewport.
    /// The result holds the exact verified bytes to use for saving or sharing.
    pub fn compare(&self, job: &Job, max_edge: u32, cancel: &CancelToken) -> Result<Comparison> {
        check_preview_edge(max_edge)?;
        let output = self.export(job, cancel)?;
        let after = self.preview_result(job, &output, max_edge, cancel)?;
        let before_image = pixels::resize(&self.image, output.info.size, cancel)?;
        let before = thumbnail(before_image, Vec::new(), max_edge, false, cancel)?;
        Ok(Comparison {
            before,
            after,
            output,
        })
    }

    fn preview_result(
        &self,
        job: &Job,
        result: &VerifiedImage,
        max_edge: u32,
        cancel: &CancelToken,
    ) -> Result<Preview> {
        let image = output::read(result.bytes(), result.info.format, result.info.size, cancel)?;
        let covered = solids(&job.plan)
            .map(|(rect, color)| (rect.project(self.source_size(), result.info.size), color))
            .collect();
        thumbnail(image, covered, max_edge, false, cancel)
    }

    /// Publish nothing until bytes and geometry have passed the read-back checks.
    pub fn export(&self, job: &Job, cancel: &CancelToken) -> Result<VerifiedImage> {
        let mut edited = Some(self.edit(job, cancel)?);
        let encodings = encoding_trials(job.plan.encoding, job.plan.target.is_some());
        let limit = job.plan.target.map(|target| target.max_kb as usize * 1000);
        let resize = job.plan.target.is_some_and(|target| target.allow_resize);
        let mut sizes = vec![job.size];
        if resize {
            for percent in [75, 50, 35, 25, 15] {
                let scale = |dimension: u32| (dimension * percent / 100).max(1);
                let next = Size {
                    width: scale(job.size.width),
                    height: scale(job.size.height),
                };
                if sizes.last() != Some(&next) {
                    sizes.push(next);
                }
            }
        }
        for (index, &size) in sizes.iter().enumerate() {
            cancel.check()?;
            // On the final candidate move the edit canvas into rendering.
            // Earlier candidates borrow it for the next size attempt.
            let canvas = if index + 1 == sizes.len() {
                Cow::Owned(edited.take().ok_or(Error::Internal)?)
            } else {
                Cow::Borrowed(edited.as_ref().ok_or(Error::Internal)?)
            };
            let (rendered, covered) = match self.render(canvas, job, size, cancel) {
                Ok(rendered) => rendered,
                Err(Error::WatermarkDoesNotFit) if index > 0 => break,
                Err(error) => return Err(error),
            };
            for &encoding in &encodings {
                cancel.check()?;
                let bytes = output::encode(&rendered, encoding, cancel)?;
                if limit.is_some_and(|limit| bytes.len() > limit) {
                    continue;
                }
                drop(edited.take());
                let format = encoding.format();
                let covered: Vec<_> = covered.iter().map(|&(rect, _)| rect).collect();
                output::verify(&bytes, format, &rendered, &covered, cancel)?;
                cancel.check()?;
                return Ok(VerifiedImage {
                    info: ImageInfo {
                        size,
                        format,
                        bytes: bytes.len(),
                    },
                    encoding,
                    bytes,
                });
            }
        }
        Err(if resize {
            Error::TargetNotReached
        } else {
            Error::TargetAtRequestedSize
        })
    }
}

fn solids(plan: &SingleImagePlan) -> impl Iterator<Item = (Rect, [u8; 3])> + '_ {
    plan.regions
        .iter()
        .filter_map(|region| match region.effect {
            Effect::Solid { color } => Some((region.rect, color)),
            _ => None,
        })
}

fn check_preview_edge(max_edge: u32) -> Result<()> {
    if max_edge == 0 || max_edge > MAX_EDGE {
        Err(Error::InvalidPlan)
    } else {
        Ok(())
    }
}

fn thumbnail(
    image: RgbaImage,
    covered: Vec<(Rect, [u8; 3])>,
    max_edge: u32,
    paint_edges: bool,
    cancel: &CancelToken,
) -> Result<Preview> {
    let full = Size::from(&image);
    let edge = full.width.max(full.height);
    let size = if max_edge >= edge {
        full
    } else {
        let scale = |value| {
            ((u64::from(value) * u64::from(max_edge) + u64::from(edge) / 2) / u64::from(edge))
                .max(1) as u32
        };
        Size {
            width: scale(full.width),
            height: scale(full.height),
        }
    };
    let projected: Vec<_> = covered
        .iter()
        .map(|&(rect, color)| (rect.project(full, size), color))
        .collect();
    let rgba = if size == full {
        image
    } else {
        let mut resized = pixels::resize(&image, size, cancel)?;
        if paint_edges {
            for &(rect, color) in &projected {
                for edge in [
                    Rect {
                        bottom: rect.top + 1,
                        ..rect
                    },
                    Rect {
                        top: rect.bottom - 1,
                        ..rect
                    },
                    Rect {
                        right: rect.left + 1,
                        ..rect
                    },
                    Rect {
                        left: rect.right - 1,
                        ..rect
                    },
                ] {
                    effects::cover(&mut resized, edge, color, cancel)?;
                }
            }
        }
        resized
    };
    cancel.check()?;
    Ok(Preview {
        size,
        rgba,
        covered: projected.into_iter().map(|(rect, _)| rect).collect(),
    })
}

fn encoding_trials(encoding: Encoding, bounded: bool) -> Vec<Encoding> {
    let mut trials = vec![encoding];
    if !bounded {
        return trials;
    }
    match encoding {
        Encoding::Jpeg { quality, matte } => {
            for percent in [85, 70, 55, 35, 15, 0] {
                let q = (u16::from(quality) * percent / 100).max(1) as u8;
                let candidate = Encoding::Jpeg { quality: q, matte };
                if trials.last() != Some(&candidate) {
                    trials.push(candidate);
                }
            }
        }
        Encoding::Png { effort } if effort != PngEffort::Best => trials.push(Encoding::Png {
            effort: PngEffort::Best,
        }),
        _ => {}
    }
    trials
}
