#![forbid(unsafe_code)]

//! Offline single-image core. Inputs and outputs are bytes; platform storage is outside the core.

mod input;
mod output;
mod pixels;
mod watermark;

use image::RgbaImage;
use serde::{Deserialize, Serialize};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};

pub const PLAN_VERSION: u16 = 1;
pub const MAX_INPUT_BYTES: usize = 16 * 1024 * 1024;
pub const MAX_EDGE: u32 = 4096;
pub const MAX_PIXELS: u64 = 4 * 1024 * 1024;
const MAX_PLAN_BYTES: usize = 8 * 1024;
const MAX_REGIONS: usize = 32;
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
    fn check(&self) -> Result<()> {
        if self.0.load(Ordering::Acquire) {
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
    plan: ProcessingPlan,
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
}

pub struct VerifiedImage {
    info: ImageInfo,
    png: Vec<u8>,
}
impl VerifiedImage {
    pub fn info(&self) -> &ImageInfo {
        &self.info
    }
    pub fn bytes(&self) -> &[u8] {
        &self.png
    }
    pub fn into_bytes(self) -> Vec<u8> {
        self.png
    }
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

    pub fn prepare(&self, plan: ProcessingPlan) -> Result<Job> {
        if plan.version != PLAN_VERSION {
            return Err(Error::UnsupportedPlanVersion);
        }
        let source = self.source_size();
        let size = plan.output_size.unwrap_or(source);
        if size.width == 0 || size.height == 0 {
            return Err(Error::InvalidPlan);
        }
        size.bounded()?;
        if plan.redactions.len() > MAX_REGIONS {
            return Err(Error::ResourceLimit);
        }
        if plan.redactions.iter().any(|rect| !rect.fits(source)) {
            return Err(Error::InvalidPlan);
        }
        if let Some(watermark) = &plan.watermark {
            watermark::validate(watermark)?;
        }
        Ok(Job {
            source_id: self.source_id,
            plan,
            size,
        })
    }

    fn prepare_pixels(&self, job: &Job, cancel: &CancelToken) -> Result<(RgbaImage, Vec<Rect>)> {
        if self.source_id != job.source_id {
            return Err(Error::StaleJob);
        }
        cancel.check()?;
        let mut safe = self.image.clone();
        for rect in &job.plan.redactions {
            pixels::cover(&mut safe, *rect, cancel)?;
        }
        let mut image = if self.source_size() == job.size {
            safe
        } else {
            pixels::resize(&safe, job.size, cancel)?
        };
        let covered: Vec<_> = job
            .plan
            .redactions
            .iter()
            .map(|r| r.project(self.source_size(), job.size))
            .collect();
        for rect in &covered {
            pixels::cover(&mut image, *rect, cancel)?;
        }
        if let Some(mark) = &job.plan.watermark {
            watermark::apply(&mut image, mark, cancel)?;
        }
        Ok((image, covered))
    }

    /// Preview uses final rendered geometry, then downsamples for display.
    pub fn preview(&self, job: &Job, max_edge: u32, cancel: &CancelToken) -> Result<Preview> {
        if max_edge == 0 || max_edge > MAX_EDGE {
            return Err(Error::InvalidPlan);
        }
        let (final_pixels, covered) = self.prepare_pixels(job, cancel)?;
        let full = job.size;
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
            .map(|rect| rect.project(full, size))
            .collect();
        let rgba = if size == full {
            final_pixels
        } else {
            let mut reduced = pixels::resize(&final_pixels, size, cancel)?;
            // The display filter can blend the outermost covered pixel with
            // its neighbor. Restore that one-pixel border at preview scale.
            for rect in &projected {
                for edge in [
                    Rect {
                        bottom: rect.top + 1,
                        ..*rect
                    },
                    Rect {
                        top: rect.bottom - 1,
                        ..*rect
                    },
                    Rect {
                        right: rect.left + 1,
                        ..*rect
                    },
                    Rect {
                        left: rect.right - 1,
                        ..*rect
                    },
                ] {
                    pixels::cover(&mut reduced, edge, cancel)?;
                }
            }
            reduced
        };
        cancel.check()?;
        Ok(Preview {
            size,
            rgba,
            covered: projected,
        })
    }

    /// The verified bytes are also the final confirmation preview. No partial result is returned.
    pub fn export(&self, job: &Job, cancel: &CancelToken) -> Result<VerifiedImage> {
        let (rendered, covered) = self.prepare_pixels(job, cancel)?;
        let png = output::encode(&rendered, cancel)?;
        output::verify(&png, &rendered, &covered, cancel)?;
        cancel.check()?;
        Ok(VerifiedImage {
            info: ImageInfo {
                size: job.size,
                format: OutputFormat::Png,
                bytes: png.len(),
            },
            png,
        })
    }
}
