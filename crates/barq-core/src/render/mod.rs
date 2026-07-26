// SPDX-License-Identifier: GPL-2.0-or-later
//! Output backends.
//!
//! Every backend consumes the same [`Scene`], so SVG, PDF, EPS and the
//! rasterisers produce the same geometry. The rasterisers go through the SVG
//! writer and `resvg`, which is what guarantees a PNG matches its SVG exactly.

pub mod eps;
pub mod pdf;
pub mod raster;
pub mod svg;
pub mod terminal;

use crate::error::{BarqError, Result};
use crate::scene::Scene;
use serde::{Deserialize, Serialize};

/// A renderable output format.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum OutputFormat {
    Svg,
    Png,
    Webp,
    Gif,
    Jpeg,
    Bmp,
    Tiff,
    Pdf,
    Eps,
    /// Plain ASCII blocks, for logs and pipes.
    Ascii,
    /// Unicode half-blocks — two module rows per text row.
    Unicode,
    /// Unicode half-blocks with 24-bit ANSI colour.
    Ansi,
    /// The raw module matrix as JSON, for callers doing their own drawing.
    Json,
}

impl OutputFormat {
    pub const ALL: &'static [OutputFormat] = &[
        OutputFormat::Svg,
        OutputFormat::Png,
        OutputFormat::Webp,
        OutputFormat::Gif,
        OutputFormat::Jpeg,
        OutputFormat::Bmp,
        OutputFormat::Tiff,
        OutputFormat::Pdf,
        OutputFormat::Eps,
        OutputFormat::Ascii,
        OutputFormat::Unicode,
        OutputFormat::Ansi,
        OutputFormat::Json,
    ];

    pub fn slug(self) -> &'static str {
        match self {
            OutputFormat::Svg => "svg",
            OutputFormat::Png => "png",
            OutputFormat::Webp => "webp",
            OutputFormat::Gif => "gif",
            OutputFormat::Jpeg => "jpeg",
            OutputFormat::Bmp => "bmp",
            OutputFormat::Tiff => "tiff",
            OutputFormat::Pdf => "pdf",
            OutputFormat::Eps => "eps",
            OutputFormat::Ascii => "ascii",
            OutputFormat::Unicode => "unicode",
            OutputFormat::Ansi => "ansi",
            OutputFormat::Json => "json",
        }
    }

    pub fn mime(self) -> &'static str {
        match self {
            OutputFormat::Svg => "image/svg+xml",
            OutputFormat::Png => "image/png",
            OutputFormat::Webp => "image/webp",
            OutputFormat::Gif => "image/gif",
            OutputFormat::Jpeg => "image/jpeg",
            OutputFormat::Bmp => "image/bmp",
            OutputFormat::Tiff => "image/tiff",
            OutputFormat::Pdf => "application/pdf",
            OutputFormat::Eps => "application/postscript",
            OutputFormat::Json => "application/json",
            OutputFormat::Ascii | OutputFormat::Unicode | OutputFormat::Ansi => {
                "text/plain; charset=utf-8"
            }
        }
    }

    pub fn extension(self) -> &'static str {
        match self {
            OutputFormat::Ascii | OutputFormat::Unicode | OutputFormat::Ansi => "txt",
            other => other.slug(),
        }
    }

    /// True when the output is human-readable text rather than binary.
    pub fn is_text(self) -> bool {
        matches!(
            self,
            OutputFormat::Svg
                | OutputFormat::Eps
                | OutputFormat::Ascii
                | OutputFormat::Unicode
                | OutputFormat::Ansi
                | OutputFormat::Json
        )
    }

    /// True when the output is drawn from the [`Scene`] rather than from the
    /// module matrix directly.
    pub fn is_vector_scene(self) -> bool {
        !matches!(
            self,
            OutputFormat::Ascii | OutputFormat::Unicode | OutputFormat::Ansi | OutputFormat::Json
        )
    }

    /// True when transparency survives the encode.
    pub fn supports_alpha(self) -> bool {
        matches!(
            self,
            OutputFormat::Svg
                | OutputFormat::Png
                | OutputFormat::Webp
                | OutputFormat::Gif
                | OutputFormat::Tiff
                | OutputFormat::Pdf
        )
    }

    pub fn parse(s: &str) -> Result<OutputFormat> {
        let n = s.trim().trim_start_matches('.').to_ascii_lowercase();
        let n = match n.as_str() {
            "jpg" => "jpeg",
            "txt" | "text" | "term" | "terminal" => "unicode",
            "tif" => "tiff",
            "ps" | "postscript" => "eps",
            other => other,
        };
        Self::ALL
            .iter()
            .copied()
            .find(|f| f.slug() == n)
            .ok_or_else(|| {
                BarqError::invalid(format!(
                    "unknown output format `{s}` (try one of: {})",
                    Self::ALL
                        .iter()
                        .map(|f| f.slug())
                        .collect::<Vec<_>>()
                        .join(", ")
                ))
            })
    }
}

impl std::fmt::Display for OutputFormat {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.slug())
    }
}

impl std::str::FromStr for OutputFormat {
    type Err = BarqError;
    fn from_str(s: &str) -> Result<Self> {
        OutputFormat::parse(s)
    }
}

/// Resolution and sizing controls for the rasterisers.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct RasterOptions {
    /// Force the output width in pixels, scaling the whole scene to fit.
    pub width: Option<u32>,
    /// Force the output height in pixels.
    pub height: Option<u32>,
    /// Multiply the scene size, e.g. `2.0` for a @2x asset.
    pub scale: Option<f64>,
    /// JPEG quality, 1-100. Ignored by other formats.
    pub quality: Option<u8>,
}

/// The bytes produced by a backend, plus enough metadata to serve or save them.
#[derive(Debug, Clone)]
pub struct Rendered {
    pub format: OutputFormat,
    pub bytes: Vec<u8>,
    /// Pixel dimensions, for raster formats only.
    pub pixel_size: Option<(u32, u32)>,
}

impl Rendered {
    pub fn mime(&self) -> &'static str {
        self.format.mime()
    }

    /// UTF-8 view of the bytes, for the text formats.
    pub fn as_text(&self) -> Option<&str> {
        if self.format.is_text() {
            std::str::from_utf8(&self.bytes).ok()
        } else {
            None
        }
    }
}

/// Render a scene to one of the scene-based formats.
///
/// The matrix-based formats ([`OutputFormat::Ascii`] and friends) are produced
/// by [`terminal`] directly from the [`crate::encode::Symbol`], because a scene
/// has already thrown away the module grid they need.
pub fn render_scene(scene: &Scene, format: OutputFormat, opts: &RasterOptions) -> Result<Rendered> {
    match format {
        OutputFormat::Svg => Ok(Rendered {
            format,
            bytes: svg::render(scene).into_bytes(),
            pixel_size: None,
        }),
        OutputFormat::Pdf => Ok(Rendered {
            format,
            bytes: pdf::render(scene)?,
            pixel_size: None,
        }),
        OutputFormat::Eps => Ok(Rendered {
            format,
            bytes: eps::render(scene)?.into_bytes(),
            pixel_size: None,
        }),
        OutputFormat::Png
        | OutputFormat::Webp
        | OutputFormat::Gif
        | OutputFormat::Jpeg
        | OutputFormat::Bmp
        | OutputFormat::Tiff => raster::render(scene, format, opts),
        other => Err(BarqError::unsupported(format!(
            "`{other}` is produced from the module matrix, not the scene"
        ))),
    }
}

/// Decompose a background paint into flat-filled shapes covering the canvas.
///
/// PDF and PostScript both have native gradient machinery, but it is fiddly,
/// differently specified in each, and a barcode background is a large flat area
/// where banding is invisible. Emitting a few hundred solid shapes instead
/// keeps those backends simple and guarantees they match the SVG — which is the
/// property that actually matters here.
///
/// Shapes deliberately overhang the canvas; every backend clips to its page.
pub(crate) fn background_shapes(
    paint: &crate::color::Paint,
    w: f64,
    h: f64,
) -> Vec<(crate::scene::Path, crate::color::Rgba)> {
    use crate::color::Paint;
    use crate::scene::{pt, Path};

    if let Paint::Solid { color } = paint {
        return vec![(Path::rect(0.0, 0.0, w, h), *color)];
    }

    // One band per output unit, so banding lands below a pixel, within reason.
    let steps = (w.max(h).ceil() as usize).clamp(32, 256);
    let mut out = Vec::with_capacity(steps + 1);
    let at = |t: f64| paint.sample_axis(t as f32);

    match paint {
        Paint::Solid { .. } => unreachable!("handled above"),
        Paint::Linear { angle, .. } => {
            let rad = (*angle as f64).to_radians();
            let (dx, dy) = (rad.cos(), rad.sin());
            let extent = dx.abs() + dy.abs();
            let (hx, hy) = (dx * extent / 2.0, dy * extent / 2.0);
            let (p0x, p0y) = (0.5 - hx, 0.5 - hy);
            let (ax, ay) = (hx * 2.0, hy * 2.0);
            // Perpendicular in normalised space, stretched well past the box.
            let (nx, ny) = (-ay * 2.0, ax * 2.0);
            for i in 0..steps {
                let t0 = i as f64 / steps as f64;
                let t1 = (i + 1) as f64 / steps as f64;
                // Overlap adjacent bands slightly to avoid hairline seams from
                // anti-aliasing in viewers that render this at low resolution.
                let t1 = (t1 + 0.5 / steps as f64).min(1.0);
                let c0 = (p0x + ax * t0, p0y + ay * t0);
                let c1 = (p0x + ax * t1, p0y + ay * t1);
                let quad = Path::polygon(&[
                    pt((c0.0 - nx) * w, (c0.1 - ny) * h),
                    pt((c1.0 - nx) * w, (c1.1 - ny) * h),
                    pt((c1.0 + nx) * w, (c1.1 + ny) * h),
                    pt((c0.0 + nx) * w, (c0.1 + ny) * h),
                ]);
                out.push((quad, at((t0 + t1) / 2.0)));
            }
        }
        Paint::Radial { cx, cy, radius, .. } => {
            // Largest first so smaller rings paint over them.
            out.push((Path::rect(0.0, 0.0, w, h), at(1.0)));
            let (cx, cy, r) = (*cx as f64, *cy as f64, (*radius as f64).max(1e-6));
            for i in (0..steps).rev() {
                let t = (i + 1) as f64 / steps as f64;
                out.push((
                    Path::ellipse(cx * w, cy * h, t * r * w, t * r * h),
                    at(t - 0.5 / steps as f64),
                ));
            }
        }
        Paint::Conic {
            cx, cy, rotation, ..
        } => {
            let (cx, cy) = (*cx as f64 * w, *cy as f64 * h);
            let reach = (w + h) * 2.0;
            for i in 0..steps {
                let t0 = i as f64 / steps as f64;
                let t1 = (i + 1) as f64 / steps as f64 + 0.5 / steps as f64;
                let ang = |t: f64| (t * 360.0 + *rotation as f64).to_radians();
                let (a0, a1) = (ang(t0), ang(t1));
                out.push((
                    Path::polygon(&[
                        pt(cx, cy),
                        pt(cx + reach * a0.cos(), cy + reach * a0.sin()),
                        pt(cx + reach * a1.cos(), cy + reach * a1.sin()),
                    ]),
                    at((t0 + t1) / 2.0),
                ));
            }
        }
    }
    out
}

/// Format a float compactly: at most 3 decimals, no trailing zeros, no `-0`.
pub(crate) fn num(v: f64) -> String {
    if !v.is_finite() {
        return "0".into();
    }
    let r = (v * 1000.0).round() / 1000.0;
    if r == 0.0 {
        return "0".into();
    }
    let mut s = format!("{r:.3}");
    if s.contains('.') {
        s = s.trim_end_matches('0').trim_end_matches('.').to_string();
    }
    s
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_format_parses_from_its_own_slug() {
        for f in OutputFormat::ALL {
            assert_eq!(OutputFormat::parse(f.slug()).unwrap(), *f);
        }
    }

    #[test]
    fn common_aliases_and_extensions_resolve() {
        assert_eq!(OutputFormat::parse("JPG").unwrap(), OutputFormat::Jpeg);
        assert_eq!(OutputFormat::parse(".png").unwrap(), OutputFormat::Png);
        assert_eq!(
            OutputFormat::parse("terminal").unwrap(),
            OutputFormat::Unicode
        );
        assert_eq!(OutputFormat::parse("ps").unwrap(), OutputFormat::Eps);
        assert!(OutputFormat::parse("xcf").is_err());
    }

    #[test]
    fn text_formats_and_binary_formats_are_classified_correctly() {
        assert!(OutputFormat::Svg.is_text());
        assert!(OutputFormat::Eps.is_text());
        assert!(!OutputFormat::Png.is_text());
        assert!(!OutputFormat::Pdf.is_text());
    }

    #[test]
    fn extensions_are_sensible_filenames() {
        assert_eq!(OutputFormat::Ansi.extension(), "txt");
        assert_eq!(OutputFormat::Jpeg.extension(), "jpeg");
        assert_eq!(OutputFormat::Svg.extension(), "svg");
    }

    #[test]
    fn matrix_only_formats_are_rejected_by_the_scene_renderer() {
        let scene = Scene::new(10.0, 10.0);
        for f in [OutputFormat::Ascii, OutputFormat::Ansi, OutputFormat::Json] {
            assert!(render_scene(&scene, f, &RasterOptions::default()).is_err());
        }
    }

    #[test]
    fn number_formatting_is_compact_and_lossless_enough() {
        assert_eq!(num(0.0), "0");
        assert_eq!(num(-0.0001), "0");
        assert_eq!(num(1.0), "1");
        assert_eq!(num(1.5), "1.5");
        assert_eq!(num(1.23456), "1.235");
        assert_eq!(num(-4.25), "-4.25");
        assert_eq!(num(f64::NAN), "0");
    }
}
