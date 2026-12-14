//! Strict read-back for the generated PDF profile. This is a bounded reader
//! for our own output, independent of the writer's object model.
use crate::output::SRGB;
use crate::pdf::{PageProof, PdfLayout};
use crate::{Error, JobControl, JobPhase, Result};
use flate2::{Decompress, FlushDecompress, Status};

const HEADER: &[u8] = b"%PDF-1.7\n%\x80\x80\x80\x80\n\n";
const OBJECT_END: &[u8] = b"\nendobj\n\n";
const STREAM_START: &[u8] = b"\nstream\n";
const INVALID: Error = Error::OutputValidation;

pub(crate) fn verify(
    bytes: &[u8],
    layout: PdfLayout,
    pages: &[PageProof],
    control: &mut JobControl<'_>,
) -> Result<()> {
    control.checkpoint(JobPhase::Verifying, 0, pages.len())?;
    let objects = cross_references(bytes, 3 + pages.len() * 3)?;
    exact(objects[1], "<< /Type /Catalog /Pages 2 0 R >>")?;
    let mut kids = String::from("<< /Type /Pages /Kids [");
    for index in 0..pages.len() {
        kids.push_str(&format!("{} 0 R ", 4 + 3 * index));
    }
    kids.push_str(&format!("] /Count {} >>", pages.len()));
    exact(objects[2], &kids)?;
    let (dict, icc) = stream(objects[3])?;
    exact(
        dict,
        &format!("<< /Length {} /N 3 /Alternate /DeviceRGB >>", SRGB.len()),
    )?;
    if icc != SRGB {
        return Err(INVALID);
    }

    for (index, proof) in pages.iter().enumerate() {
        control.cancel.check()?;
        verify_page(&objects, index, layout, proof, control.cancel)?;
        control.checkpoint(JobPhase::Verifying, index + 1, pages.len())?;
    }
    Ok(())
}

fn cross_references(bytes: &[u8], count: usize) -> Result<Vec<&[u8]>> {
    if !bytes.starts_with(HEADER) {
        return Err(INVALID);
    }
    // The generated trailer is short and the last marker cannot come from a stream.
    let tail = &bytes[bytes.len().saturating_sub(64)..];
    let marker = b"\nstartxref\n";
    let marker_pos = tail
        .windows(marker.len())
        .rposition(|window| window == marker)
        .ok_or(INVALID)?;
    let location = tail[marker_pos + marker.len()..]
        .strip_suffix(b"\n%%EOF")
        .ok_or(INVALID)?;
    let start = integer(location)?;
    let xref = bytes.get(start..).ok_or(INVALID)?;
    let xref = xref
        .strip_prefix(format!("xref\n0 {}\n0000000000 65535 f\r\n", count + 1).as_bytes())
        .ok_or(INVALID)?;
    let (entries, trailer) = xref.split_at_checked(count * 20).ok_or(INVALID)?;
    let trailer = trailer.strip_prefix(b"trailer\n").ok_or(INVALID)?;
    let (dict, end) = trailer
        .split_at_checked(
            trailer
                .windows(marker.len())
                .position(|window| window == marker)
                .ok_or(INVALID)?,
        )
        .ok_or(INVALID)?;
    if end != &tail[marker_pos..] {
        return Err(INVALID);
    }
    exact(dict, &format!("<< /Size {} /Root 1 0 R >>", count + 1))?;

    let mut physical = Vec::with_capacity(count + 1);
    for (index, entry) in entries.chunks_exact(20).enumerate() {
        if &entry[10..] != b" 00000 n\r\n" {
            return Err(INVALID);
        }
        physical.push((integer(&entry[..10])?, index + 1));
    }
    physical.sort_unstable();
    if physical.first().map(|entry| entry.0) != Some(HEADER.len()) {
        return Err(INVALID);
    }
    physical.push((start, 0));
    let mut objects = vec![&[][..]; count + 1];
    for pair in physical.windows(2) {
        let [(offset, id), (end, _)] = [pair[0], pair[1]];
        let object = bytes.get(offset..end).ok_or(INVALID)?;
        objects[id] = object
            .strip_prefix(format!("{id} 0 obj\n").as_bytes())
            .and_then(|body| body.strip_suffix(OBJECT_END))
            .ok_or(INVALID)?;
    }
    Ok(objects)
}

fn verify_page(
    objects: &[&[u8]],
    index: usize,
    layout: PdfLayout,
    proof: &PageProof,
    cancel: &crate::CancelToken,
) -> Result<()> {
    let id = 4 + index * 3;
    let image = id + 1;
    let contents = id + 2;
    let width = proof.size.width;
    let height = proof.size.height;
    let [w, h] = layout.dimensions();
    exact(
        objects[id],
        &format!(
            "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 {w} {h}] /Contents {contents} 0 R /Resources << /XObject << /Im0 {image} 0 R >> >> >>"
        ),
    )?;
    let (dict, data) = stream(objects[contents])?;
    exact(dict, &format!("<< /Length {} >>", data.len()))?;
    verify_placement(data, [w, h], f64::from(layout.margin_points), width, height)?;

    let (dict, data) = stream(objects[image])?;
    exact(
        dict,
        &format!(
            "<< /Length {} /Type /XObject /Subtype /Image /Filter /FlateDecode /Width {width} /Height {height} /ColorSpace [/ICCBased 3 0 R] /BitsPerComponent 8 >>",
            data.len()
        ),
    )?;
    verify_pixels(
        data,
        width as usize * height as usize * 3,
        proof.rgb_crc,
        cancel,
    )?;
    Ok(())
}

fn verify_placement(
    data: &[u8],
    [w, h]: [f32; 2],
    margin: f64,
    width: u32,
    height: u32,
) -> Result<()> {
    if data.len() > 256 {
        return Err(INVALID);
    }
    let data = std::str::from_utf8(data).map_err(|_| INVALID)?;
    let terms: Vec<_> = data.split_ascii_whitespace().collect();
    let ["q", dw, "0", "0", dh, x, y, "cm", "/Im0", "Do", "Q"] = terms.as_slice() else {
        return Err(INVALID);
    };
    let number = |text: &str| {
        if !text
            .bytes()
            .all(|byte| byte.is_ascii_digit() || byte == b'.')
        {
            return Err(INVALID);
        }
        text.parse::<f64>()
            .ok()
            .filter(|value| value.is_finite())
            .ok_or(INVALID)
    };
    let (dw, dh, x, y) = (number(dw)?, number(dh)?, number(x)?, number(y)?);
    let (w, h) = (f64::from(w), f64::from(h));
    let close = |a: f64, b: f64| (a - b).abs() < 0.002;
    let aspect_error = if width >= height {
        (dw * f64::from(height) / f64::from(width) - dh).abs()
    } else {
        (dh * f64::from(width) / f64::from(height) - dw).abs()
    };
    if dw <= 0.0
        || dh <= 0.0
        || x < margin - 0.002
        || y < margin - 0.002
        || !close(2.0 * x + dw, w)
        || !close(2.0 * y + dh, h)
        || (!close(x, margin) && !close(y, margin))
        || aspect_error > 0.000_01
    {
        return Err(INVALID);
    }
    Ok(())
}

fn verify_pixels(
    data: &[u8],
    expected: usize,
    checksum: u32,
    cancel: &crate::CancelToken,
) -> Result<()> {
    let mut decoder = Decompress::new(true);
    let mut buffer = [0; 16 * 1024];
    let mut crc = crc32fast::Hasher::new();
    loop {
        cancel.check()?;
        let old_in = decoder.total_in() as usize;
        let old_out = decoder.total_out() as usize;
        let status = decoder
            .decompress(&data[old_in..], &mut buffer, FlushDecompress::None)
            .map_err(|_| INVALID)?;
        let produced = decoder.total_out() as usize - old_out;
        if decoder.total_out() as usize > expected {
            return Err(INVALID);
        }
        crc.update(&buffer[..produced]);
        if status == Status::StreamEnd {
            if decoder.total_in() as usize == data.len()
                && decoder.total_out() as usize == expected
                && crc.finalize() == checksum
            {
                return Ok(());
            }
            return Err(INVALID);
        }
        if produced == 0 && decoder.total_in() as usize == old_in {
            return Err(INVALID);
        }
    }
}

fn stream(object: &[u8]) -> Result<(&[u8], &[u8])> {
    // A valid stream dictionary is small and always begins with /Length.
    let prefix = &object[..object.len().min(512)];
    let end = prefix
        .windows(STREAM_START.len())
        .position(|value| value == STREAM_START)
        .ok_or(INVALID)?;
    let dict = &object[..end];
    let value = dict.strip_prefix(b"<<\n  /Length ").ok_or(INVALID)?;
    let length = integer(value.split(|byte| *byte == b'\n').next().ok_or(INVALID)?)?;
    let stream = object[end + STREAM_START.len()..]
        .strip_suffix(b"\nendstream")
        .ok_or(INVALID)?;
    if stream.len() != length {
        return Err(INVALID);
    }
    Ok((dict, stream))
}

fn integer(text: &[u8]) -> Result<usize> {
    if text.is_empty() || !text.iter().all(u8::is_ascii_digit) {
        return Err(INVALID);
    }
    std::str::from_utf8(text)
        .ok()
        .and_then(|value| value.parse::<usize>().ok())
        .ok_or(INVALID)
}

fn exact(data: &[u8], expected: &str) -> Result<()> {
    if data.len() > 4096 || !tokens(data).eq(tokens(expected.as_bytes())) {
        return Err(INVALID);
    }
    Ok(())
}

fn tokens(mut bytes: &[u8]) -> impl Iterator<Item = &[u8]> {
    let delimiter = |byte: u8| b"<>[]/".contains(&byte);
    std::iter::from_fn(move || {
        bytes = bytes.trim_ascii_start();
        let length = match *bytes.first()? {
            b'<' if bytes.starts_with(b"<<") => 2,
            b'>' if bytes.starts_with(b">>") => 2,
            b'/' => {
                1 + bytes[1..]
                    .iter()
                    .position(|byte| byte.is_ascii_whitespace() || delimiter(*byte))
                    .unwrap_or(bytes.len() - 1)
            }
            byte if delimiter(byte) => 1,
            _ => bytes
                .iter()
                .position(|byte| byte.is_ascii_whitespace() || delimiter(*byte))
                .unwrap_or(bytes.len()),
        };
        let (token, rest) = bytes.split_at(length);
        bytes = rest;
        Some(token)
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{CancelToken, JobLimits, PDF_PLAN_VERSION, PdfPage, PdfPlan, Size, render_pdf};
    use image::{ExtendedColorType, ImageEncoder, codecs::png::PngEncoder};

    #[test]
    fn readback_rejects_xref_altered_pixels_and_unapproved_structure() {
        let pixel = [28, 40, 65];
        let mut source = Vec::new();
        PngEncoder::new(&mut source)
            .write_image(&pixel, 1, 1, ExtendedColorType::Rgb8)
            .unwrap();
        let plan = PdfPlan {
            version: PDF_PLAN_VERSION,
            layout: PdfLayout::default(),
            pages: vec![PdfPage {
                input_index: 0,
                edit: Default::default(),
            }],
        };
        let cancel = CancelToken::default();
        let mut control = JobControl {
            cancel: &cancel,
            progress: &mut |_| {},
        };
        let pdf = render_pdf(
            &plan,
            JobLimits::default(),
            |_| Ok(source.as_slice()),
            &mut control,
        )
        .unwrap();
        let proof = [PageProof {
            size: Size {
                width: 1,
                height: 1,
            },
            rgb_crc: crc32fast::hash(&pixel),
        }];
        let bytes = pdf.bytes();
        let check = |bytes: &[u8], control: &mut JobControl<'_>| {
            verify(bytes, plan.layout, &proof, control)
        };
        assert_eq!(check(bytes, &mut control), Ok(()));
        for (before, after) in [
            (&b"/Root 1 0 R"[..], &b"/Info 1 0 R"[..]),
            (
                b"/Type /Page
",
                b"/TypE /Page
",
            ),
            (b"0000000016 00000 n", b"0000000017 00000 n"),
        ] {
            let start = bytes
                .windows(before.len())
                .position(|token| token == before)
                .unwrap();
            let mut changed = bytes.to_vec();
            changed[start..start + before.len()].copy_from_slice(after);
            assert_eq!(check(&changed, &mut control), Err(INVALID));
        }

        let objects = cross_references(bytes, 6).unwrap();
        let (_, data) = stream(objects[5]).unwrap();
        let image_offset = data.as_ptr() as usize - bytes.as_ptr() as usize;
        let mut bad_zlib = bytes.to_vec();
        bad_zlib[image_offset + data.len() - 1] ^= 1;
        assert_eq!(check(&bad_zlib, &mut control), Err(INVALID));
        assert_eq!(check(&bytes[..bytes.len() - 1], &mut control), Err(INVALID));
        assert_eq!(verify_pixels(data, 3, 0, &cancel), Err(INVALID));
        assert_eq!(
            verify_pixels(data, 2, proof[0].rgb_crc, &cancel),
            Err(INVALID)
        );
        assert_eq!(
            verify_pixels(&data[..data.len() - 1], 3, proof[0].rgb_crc, &cancel),
            Err(INVALID)
        );
    }
}
