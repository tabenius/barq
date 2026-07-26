// SPDX-License-Identifier: GPL-2.0-or-later
//! Scanning: image or camera frame → decoded payloads.
//!
//! The decoder reads more symbologies than the encoder writes (MaxiCode, Micro
//! QR, GS1 DataBar and so on). Those have no [`Symbology`] to map onto, so they
//! are reported under their specification name in [`DecodeResult::format`] with
//! `symbology` left null rather than being dropped.

use crate::error::{BarqError, Result};
use crate::symbology::Symbology;
use base64::Engine;
use rxing::{BarcodeFormat, DecodeHints, RXingResult};
use serde::{Deserialize, Serialize};
use std::collections::HashSet;

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct DecodeOptions {
    /// Only look for these symbologies. Empty means "try everything", which is
    /// slower but needs no prior knowledge.
    pub formats: Vec<Symbology>,
    /// Spend more time on difficult images: rotated, skewed or low contrast.
    pub try_harder: bool,
    /// Find every symbol in the image rather than stopping at the first.
    pub multiple: bool,
    /// Also try the image with light and dark swapped.
    pub also_inverted: bool,
    /// Treat the image as a clean, cropped symbol with no surroundings.
    pub pure_barcode: bool,
    /// Character set to decode bytes with, when the symbol does not declare one.
    pub charset: Option<String>,
}

impl Default for DecodeOptions {
    fn default() -> Self {
        Self {
            formats: Vec::new(),
            try_harder: true,
            multiple: true,
            also_inverted: true,
            pure_barcode: false,
            charset: None,
        }
    }
}

/// One decoded symbol.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DecodeResult {
    /// The decoded payload as text.
    pub text: String,
    /// The raw codeword bytes, base64 encoded — present when the payload is
    /// binary rather than text.
    pub bytes_base64: Option<String>,
    /// The matching writable symbology, or null for read-only formats.
    pub symbology: Option<Symbology>,
    /// Specification name, always populated.
    pub format: String,
    /// Corner or alignment points found in the image, in pixels.
    pub points: Vec<[f32; 2]>,
    /// Decoder metadata: orientation, ECC level, symbol sequence and so on.
    pub metadata: Vec<(String, String)>,
}

/// Decode from encoded image bytes (PNG, JPEG, GIF, WebP, BMP, TIFF).
pub fn decode_image_bytes(bytes: &[u8], opts: &DecodeOptions) -> Result<Vec<DecodeResult>> {
    if bytes.is_empty() {
        return Err(BarqError::invalid("no image data"));
    }
    let img = image::load_from_memory(bytes)?;
    decode_dynamic_image(img, opts)
}

/// Decode from a decoded image.
pub fn decode_dynamic_image(
    img: image::DynamicImage,
    opts: &DecodeOptions,
) -> Result<Vec<DecodeResult>> {
    if img.width() == 0 || img.height() == 0 {
        return Err(BarqError::invalid("image has zero size"));
    }
    let mut hints = build_hints(opts);
    let results = if opts.multiple {
        rxing::helpers::detect_multiple_in_image_with_hints(img, &mut hints)
    } else {
        rxing::helpers::detect_in_image_with_hints(img, single_format(opts), &mut hints)
            .map(|r| vec![r])
    };
    finish(results)
}

/// Decode from a raw RGBA frame — the path a camera preview takes, since a
/// browser canvas hands over RGBA and re-encoding to PNG first would be pure
/// overhead on every frame.
pub fn decode_rgba(
    rgba: &[u8],
    width: u32,
    height: u32,
    opts: &DecodeOptions,
) -> Result<Vec<DecodeResult>> {
    let expected = (width as usize)
        .checked_mul(height as usize)
        .and_then(|n| n.checked_mul(4))
        .ok_or_else(|| BarqError::invalid("frame dimensions overflow"))?;
    if width == 0 || height == 0 {
        return Err(BarqError::invalid("frame has zero size"));
    }
    if rgba.len() < expected {
        return Err(BarqError::invalid(format!(
            "frame is {} bytes but {width}x{height} RGBA needs {expected}",
            rgba.len()
        )));
    }
    decode_luma(&rgba_to_luma(rgba, width, height), width, height, opts)
}

/// Decode from an 8-bit greyscale frame.
pub fn decode_luma(
    luma: &[u8],
    width: u32,
    height: u32,
    opts: &DecodeOptions,
) -> Result<Vec<DecodeResult>> {
    if width == 0 || height == 0 {
        return Err(BarqError::invalid("frame has zero size"));
    }
    let expected = (width as usize) * (height as usize);
    if luma.len() < expected {
        return Err(BarqError::invalid(format!(
            "frame is {} bytes but {width}x{height} greyscale needs {expected}",
            luma.len()
        )));
    }
    let buf = luma[..expected].to_vec();
    let mut hints = build_hints(opts);
    let results = if opts.multiple {
        rxing::helpers::detect_multiple_in_luma_with_hints(buf, width, height, &mut hints)
    } else {
        rxing::helpers::detect_in_luma_with_hints(
            buf,
            width,
            height,
            single_format(opts),
            &mut hints,
        )
        .map(|r| vec![r])
    };
    finish(results)
}

/// ITU-R BT.601 luma, which is what the binarisers expect.
fn rgba_to_luma(rgba: &[u8], width: u32, height: u32) -> Vec<u8> {
    let n = (width as usize) * (height as usize);
    let mut out = Vec::with_capacity(n);
    for px in rgba.chunks_exact(4).take(n) {
        let (r, g, b, a) = (px[0] as u32, px[1] as u32, px[2] as u32, px[3] as u32);
        let y = (r * 299 + g * 587 + b * 114) / 1000;
        // Composite onto white: a transparent PNG of a code would otherwise
        // binarise to solid black and decode nothing.
        let y = (y * a + 255 * (255 - a)) / 255;
        out.push(y as u8);
    }
    out
}

fn build_hints(opts: &DecodeOptions) -> DecodeHints {
    let mut h = DecodeHints {
        TryHarder: Some(opts.try_harder),
        AlsoInverted: Some(opts.also_inverted),
        ..Default::default()
    };
    if opts.pure_barcode {
        h.PureBarcode = Some(true);
    }
    if let Some(cs) = &opts.charset {
        h.CharacterSet = Some(cs.clone());
    }
    if !opts.formats.is_empty() {
        h.PossibleFormats = Some(
            opts.formats
                .iter()
                .map(|s| s.barcode_format())
                .collect::<HashSet<_>>(),
        );
    }
    h
}

/// The single-symbol readers take one format rather than a set, so a
/// one-element restriction is passed through and anything longer falls back to
/// the hint set built in [`build_hints`].
fn single_format(opts: &DecodeOptions) -> Option<BarcodeFormat> {
    match opts.formats.as_slice() {
        [one] => Some(one.barcode_format()),
        _ => None,
    }
}

fn finish(
    results: std::result::Result<Vec<RXingResult>, rxing::Exceptions>,
) -> Result<Vec<DecodeResult>> {
    match results {
        Ok(found) if found.is_empty() => Err(BarqError::NotFound),
        Ok(found) => Ok(found.iter().map(convert).collect()),
        // rxing reports "nothing here" as an error; that is a normal outcome.
        Err(rxing::Exceptions::NotFoundException(_)) => Err(BarqError::NotFound),
        Err(e) => Err(BarqError::invalid(format!("decode failed: {e}"))),
    }
}

fn convert(r: &RXingResult) -> DecodeResult {
    let format = r.getBarcodeFormat();
    let text = r.getText().to_string();
    let raw = r.getRawBytes();

    // Only surface raw bytes when they carry something the text form does not.
    let bytes_base64 = if !raw.is_empty() && raw != text.as_bytes() {
        Some(base64::engine::general_purpose::STANDARD.encode(raw))
    } else {
        None
    };

    DecodeResult {
        text,
        bytes_base64,
        symbology: Symbology::from_barcode_format(format),
        format: format_name(format).to_string(),
        points: r.getPoints().iter().map(|p| [p.x, p.y]).collect(),
        metadata: r
            .getRXingResultMetadata()
            .iter()
            .map(|(k, v)| (format!("{k:?}"), format!("{v:?}")))
            .collect(),
    }
}

/// Specification names for every format rxing can read, including the ones
/// `barq` cannot write.
fn format_name(f: &BarcodeFormat) -> &'static str {
    match f {
        BarcodeFormat::AZTEC => "Aztec",
        BarcodeFormat::CODABAR => "Codabar",
        BarcodeFormat::CODE_39 => "Code 39",
        BarcodeFormat::CODE_93 => "Code 93",
        BarcodeFormat::CODE_128 => "Code 128",
        BarcodeFormat::DATA_MATRIX => "Data Matrix",
        BarcodeFormat::EAN_8 => "EAN-8",
        BarcodeFormat::EAN_13 => "EAN-13",
        BarcodeFormat::ITF => "Interleaved 2 of 5",
        BarcodeFormat::MAXICODE => "MaxiCode",
        BarcodeFormat::PDF_417 => "PDF417",
        BarcodeFormat::QR_CODE => "QR Code",
        BarcodeFormat::MICRO_QR_CODE => "Micro QR Code",
        BarcodeFormat::RECTANGULAR_MICRO_QR_CODE => "Rectangular Micro QR Code",
        BarcodeFormat::RSS_14 => "GS1 DataBar",
        BarcodeFormat::RSS_EXPANDED => "GS1 DataBar Expanded",
        BarcodeFormat::TELEPEN => "Telepen",
        BarcodeFormat::UPC_A => "UPC-A",
        BarcodeFormat::UPC_E => "UPC-E",
        BarcodeFormat::UPC_EAN_EXTENSION => "UPC/EAN extension",
        BarcodeFormat::DXFilmEdge => "DX Film Edge",
        BarcodeFormat::UNSUPORTED_FORMAT => "unknown",
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::encode::{encode, EncodeOptions};
    use crate::layout::layout;
    use crate::render::{raster, OutputFormat, RasterOptions};
    use crate::style::Style;

    /// Encode, render to PNG, and hand the bytes back — the full round trip a
    /// user gets when they save a code and scan it again.
    fn png_of(data: &str, sym: Symbology) -> Vec<u8> {
        let symbol = encode(data, sym, &EncodeOptions::default()).unwrap();
        let style = Style {
            scale: 6.0,
            ..Default::default()
        };
        let l = layout(&symbol, &style).unwrap();
        raster::render(&l.scene, OutputFormat::Png, &RasterOptions::default())
            .unwrap()
            .bytes
    }

    #[test]
    fn every_encodable_symbology_survives_a_render_and_scan_round_trip() {
        for sym in Symbology::ALL {
            let payload = sym.info().example;
            let png = png_of(payload, *sym);
            let results = decode_image_bytes(&png, &DecodeOptions::default())
                .unwrap_or_else(|e| panic!("{sym} did not scan: {e}"));
            let hit = results
                .iter()
                .find(|r| r.symbology == Some(*sym))
                .unwrap_or_else(|| panic!("{sym} decoded as {:?}", results[0].format));
            // EAN/UPC payloads gain a check digit during encoding, and the
            // Codabar reader strips the start/stop letters, so compare on the
            // shared core rather than demanding an identical string.
            let expected = if *sym == Symbology::Codabar {
                payload[1..payload.len() - 1].to_string()
            } else {
                payload.to_string()
            };
            assert!(
                hit.text.starts_with(&expected) || expected.starts_with(&hit.text),
                "{sym}: encoded {payload:?} but read back {:?}",
                hit.text
            );
        }
    }

    #[test]
    fn restricting_formats_excludes_everything_else() {
        let png = png_of("https://example.com", Symbology::Qr);
        let opts = DecodeOptions {
            formats: vec![Symbology::Ean13],
            ..Default::default()
        };
        assert!(matches!(
            decode_image_bytes(&png, &opts),
            Err(BarqError::NotFound)
        ));

        let opts = DecodeOptions {
            formats: vec![Symbology::Qr],
            ..Default::default()
        };
        let hit = &decode_image_bytes(&png, &opts).unwrap()[0];
        assert_eq!(hit.text, "https://example.com");
    }

    #[test]
    fn results_carry_the_specification_name_and_locator_points() {
        let png = png_of("https://example.com", Symbology::Qr);
        let hit = &decode_image_bytes(&png, &DecodeOptions::default()).unwrap()[0];
        assert_eq!(hit.format, "QR Code");
        assert_eq!(hit.symbology, Some(Symbology::Qr));
        assert!(
            hit.points.len() >= 3,
            "expected finder points, got {:?}",
            hit.points
        );
        assert!(!hit.metadata.is_empty());
    }

    #[test]
    fn an_image_with_no_barcode_reports_not_found() {
        let blank = image::DynamicImage::ImageLuma8(image::GrayImage::from_pixel(
            80,
            80,
            image::Luma([255]),
        ));
        let mut buf = std::io::Cursor::new(Vec::new());
        blank.write_to(&mut buf, image::ImageFormat::Png).unwrap();
        assert!(matches!(
            decode_image_bytes(buf.get_ref(), &DecodeOptions::default()),
            Err(BarqError::NotFound)
        ));
    }

    #[test]
    fn non_image_bytes_are_rejected_as_a_bad_image_not_a_miss() {
        let err =
            decode_image_bytes(b"this is not an image", &DecodeOptions::default()).unwrap_err();
        assert_eq!(err.code(), "bad_image");
        assert!(decode_image_bytes(&[], &DecodeOptions::default()).is_err());
    }

    #[test]
    fn rgba_frames_decode_without_a_round_trip_through_png() {
        let png = png_of("FRAME-TEST", Symbology::Qr);
        let img = image::load_from_memory(&png).unwrap().to_rgba8();
        let (w, h) = img.dimensions();
        let results = decode_rgba(img.as_raw(), w, h, &DecodeOptions::default()).unwrap();
        assert_eq!(results[0].text, "FRAME-TEST");
    }

    #[test]
    fn rgba_decoding_composites_transparency_onto_white() {
        // A code drawn on a transparent background must still scan, which only
        // works if the alpha channel is flattened before binarising.
        let symbol = encode("ALPHA-TEST", Symbology::Qr, &EncodeOptions::default()).unwrap();
        let style = Style {
            scale: 6.0,
            background: crate::color::Paint::solid(crate::color::TRANSPARENT),
            ..Default::default()
        };
        let l = layout(&symbol, &style).unwrap();
        let png = raster::render(&l.scene, OutputFormat::Png, &RasterOptions::default())
            .unwrap()
            .bytes;
        let img = image::load_from_memory(&png).unwrap().to_rgba8();
        let (w, h) = img.dimensions();
        let results = decode_rgba(img.as_raw(), w, h, &DecodeOptions::default()).unwrap();
        assert_eq!(results[0].text, "ALPHA-TEST");
    }

    #[test]
    fn undersized_frame_buffers_are_rejected_with_the_expected_size() {
        let err = decode_rgba(&[0; 16], 100, 100, &DecodeOptions::default())
            .unwrap_err()
            .to_string();
        assert!(err.contains("40000"), "{err}");
        assert!(decode_luma(&[0; 4], 100, 100, &DecodeOptions::default()).is_err());
        assert!(decode_rgba(&[], 0, 10, &DecodeOptions::default()).is_err());
    }

    #[test]
    fn multiple_symbols_in_one_image_are_all_found() {
        let a = encode("LEFT", Symbology::Qr, &EncodeOptions::default()).unwrap();
        let b = encode("RIGHT", Symbology::Qr, &EncodeOptions::default()).unwrap();
        let style = Style {
            scale: 6.0,
            ..Default::default()
        };
        let (la, lb) = (layout(&a, &style).unwrap(), layout(&b, &style).unwrap());
        let (pa, _, _) = raster::rasterise(&la.scene, &RasterOptions::default()).unwrap();
        let (pb, _, _) = raster::rasterise(&lb.scene, &RasterOptions::default()).unwrap();

        let (w, h) = (la.metrics.width as u32, la.metrics.height as u32);
        let mut canvas = image::RgbaImage::from_pixel(w * 2 + 40, h + 20, image::Rgba([255; 4]));
        let ia = image::RgbaImage::from_raw(w, h, pa.data().to_vec()).unwrap();
        let ib = image::RgbaImage::from_raw(w, h, pb.data().to_vec()).unwrap();
        image::imageops::overlay(&mut canvas, &ia, 10, 10);
        image::imageops::overlay(&mut canvas, &ib, (w + 30) as i64, 10);

        let found = decode_rgba(
            canvas.as_raw(),
            canvas.width(),
            canvas.height(),
            &DecodeOptions::default(),
        )
        .unwrap();
        let texts: HashSet<&str> = found.iter().map(|r| r.text.as_str()).collect();
        assert!(
            texts.contains("LEFT") && texts.contains("RIGHT"),
            "{texts:?}"
        );
    }

    #[test]
    fn single_mode_stops_at_the_first_symbol() {
        let png = png_of("ONLY-ONE", Symbology::Qr);
        let found = decode_image_bytes(
            &png,
            &DecodeOptions {
                multiple: false,
                ..Default::default()
            },
        )
        .unwrap();
        assert_eq!(found.len(), 1);
    }

    #[test]
    fn options_round_trip_through_json_and_reject_typos() {
        let json = r#"{"formats":["qr","ean13"],"try_harder":false,"multiple":false}"#;
        let opts: DecodeOptions = serde_json::from_str(json).unwrap();
        assert_eq!(opts.formats, vec![Symbology::Qr, Symbology::Ean13]);
        assert!(!opts.try_harder);
        // Defaults fill in the rest.
        assert!(opts.also_inverted);

        assert!(serde_json::from_str::<DecodeOptions>(r#"{"tryharder":true}"#).is_err());
    }
}
