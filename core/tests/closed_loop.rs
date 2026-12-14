use image::{
    ExtendedColorType, ImageEncoder, Rgba, RgbaImage,
    codecs::{jpeg::JpegEncoder, png::PngEncoder},
};
use privatedocs_core::{
    CancelToken, Error, MAX_INPUT_BYTES, ProcessingPlan, Rect, Session, Size, Watermark,
};

const INPUT: &[u8] = include_bytes!("../../shared/test-vectors/k2-source.png");
const PLAN: &[u8] = include_bytes!("../../shared/test-vectors/k2-plan.json");
const P3: &[u8] = include_bytes!("../../shared/test-vectors/p3.png");
const P3_RGB: &[u8] = include_bytes!("../../shared/test-vectors/p3-lcms-reference.rgb");
const JPEG: &[u8] = include_bytes!("../../shared/test-vectors/oriented.jpg");

fn base_plan() -> ProcessingPlan {
    ProcessingPlan {
        version: 1,
        output_size: None,
        redactions: vec![],
        watermark: None,
    }
}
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
fn chunk(kind: &[u8; 4], data: &[u8]) -> Vec<u8> {
    let mut bytes = (data.len() as u32).to_be_bytes().to_vec();
    bytes.extend(kind);
    bytes.extend(data);
    bytes.extend(crc32fast::hash(&bytes[4..]).to_be_bytes());
    bytes
}
fn insert_chunk(data: &[u8], kind: &[u8; 4], contents: &[u8]) -> Vec<u8> {
    [&data[..33], &chunk(kind, contents), &data[33..]].concat()
}
fn decoded(data: &[u8]) -> RgbaImage {
    image::load_from_memory_with_format(data, image::ImageFormat::Png)
        .unwrap()
        .into_rgba8()
}
fn err<T>(result: privatedocs_core::Result<T>) -> Error {
    result.err().expect("expected a typed error")
}

#[test]
fn single_image_closed_loop() {
    let original = INPUT.to_vec();
    let session = Session::open(&original).unwrap();
    assert_eq!(
        session.source_size(),
        Size {
            width: 240,
            height: 320
        }
    );
    let plan = ProcessingPlan::from_json(PLAN).unwrap();
    let job = session.prepare(plan.clone()).unwrap();
    let cancel = CancelToken::default();
    let png = session.export(&job, &cancel).unwrap();
    let image = decoded(png.bytes());
    assert_eq!(image.dimensions(), (192, 256));
    assert_eq!(png.info().bytes, png.bytes().len());
    assert_eq!(png.info().size.width, 192);
    assert_eq!(original, INPUT);
    let preview = session.preview(&job, 256, &cancel).unwrap();
    assert_eq!(preview.rgba(), image.as_raw());
    let small = session.preview(&job, 128, &cancel).unwrap();
    assert_eq!(
        small.size(),
        Size {
            width: 96,
            height: 128
        }
    );
    let projected = small.covered_regions()[0];
    let boundary = (((projected.top + projected.bottom) / 2 * small.size().width + projected.left)
        * 4) as usize;
    assert_eq!(small.rgba()[boundary..boundary + 4], [0, 0, 0, 255]);
    for (value, expected) in [
        (projected.left, 24),
        (projected.top, 41),
        (projected.right, 72),
        (projected.bottom, 61),
    ] {
        assert!(value.abs_diff(expected) <= 1);
    }
    assert_eq!(image.get_pixel(90, 100).0, [0, 0, 0, 255]);
    assert!(image.pixels().any(|p| p[3] == 0) || small.rgba().chunks_exact(4).any(|p| p[3] < 255));
    let mut no_mark = plan;
    no_mark.watermark = None;
    let without = session
        .export(&session.prepare(no_mark).unwrap(), &cancel)
        .unwrap();
    let bare = decoded(without.bytes());
    let changed = image
        .enumerate_pixels()
        .filter(|(x, y, p)| *p != bare.get_pixel(*x, *y))
        .count();
    assert!(changed > 150);
    for marker in [b"iCCP", b"eXIf", b"iTXt", b"tEXt", b"zTXt"] {
        assert!(!png.bytes().windows(4).any(|span| span == marker));
    }
    assert!(png.bytes().windows(4).any(|span| span == b"sRGB"));
    assert!(!png.bytes().windows(12).any(|span| span == b"SYNTHETIC-K2"));
    if let Some(path) = std::env::var_os("K2_EVIDENCE_DIR") {
        let root = std::path::Path::new(&path);
        std::fs::write(root.join("k2-output.png"), png.bytes()).unwrap();
        std::fs::write(
            root.join("k2-image-info.json"),
            serde_json::to_vec_pretty(png.info()).unwrap(),
        )
        .unwrap();
    }
}

#[test]
fn privacy_differential_and_linear_alpha() {
    let bounds = Rect {
        left: 31,
        top: 29,
        right: 117,
        bottom: 81,
    };
    let mut a = RgbaImage::from_fn(169, 113, |x, y| {
        Rgba([10, 200, 90, if (x + y) % 5 == 0 { 128 } else { 255 }])
    });
    let mut b = a.clone();
    for y in bounds.top..bounds.bottom {
        for x in bounds.left..bounds.right {
            a.put_pixel(x, y, Rgba([210, 6, 110, 255]));
            b.put_pixel(x, y, Rgba([0, 3, 230, 0]));
        }
    }
    a.put_pixel(0, 0, Rgba([255, 1, 3, 0]));
    b.put_pixel(0, 0, Rgba([0, 220, 17, 0]));
    let plan = ProcessingPlan {
        output_size: Some(Size {
            width: 131,
            height: 77,
        }),
        redactions: vec![bounds],
        watermark: Some(Watermark {
            text: "仅供办理".into(),
            size_px: 13,
            color: [90, 50, 40],
            opacity: 150,
        }),
        ..base_plan()
    };
    let process = |input| {
        let session = Session::open(&png(&input)).unwrap();
        session
            .export(
                &session.prepare(plan.clone()).unwrap(),
                &CancelToken::default(),
            )
            .unwrap()
    };
    let a = process(a);
    let b = process(b);
    assert_eq!(a.bytes(), b.bytes());
    let a = decoded(a.bytes());
    assert_eq!(a.get_pixel(24, 20).0, [0, 0, 0, 255]);
    assert_eq!(a.get_pixel(90, 55).0, [0, 0, 0, 255]);
    let source = RgbaImage::from_raw(2, 1, vec![255, 0, 50, 0, 0, 255, 0, 255]).unwrap();
    let session = Session::open(&png(&source)).unwrap();
    let target = ProcessingPlan {
        output_size: Some(Size {
            width: 1,
            height: 1,
        }),
        ..base_plan()
    };
    let output = session
        .export(&session.prepare(target).unwrap(), &CancelToken::default())
        .unwrap();
    assert_eq!(decoded(output.bytes()).get_pixel(0, 0).0, [0, 255, 0, 128]);
    let output = session
        .export(
            &session.prepare(base_plan()).unwrap(),
            &CancelToken::default(),
        )
        .unwrap();
    assert_eq!(decoded(output.bytes()).get_pixel(0, 0).0, [0, 0, 0, 0]);
}

fn exif(value: u8) -> Vec<u8> {
    vec![
        73, 73, 42, 0, 8, 0, 0, 0, 1, 0, 0x12, 1, 3, 0, 1, 0, 0, 0, value, 0, 0, 0, 0, 0, 0, 0,
    ]
}
#[test]
fn all_eight_exif_orientations_and_jpeg() {
    let source = RgbaImage::from_raw(3, 2, (1..=6).flat_map(|n| [n, 0, 0, 255]).collect()).unwrap();
    let expected = [
        [1, 2, 3, 4, 5, 6],
        [3, 2, 1, 6, 5, 4],
        [6, 5, 4, 3, 2, 1],
        [4, 5, 6, 1, 2, 3],
        [1, 4, 2, 5, 3, 6],
        [4, 1, 5, 2, 6, 3],
        [6, 3, 5, 2, 4, 1],
        [3, 6, 2, 5, 1, 4],
    ];
    for (i, order) in expected.into_iter().enumerate() {
        let input = insert_chunk(&png(&source), b"eXIf", &exif((i + 1) as u8));
        let session = Session::open(&input).unwrap();
        let output = session
            .export(
                &session.prepare(base_plan()).unwrap(),
                &CancelToken::default(),
            )
            .unwrap();
        assert_eq!(
            decoded(output.bytes())
                .pixels()
                .map(|p| p[0])
                .collect::<Vec<_>>(),
            order
        );
        assert_eq!(output.info().size.width, if i < 4 { 3 } else { 2 });
    }
    let jpeg = Session::open(JPEG).unwrap();
    assert_eq!(
        jpeg.source_size(),
        Size {
            width: 12,
            height: 24
        }
    );
    let export = jpeg
        .export(&jpeg.prepare(base_plan()).unwrap(), &CancelToken::default())
        .unwrap();
    assert_eq!(decoded(export.bytes()).dimensions(), (12, 24));
}

#[test]
fn undefined_exif_orientation_matches_an_image_without_exif() {
    let source = RgbaImage::from_fn(24, 12, |x, y| {
        Rgba([(x * 9) as u8, (y * 17) as u8, 40, 255])
    });
    let plain_png = png(&source);
    let mut jpeg = Vec::new();
    let rgb = image::DynamicImage::ImageRgba8(source).into_rgb8();
    JpegEncoder::new_with_quality(&mut jpeg, 95)
        .encode(rgb.as_raw(), 24, 12, ExtendedColorType::Rgb8)
        .unwrap();
    let tagged_jpeg = |tag: &[u8]| {
        let mut tagged = vec![0xff, 0xd8, 0xff, 0xe1];
        tagged.extend(((tag.len() + 8) as u16).to_be_bytes());
        tagged.extend(b"Exif\0\0");
        tagged.extend(tag);
        tagged.extend(&jpeg[2..]);
        tagged
    };

    let export = |bytes: &[u8]| {
        let session = Session::open(bytes).unwrap();
        session
            .export(
                &session.prepare(base_plan()).unwrap(),
                &CancelToken::default(),
            )
            .unwrap()
    };
    for (plain, tagged) in [
        (
            plain_png.as_slice(),
            insert_chunk(&plain_png, b"eXIf", &exif(0)),
        ),
        (jpeg.as_slice(), tagged_jpeg(&exif(0))),
    ] {
        assert_eq!(export(plain).bytes(), export(&tagged).bytes());
    }
    assert_eq!(
        decoded(export(&tagged_jpeg(&exif(6))).bytes()).dimensions(),
        (12, 24)
    );
    assert!(matches!(
        Session::open(&tagged_jpeg(&exif(9))),
        Err(Error::InvalidOrientation)
    ));
    assert!(matches!(
        Session::open(&tagged_jpeg(&exif(0)[..18])),
        Err(Error::InvalidOrientation)
    ));
    let mut wrong_type = exif(0);
    wrong_type[12] = 4;
    assert!(matches!(
        Session::open(&tagged_jpeg(&wrong_type)),
        Err(Error::InvalidOrientation)
    ));
    let mut duplicate_tag = exif(0);
    duplicate_tag[8] = 2;
    duplicate_tag.splice(22..22, exif(0)[10..22].iter().copied());
    assert!(matches!(
        Session::open(&tagged_jpeg(&duplicate_tag)),
        Err(Error::InvalidOrientation)
    ));
}

#[test]
fn display_p3_matches_independent_lcms_reference() {
    let session = Session::open(P3).unwrap();
    let output = session
        .export(
            &session.prepare(base_plan()).unwrap(),
            &CancelToken::default(),
        )
        .unwrap();
    let image = decoded(output.bytes());
    let actual: Vec<_> = image.pixels().flat_map(|p| [p[0], p[1], p[2]]).collect();
    assert_eq!(actual.len(), P3_RGB.len());
    assert!(
        actual
            .iter()
            .zip(P3_RGB)
            .all(|(real, reference)| real.abs_diff(*reference) <= 2)
    );
}
#[test]
fn typed_rejections_and_resource_checks() {
    let plain = png(&RgbaImage::new(16, 16));
    assert_eq!(
        err(Session::open(b"RIFF fake WEBP")),
        Error::UnsupportedFormat
    );
    assert_eq!(
        err(Session::open(&plain[..plain.len() - 2])),
        Error::InvalidImage
    );
    assert_eq!(
        err(Session::open(&JPEG[..JPEG.len() - 2])),
        Error::InvalidImage
    );
    assert_eq!(
        err(Session::open(&vec![0; MAX_INPUT_BYTES + 1])),
        Error::ResourceLimit
    );
    let mut oversized = plain[16..29].to_vec();
    oversized[..4].copy_from_slice(&4096_u32.to_be_bytes());
    oversized[4..8].copy_from_slice(&4096_u32.to_be_bytes());
    let input = [&plain[..8], &chunk(b"IHDR", &oversized), &plain[33..]].concat();
    assert_eq!(err(Session::open(&input)), Error::ResourceLimit);
    let mut depth = plain[16..29].to_vec();
    depth[8] = 16;
    let input = [&plain[..8], &chunk(b"IHDR", &depth), &plain[33..]].concat();
    assert_eq!(err(Session::open(&input)), Error::UnsupportedImage);
    assert_eq!(
        err(Session::open(&insert_chunk(
            &plain,
            b"acTL",
            &[0, 0, 0, 1, 0, 0, 0, 0]
        ))),
        Error::UnsupportedImage
    );
    assert_eq!(
        err(Session::open(&insert_chunk(&plain, b"eXIf", &exif(9)))),
        Error::InvalidOrientation
    );
    assert_eq!(
        err(Session::open(&insert_chunk(
            &plain,
            b"iCCP",
            b"bad\0\0invalid"
        ))),
        Error::InvalidColorProfile
    );
    let mut oversized_icc = b"test\0\0".to_vec();
    oversized_icc.extend(fdeflate::compress_to_vec(&[0_u8; 65_537]));
    assert!(oversized_icc.len() < 65_536);
    assert_eq!(
        err(Session::open(&insert_chunk(
            &plain,
            b"iCCP",
            &oversized_icc
        ))),
        Error::ResourceLimit
    );
    let mut jpeg = Vec::new();
    JpegEncoder::new(&mut jpeg)
        .encode(&[12, 20, 50], 1, 1, ExtendedColorType::Rgb8)
        .unwrap();
    let at = jpeg.windows(2).position(|b| b == [0xff, 0xc0]).unwrap();
    jpeg[at + 9] = 4;
    assert_eq!(err(Session::open(&jpeg)), Error::UnsupportedImage);
    assert_eq!(
        err(ProcessingPlan::from_json(br#"{"version":2,"future":true}"#)),
        Error::UnsupportedPlanVersion
    );
    assert_eq!(
        err(ProcessingPlan::from_json(
            br#"{"version":1,"unrecognized":0}"#
        )),
        Error::InvalidPlan
    );
    let session = Session::open(INPUT).unwrap();
    let region = Rect {
        left: 3,
        top: 4,
        right: u32::MAX,
        bottom: 50,
    };
    assert_eq!(
        err(session.prepare(ProcessingPlan {
            redactions: vec![region],
            ..base_plan()
        })),
        Error::InvalidPlan
    );
    assert_eq!(
        err(session.prepare(ProcessingPlan {
            output_size: Some(Size {
                width: u32::MAX,
                height: 1
            }),
            ..base_plan()
        })),
        Error::ResourceLimit
    );
    assert_eq!(
        err(session.prepare(ProcessingPlan {
            watermark: Some(Watermark {
                text: "\u{10ffff}".into(),
                size_px: 16,
                color: [0; 3],
                opacity: 255
            }),
            ..base_plan()
        })),
        Error::MissingGlyph
    );
}

#[test]
fn source_snapshot_replacement_cancellation_and_result_commit() {
    let mut bytes = INPUT.to_vec();
    let mut session = Session::open(&bytes).unwrap();
    let job = session
        .prepare(ProcessingPlan::from_json(PLAN).unwrap())
        .unwrap();
    let cancel = CancelToken::default();
    let initial = session.export(&job, &cancel).unwrap();
    bytes.fill(0);
    assert_eq!(
        session.export(&job, &cancel).unwrap().bytes(),
        initial.bytes()
    );
    assert_eq!(err(session.replace(&bytes)), Error::UnsupportedFormat);
    assert_eq!(
        session.export(&job, &cancel).unwrap().bytes(),
        initial.bytes()
    );
    cancel.cancel();
    assert_eq!(err(session.export(&job, &cancel)), Error::Cancelled);
    assert_eq!(err(session.preview(&job, 64, &cancel)), Error::Cancelled);
    session.replace(JPEG).unwrap();
    assert_eq!(
        err(session.export(&job, &CancelToken::default())),
        Error::StaleJob
    );
}

#[test]
#[ignore = "record local resource observation separately"]
fn resource_sample() {
    let mut state = 0xf04431_u32;
    let source = RgbaImage::from_fn(2048, 1536, |x, y| {
        state ^= state << 13;
        state ^= state >> 17;
        state ^= state << 5;
        let [r, g, b, _] = state.to_le_bytes();
        Rgba([r, g, b, if (x + y) % 17 == 0 { 110 } else { 255 }])
    });
    let encoded = png(&source);
    drop(source);
    let start = std::time::Instant::now();
    let session = Session::open(&encoded).unwrap();
    let plan = ProcessingPlan {
        output_size: Some(Size {
            width: 1600,
            height: 1200,
        }),
        redactions: vec![Rect {
            left: 250,
            top: 150,
            right: 1050,
            bottom: 800,
        }],
        watermark: Some(Watermark {
            text: "仅供办理使用".into(),
            size_px: 24,
            color: [0, 0, 0],
            opacity: 180,
        }),
        ..base_plan()
    };
    let job = session.prepare(plan).unwrap();
    let verified = session.export(&job, &CancelToken::default()).unwrap();
    assert_eq!(
        verified.info().size,
        Size {
            width: 1600,
            height: 1200
        }
    );
    assert!(verified.info().bytes < 24 * 1024 * 1024);
    println!(
        "input=2048x1536 {} bytes output=1600x1200 {} bytes open_and_export_ms={}",
        encoded.len(),
        verified.info().bytes,
        start.elapsed().as_millis()
    );
}
