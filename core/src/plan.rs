use crate::{
    Error, MAX_PLAN_BYTES, MAX_REGIONS, ProcessingPlan, Rect, Result, Session, Size, Watermark,
};
use serde::{Deserialize, Serialize};

pub const SINGLE_IMAGE_VERSION: u16 = 2;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", tag = "kind", deny_unknown_fields)]
pub enum Effect {
    Solid { color: [u8; 3] },
    Mosaic { block_px: u8 },
    Blur { radius_px: u8 },
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Region {
    pub rect: Rect,
    pub effect: Effect,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PngEffort {
    Fast,
    #[default]
    Balanced,
    Best,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", tag = "format", deny_unknown_fields)]
pub enum Encoding {
    Png {
        #[serde(default)]
        effort: PngEffort,
    },
    Jpeg {
        quality: u8,
        matte: [u8; 3],
    },
    Webp {},
}
impl Default for Encoding {
    fn default() -> Self {
        Self::Png {
            effort: PngEffort::Balanced,
        }
    }
}
impl Encoding {
    pub(crate) fn format(self) -> crate::OutputFormat {
        match self {
            Self::Png { .. } => crate::OutputFormat::Png,
            Self::Jpeg { .. } => crate::OutputFormat::Jpeg,
            Self::Webp {} => crate::OutputFormat::Webp,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SizeTarget {
    /// Hard upper bound, with 1 KB = 1,000 bytes.
    pub max_kb: u32,
    #[serde(default)]
    pub allow_resize: bool,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WatermarkPlacement {
    #[default]
    Corner,
    Center,
    Tile,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WatermarkStyle {
    #[default]
    Regular,
    Emphasis,
}

/// Version two adds layout and independent purpose/date fields. Text is local only.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WatermarkDesign {
    pub text: String,
    #[serde(default)]
    pub purpose: Option<String>,
    /// Explicit civil date in YYYY-MM-DD. Never derived from the host clock.
    #[serde(default)]
    pub date: Option<String>,
    pub size_px: u16,
    pub color: [u8; 3],
    pub opacity: u8,
    #[serde(default)]
    pub placement: WatermarkPlacement,
    #[serde(default)]
    pub style: WatermarkStyle,
    #[serde(default)]
    pub angle_degrees: i16,
    #[serde(default)]
    pub gap_px: Option<u16>,
}
impl From<Watermark> for WatermarkDesign {
    fn from(mark: Watermark) -> Self {
        Self {
            text: mark.text,
            purpose: None,
            date: None,
            size_px: mark.size_px,
            color: mark.color,
            opacity: mark.opacity,
            placement: WatermarkPlacement::Corner,
            style: WatermarkStyle::Regular,
            angle_degrees: 0,
            gap_px: None,
        }
    }
}

impl WatermarkDesign {
    pub(crate) fn text(&self) -> Result<String> {
        if !(-180..=180).contains(&self.angle_degrees)
            || self.gap_px.is_some_and(|gap| {
                self.placement != WatermarkPlacement::Tile || !(8..=512).contains(&gap)
            })
            || self.date.as_deref().is_some_and(|date| !valid_date(date))
        {
            return Err(Error::InvalidPlan);
        }
        let value = [
            Some(self.text.trim()),
            self.purpose.as_deref(),
            self.date.as_deref(),
        ]
        .into_iter()
        .flatten()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .collect::<Vec<_>>()
        .join(" ");
        if self.text.chars().any(char::is_control)
            || self
                .purpose
                .as_deref()
                .is_some_and(|s| s.chars().any(char::is_control))
        {
            return Err(Error::InvalidPlan);
        }
        Ok(value)
    }
}

fn valid_date(date: &str) -> bool {
    let bytes = date.as_bytes();
    if bytes.len() != 10
        || bytes[4] != b'-'
        || bytes[7] != b'-'
        || bytes
            .iter()
            .enumerate()
            .any(|(i, b)| i != 4 && i != 7 && !b.is_ascii_digit())
    {
        return false;
    }
    let number = |start, end| date[start..end].parse::<u16>().unwrap_or(0);
    let y = number(0, 4);
    let m = number(5, 7);
    let d = number(8, 10);
    let leap = y.is_multiple_of(4) && (!y.is_multiple_of(100) || y.is_multiple_of(400));
    let days = match m {
        2 if leap => 29,
        2 => 28,
        4 | 6 | 9 | 11 => 30,
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        _ => 0,
    };
    y != 0 && d != 0 && d <= days
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SingleImagePlan {
    pub version: u16,
    #[serde(default)]
    pub output_size: Option<Size>,
    #[serde(default)]
    pub regions: Vec<Region>,
    #[serde(default)]
    pub watermark: Option<WatermarkDesign>,
    #[serde(default)]
    pub encoding: Encoding,
    #[serde(default)]
    pub target: Option<SizeTarget>,
}
impl Default for SingleImagePlan {
    fn default() -> Self {
        Self {
            version: SINGLE_IMAGE_VERSION,
            output_size: None,
            regions: vec![],
            watermark: None,
            encoding: Encoding::default(),
            target: None,
        }
    }
}
impl SingleImagePlan {
    pub fn from_json(bytes: &[u8]) -> Result<Self> {
        if bytes.len() > MAX_PLAN_BYTES {
            return Err(Error::ResourceLimit);
        }
        #[derive(Deserialize)]
        struct Version {
            version: u16,
        }
        match serde_json::from_slice::<Version>(bytes)
            .map_err(|_| Error::InvalidPlan)?
            .version
        {
            crate::PLAN_VERSION => Ok(ProcessingPlan::from_json(bytes)?.into()),
            SINGLE_IMAGE_VERSION => serde_json::from_slice(bytes).map_err(|_| Error::InvalidPlan),
            _ => Err(Error::UnsupportedPlanVersion),
        }
    }

    pub(crate) fn validate(&self, source: Size) -> Result<Size> {
        self.validate_parameters()?;
        if self.regions.iter().any(|region| !region.rect.fits(source)) {
            return Err(Error::InvalidPlan);
        }
        Ok(self.output_size.unwrap_or(source))
    }

    pub fn validate_parameters(&self) -> Result<()> {
        if self.version != SINGLE_IMAGE_VERSION {
            return Err(Error::UnsupportedPlanVersion);
        }
        if let Some(size) = self.output_size {
            if size.width == 0 || size.height == 0 {
                return Err(Error::InvalidPlan);
            }
            size.bounded()?;
        }
        if self.regions.len() > MAX_REGIONS {
            return Err(Error::ResourceLimit);
        }
        let mut area = 0;
        for region in &self.regions {
            if !region.rect.fits(Size {
                width: crate::MAX_EDGE,
                height: crate::MAX_EDGE,
            }) {
                return Err(Error::InvalidPlan);
            }
            match region.effect {
                Effect::Solid { .. } => {}
                Effect::Mosaic { block_px: 2..=128 } | Effect::Blur { radius_px: 1..=32 } => {
                    area += u64::from(region.rect.right - region.rect.left)
                        * u64::from(region.rect.bottom - region.rect.top);
                }
                _ => return Err(Error::InvalidPlan),
            }
        }
        if area > 2 * crate::MAX_PIXELS {
            return Err(Error::ResourceLimit);
        }
        if matches!(
            self.encoding,
            Encoding::Jpeg {
                quality: 0 | 101..=255,
                ..
            }
        ) || self
            .target
            .is_some_and(|t| t.max_kb == 0 || t.max_kb > 24_000)
        {
            return Err(Error::InvalidPlan);
        }
        if let Some(mark) = &self.watermark {
            crate::watermark::validate(mark)?;
        }
        Ok(())
    }
}
impl From<ProcessingPlan> for SingleImagePlan {
    fn from(plan: ProcessingPlan) -> Self {
        Self {
            output_size: plan.output_size,
            regions: plan
                .redactions
                .into_iter()
                .map(|rect| Region {
                    rect,
                    effect: Effect::Solid { color: [0; 3] },
                })
                .collect(),
            watermark: plan.watermark.map(Into::into),
            ..Self::default()
        }
    }
}

/// Stores plans, not images. A rejected edit leaves the previous plan intact.
pub struct EditHistory {
    source_id: u64,
    history: Vec<SingleImagePlan>,
    cursor: usize,
}
impl EditHistory {
    const LIMIT: usize = 32;
    pub fn new(session: &Session, plan: SingleImagePlan) -> Result<Self> {
        plan.validate(session.source_size())?;
        Ok(Self {
            source_id: session.source_id,
            history: vec![plan],
            cursor: 0,
        })
    }
    pub fn current(&self) -> &SingleImagePlan {
        &self.history[self.cursor]
    }
    pub fn apply(&mut self, session: &Session, value: SingleImagePlan) -> Result<()> {
        self.check_source(session)?;
        value.validate(session.source_size())?;
        if self.current() == &value {
            return Ok(());
        }
        self.history.truncate(self.cursor + 1);
        if self.history.len() == Self::LIMIT {
            self.history.remove(0);
        }
        self.history.push(value);
        self.cursor = self.history.len() - 1;
        Ok(())
    }
    pub fn undo(&mut self) -> bool {
        if !self.can_undo() {
            return false;
        }
        self.cursor -= 1;
        true
    }
    pub fn redo(&mut self) -> bool {
        if !self.can_redo() {
            return false;
        }
        self.cursor += 1;
        true
    }
    pub fn can_undo(&self) -> bool {
        self.cursor > 0
    }
    pub fn can_redo(&self) -> bool {
        self.cursor + 1 < self.history.len()
    }
    pub fn prepare(&self, session: &Session) -> Result<crate::Job> {
        self.check_source(session)?;
        session.prepare_single(self.current().clone())
    }
    fn check_source(&self, session: &Session) -> Result<()> {
        if session.source_id == self.source_id {
            Ok(())
        } else {
            Err(Error::StaleJob)
        }
    }
}

/// An edit history that borrows its source for ordinary Rust callers.
pub struct Editor<'a> {
    session: &'a Session,
    edits: EditHistory,
}

impl<'a> Editor<'a> {
    pub fn new(session: &'a Session, plan: SingleImagePlan) -> Result<Self> {
        Ok(Self {
            session,
            edits: EditHistory::new(session, plan)?,
        })
    }
    pub fn current(&self) -> &SingleImagePlan {
        self.edits.current()
    }
    pub fn apply(&mut self, plan: SingleImagePlan) -> Result<()> {
        self.edits.apply(self.session, plan)
    }
    pub fn undo(&mut self) -> bool {
        self.edits.undo()
    }
    pub fn redo(&mut self) -> bool {
        self.edits.redo()
    }
    pub fn prepare(&self) -> Result<crate::Job> {
        self.edits.prepare(self.session)
    }
}
