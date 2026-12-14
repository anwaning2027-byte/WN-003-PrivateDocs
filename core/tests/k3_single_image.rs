use image::{
    ExtendedColorType, ImageEncoder, ImageFormat, Rgba, RgbaImage, codecs::png::PngEncoder,
};
use privatedocs_core::{
    CancelToken, Editor, Effect, Encoding, Error, OutputFormat, PngEffort, Rect, Region, Session,
    SingleImagePlan, Size, SizeTarget, VerifiedImage, WatermarkDesign, WatermarkPlacement,
    WatermarkStyle,
};
const JPG: &[u8] = include_bytes!("../../shared/test-vectors/oriented.jpg");
const P3: &[u8] = include_bytes!("../../shared/test-vectors/p3.png");
const VP8: &[u8] = include_bytes!("../../shared/test-vectors/lossy.webp");
const SRGB: &[u8] = include_bytes!("../assets/sRGB-v2-micro.icc");

fn png(image: &RgbaImage) -> Vec<u8> {
    let mut bytes = Vec::new();
    PngEncoder::new(&mut bytes)
        .write_image(
            image.as_raw(),
            image.width(),
            image.height(),
            ExtendedColorType::Rgba8,
        )
        .unwrap();
    bytes
}
fn noise(width: u32, height: u32) -> RgbaImage {
    let mut state = 0xf04534_u32;
    RgbaImage::from_fn(width, height, |x, y| {
        state ^= state << 13;
        state ^= state >> 17;
        state ^= state << 5;
        let [r, g, b, _] = state.to_le_bytes();
        Rgba([
            r,
            g,
            b,
            if (x + y) % 9 == 0 {
                0
            } else if (x + y) % 5 == 0 {
                129
            } else {
                255
            },
        ])
    })
}
fn execute(session: &Session, plan: SingleImagePlan) -> privatedocs_core::Result<VerifiedImage> {
    session.export(&session.prepare_single(plan)?, &CancelToken::default())
}
fn with(encoding: Encoding) -> SingleImagePlan {
    SingleImagePlan {
        encoding,
        ..Default::default()
    }
}
fn pixel_format(image: &VerifiedImage) -> ImageFormat {
    match image.info().format {
        OutputFormat::Png => ImageFormat::Png,
        OutputFormat::Jpeg => ImageFormat::Jpeg,
        OutputFormat::Webp => ImageFormat::WebP,
    }
}
fn decode(image: &VerifiedImage) -> RgbaImage {
    image::load_from_memory_with_format(image.bytes(), pixel_format(image))
        .unwrap()
        .into_rgba8()
}
fn jpeg(quality: u8) -> Encoding {
    Encoding::Jpeg {
        quality,
        matte: [255, 255, 255],
    }
}

#[test]
fn cross_format_roundtrips_and_profiles() {
    let source = Session::open(&png(&noise(119, 105))).unwrap();
    let lossless = execute(&source, with(Encoding::Webp {})).unwrap();
    let png_export = execute(&source, with(Encoding::default())).unwrap();
    assert_eq!(decode(&lossless), decode(&png_export));
    for input in [JPG, P3, VP8, lossless.bytes()] {
        let session = Session::open(input).unwrap();
        for cfg in [Encoding::default(), Encoding::Webp {}, jpeg(80)] {
            let exported = execute(&session, with(cfg)).unwrap();
            assert_eq!(exported.encoding(), cfg);
            assert_eq!(exported.info().bytes, exported.bytes().len());
            assert_eq!(exported.info().size, session.source_size());
            let reader = image::ImageReader::with_format(
                std::io::Cursor::new(exported.bytes()),
                pixel_format(&exported),
            );
            let mut decoder = reader.into_decoder().unwrap();
            use image::ImageDecoder;
            if !matches!(cfg, Encoding::Png { .. }) {
                assert_eq!(decoder.icc_profile().unwrap().as_deref(), Some(SRGB));
            }
            assert!(decoder.exif_metadata().unwrap().is_none());
        }
    }
    let source = Session::open(&png(&RgbaImage::from_pixel(12, 12, Rgba([255, 0, 0, 0])))).unwrap();
    let jpg = execute(
        &source,
        with(Encoding::Jpeg {
            quality: 95,
            matte: [40, 60, 180],
        }),
    )
    .unwrap();
    let pixel = decode(&jpg).get_pixel(0, 0).0;
    assert_eq!(pixel[3], 255);
    for (value, expected) in pixel.iter().zip([40, 60, 180, 255]) {
        assert!(value.abs_diff(expected) <= 3);
    }
}

fn append_chunk(bytes: &mut Vec<u8>, tag: &[u8; 4], payload: &[u8]) {
    bytes.extend_from_slice(tag);
    bytes.extend_from_slice(&(payload.len() as u32).to_le_bytes());
    bytes.extend_from_slice(payload);
    if !payload.len().is_multiple_of(2) {
        bytes.push(0);
    }
    let body = (bytes.len() - 8) as u32;
    bytes[4..8].copy_from_slice(&body.to_le_bytes());
}

#[test]
fn redacted_metadata_roundtrip_and_static_webp_errors() {
    let src = Session::open(&png(&noise(121, 99))).unwrap();
    let mut tagged = execute(&src, with(Encoding::Webp {})).unwrap().into_bytes();
    assert_eq!(&tagged[12..16], b"VP8X");
    tagged[20] |= 0x0c;
    let tiff = [
        73, 73, 42, 0, 8, 0, 0, 0, 1, 0, 0x12, 1, 3, 0, 1, 0, 0, 0, 6, 0, 0, 0, 0, 0, 0, 0,
    ];
    append_chunk(&mut tagged, b"EXIF", &tiff);
    append_chunk(&mut tagged, b"XMP ", b"SYNTHETIC-PRIVATEDOCS");
    let imported = Session::open(&tagged).unwrap();
    assert_eq!(
        imported.source_size(),
        Size {
            width: 99,
            height: 121
        }
    );
    let clean = execute(&imported, with(Encoding::Webp {})).unwrap();
    assert!(
        !clean
            .bytes()
            .windows(4)
            .any(|b| b == b"EXIF" || b == b"XMP ")
    );
    assert_eq!(clean.bytes()[20] & 0x0c, 0);
    let mut bad = tagged.clone();
    bad[20] |= 2;
    assert_eq!(Session::open(&bad).err(), Some(Error::UnsupportedImage));
    bad = tagged.clone();
    bad[4] ^= 1;
    assert_eq!(Session::open(&bad).err(), Some(Error::InvalidImage));
    assert_eq!(
        Session::open(&tagged[..tagged.len() - 1]).err(),
        Some(Error::InvalidImage)
    );

    let mut jpg = JPG.to_vec();
    let comment = b"SYNTHETIC-PRIVATE-COMMENT";
    let segment = [
        &[0xff, 0xfe],
        &((comment.len() + 2) as u16).to_be_bytes(),
        comment.as_slice(),
    ]
    .concat();
    jpg.splice(2..2, segment);
    let imported = Session::open(&jpg).unwrap();
    let cleaned = execute(&imported, with(jpeg(80))).unwrap();
    assert!(!cleaned.bytes().windows(comment.len()).any(|b| b == comment));
    let mut reader =
        image::ImageReader::with_format(std::io::Cursor::new(cleaned.bytes()), ImageFormat::Jpeg)
            .into_decoder()
            .unwrap();
    use image::ImageDecoder;
    assert!(reader.exif_metadata().unwrap().is_none());
    assert_eq!(reader.icc_profile().unwrap().as_deref(), Some(SRGB));
}

#[test]
fn solid_privacy_holds_through_soft_effects_and_all_outputs() {
    let solid = Rect {
        left: 38,
        top: 35,
        right: 85,
        bottom: 88,
    };
    let mut a = noise(151, 137);
    let mut b = a.clone();
    for y in solid.top..solid.bottom {
        for x in solid.left..solid.right {
            a.put_pixel(x, y, Rgba([230, 12, 60, 255]));
            b.put_pixel(x, y, Rgba([7, 70, 251, 67]));
        }
    }
    let regions = vec![
        Region {
            rect: solid,
            effect: Effect::Solid {
                color: [26, 98, 175],
            },
        },
        Region {
            rect: Rect {
                left: 26,
                top: 23,
                right: 105,
                bottom: 103,
            },
            effect: Effect::Blur { radius_px: 5 },
        },
        Region {
            rect: Rect {
                left: 60,
                top: 45,
                right: 130,
                bottom: 115,
            },
            effect: Effect::Mosaic { block_px: 9 },
        },
    ];
    let a = Session::open(&png(&a)).unwrap();
    let b = Session::open(&png(&b)).unwrap();
    for encoding in [Encoding::default(), Encoding::Webp {}, jpeg(61)] {
        let plan = SingleImagePlan {
            regions: regions.clone(),
            output_size: Some(Size {
                width: 113,
                height: 107,
            }),
            encoding,
            ..Default::default()
        };
        let x = execute(&a, plan.clone()).unwrap();
        let y = execute(&b, plan).unwrap();
        assert_eq!(x.bytes(), y.bytes());
        if !matches!(encoding, Encoding::Jpeg { .. }) {
            assert_eq!(decode(&x).get_pixel(42, 48).0, [26, 98, 175, 255]);
        }
    }
}

#[test]
fn visual_effects_change_only_the_selected_region_and_editor_undoes() {
    let session = Session::open(&png(&noise(96, 100))).unwrap();
    let rect = Rect {
        left: 14,
        top: 20,
        right: 74,
        bottom: 85,
    };
    let mut editor = Editor::new(&session, SingleImagePlan::default()).unwrap();
    let original = session
        .export(&editor.prepare().unwrap(), &CancelToken::default())
        .unwrap();
    assert!(!editor.undo());
    let plan = |effect| SingleImagePlan {
        regions: vec![Region { rect, effect }],
        ..Default::default()
    };
    editor.apply(plan(Effect::Mosaic { block_px: 8 })).unwrap();
    let mosaic = session
        .export(&editor.prepare().unwrap(), &CancelToken::default())
        .unwrap();
    let grid = decode(&mosaic);
    assert_eq!(grid.get_pixel(14, 20), grid.get_pixel(21, 27));
    assert_ne!(mosaic.bytes(), original.bytes());
    editor.apply(plan(Effect::Blur { radius_px: 5 })).unwrap();
    let blur = session
        .export(&editor.prepare().unwrap(), &CancelToken::default())
        .unwrap();
    assert_ne!(mosaic.bytes(), blur.bytes());
    let raw = decode(&original);
    let blurred = decode(&blur);
    for (x, y, pixel) in blurred.enumerate_pixels() {
        if x < rect.left || x >= rect.right || y < rect.top || y >= rect.bottom {
            assert_eq!(pixel, raw.get_pixel(x, y));
        }
    }
    assert_eq!(
        editor.apply(plan(Effect::Blur { radius_px: 0 })),
        Err(Error::InvalidPlan)
    );
    assert_eq!(
        session
            .export(&editor.prepare().unwrap(), &CancelToken::default())
            .unwrap()
            .bytes(),
        blur.bytes()
    );
    assert!(editor.undo());
    assert_eq!(
        session
            .export(&editor.prepare().unwrap(), &CancelToken::default())
            .unwrap()
            .bytes(),
        mosaic.bytes()
    );
    assert!(editor.undo());
    assert_eq!(editor.current().regions.len(), 0);
    assert!(editor.redo());
    editor
        .apply(plan(Effect::Solid { color: [34; 3] }))
        .unwrap();
    assert!(!editor.redo());
    for value in 2..40 {
        editor
            .apply(plan(Effect::Mosaic { block_px: value }))
            .unwrap();
    }
    let mut undo = 0;
    while editor.undo() {
        undo += 1;
    }
    assert_eq!(undo, 31);
}

#[test]
fn target_kb_preserves_size_until_explicit_resize_and_compare_uses_actual_export() {
    let session = Session::open(&png(&noise(420, 300))).unwrap();
    let full = execute(&session, with(jpeg(95))).unwrap();
    assert!(full.info().bytes > 35_000);
    let target = SingleImagePlan {
        target: Some(SizeTarget {
            max_kb: 35,
            allow_resize: false,
        }),
        ..with(jpeg(95))
    };
    let job = session.prepare_single(target.clone()).unwrap();
    let compared = session.compare(&job, 420, &CancelToken::default()).unwrap();
    assert_eq!(
        compared.output.info().size,
        Size {
            width: 420,
            height: 300
        }
    );
    assert!(compared.output.info().bytes <= 35_000);
    assert!(matches!(
        compared.output.encoding(),
        Encoding::Jpeg {
            quality: 1..=94,
            ..
        }
    ));
    assert_eq!(compared.before.size(), compared.after.size());
    assert_eq!(compared.after.rgba(), decode(&compared.output).as_raw());
    assert_ne!(compared.before.rgba(), compared.after.rgba());
    assert_eq!(
        session
            .preview(&job, 420, &CancelToken::default())
            .unwrap()
            .rgba(),
        compared.after.rgba()
    );
    for encoding in [Encoding::default(), Encoding::Webp {}] {
        let mut tight = SingleImagePlan {
            target: Some(SizeTarget {
                max_kb: 15,
                allow_resize: false,
            }),
            ..with(encoding)
        };
        assert_eq!(
            execute(&session, tight.clone()).err(),
            Some(Error::TargetAtRequestedSize)
        );
        tight.target.as_mut().unwrap().allow_resize = true;
        let output = execute(&session, tight).unwrap();
        assert!(output.info().size.width < 420);
        assert!(output.info().bytes <= 15_000);
    }
    let exhausted = SingleImagePlan {
        target: Some(SizeTarget {
            max_kb: 1,
            allow_resize: true,
        }),
        ..with(Encoding::Webp {})
    };
    assert_eq!(
        execute(&session, exhausted).err(),
        Some(Error::TargetNotReached)
    );
    let cancel = CancelToken::default();
    cancel.cancel();
    assert_eq!(
        session.compare(&job, 100, &cancel).err(),
        Some(Error::Cancelled)
    );
}

#[test]
fn watermark_purpose_date_style_rotation_and_spacing() {
    let session = Session::open(&png(&RgbaImage::from_pixel(
        450,
        340,
        Rgba([246, 245, 232, 255]),
    )))
    .unwrap();
    let mark = WatermarkDesign {
        text: "仅供使用".into(),
        purpose: Some("材料提交".into()),
        date: Some("2028-02-29".into()),
        size_px: 16,
        color: [11, 70, 95],
        opacity: 180,
        placement: WatermarkPlacement::Tile,
        style: WatermarkStyle::Emphasis,
        angle_degrees: -24,
        gap_px: Some(25),
    };
    let result = |mark| {
        execute(
            &session,
            SingleImagePlan {
                watermark: Some(mark),
                ..Default::default()
            },
        )
    };
    let dense = result(mark.clone()).unwrap();
    let mut sparse = mark.clone();
    sparse.gap_px = Some(112);
    let sparse_img = result(sparse).unwrap();
    let count = |img: &VerifiedImage| {
        decode(img)
            .pixels()
            .filter(|p| p.0 != [246, 245, 232, 255])
            .count()
    };
    assert!(count(&dense) > count(&sparse_img));
    let mut normal = mark.clone();
    normal.style = WatermarkStyle::Regular;
    assert_ne!(result(normal).unwrap().bytes(), dense.bytes());
    let mut flat = mark.clone();
    flat.angle_degrees = 0;
    assert_ne!(result(flat).unwrap().bytes(), dense.bytes());
    let mut centered = mark.clone();
    centered.placement = WatermarkPlacement::Center;
    centered.gap_px = None;
    assert_ne!(result(centered).unwrap().bytes(), dense.bytes());
    let mut bad = mark.clone();
    bad.date = Some("2027-02-29".into());
    assert_eq!(result(bad).err(), Some(Error::InvalidPlan));
    let mut missing = mark;
    missing.text = "\u{10ffff}".into();
    assert_eq!(result(missing).err(), Some(Error::MissingGlyph));
}

#[test]
fn version_two_json_and_legacy_path_are_bounded() {
    let plan=SingleImagePlan::from_json(br#"{"version":2,"regions":[{"rect":{"left":0,"top":0,"right":3,"bottom":4},"effect":{"kind":"mosaic","block_px":4}}],"encoding":{"format":"webp"},"target":{"max_kb":8}}"#).unwrap();
    assert_eq!(plan.encoding, Encoding::Webp {});
    assert!(!plan.target.unwrap().allow_resize);
    assert_eq!(
        SingleImagePlan::from_json(br#"{"version":2,"encoding":{"format":"webp","quality":3}}"#)
            .err(),
        Some(Error::InvalidPlan)
    );
    assert_eq!(
        SingleImagePlan::from_json(br#"{"version":1}"#).unwrap(),
        SingleImagePlan::default()
    );
    assert_eq!(
        SingleImagePlan::from_json(br#"{"version":9}"#).err(),
        Some(Error::UnsupportedPlanVersion)
    );
}

#[test]
fn documented_v2_fixture_reaches_verifiable_outputs() {
    let source = include_bytes!("../../shared/test-vectors/k2-source.png");
    let input = include_bytes!("../../shared/test-vectors/k3-plan.json");
    let session = Session::open(source).unwrap();
    let plan = SingleImagePlan::from_json(input).unwrap();
    let editor = Editor::new(&session, plan.clone()).unwrap();
    let checked = session
        .compare(&editor.prepare().unwrap(), 192, &CancelToken::default())
        .unwrap();
    assert_eq!(checked.output.info().format, OutputFormat::Jpeg);
    assert_eq!(
        checked.output.info().size,
        Size {
            width: 192,
            height: 256
        }
    );
    assert!(checked.output.bytes().len() <= 45_000);
    assert_eq!(checked.before.size(), checked.after.size());
    if let Some(dir) = std::env::var_os("K3_EVIDENCE_DIR") {
        let root = std::path::Path::new(&dir);
        std::fs::write(root.join("k3-output.jpg"), checked.output.bytes()).unwrap();
        for (name, encoding) in [
            (
                "k3-output.png",
                Encoding::Png {
                    effort: PngEffort::Balanced,
                },
            ),
            ("k3-output.webp", Encoding::Webp {}),
        ] {
            let output = execute(
                &session,
                SingleImagePlan {
                    encoding,
                    target: None,
                    ..plan.clone()
                },
            )
            .unwrap();
            std::fs::write(root.join(name), output.bytes()).unwrap();
        }
    }
}

#[test]
#[ignore = "record K3 resource observation separately"]
fn k3_resource_sample() {
    let encoded = png(&noise(2048, 1536));
    let start = std::time::Instant::now();
    let session = Session::open(&encoded).unwrap();
    let plan = SingleImagePlan {
        output_size: Some(Size {
            width: 1600,
            height: 1200,
        }),
        regions: vec![
            Region {
                rect: Rect {
                    left: 160,
                    top: 210,
                    right: 1400,
                    bottom: 1240,
                },
                effect: Effect::Blur { radius_px: 12 },
            },
            Region {
                rect: Rect {
                    left: 250,
                    top: 280,
                    right: 730,
                    bottom: 800,
                },
                effect: Effect::Solid {
                    color: [55, 76, 95],
                },
            },
            Region {
                rect: Rect {
                    left: 640,
                    top: 390,
                    right: 1700,
                    bottom: 1260,
                },
                effect: Effect::Mosaic { block_px: 12 },
            },
        ],
        encoding: jpeg(87),
        target: Some(SizeTarget {
            max_kb: 300,
            allow_resize: false,
        }),
        ..Default::default()
    };
    let result = execute(&session, plan).unwrap();
    assert_eq!(
        result.info().size,
        Size {
            width: 1600,
            height: 1200
        }
    );
    assert!(result.info().bytes <= 300_000);
    println!(
        "input=2048x1536 {} bytes; output 1600x1200 {} bytes; encoding={:?}; open_and_export_ms={}",
        encoded.len(),
        result.info().bytes,
        result.encoding(),
        start.elapsed().as_millis()
    );
}
