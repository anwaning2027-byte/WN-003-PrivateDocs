use image::{ExtendedColorType, ImageEncoder, Rgba, RgbaImage, codecs::png::PngEncoder};
use privatedocs_core::{
    BatchState, CancelToken, Effect, Encoding, Error, ItemOutcome, JobControl, JobLimits, JobPhase,
    Orientation, OutputFormat, PDF_PLAN_VERSION, Paper, PdfLayout, PdfPage, PdfPlan, Rect, Region,
    SingleImagePlan, Size, SizeTarget, WatermarkDesign, WatermarkPlacement, render_pdf, run_batch,
};
use std::{
    cell::{Cell, RefCell},
    path::PathBuf,
};

const SOURCE: &[u8] = include_bytes!("../../shared/test-vectors/k2-source.png");
const JPG: &[u8] = include_bytes!("../../shared/test-vectors/oriented.jpg");
const WEBP: &[u8] = include_bytes!("../../shared/test-vectors/lossy.webp");

fn png(source: &RgbaImage) -> Vec<u8> {
    let mut bytes = Vec::new();
    PngEncoder::new(&mut bytes)
        .write_image(
            source.as_raw(),
            source.width(),
            source.height(),
            ExtendedColorType::Rgba8,
        )
        .unwrap();
    bytes
}

fn noise(width: u32, height: u32) -> RgbaImage {
    let mut state = 0x1a59_db34_u32;
    RgbaImage::from_fn(width, height, |_, _| {
        state ^= state << 13;
        state ^= state >> 17;
        state ^= state << 5;
        let [r, g, b, _] = state.to_le_bytes();
        Rgba([r, g, b, 255])
    })
}

fn plan(indices: impl IntoIterator<Item = usize>) -> PdfPlan {
    PdfPlan {
        version: PDF_PLAN_VERSION,
        layout: PdfLayout::default(),
        pages: indices
            .into_iter()
            .map(|input_index| PdfPage {
                input_index,
                edit: SingleImagePlan::default(),
            })
            .collect(),
    }
}

fn control<'a>(
    cancel: &'a CancelToken,
    progress: &'a mut dyn FnMut(privatedocs_core::JobProgress),
) -> JobControl<'a> {
    JobControl { cancel, progress }
}

#[test]
fn pdf_layout_order_and_independent_reader_fixtures() {
    let red = png(&RgbaImage::from_pixel(120, 60, Rgba([236, 18, 28, 255])));
    let green = png(&RgbaImage::from_pixel(50, 100, Rgba([10, 230, 30, 255])));
    let blue = png(&RgbaImage::from_pixel(64, 64, Rgba([20, 50, 240, 255])));
    let inputs = [&red, &green, &blue];
    let seen = RefCell::new(Vec::new());
    let events = RefCell::new(Vec::new());
    let cancel = CancelToken::default();
    let mut recipe = plan([2, 0, 1]);
    let directory = std::env::var_os("K4_EVIDENCE_DIR").map(PathBuf::from);
    for (paper, orientation, name) in [
        (Paper::A4, Orientation::Portrait, "k4-a4.pdf"),
        (Paper::Letter, Orientation::Landscape, "k4-letter.pdf"),
    ] {
        recipe.layout = PdfLayout {
            paper,
            orientation,
            margin_points: 24,
        };
        let pdf = render_pdf(
            &recipe,
            JobLimits::default(),
            |i| {
                seen.borrow_mut().push(i);
                Ok(inputs[i].as_slice())
            },
            &mut control(&cancel, &mut |p| events.borrow_mut().push(p)),
        )
        .unwrap();
        assert_eq!(&*seen.borrow(), &[2, 0, 1]);
        seen.borrow_mut().clear();
        assert_eq!(pdf.info().page_count, 3);
        assert_eq!(pdf.info().layout, recipe.layout);
        assert_eq!(pdf.info().bytes, pdf.bytes().len());
        let events: Vec<_> = events
            .borrow_mut()
            .drain(..)
            .map(|p| (p.phase, p.completed, p.total))
            .collect();
        assert_eq!(
            events,
            [
                (JobPhase::Processing, 0, 3),
                (JobPhase::Processing, 1, 3),
                (JobPhase::Processing, 2, 3),
                (JobPhase::Verifying, 0, 3),
                (JobPhase::Verifying, 1, 3),
                (JobPhase::Verifying, 2, 3),
                (JobPhase::Verifying, 3, 3),
                (JobPhase::Finished, 3, 3),
            ]
        );
        if let Some(dir) = &directory {
            std::fs::write(dir.join(name), pdf.bytes()).unwrap();
        }
    }
}

#[test]
fn pdf_extreme_aspect_ratios_and_zero_margin() {
    let horizontal = png(&RgbaImage::from_pixel(4096, 1, Rgba([2, 4, 8, 255])));
    let vertical = png(&RgbaImage::from_pixel(1, 4096, Rgba([8, 4, 2, 255])));
    let mut plan = plan([0, 1]);
    let cancel = CancelToken::default();
    for margin in [0, 297] {
        plan.layout.margin_points = margin;
        let pdf = render_pdf(
            &plan,
            JobLimits::default(),
            |i| Ok([horizontal.as_slice(), vertical.as_slice()][i]),
            &mut control(&cancel, &mut |_| {}),
        )
        .unwrap();
        assert_eq!(pdf.info().page_count, 2);
        if let Some(dir) = std::env::var_os("K4_EVIDENCE_DIR").map(PathBuf::from) {
            std::fs::write(dir.join(format!("k4-edge-{margin}.pdf")), pdf.bytes()).unwrap();
        }
    }
}

#[test]
fn pdf_redaction_differential_and_transparent_rgb_are_flattened() {
    let rect = Rect {
        left: 25,
        top: 30,
        right: 105,
        bottom: 90,
    };
    let mut a = noise(160, 130);
    a.put_pixel(0, 0, Rgba([255, 0, 0, 0]));
    a.put_pixel(7, 0, Rgba([0, 0, 0, 128]));
    let mut b = a.clone();
    b.put_pixel(0, 0, Rgba([0, 255, 0, 0]));
    for y in rect.top..rect.bottom {
        for x in rect.left..rect.right {
            b.put_pixel(x, y, Rgba([255, 22, 222, (x * y) as u8]));
        }
    }
    let mut plan = plan([0]);
    plan.pages[0].edit = SingleImagePlan {
        regions: vec![
            Region {
                rect,
                effect: Effect::Solid {
                    color: [17, 19, 23],
                },
            },
            Region {
                rect: Rect {
                    left: 20,
                    right: 115,
                    ..rect
                },
                effect: Effect::Blur { radius_px: 12 },
            },
        ],
        ..Default::default()
    };
    let export = |source: Vec<u8>| {
        render_pdf(
            &plan,
            JobLimits::default(),
            |_| Ok(source.as_slice()),
            &mut control(&CancelToken::default(), &mut |_| {}),
        )
        .unwrap()
    };
    let first = export(png(&a));
    let second = export(png(&b));
    assert_eq!(first.bytes(), second.bytes());
    if let Some(path) = std::env::var_os("K4_EVIDENCE_DIR") {
        std::fs::write(PathBuf::from(path).join("k4-privacy.pdf"), first.bytes()).unwrap();
    }
}

#[test]
fn pdf_rejects_partial_output_and_cancellation_in_each_phase() {
    let cancel = CancelToken::default();
    let mut loaded = Vec::new();
    let layout = plan([0, 1, 2]);
    let error = render_pdf(
        &layout,
        JobLimits::default(),
        |i| {
            loaded.push(i);
            Ok(if i == 1 { &JPG[..20] } else { SOURCE })
        },
        &mut control(&cancel, &mut |_| {}),
    )
    .err();
    assert_eq!(error, Some(Error::InvalidImage));
    assert_eq!(loaded, [0, 1]);

    for (phase, completed, count) in [
        (JobPhase::Processing, 0, 0),
        (JobPhase::Processing, 1, 1),
        (JobPhase::Verifying, 1, 3),
        (JobPhase::Verifying, 3, 3),
    ] {
        let cancel = CancelToken::default();
        let loaded = Cell::new(0);
        let result = render_pdf(
            &layout,
            JobLimits::default(),
            |_| {
                loaded.set(loaded.get() + 1);
                Ok(SOURCE)
            },
            &mut control(&cancel, &mut |p| {
                if p.phase == phase && p.completed == completed {
                    cancel.cancel();
                }
            }),
        );
        assert_eq!(result.err(), Some(Error::Cancelled));
        assert_eq!(loaded.get(), count);
    }
}

#[test]
fn pdf_admission_and_cumulative_limits() {
    let source = png(&noise(512, 384));
    let attempt = |plan: &PdfPlan, limits| {
        render_pdf(
            plan,
            limits,
            |_| Ok(source.as_slice()),
            &mut control(&CancelToken::default(), &mut |_| {}),
        )
    };
    let one = attempt(&plan([0]), JobLimits::default()).unwrap();
    let exact_limit = JobLimits {
        max_output_bytes: one.bytes().len(),
        ..Default::default()
    };
    assert_eq!(
        attempt(&plan([0]), exact_limit).unwrap().bytes(),
        one.bytes()
    );
    let smaller = JobLimits {
        max_output_bytes: one.bytes().len() - 1,
        ..Default::default()
    };
    assert_eq!(attempt(&plan([0]), smaller).err(), Some(Error::OutputLimit));
    assert_eq!(
        attempt(&plan([0, 1]), exact_limit).err(),
        Some(Error::OutputLimit)
    );
    let tight = JobLimits {
        max_working_bytes: 14 * 1024 * 1024,
        ..Default::default()
    };
    assert!(attempt(&plan([0]), tight).is_ok());
    assert_eq!(
        attempt(&plan(0..8), tight).err(),
        Some(Error::WorkingMemoryLimit)
    );

    let check = |plan: &PdfPlan, limits| {
        render_pdf::<&[u8]>(
            plan,
            limits,
            |_| panic!("invalid request was loaded"),
            &mut control(&CancelToken::default(), &mut |_| {}),
        )
        .err()
    };
    assert_eq!(
        check(&plan([0, 0]), JobLimits::default()),
        Some(Error::InvalidPlan)
    );
    assert_eq!(
        check(&plan(0..65), JobLimits::default()),
        Some(Error::ResourceLimit)
    );
    let mut invalid = plan([0]);
    invalid.layout.margin_points = 400;
    assert_eq!(
        check(&invalid, JobLimits::default()),
        Some(Error::InvalidPlan)
    );
}

#[test]
fn batch_watermarks_converts_compresses_and_isolates_inputs() {
    let plan = SingleImagePlan {
        output_size: Some(Size {
            width: 192,
            height: 256,
        }),
        encoding: Encoding::Jpeg {
            quality: 90,
            matte: [255; 3],
        },
        target: Some(SizeTarget {
            max_kb: 45,
            allow_resize: false,
        }),
        watermark: Some(WatermarkDesign {
            text: "仅供使用".into(),
            purpose: None,
            date: Some("2026-12-14".into()),
            size_px: 12,
            color: [44, 72, 50],
            opacity: 220,
            placement: WatermarkPlacement::Center,
            style: Default::default(),
            angle_degrees: -15,
            gap_px: None,
        }),
        ..Default::default()
    };
    let inputs = [SOURCE, &JPG[..20], WEBP, JPG];
    let cancel = CancelToken::default();
    let mut outputs = Vec::new();
    let mut events = Vec::new();
    let report = run_batch(
        inputs.len(),
        &plan,
        JobLimits::default(),
        |i| Ok(inputs[i]),
        |i, output| {
            assert_eq!(output.info().format, OutputFormat::Jpeg);
            assert_eq!(output.info().size, plan.output_size.unwrap());
            assert!(output.bytes().len() <= 45_000);
            outputs.push((i, output.bytes().to_vec()));
            Ok(())
        },
        &mut control(&cancel, &mut |p| events.push(p)),
    )
    .unwrap();
    assert_eq!(report.state, BatchState::Partial, "{report:?}");
    assert_eq!(report.items[1], ItemOutcome::Failed(Error::InvalidImage));
    assert_eq!(
        outputs.iter().map(|(i, _)| *i).collect::<Vec<_>>(),
        [0, 2, 3]
    );
    assert_eq!(
        report.published_bytes,
        outputs.iter().map(|(_, bytes)| bytes.len()).sum::<usize>()
    );
    assert_eq!(events.last().unwrap().phase, JobPhase::Finished);
    assert_eq!(events.last().unwrap().completed, 4);
    if let Some(dir) = std::env::var_os("K4_EVIDENCE_DIR").map(PathBuf::from) {
        for (i, data) in outputs {
            std::fs::write(dir.join(format!("k4-batch-{i}.jpg")), data).unwrap();
        }
    }
}

#[test]
fn batch_sink_failure_cancellation_and_cumulative_limit() {
    let plan = SingleImagePlan::default();
    let cancel = CancelToken::default();
    let touched = RefCell::new(Vec::new());
    let report = run_batch(
        4,
        &plan,
        JobLimits::default(),
        |i| {
            touched.borrow_mut().push(i);
            if i == 2 {
                cancel.cancel();
            }
            Ok(SOURCE)
        },
        |i, _| {
            if i == 0 {
                Err(Error::PublishFailed)
            } else {
                Ok(())
            }
        },
        &mut control(&cancel, &mut |_| {}),
    )
    .unwrap();
    assert_eq!(report.state, BatchState::Cancelled);
    assert_eq!(report.items[0], ItemOutcome::Failed(Error::PublishFailed));
    assert!(matches!(report.items[1], ItemOutcome::Published(_)));
    assert_eq!(
        &report.items[2..],
        [ItemOutcome::Cancelled, ItemOutcome::NotStarted]
    );
    assert_eq!(&*touched.borrow(), &[0, 1, 2]);

    let full = run_batch(
        1,
        &plan,
        JobLimits::default(),
        |_| Ok(SOURCE),
        |_, _| Ok(()),
        &mut control(&CancelToken::default(), &mut |_| {}),
    )
    .unwrap();
    let mut delivered = 0;
    let report = run_batch(
        2,
        &plan,
        JobLimits {
            max_output_bytes: full.published_bytes,
            ..Default::default()
        },
        |_| Ok(SOURCE),
        |_, _| {
            delivered += 1;
            Ok(())
        },
        &mut control(&CancelToken::default(), &mut |_| {}),
    )
    .unwrap();
    assert_eq!(delivered, 1);
    assert_eq!(report.published_bytes, full.published_bytes);
    assert_eq!(report.items[1], ItemOutcome::Failed(Error::OutputLimit));
}

struct Tracked<'a> {
    data: &'a [u8],
    live: &'a Cell<bool>,
}

impl AsRef<[u8]> for Tracked<'_> {
    fn as_ref(&self) -> &[u8] {
        self.data
    }
}

impl Drop for Tracked<'_> {
    fn drop(&mut self) {
        assert!(self.live.replace(false));
    }
}

#[test]
fn each_input_snapshot_is_released_before_loading_next() {
    let live = Cell::new(false);
    let source = |_: usize| {
        assert!(!live.replace(true));
        Ok(Tracked {
            data: SOURCE,
            live: &live,
        })
    };
    let cancel = CancelToken::default();
    let mut progress = |_| {};
    let mut context = control(&cancel, &mut progress);
    let pdf = render_pdf(&plan(0..8), JobLimits::default(), source, &mut context).unwrap();
    assert_eq!(pdf.info().page_count, 8);
    assert!(!live.get());
    let report = run_batch(
        8,
        &SingleImagePlan::default(),
        JobLimits::default(),
        source,
        |_, _| {
            assert!(!live.get());
            Ok(())
        },
        &mut context,
    )
    .unwrap();
    assert_eq!(report.state, BatchState::Complete);
    assert!(!live.get());
}

#[test]
#[ignore = "isolated process peak working-set observation"]
fn k4_resource_probe() {
    let count: usize = std::env::var("K4_PROBE_PAGES").unwrap().parse().unwrap();
    let source = png(&noise(1200, 900));
    let mut recipe = plan(0..count);
    for page in &mut recipe.pages {
        page.edit.output_size = Some(Size {
            width: 1000,
            height: 750,
        });
    }
    let start = std::time::Instant::now();
    let pdf = render_pdf(
        &recipe,
        JobLimits::default(),
        |_| Ok(source.as_slice()),
        &mut control(&CancelToken::default(), &mut |_| {}),
    )
    .unwrap();
    eprintln!(
        "K4 resource pages={count}, source_bytes={}, output_bytes={}, elapsed_ms={}",
        source.len(),
        pdf.info().bytes,
        start.elapsed().as_millis()
    );
}
