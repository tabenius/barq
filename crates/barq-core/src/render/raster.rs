// SPDX-License-Identifier: GPL-2.0-or-later
//! Raster output: PNG, WebP, GIF, JPEG, BMP and TIFF.
//!
//! Rasterising goes through the SVG writer and `resvg` rather than a second
//! drawing implementation, so a PNG is guaranteed to be exactly what the SVG
//! describes — including gradients, clipped logos and HRI text.

use super::{svg, OutputFormat, RasterOptions, Rendered};
use crate::error::{BarqError, Result};
use crate::scene::Scene;
use image::{DynamicImage, ImageFormat, RgbaImage};
use resvg::tiny_skia;
use resvg::usvg;
use std::io::Cursor;
use std::sync::{Arc, OnceLock};

/// Guard against a caller asking for a gigapixel image and exhausting memory.
const MAX_PIXELS: u64 = 64_000_000;
const MAX_DIMENSION: u32 = 20_000;

/// System fonts are loaded once — the scan costs ~100 ms and the result is
/// immutable, so every later render reuses it.
fn font_database() -> Arc<usvg::fontdb::Database> {
    static DB: OnceLock<Arc<usvg::fontdb::Database>> = OnceLock::new();
    DB.get_or_init(|| {
        let mut db = usvg::fontdb::Database::new();
        db.load_system_fonts();
        // Generic families let HRI text fall back sensibly on minimal systems
        // (containers, CI) where the named font is missing.
        db.set_sans_serif_family("DejaVu Sans");
        db.set_monospace_family("DejaVu Sans Mono");
        db.set_serif_family("DejaVu Serif");
        Arc::new(db)
    })
    .clone()
}

pub fn render(scene: &Scene, format: OutputFormat, opts: &RasterOptions) -> Result<Rendered> {
    let (pixmap, w, h) = rasterise(scene, opts)?;
    let rgba = RgbaImage::from_raw(w, h, pixmap.data().to_vec())
        .ok_or_else(|| BarqError::render("rasteriser produced a malformed buffer"))?;

    let image_format = match format {
        OutputFormat::Png => ImageFormat::Png,
        OutputFormat::Webp => ImageFormat::WebP,
        OutputFormat::Gif => ImageFormat::Gif,
        OutputFormat::Jpeg => ImageFormat::Jpeg,
        OutputFormat::Bmp => ImageFormat::Bmp,
        OutputFormat::Tiff => ImageFormat::Tiff,
        other => {
            return Err(BarqError::unsupported(format!(
                "`{other}` is not a raster format"
            )))
        }
    };

    // JPEG and BMP have no alpha channel; flatten onto white rather than
    // letting the encoder drop the channel and reveal black.
    let dynamic = if format.supports_alpha() {
        DynamicImage::ImageRgba8(rgba)
    } else {
        DynamicImage::ImageRgb8(flatten_onto_white(&rgba))
    };

    let mut buf = Cursor::new(Vec::new());
    match (format, opts.quality) {
        (OutputFormat::Jpeg, quality) => {
            let q = quality.unwrap_or(92).clamp(1, 100);
            let mut enc = image::codecs::jpeg::JpegEncoder::new_with_quality(&mut buf, q);
            enc.encode_image(&dynamic)
                .map_err(|e| BarqError::render(format!("JPEG encoding failed: {e}")))?;
        }
        _ => {
            dynamic
                .write_to(&mut buf, image_format)
                .map_err(|e| BarqError::render(format!("{format} encoding failed: {e}")))?;
        }
    }

    Ok(Rendered {
        format,
        bytes: buf.into_inner(),
        pixel_size: Some((w, h)),
    })
}

/// Rasterise a scene to an RGBA pixmap at the requested size.
pub fn rasterise(scene: &Scene, opts: &RasterOptions) -> Result<(tiny_skia::Pixmap, u32, u32)> {
    if scene.width <= 0.0 || scene.height <= 0.0 {
        return Err(BarqError::render("scene has zero size"));
    }

    let (w, h, scale_x, scale_y) = target_size(scene.width, scene.height, opts)?;

    let markup = svg::render(scene);
    let mut options = usvg::Options {
        fontdb: font_database(),
        ..Default::default()
    };
    // Lengths in the document are already absolute, but usvg needs a viewport
    // for any percentage values a future scene might introduce.
    options.default_size = usvg::Size::from_wh(scene.width as f32, scene.height as f32)
        .unwrap_or(options.default_size);

    let tree = usvg::Tree::from_str(&markup, &options)
        .map_err(|e| BarqError::render(format!("generated SVG did not parse: {e}")))?;

    let mut pixmap = tiny_skia::Pixmap::new(w, h)
        .ok_or_else(|| BarqError::render(format!("could not allocate a {w}x{h} pixmap")))?;
    resvg::render(
        &tree,
        tiny_skia::Transform::from_scale(scale_x as f32, scale_y as f32),
        &mut pixmap.as_mut(),
    );

    Ok((pixmap, w, h))
}

/// Resolve `width`/`height`/`scale` into concrete pixels plus the scale factors
/// that get us there.
///
/// Setting only one of width/height preserves the aspect ratio; setting both
/// stretches, which is occasionally what a label template needs.
fn target_size(
    natural_w: f64,
    natural_h: f64,
    opts: &RasterOptions,
) -> Result<(u32, u32, f64, f64)> {
    let (mut w, mut h) = match (opts.width, opts.height) {
        (Some(w), Some(h)) => (w as f64, h as f64),
        (Some(w), None) => (w as f64, w as f64 * natural_h / natural_w),
        (None, Some(h)) => (h as f64 * natural_w / natural_h, h as f64),
        (None, None) => {
            let s = opts.scale.unwrap_or(1.0);
            if s <= 0.0 {
                return Err(BarqError::invalid("scale must be greater than zero"));
            }
            (natural_w * s, natural_h * s)
        }
    };
    // An explicit scale on top of an explicit size multiplies both.
    if opts.width.is_some() || opts.height.is_some() {
        if let Some(s) = opts.scale {
            if s <= 0.0 {
                return Err(BarqError::invalid("scale must be greater than zero"));
            }
            w *= s;
            h *= s;
        }
    }

    let pw = w.round().max(1.0);
    let ph = h.round().max(1.0);
    if pw > MAX_DIMENSION as f64 || ph > MAX_DIMENSION as f64 {
        return Err(BarqError::invalid(format!(
            "output would be {pw:.0}x{ph:.0}px; the limit is {MAX_DIMENSION}px per side"
        )));
    }
    if (pw as u64) * (ph as u64) > MAX_PIXELS {
        return Err(BarqError::invalid(format!(
            "output would be {pw:.0}x{ph:.0}px, over the {}Mpx limit",
            MAX_PIXELS / 1_000_000
        )));
    }

    Ok((pw as u32, ph as u32, pw / natural_w, ph / natural_h))
}

fn flatten_onto_white(src: &RgbaImage) -> image::RgbImage {
    let mut out = image::RgbImage::new(src.width(), src.height());
    for (x, y, p) in src.enumerate_pixels() {
        let a = p.0[3] as f32 / 255.0;
        let mix = |c: u8| (c as f32 * a + 255.0 * (1.0 - a)).round().clamp(0.0, 255.0) as u8;
        out.put_pixel(x, y, image::Rgb([mix(p.0[0]), mix(p.0[1]), mix(p.0[2])]));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::color::{Paint, BLACK, WHITE};
    use crate::scene::{Item, Path};

    fn checkerboard() -> Scene {
        let mut s = Scene::new(40.0, 40.0);
        s.background = Some(Paint::solid(WHITE));
        for i in 0..4 {
            s.fill(
                Path::rect(i as f64 * 10.0, i as f64 * 10.0, 10.0, 10.0),
                BLACK,
            );
        }
        s
    }

    fn decode(bytes: &[u8]) -> DynamicImage {
        image::load_from_memory(bytes).expect("output was not a readable image")
    }

    #[test]
    fn every_raster_format_encodes_and_decodes() {
        for f in [
            OutputFormat::Png,
            OutputFormat::Webp,
            OutputFormat::Gif,
            OutputFormat::Jpeg,
            OutputFormat::Bmp,
            OutputFormat::Tiff,
        ] {
            let out = render(&checkerboard(), f, &RasterOptions::default())
                .unwrap_or_else(|e| panic!("{f} failed: {e}"));
            assert_eq!(out.format, f);
            assert!(!out.bytes.is_empty(), "{f} produced no bytes");
            let img = decode(&out.bytes);
            assert_eq!((img.width(), img.height()), (40, 40), "{f} wrong size");
            assert_eq!(out.pixel_size, Some((40, 40)));
        }
    }

    #[test]
    fn the_scene_actually_reaches_the_pixels() {
        let out = render(
            &checkerboard(),
            OutputFormat::Png,
            &RasterOptions::default(),
        )
        .unwrap();
        let img = decode(&out.bytes).to_rgba8();
        // Top-left square is black, the cell to its right is white.
        assert_eq!(img.get_pixel(5, 5).0[..3], [0, 0, 0]);
        assert_eq!(img.get_pixel(15, 5).0[..3], [255, 255, 255]);
    }

    #[test]
    fn width_alone_preserves_the_aspect_ratio() {
        let mut s = Scene::new(100.0, 50.0);
        s.background = Some(Paint::solid(WHITE));
        let out = render(
            &s,
            OutputFormat::Png,
            &RasterOptions {
                width: Some(300),
                ..Default::default()
            },
        )
        .unwrap();
        assert_eq!(out.pixel_size, Some((300, 150)));
    }

    #[test]
    fn height_alone_preserves_the_aspect_ratio() {
        let (_, w, h) = rasterise(
            &Scene::new(100.0, 50.0),
            &RasterOptions {
                height: Some(200),
                ..Default::default()
            },
        )
        .unwrap();
        assert_eq!((w, h), (400, 200));
    }

    #[test]
    fn both_dimensions_stretch_without_preserving_ratio() {
        let (_, w, h) = rasterise(
            &Scene::new(100.0, 50.0),
            &RasterOptions {
                width: Some(120),
                height: Some(400),
                ..Default::default()
            },
        )
        .unwrap();
        assert_eq!((w, h), (120, 400));
    }

    #[test]
    fn scale_multiplies_the_natural_size() {
        let (_, w, h) = rasterise(
            &Scene::new(40.0, 20.0),
            &RasterOptions {
                scale: Some(2.5),
                ..Default::default()
            },
        )
        .unwrap();
        assert_eq!((w, h), (100, 50));
    }

    #[test]
    fn oversized_requests_are_refused_rather_than_allocated() {
        let err = rasterise(
            &Scene::new(100.0, 100.0),
            &RasterOptions {
                width: Some(50_000),
                ..Default::default()
            },
        )
        .unwrap_err()
        .to_string();
        assert!(err.contains("limit"), "{err}");

        let err = rasterise(
            &Scene::new(100.0, 100.0),
            &RasterOptions {
                width: Some(19_000),
                height: Some(19_000),
                ..Default::default()
            },
        )
        .unwrap_err()
        .to_string();
        assert!(err.contains("Mpx"), "{err}");
    }

    #[test]
    fn a_zero_or_negative_scale_is_rejected() {
        assert!(rasterise(
            &Scene::new(10.0, 10.0),
            &RasterOptions {
                scale: Some(0.0),
                ..Default::default()
            }
        )
        .is_err());
    }

    #[test]
    fn transparency_survives_png_but_is_flattened_for_jpeg() {
        let mut s = Scene::new(10.0, 10.0);
        s.background = None;
        s.fill(Path::rect(0.0, 0.0, 4.0, 4.0), BLACK);

        let png = decode(
            &render(&s, OutputFormat::Png, &RasterOptions::default())
                .unwrap()
                .bytes,
        )
        .to_rgba8();
        assert_eq!(png.get_pixel(8, 8).0[3], 0, "PNG lost its transparency");

        let jpeg = decode(
            &render(&s, OutputFormat::Jpeg, &RasterOptions::default())
                .unwrap()
                .bytes,
        )
        .to_rgba8();
        let px = jpeg.get_pixel(8, 8).0;
        assert_eq!(px[3], 255);
        assert!(px[0] > 240 && px[1] > 240, "JPEG background was {px:?}");
    }

    #[test]
    fn jpeg_quality_changes_the_output_size() {
        let low = render(
            &checkerboard(),
            OutputFormat::Jpeg,
            &RasterOptions {
                width: Some(600),
                quality: Some(20),
                ..Default::default()
            },
        )
        .unwrap();
        let high = render(
            &checkerboard(),
            OutputFormat::Jpeg,
            &RasterOptions {
                width: Some(600),
                quality: Some(98),
                ..Default::default()
            },
        )
        .unwrap();
        assert!(
            high.bytes.len() > low.bytes.len(),
            "quality 98 ({}) was not larger than quality 20 ({})",
            high.bytes.len(),
            low.bytes.len()
        );
    }

    #[test]
    fn a_zero_sized_scene_is_an_error() {
        assert!(rasterise(&Scene::new(0.0, 10.0), &RasterOptions::default()).is_err());
    }

    #[test]
    fn text_items_render_with_real_glyphs() {
        let mut s = Scene::new(120.0, 40.0);
        s.background = Some(Paint::solid(WHITE));
        s.push(Item::Text {
            x: 60.0,
            y: 30.0,
            text: "0123456789".into(),
            family: crate::text::BaseFont::Helvetica.css_stack().into(),
            size: 24.0,
            bold: false,
            anchor: crate::scene::TextAnchor::Middle,
            color: BLACK,
            letter_spacing: 0.0,
        });
        let out = render(&s, OutputFormat::Png, &RasterOptions::default()).unwrap();
        let img = decode(&out.bytes).to_luma8();
        let dark = img.pixels().filter(|p| p.0[0] < 128).count();
        // If no font resolved we would get a blank canvas.
        assert!(
            dark > 50,
            "text rendered {dark} dark pixels; fonts missing?"
        );
    }
}
