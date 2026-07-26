// SPDX-License-Identifier: GPL-2.0-or-later
//! # barq-core
//!
//! Barcode and 2D symbol generation, styling, rendering and scanning.
//!
//! The pipeline is four stages, each independently usable:
//!
//! ```text
//!   payload ──encode──▶ Symbol ──layout──▶ Scene ──render──▶ bytes
//!                    (modules)         (geometry)      (svg/pdf/eps/png/…)
//! ```
//!
//! [`Symbol`] is resolution-free — one bit per module, no quiet zone — so
//! styling and output size are decided later and independently. [`Scene`] is a
//! backend-neutral vector drawing; every renderer consumes it, and the
//! rasterisers go through the SVG writer, which is what makes a PNG match its
//! SVG exactly.
//!
//! ## Quick start
//!
//! ```
//! use barq_core::{api::{EncodeRequest, run_encode}, Symbology, OutputFormat};
//!
//! let mut req = EncodeRequest::new("https://example.com", Symbology::Qr);
//! req.output.format = OutputFormat::Svg;
//! let svg = run_encode(&req)?.rendered;
//! assert!(svg.as_text().unwrap().starts_with("<svg"));
//! # Ok::<(), barq_core::BarqError>(())
//! ```
//!
//! Reading one back:
//!
//! ```
//! use barq_core::{api::{EncodeRequest, run_encode}, decode, OutputFormat, Symbology};
//!
//! let mut req = EncodeRequest::new("5901234123457", Symbology::Ean13);
//! req.output.format = OutputFormat::Png;
//! let png = run_encode(&req)?.rendered.bytes;
//!
//! let found = decode::decode_image_bytes(&png, &decode::DecodeOptions::default())?;
//! assert_eq!(found[0].text, "5901234123457");
//! # Ok::<(), barq_core::BarqError>(())
//! ```

pub mod api;
pub mod color;
pub mod decode;
pub mod encode;
pub mod error;
pub mod layout;
pub mod render;
pub mod scene;
pub mod shapes;
pub mod style;
pub mod symbology;
pub mod text;

pub use color::{parse_color, Paint, Rgba, Stop};
pub use decode::{DecodeOptions, DecodeResult};
pub use encode::{encode, EncodeOptions, Symbol};
pub use error::{BarqError, Result};
pub use layout::{layout, Layout, Metrics, Severity, Warning};
pub use render::{OutputFormat, RasterOptions, Rendered};
pub use scene::Scene;
pub use style::{FinderShape, ModuleShape, Preset, Rotation, Style};
pub use symbology::{SymbolKind, Symbology, SymbologyInfo};

/// The crate version, surfaced by the API and the CLI's `--version`.
pub const VERSION: &str = env!("CARGO_PKG_VERSION");

#[cfg(test)]
mod integration_tests {
    use super::*;
    use crate::api::{run_encode, EncodeRequest};

    /// Render a request and read it back, returning the decoded text.
    fn round_trip(req: &EncodeRequest) -> String {
        let png = run_encode(req).expect("encode failed").rendered.bytes;
        let found =
            decode::decode_image_bytes(&png, &DecodeOptions::default()).expect("decode failed");
        found[0].text.clone()
    }

    #[test]
    fn styled_symbols_still_scan() {
        // The whole point of the styling options is that they stay readable.
        for preset in Preset::ALL {
            let mut req = EncodeRequest::new("https://example.com/styled", Symbology::Qr);
            req.preset = Some(*preset);
            req.output.format = OutputFormat::Png;
            req.style = Some(serde_json::json!({ "scale": 8.0 }));
            assert_eq!(
                round_trip(&req),
                "https://example.com/styled",
                "preset {} broke scanning",
                preset.slug()
            );
        }
    }

    #[test]
    fn every_module_shape_still_scans() {
        for shape in api::capabilities().module_shapes {
            let mut req = EncodeRequest::new("SHAPE-TEST", Symbology::Qr);
            req.output.format = OutputFormat::Png;
            req.style = Some(serde_json::json!({
                "scale": 10.0,
                "module_shape": shape,
                "corner_radius": 0.4,
            }));
            assert_eq!(
                round_trip(&req),
                "SHAPE-TEST",
                "module shape `{shape}` broke scanning"
            );
        }
    }

    #[test]
    fn a_gradient_and_a_logo_still_scan() {
        let logo = {
            let img = image::RgbaImage::from_pixel(32, 32, image::Rgba([20, 20, 200, 255]));
            let mut buf = std::io::Cursor::new(Vec::new());
            image::DynamicImage::ImageRgba8(img)
                .write_to(&mut buf, image::ImageFormat::Png)
                .unwrap();
            use base64::Engine;
            base64::engine::general_purpose::STANDARD.encode(buf.into_inner())
        };
        let mut req = EncodeRequest::new("https://example.com/logo-test", Symbology::Qr);
        req.options.ecc = Some("H".into());
        req.output.format = OutputFormat::Png;
        req.style = Some(serde_json::json!({
            "scale": 10.0,
            "module_shape": "rounded",
            "foreground": {
                "type": "linear",
                "angle": 45.0,
                "stops": [
                    { "at": 0.0, "color": {"r": 10, "g": 40, "b": 90, "a": 255} },
                    { "at": 1.0, "color": {"r": 0,  "g": 0,  "b": 0,  "a": 255} }
                ]
            },
            "logo": { "image_base64": logo, "scale": 0.18, "excavate": true }
        }));
        assert_eq!(round_trip(&req), "https://example.com/logo-test");
    }

    #[test]
    fn rotated_symbols_still_scan() {
        for rot in ["none", "90", "180", "270"] {
            let mut req = EncodeRequest::new("ROTATION-TEST", Symbology::Qr);
            req.output.format = OutputFormat::Png;
            req.style = Some(serde_json::json!({ "scale": 8.0, "rotation": rot }));
            assert_eq!(
                round_trip(&req),
                "ROTATION-TEST",
                "rotation {rot} broke scanning"
            );
        }
    }

    #[test]
    fn linear_symbols_scan_with_their_human_readable_text_drawn() {
        let mut req = EncodeRequest::new("SHIP-1029384", Symbology::Code128);
        req.output.format = OutputFormat::Png;
        req.style = Some(serde_json::json!({ "scale": 3.0, "bar_height": 40.0 }));
        assert_eq!(round_trip(&req), "SHIP-1029384");
    }

    #[test]
    fn the_vector_backends_agree_with_the_raster_one() {
        // All four go through the same Scene, so the geometry must match; the
        // cheap observable proof is that the declared page size agrees.
        let mut req = EncodeRequest::new("AGREEMENT", Symbology::Qr);
        req.style = Some(serde_json::json!({ "scale": 7.0 }));

        req.output.format = OutputFormat::Svg;
        let out = run_encode(&req).unwrap();
        let size = (out.metrics.width, out.metrics.height);
        let svg = out.rendered.as_text().unwrap().to_string();
        assert!(svg.contains(&format!(r#"width="{}""#, size.0)));

        req.output.format = OutputFormat::Eps;
        let eps = run_encode(&req).unwrap();
        assert!(eps
            .rendered
            .as_text()
            .unwrap()
            .contains(&format!("%%HiResBoundingBox: 0 0 {} {}", size.0, size.1)));

        req.output.format = OutputFormat::Pdf;
        let pdf = run_encode(&req).unwrap();
        let pdf_text = String::from_utf8_lossy(&pdf.rendered.bytes).into_owned();
        assert!(pdf_text.contains(&format!("/MediaBox[0 0 {} {}]", size.0, size.1)));

        req.output.format = OutputFormat::Png;
        let png = run_encode(&req).unwrap();
        assert_eq!(
            png.rendered.pixel_size,
            Some((size.0 as u32, size.1 as u32))
        );
    }

    #[test]
    fn the_readme_example_symbologies_all_produce_working_codes() {
        for sym in Symbology::ALL {
            let mut req = EncodeRequest::new(sym.info().example, *sym);
            req.output.format = OutputFormat::Png;
            req.style = Some(serde_json::json!({ "scale": 6.0 }));
            let out = run_encode(&req).unwrap_or_else(|e| panic!("{sym}: {e}"));
            let found = decode::decode_image_bytes(
                &out.rendered.bytes,
                &DecodeOptions {
                    formats: vec![*sym],
                    ..Default::default()
                },
            )
            .unwrap_or_else(|e| panic!("{sym} did not scan: {e}"));
            assert!(!found.is_empty());
        }
    }
}
