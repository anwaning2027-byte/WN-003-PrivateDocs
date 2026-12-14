use crate::jobs::{MAX_PDF_BYTES, open_item};
use crate::{
    CancelToken, Encoding, Error, JobControl, JobLimits, JobPhase, Result, SingleImagePlan, Size,
    pixels,
};
use flate2::{Compression, write::ZlibEncoder};
use image::{Rgba, RgbaImage};
use pdf_writer::{Filter, Name, Pdf, Rect, Ref};
use serde::{Deserialize, Serialize};
use std::{
    borrow::Cow,
    io::{self, Write},
};

pub const PDF_PLAN_VERSION: u16 = 1;
pub const MAX_PDF_PLAN_BYTES: usize = 512 * 1024;
use crate::output::{Limited, SRGB};
const STRUCTURE_RESERVE: usize = 8192;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Paper {
    #[default]
    A4,
    Letter,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Orientation {
    #[default]
    Portrait,
    Landscape,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PdfLayout {
    pub paper: Paper,
    pub orientation: Orientation,
    pub margin_points: u16,
}

impl Default for PdfLayout {
    fn default() -> Self {
        Self {
            paper: Paper::A4,
            orientation: Orientation::Portrait,
            margin_points: 24,
        }
    }
}

impl PdfLayout {
    pub(crate) fn dimensions(self) -> [f32; 2] {
        let [w, h] = match self.paper {
            Paper::A4 => [595.2756, 841.8898],
            Paper::Letter => [612.0, 792.0],
        };
        match self.orientation {
            Orientation::Portrait => [w, h],
            Orientation::Landscape => [h, w],
        }
    }

    fn validate(self) -> Result<()> {
        let [w, h] = self.dimensions();
        if f32::from(self.margin_points) * 2.0 >= w.min(h) {
            return Err(Error::InvalidPlan);
        }
        Ok(())
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PdfPage {
    pub input_index: usize,
    /// Use the default image encoding and no image byte target. PDF embeds the
    /// processed pixels as lossless RGB, with an independent document byte limit.
    #[serde(default)]
    pub edit: SingleImagePlan,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PdfPlan {
    pub version: u16,
    #[serde(default)]
    pub layout: PdfLayout,
    /// The input indices are a permutation of 0..pages.len(), in output order.
    pub pages: Vec<PdfPage>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct PdfInfo {
    pub page_count: usize,
    pub layout: PdfLayout,
    pub bytes: usize,
}

pub struct VerifiedPdf {
    info: PdfInfo,
    bytes: Vec<u8>,
}

impl VerifiedPdf {
    pub fn info(&self) -> &PdfInfo {
        &self.info
    }
    pub fn bytes(&self) -> &[u8] {
        &self.bytes
    }
    pub fn into_bytes(self) -> Vec<u8> {
        self.bytes
    }
}

impl PdfPlan {
    pub fn from_json(bytes: &[u8]) -> Result<Self> {
        if bytes.len() > MAX_PDF_PLAN_BYTES {
            return Err(Error::ResourceLimit);
        }
        #[derive(Deserialize)]
        struct Version {
            version: u16,
        }
        let header: Version = serde_json::from_slice(bytes).map_err(|_| Error::InvalidPlan)?;
        if header.version != PDF_PLAN_VERSION {
            return Err(Error::UnsupportedPlanVersion);
        }
        serde_json::from_slice(bytes).map_err(|_| Error::InvalidPlan)
    }
    pub fn validate(&self, limits: JobLimits) -> Result<()> {
        let count = self.pages.len();
        limits.check(count)?;
        self.layout.validate()?;
        if self.version != PDF_PLAN_VERSION {
            return Err(Error::UnsupportedPlanVersion);
        }
        let mut seen = [false; crate::MAX_JOB_ITEMS];
        for page in &self.pages {
            if page.input_index >= count
                || seen[page.input_index]
                || page.edit.encoding != Encoding::default()
                || page.edit.target.is_some()
            {
                return Err(Error::InvalidPlan);
            }
            seen[page.input_index] = true;
            page.edit.validate_parameters()?;
        }
        Ok(())
    }
}

pub(crate) struct PageProof {
    pub(crate) size: Size,
    pub(crate) rgb_crc: u32,
}

/// Reads one immutable input snapshot per page and returns a PDF only after
/// all pages, output limits and read-back checks succeed.
pub fn render_pdf<B: AsRef<[u8]>>(
    plan: &PdfPlan,
    limits: JobLimits,
    mut load: impl FnMut(usize) -> Result<B>,
    control: &mut JobControl<'_>,
) -> Result<VerifiedPdf> {
    plan.validate(limits)?;
    let count = plan.pages.len();
    let mut proof = Vec::with_capacity(count);
    let result = build(plan, limits, &mut load, control, &mut proof);
    control.notify(JobPhase::Finished, proof.len(), count);
    result
}

fn build<B: AsRef<[u8]>>(
    plan: &PdfPlan,
    limits: JobLimits,
    load: &mut impl FnMut(usize) -> Result<B>,
    control: &mut JobControl<'_>,
    proof: &mut Vec<PageProof>,
) -> Result<VerifiedPdf> {
    let limit = limits.max_output_bytes.min(MAX_PDF_BYTES);
    let count = plan.pages.len();
    let mut pdf = Pdf::new();
    let tree = Ref::new(2);
    let profile = Ref::new(3);
    pdf.catalog(Ref::new(1)).pages(tree);
    pdf.icc_profile(profile, SRGB).n(3).alternate().device_rgb();
    for (index, page) in plan.pages.iter().enumerate() {
        control.checkpoint(JobPhase::Processing, index, count)?;
        let retained = document_reserve(pdf.len());
        let capacity = limit.checked_sub(pdf.len()).ok_or(Error::OutputLimit)?;
        let session = open_item(
            load(page.input_index)?,
            &page.edit,
            limits,
            retained,
            control.cancel,
        )?;
        let job = session.prepare_single(page.edit.clone())?;
        let edited = session.edit(&job, control.cancel)?;
        let (image, _) = session.render(Cow::Owned(edited), &job, job.size, control.cancel)?;
        let size = Size::from(&image);
        drop(session);
        let (encoded, rgb_crc) = encode(&image, capacity, control.cancel)?;
        drop(image);
        let next = pdf.len() + encoded.len() + STRUCTURE_RESERVE;
        // The page reservation above covers encoding. During append both the
        // compressed page and the growing document can coexist.
        if document_reserve(next) + encoded.capacity() > limits.max_working_bytes {
            return Err(Error::WorkingMemoryLimit);
        }
        write_page(&mut pdf, index, plan.layout, size, &encoded);
        if pdf.len() > limit {
            return Err(Error::OutputLimit);
        }
        proof.push(PageProof { size, rgb_crc });
    }
    pdf.pages(tree)
        .kids((0..count).map(|i| page_refs(i)[0]))
        .count(count as i32);
    let bytes = pdf.finish();
    if bytes.len() > limit {
        return Err(Error::OutputLimit);
    }
    crate::pdf_readback::verify(&bytes, plan.layout, proof, control)?;
    Ok(VerifiedPdf {
        info: PdfInfo {
            page_count: count,
            layout: plan.layout,
            bytes: bytes.len(),
        },
        bytes,
    })
}

fn document_reserve(len: usize) -> usize {
    // Allow simultaneous old and new writer allocations during amortized Vec
    // growth, plus page dictionaries, tree, profile, xref and proof data.
    len * 4 + STRUCTURE_RESERVE
}

fn page_refs(index: usize) -> [Ref; 3] {
    let id = 4 + 3 * index as i32;
    [Ref::new(id), Ref::new(id + 1), Ref::new(id + 2)]
}

fn write_page(pdf: &mut Pdf, index: usize, layout: PdfLayout, size: Size, encoded: &[u8]) {
    let [page_ref, image_ref, contents_ref] = page_refs(index);
    let name = Name(b"Im0");
    {
        let mut object = pdf.image_xobject(image_ref, encoded);
        object.filter(Filter::FlateDecode);
        object.width(size.width as i32).height(size.height as i32);
        object.color_space().icc_based(Ref::new(3));
        object.bits_per_component(8);
    }
    let [w, h] = layout.dimensions();
    {
        let mut page = pdf.page(page_ref);
        page.parent(Ref::new(2))
            .media_box(Rect::new(0.0, 0.0, w, h))
            .contents(contents_ref);
        page.resources().x_objects().pair(name, image_ref);
    }
    let (w, h) = (f64::from(w), f64::from(h));
    let (width, height) = (f64::from(size.width), f64::from(size.height));
    let margin = f64::from(layout.margin_points);
    let available_w = w - 2.0 * margin;
    let available_h = h - 2.0 * margin;
    let scale = (available_w / width).min(available_h / height);
    let dw = (width * scale).min(available_w);
    let dh = (height * scale).min(available_h);
    let x = (w - dw) / 2.0;
    let y = (h - dh) / 2.0;
    // PDF numbers use decimal notation, including for a near-zero offset.
    let contents = format!("q\n{dw:.6} 0 0 {dh:.6} {x:.6} {y:.6} cm\n/Im0 Do\nQ");
    pdf.stream(contents_ref, contents.as_bytes());
}

fn encode(image: &RgbaImage, limit: usize, cancel: &CancelToken) -> Result<(Vec<u8>, u32)> {
    let mut sink = Limited::new(limit, cancel);
    let mut crc = crc32fast::Hasher::new();
    let result = (|| -> io::Result<()> {
        let mut encoder = ZlibEncoder::new(&mut sink, Compression::default());
        let mut row = Vec::with_capacity(image.width() as usize * 3);
        for pixels in image.rows() {
            cancel.check().map_err(io::Error::other)?;
            row.clear();
            for p in pixels {
                match p[3] {
                    255 => row.extend_from_slice(&p.0[..3]),
                    0 => row.extend_from_slice(&[255; 3]),
                    alpha => {
                        let mut white = Rgba([255; 4]);
                        pixels::over(&mut white, [p[0], p[1], p[2]], f32::from(alpha) / 255.0);
                        row.extend_from_slice(&white.0[..3]);
                    }
                }
            }
            crc.update(&row);
            encoder.write_all(&row)?;
        }
        encoder.finish()?;
        Ok(())
    })();
    cancel.check()?;
    result.map_err(|_| {
        if sink.overflow {
            Error::OutputLimit
        } else {
            Error::OutputEncoding
        }
    })?;
    Ok((sink.data, crc.finalize()))
}
