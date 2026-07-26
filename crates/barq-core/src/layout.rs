// SPDX-License-Identifier: GPL-2.0-or-later
//! Symbol + style → vector scene.
//!
//! This is where modules become geometry, gradients are resolved per module,
//! and the canvas is measured. It is also where we check the result against the
//! things that actually stop a scanner reading a code, and report them as
//! warnings rather than silently shipping a pretty but useless symbol.

use crate::color::{Paint, Rgba};
use crate::encode::{HriPlacement, Symbol};
use crate::error::{BarqError, Result};
use crate::scene::{Item, Path, RasterImage, Scene, TextAnchor};
use crate::shapes::{finder_origins, finder_paths, module_path, run_path, Neighbours};
use crate::style::{default_quiet_zone, LogoShape, ModuleShape, Rotation, Style};
use crate::symbology::{SymbolKind, Symbology};
use crate::text::BaseFont;
use base64::Engine;
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Severity {
    /// Worth knowing, but the symbol is fine.
    Info,
    /// The symbol may fail to scan on some hardware.
    Warning,
}

/// A scannability or legibility issue found while laying out the symbol.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Warning {
    pub severity: Severity,
    /// Stable machine-readable identifier.
    pub code: String,
    pub message: String,
}

impl Warning {
    fn warn(code: &'static str, message: impl Into<String>) -> Self {
        Self {
            severity: Severity::Warning,
            code: code.into(),
            message: message.into(),
        }
    }
    fn info(code: &'static str, message: impl Into<String>) -> Self {
        Self {
            severity: Severity::Info,
            code: code.into(),
            message: message.into(),
        }
    }
}

/// Measurements of a laid-out symbol, reported back to callers so a UI can
/// show real dimensions without re-deriving them.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Metrics {
    /// Symbol size in modules, excluding the quiet zone.
    pub modules_wide: u32,
    pub modules_high: u32,
    /// Output units per module.
    pub module_size: f64,
    /// Quiet zone actually applied, in modules.
    pub quiet_zone: f64,
    /// Final canvas size in output units, after rotation.
    pub width: f64,
    pub height: f64,
    /// Fraction of the symbol area that is dark.
    pub density: f64,
}

pub struct Layout {
    pub scene: Scene,
    pub metrics: Metrics,
    pub warnings: Vec<Warning>,
}

/// Below this WCAG contrast ratio between the darkest foreground and the
/// background, camera scanners start to struggle.
const MIN_CONTRAST: f64 = 3.0;
/// Module gap beyond which printed symbols lose too much ink coverage.
const MAX_SAFE_GAP: f64 = 0.15;
/// Logo coverage beyond which QR needs error correction level H.
const MAX_SAFE_LOGO: f64 = 0.25;

pub fn layout(symbol: &Symbol, style: &Style) -> Result<Layout> {
    let sym = symbol.symbology;
    let st = style.clone().sanitised(sym);
    let m = st.scale;
    let (fg, bg) = st.resolved_paints();
    let (fg, bg) = (fg.clone(), bg.clone());

    let mut warnings = Vec::new();

    // ---- geometry, all in modules until the very end -----------------------

    let sym_w = symbol.width as f64;
    let is_linear = symbol.kind == SymbolKind::Linear;
    let sym_h = if is_linear {
        st.bar_height
    } else {
        symbol.height as f64
    };

    let quiet = st.effective_quiet_zone(sym);
    let font = BaseFont::resolve(&st.hri.font_family, st.hri.bold);

    // Outset HRI digits live in the quiet zone; widen it if they would spill.
    let mut left_quiet = quiet;
    let mut right_quiet = quiet;
    let show_hri = st.hri.show && !symbol.hri.is_empty();
    if show_hri {
        for run in &symbol.hri {
            let w = font.measure(&run.text, st.hri.font_size, st.hri.letter_spacing) + 1.0;
            match run.placement {
                HriPlacement::LeadingQuietZone => left_quiet = left_quiet.max(w),
                HriPlacement::TrailingQuietZone => right_quiet = right_quiet.max(w),
                _ => {}
            }
        }
    }

    // Everything that hangs below the bars.
    let guard_bottom = if symbol.guard_bars.is_empty() {
        sym_h
    } else {
        sym_h + st.guard_extension
    };
    let hri_baseline = sym_h + st.hri.gap + st.hri.font_size;
    let hri_bottom = if show_hri {
        hri_baseline + st.hri.font_size * 0.25
    } else {
        sym_h
    };
    let below = guard_bottom.max(hri_bottom) - sym_h;

    let frame_pad = st.frame.as_ref().map(|f| f.padding).unwrap_or(0.0);
    let caption_block = st
        .frame
        .as_ref()
        .and_then(|f| f.caption.as_ref().map(|_| f.caption_size * 1.8))
        .unwrap_or(0.0);

    let left = frame_pad + left_quiet;
    let top = frame_pad + quiet;
    let content_w = left + sym_w + right_quiet + frame_pad;
    let content_h = top + sym_h + below + quiet + frame_pad + caption_block;

    let (canvas_w, canvas_h) = (content_w * m, content_h * m);
    let (final_w, final_h) = if st.rotation.swaps_axes() {
        (canvas_h, canvas_w)
    } else {
        (canvas_w, canvas_h)
    };

    let mut scene = Scene::new(final_w, final_h);
    scene.background = if bg.is_fully_transparent() {
        None
    } else {
        Some(bg.clone())
    };
    scene.transform = rotation_transform(st.rotation, canvas_w, canvas_h);

    // ---- frame card --------------------------------------------------------

    if let Some(frame) = &st.frame {
        let card_h = content_h - caption_block;
        let rect = Path::rounded_rect(0.0, 0.0, content_w * m, card_h * m, [frame.radius * m; 4]);
        if let Some(fill) = &frame.fill {
            scene.fill(rect.clone(), fill.sample(0.5, 0.5));
        }
        if let Some(stroke) = frame.stroke {
            if frame.stroke_width > 0.0 && !stroke.is_transparent() {
                let inset = frame.stroke_width * m / 2.0;
                scene.push(Item::Stroke {
                    path: Path::rounded_rect(
                        inset,
                        inset,
                        content_w * m - inset * 2.0,
                        card_h * m - inset * 2.0,
                        [(frame.radius * m - inset).max(0.0); 4],
                    ),
                    color: stroke,
                    width: frame.stroke_width * m,
                });
            }
        }
    }

    // ---- logo box, needed before modules so we can excavate ----------------

    let logo_box = st.logo.as_ref().map(|logo| {
        let size = sym_w * logo.scale;
        let clear = size + logo.padding * 2.0;
        LogoBox {
            x: (sym_w - size) / 2.0,
            y: (symbol.height as f64 - size) / 2.0,
            size,
            clear_x: (sym_w - clear) / 2.0,
            clear_y: (symbol.height as f64 - clear) / 2.0,
            clear,
        }
    });

    // ---- modules -----------------------------------------------------------

    let sample = |cx: f64, cy: f64| -> Rgba {
        let u = (cx / sym_w).clamp(0.0, 1.0) as f32;
        let v = if is_linear {
            0.5
        } else {
            (cy / symbol.height.max(1) as f64).clamp(0.0, 1.0) as f32
        };
        fg.sample(u, v)
    };

    let ox = left * m;
    let oy = top * m;

    // QR eyes are drawn as one ring plus one pupil so their shape can differ
    // from the data modules; those modules are then skipped below.
    let mut finder_cells: Vec<(u32, u32)> = Vec::new();
    if sym == Symbology::Qr {
        for (fx, fy) in finder_origins(symbol.width, symbol.height) {
            for dy in 0..7 {
                for dx in 0..7 {
                    finder_cells.push((fx + dx, fy + dy));
                }
            }
            let (ring, pupil) = finder_paths(
                st.finder.shape,
                st.module_shape,
                ox + fx as f64 * m,
                oy + fy as f64 * m,
                m,
                st.corner_radius,
            );
            let ring_paint = st.finder.ring.as_ref().unwrap_or(&fg);
            let pupil_paint = st
                .finder
                .center
                .as_ref()
                .or(st.finder.ring.as_ref())
                .unwrap_or(&fg);
            let cx = fx as f64 + 3.5;
            let cy = fy as f64 + 3.5;
            let uv = |p: &Paint| {
                p.sample(
                    (cx / sym_w).clamp(0.0, 1.0) as f32,
                    (cy / symbol.height.max(1) as f64).clamp(0.0, 1.0) as f32,
                )
            };
            scene.fill(ring, uv(ring_paint));
            scene.fill(pupil, uv(pupil_paint));
        }
    }
    let is_finder = |x: u32, y: u32| finder_cells.contains(&(x, y));

    let excavated = |x: u32, y: u32| -> bool {
        match (&logo_box, &st.logo) {
            (Some(b), Some(l)) if l.excavate => {
                let (cx, cy) = (x as f64 + 0.5, y as f64 + 0.5);
                cx >= b.clear_x
                    && cx <= b.clear_x + b.clear
                    && cy >= b.clear_y
                    && cy <= b.clear_y + b.clear
            }
            _ => false,
        }
    };

    if is_linear {
        for x in 0..symbol.width {
            if !symbol.get(x, 0) {
                continue;
            }
            let extends = symbol.guard_bars.iter().any(|[a, b]| x >= *a && x < *b);
            let h = if extends { guard_bottom } else { sym_h };
            let path = Path::rect(ox + x as f64 * m, oy, m, h * m);
            scene.fill(path, sample(x as f64 + 0.5, 0.5));
        }
    } else if matches!(
        st.module_shape,
        ModuleShape::Horizontal | ModuleShape::Vertical
    ) {
        let vertical = st.module_shape == ModuleShape::Vertical;
        let (outer, inner) = if vertical {
            (symbol.width, symbol.height)
        } else {
            (symbol.height, symbol.width)
        };
        for a in 0..outer {
            let mut b = 0;
            while b < inner {
                let dark = |i: u32| {
                    let (x, y) = if vertical { (a, i) } else { (i, a) };
                    symbol.get(x, y) && !is_finder(x, y) && !excavated(x, y)
                };
                if !dark(b) {
                    b += 1;
                    continue;
                }
                let start = b;
                while b < inner && dark(b) {
                    b += 1;
                }
                let len = b - start;
                let (cell_x, cell_y) = if vertical { (a, start) } else { (start, a) };
                let path = run_path(
                    ox + cell_x as f64 * m,
                    oy + cell_y as f64 * m,
                    m,
                    len,
                    vertical,
                    st.module_gap,
                    st.corner_radius,
                );
                let (mid_x, mid_y) = if vertical {
                    (a as f64 + 0.5, start as f64 + len as f64 / 2.0)
                } else {
                    (start as f64 + len as f64 / 2.0, a as f64 + 0.5)
                };
                scene.fill(path, sample(mid_x, mid_y));
            }
        }
    } else {
        for y in 0..symbol.height {
            for x in 0..symbol.width {
                if !symbol.get(x, y) || is_finder(x, y) || excavated(x, y) {
                    continue;
                }
                let nb = Neighbours {
                    north: y > 0 && symbol.get(x, y - 1),
                    east: symbol.get(x + 1, y),
                    south: symbol.get(x, y + 1),
                    west: x > 0 && symbol.get(x - 1, y),
                };
                let path = module_path(
                    st.module_shape,
                    ox + x as f64 * m,
                    oy + y as f64 * m,
                    m,
                    st.module_gap,
                    st.corner_radius,
                    nb,
                );
                scene.fill(path, sample(x as f64 + 0.5, y as f64 + 0.5));
            }
        }
    }

    // ---- logo --------------------------------------------------------------

    if let (Some(logo), Some(b)) = (&st.logo, &logo_box) {
        let image = decode_logo(&logo.image_base64)?;
        let (bx, by, bs) = (ox + b.x * m, oy + b.y * m, b.size * m);
        let plate_size = b.clear * m;
        let (plx, ply) = (ox + b.clear_x * m, oy + b.clear_y * m);

        let mask = |x: f64, y: f64, s: f64| -> Path {
            match logo.shape {
                LogoShape::Square => Path::rect(x, y, s, s),
                LogoShape::Rounded => Path::rounded_rect(x, y, s, s, [s * 0.18; 4]),
                LogoShape::Circle => Path::ellipse(x + s / 2.0, y + s / 2.0, s / 2.0, s / 2.0),
            }
        };

        if let Some(backdrop) = logo.backdrop {
            scene.fill(mask(plx, ply, plate_size), backdrop);
        }
        scene.push(Item::Image {
            x: bx,
            y: by,
            w: bs,
            h: bs,
            image,
            clip: Some(mask(bx, by, bs)),
        });

        if logo.scale > MAX_SAFE_LOGO {
            warnings.push(Warning::warn(
                "logo_too_large",
                format!(
                    "The logo covers {:.0}% of the symbol width. Above {:.0}% you need error \
                     correction level H, and many scanners will still struggle.",
                    logo.scale * 100.0,
                    MAX_SAFE_LOGO * 100.0
                ),
            ));
        }
    }

    // ---- human-readable text ----------------------------------------------

    if show_hri {
        let color = st.hri.color.unwrap_or_else(|| fg.average());
        let baseline = oy + hri_baseline * m;
        for run in &symbol.hri {
            let (x, anchor) = match run.placement {
                HriPlacement::LeadingQuietZone => (ox - 0.5 * m, TextAnchor::End),
                HriPlacement::TrailingQuietZone => (ox + sym_w * m + 0.5 * m, TextAnchor::Start),
                HriPlacement::Span { start, end } => (
                    ox + (start as f64 + end as f64) / 2.0 * m,
                    TextAnchor::Middle,
                ),
                HriPlacement::FullWidth => (ox + sym_w * m / 2.0, TextAnchor::Middle),
            };
            scene.push(Item::Text {
                x,
                y: baseline,
                text: run.text.clone(),
                family: font.css_stack().to_string(),
                size: st.hri.font_size * m,
                bold: st.hri.bold,
                anchor,
                color,
                letter_spacing: st.hri.letter_spacing * m,
            });
        }
    }

    // ---- caption -----------------------------------------------------------

    if let Some(frame) = &st.frame {
        if let Some(caption) = &frame.caption {
            let color = frame.caption_color.unwrap_or_else(|| fg.average());
            scene.push(Item::Text {
                x: content_w * m / 2.0,
                y: (content_h - caption_block + frame.caption_size * 1.2) * m,
                text: caption.clone(),
                family: BaseFont::Helvetica.css_stack().to_string(),
                size: frame.caption_size * m,
                bold: false,
                anchor: TextAnchor::Middle,
                color,
                letter_spacing: 0.0,
            });
        }
    }

    // ---- scannability review ----------------------------------------------

    warnings.extend(review(symbol, &st, &fg, &bg, quiet));

    let dark = symbol.dark_count() as f64;
    Ok(Layout {
        scene,
        metrics: Metrics {
            modules_wide: symbol.width,
            modules_high: symbol.height,
            module_size: m,
            quiet_zone: quiet,
            width: final_w,
            height: final_h,
            density: dark / (symbol.width as f64 * symbol.height as f64).max(1.0),
        },
        warnings,
    })
}

struct LogoBox {
    x: f64,
    y: f64,
    size: f64,
    clear_x: f64,
    clear_y: f64,
    clear: f64,
}

fn rotation_transform(rot: Rotation, w: f64, h: f64) -> Option<[f64; 6]> {
    match rot {
        Rotation::None => None,
        // x' = h - y, y' = x
        Rotation::Cw90 => Some([0.0, 1.0, -1.0, 0.0, h, 0.0]),
        Rotation::Cw180 => Some([-1.0, 0.0, 0.0, -1.0, w, h]),
        // x' = y, y' = w - x
        Rotation::Cw270 => Some([0.0, -1.0, 1.0, 0.0, 0.0, w]),
    }
}

fn decode_logo(src: &str) -> Result<RasterImage> {
    let payload = match src.find("base64,") {
        Some(i) => &src[i + 7..],
        None => src,
    };
    let cleaned: String = payload.chars().filter(|c| !c.is_whitespace()).collect();
    let bytes = base64::engine::general_purpose::STANDARD
        .decode(cleaned.as_bytes())
        .or_else(|_| base64::engine::general_purpose::STANDARD_NO_PAD.decode(cleaned.as_bytes()))
        .map_err(|e| BarqError::invalid(format!("logo is not valid base64: {e}")))?;
    let img = image::load_from_memory(&bytes)?.to_rgba8();
    let (w, h) = img.dimensions();
    if w == 0 || h == 0 {
        return Err(BarqError::invalid("logo image has zero size"));
    }
    Ok(RasterImage {
        width: w,
        height: h,
        rgba: img.into_raw(),
    })
}

/// The checks that catch symbols which look right but will not scan.
fn review(symbol: &Symbol, st: &Style, fg: &Paint, bg: &Paint, quiet: f64) -> Vec<Warning> {
    let mut out = Vec::new();
    let sym = symbol.symbology;

    let bg_flat = bg.average();
    let contrast = fg.average().contrast_ratio(bg_flat);
    if contrast < MIN_CONTRAST {
        out.push(Warning::warn(
            "low_contrast",
            format!(
                "Foreground and background differ by only {contrast:.1}:1. Scanners need at \
                 least {MIN_CONTRAST:.0}:1 — darken the modules or lighten the background."
            ),
        ));
    }

    if fg.average().relative_luminance() > bg_flat.relative_luminance() {
        out.push(Warning::warn(
            "inverted_polarity",
            "The modules are lighter than the background. Many laser scanners only read \
             dark-on-light and will reject this symbol.",
        ));
    }

    let spec_quiet = default_quiet_zone(sym);
    if quiet < spec_quiet {
        out.push(Warning::warn(
            "quiet_zone_too_small",
            format!(
                "The quiet zone is {quiet} modules; {} specifies at least {spec_quiet}.",
                sym.name()
            ),
        ));
    }

    if st.module_gap > MAX_SAFE_GAP {
        out.push(Warning::warn(
            "module_gap_too_large",
            format!(
                "A module gap of {:.2} leaves large light areas inside dark regions, which \
                 confuses edge detection. Keep it at or below {MAX_SAFE_GAP:.2}.",
                st.module_gap
            ),
        ));
    }

    if st.module_shape.reduces_module_coverage() && st.scale < 4.0 {
        out.push(Warning::info(
            "shape_needs_resolution",
            format!(
                "{:?} modules lose detail below about 4 units per module; this symbol is at \
                 {:.1}.",
                st.module_shape, st.scale
            ),
        ));
    }

    if symbol.kind != SymbolKind::Linear && st.scale < 2.0 {
        out.push(Warning::warn(
            "scale_too_small",
            format!(
                "At {:.1} units per module the symbol is {:.0} units across; camera scanners \
                 want at least 2 pixels per module and preferably 4.",
                st.scale,
                st.scale * symbol.width as f64
            ),
        ));
    }

    if st.invert {
        out.push(Warning::info(
            "inverted",
            "Colours are inverted. Check against your target scanner before printing.",
        ));
    }

    if bg.is_fully_transparent() {
        out.push(Warning::info(
            "transparent_background",
            "The background is transparent. Whatever sits behind the symbol becomes its quiet \
             zone, so place it on a plain light surface.",
        ));
    }

    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::color::{Stop, BLACK, WHITE};
    use crate::encode::{encode, EncodeOptions};
    use crate::style::{FinderShape, FinderStyle, Frame, Preset};

    fn qr() -> Symbol {
        encode(
            "https://example.com",
            Symbology::Qr,
            &EncodeOptions::default(),
        )
        .unwrap()
    }

    fn ean() -> Symbol {
        encode("5901234123457", Symbology::Ean13, &EncodeOptions::default()).unwrap()
    }

    fn fills(scene: &Scene) -> usize {
        scene
            .items
            .iter()
            .filter(|i| matches!(i, Item::Fill { .. }))
            .count()
    }

    #[test]
    fn canvas_accounts_for_the_quiet_zone_on_every_side() {
        let s = qr();
        let style = Style {
            scale: 10.0,
            quiet_zone: Some(4.0),
            ..Default::default()
        };
        let l = layout(&s, &style).unwrap();
        let expected = (s.width as f64 + 8.0) * 10.0;
        assert!((l.metrics.width - expected).abs() < 1e-9, "{:?}", l.metrics);
        assert!((l.metrics.height - expected).abs() < 1e-9);
    }

    #[test]
    fn rotation_swaps_the_canvas_for_quarter_turns_only() {
        let s = ean();
        let base = Style::default();
        let flat = layout(&s, &base).unwrap().metrics;
        let turned = layout(
            &s,
            &Style {
                rotation: Rotation::Cw90,
                ..base.clone()
            },
        )
        .unwrap()
        .metrics;
        assert!((flat.width - turned.height).abs() < 1e-9);
        assert!((flat.height - turned.width).abs() < 1e-9);

        let half = layout(
            &s,
            &Style {
                rotation: Rotation::Cw180,
                ..base
            },
        )
        .unwrap()
        .metrics;
        assert!((flat.width - half.width).abs() < 1e-9);
    }

    #[test]
    fn rotation_transform_maps_the_content_corners_onto_the_canvas() {
        for (rot, w, h) in [
            (Rotation::Cw90, 40.0, 10.0),
            (Rotation::Cw180, 40.0, 10.0),
            (Rotation::Cw270, 40.0, 10.0),
        ] {
            let t = rotation_transform(rot, w, h).unwrap();
            let apply = |x: f64, y: f64| (t[0] * x + t[2] * y + t[4], t[1] * x + t[3] * y + t[5]);
            let (fw, fh) = if rot.swaps_axes() { (h, w) } else { (w, h) };
            for (x, y) in [(0.0, 0.0), (w, 0.0), (0.0, h), (w, h)] {
                let (px, py) = apply(x, y);
                assert!(
                    px >= -1e-9 && px <= fw + 1e-9 && py >= -1e-9 && py <= fh + 1e-9,
                    "{rot:?} sent ({x},{y}) to ({px},{py}), outside {fw}x{fh}"
                );
            }
        }
    }

    #[test]
    fn every_dark_module_becomes_exactly_one_fill() {
        let s = qr();
        let style = Style {
            // Square eyes with default colours still draw as ring + pupil, so
            // count those separately.
            ..Default::default()
        };
        let l = layout(&s, &style).unwrap();
        let finder_modules: usize = finder_origins(s.width, s.height)
            .iter()
            .map(|(fx, fy)| {
                (0..7)
                    .flat_map(|dy| (0..7).map(move |dx| (dx, dy)))
                    .filter(|(dx, dy)| s.get(fx + dx, fy + dy))
                    .count()
            })
            .sum();
        let data_modules = s.dark_count() - finder_modules;
        // 3 eyes → 3 rings + 3 pupils.
        assert_eq!(fills(&l.scene), data_modules + 6);
    }

    #[test]
    fn linear_guard_bars_reach_lower_than_the_data_bars() {
        let s = ean();
        let l = layout(
            &s,
            &Style {
                scale: 1.0,
                bar_height: 50.0,
                guard_extension: 5.0,
                ..Default::default()
            },
        )
        .unwrap();
        let bottoms: Vec<f64> = l
            .scene
            .items
            .iter()
            .filter_map(|i| match i {
                Item::Fill { path, .. } => path.bounds().map(|b| b.3),
                _ => None,
            })
            .collect();
        let deepest = bottoms.iter().cloned().fold(f64::MIN, f64::max);
        let typical = bottoms.iter().cloned().fold(f64::MAX, f64::min);
        assert!(
            (deepest - typical - 5.0).abs() < 1e-6,
            "{typical} .. {deepest}"
        );
    }

    #[test]
    fn hri_runs_become_text_items_in_reading_order() {
        let l = layout(&ean(), &Style::default()).unwrap();
        let texts: Vec<&str> = l
            .scene
            .items
            .iter()
            .filter_map(|i| match i {
                Item::Text { text, .. } => Some(text.as_str()),
                _ => None,
            })
            .collect();
        assert_eq!(texts, ["5", "901234", "123457"]);
    }

    #[test]
    fn matrix_symbologies_never_get_hri_text() {
        let l = layout(&qr(), &Style::default()).unwrap();
        assert!(!l.scene.items.iter().any(|i| matches!(i, Item::Text { .. })));
    }

    #[test]
    fn outset_hri_widens_the_quiet_zone_instead_of_overflowing() {
        let s = ean();
        let narrow = layout(
            &s,
            &Style {
                quiet_zone: Some(0.0),
                hri: crate::style::HriStyle {
                    font_size: 20.0,
                    ..Default::default()
                },
                ..Default::default()
            },
        )
        .unwrap();
        // The leading digit is ~11 modules wide at size 20, so the canvas must
        // be wider than the bare symbol even with a zero quiet zone.
        assert!(
            narrow.metrics.width > s.width as f64 * 8.0 + 8.0 * 8.0,
            "canvas {} did not grow for the outset digit",
            narrow.metrics.width
        );
    }

    #[test]
    fn gradients_are_resolved_to_different_colours_per_module() {
        let style = Style {
            foreground: Paint::Linear {
                angle: 0.0,
                stops: vec![
                    Stop {
                        at: 0.0,
                        color: BLACK,
                    },
                    Stop {
                        at: 1.0,
                        color: Rgba::rgb(255, 0, 0),
                    },
                ],
            },
            ..Default::default()
        };
        let l = layout(&qr(), &style).unwrap();
        let colors: std::collections::HashSet<String> = l
            .scene
            .items
            .iter()
            .filter_map(|i| match i {
                Item::Fill { color, .. } => Some(color.to_hex()),
                _ => None,
            })
            .collect();
        assert!(
            colors.len() > 5,
            "gradient collapsed to {} colours",
            colors.len()
        );
    }

    #[test]
    fn logo_excavates_the_modules_underneath_it() {
        let png = tiny_png();
        let with = Style {
            logo: Some(crate::style::Logo {
                image_base64: png.clone(),
                scale: 0.2,
                padding: 0.5,
                shape: LogoShape::Circle,
                backdrop: Some(WHITE),
                excavate: true,
            }),
            ..Default::default()
        };
        let without = Style::default();
        let a = layout(&qr(), &with).unwrap();
        let b = layout(&qr(), &without).unwrap();
        assert!(
            fills(&a.scene) < fills(&b.scene),
            "excavation removed no modules"
        );
        assert!(a
            .scene
            .items
            .iter()
            .any(|i| matches!(i, Item::Image { .. })));
    }

    #[test]
    fn an_unreadable_logo_is_an_error_not_a_silent_omission() {
        let style = Style {
            logo: Some(crate::style::Logo {
                image_base64: "not base64!!".into(),
                scale: 0.2,
                padding: 0.5,
                shape: LogoShape::Square,
                backdrop: None,
                excavate: false,
            }),
            ..Default::default()
        };
        assert!(layout(&qr(), &style).is_err());
    }

    #[test]
    fn low_contrast_is_reported() {
        let style = Style {
            foreground: Paint::solid(Rgba::rgb(0x88, 0x88, 0x88)),
            background: Paint::solid(Rgba::rgb(0x99, 0x99, 0x99)),
            ..Default::default()
        };
        let l = layout(&qr(), &style).unwrap();
        assert!(l.warnings.iter().any(|w| w.code == "low_contrast"));
    }

    #[test]
    fn light_modules_on_a_dark_background_are_reported() {
        let l = layout(&qr(), &Preset::Midnight.style()).unwrap();
        assert!(l.warnings.iter().any(|w| w.code == "inverted_polarity"));
    }

    #[test]
    fn a_clean_classic_symbol_raises_no_warnings() {
        let l = layout(&qr(), &Preset::Classic.style()).unwrap();
        assert!(
            l.warnings.iter().all(|w| w.severity == Severity::Info),
            "{:?}",
            l.warnings
        );
    }

    #[test]
    fn shrinking_the_quiet_zone_below_spec_is_reported() {
        let l = layout(
            &qr(),
            &Style {
                quiet_zone: Some(1.0),
                ..Default::default()
            },
        )
        .unwrap();
        assert!(l.warnings.iter().any(|w| w.code == "quiet_zone_too_small"));
    }

    #[test]
    fn metrics_report_module_count_and_density() {
        let s = qr();
        let l = layout(&s, &Style::default()).unwrap();
        assert_eq!(l.metrics.modules_wide, s.width);
        assert!(l.metrics.density > 0.2 && l.metrics.density < 0.8);
    }

    #[test]
    fn a_frame_adds_padding_and_a_caption() {
        let plain = layout(&qr(), &Style::default()).unwrap();
        let framed = layout(
            &qr(),
            &Style {
                frame: Some(Frame {
                    padding: 3.0,
                    caption: Some("Scan me".into()),
                    fill: Some(Paint::solid(WHITE)),
                    ..Default::default()
                }),
                ..Default::default()
            },
        )
        .unwrap();
        assert!(framed.metrics.width > plain.metrics.width);
        assert!(
            framed.metrics.height > framed.metrics.width,
            "caption adds height"
        );
        assert!(framed
            .scene
            .items
            .iter()
            .any(|i| matches!(i, Item::Text { text, .. } if text == "Scan me")));
    }

    #[test]
    fn custom_finder_colours_are_applied_to_the_eyes() {
        let l = layout(
            &qr(),
            &Style {
                finder: FinderStyle {
                    shape: FinderShape::Circle,
                    ring: Some(Paint::solid(Rgba::rgb(0, 0, 255))),
                    center: Some(Paint::solid(Rgba::rgb(255, 0, 0))),
                },
                ..Default::default()
            },
        )
        .unwrap();
        let colors: Vec<String> = l
            .scene
            .items
            .iter()
            .filter_map(|i| match i {
                Item::Fill { color, .. } => Some(color.to_hex()),
                _ => None,
            })
            .collect();
        assert!(colors.iter().filter(|c| *c == "#0000ff").count() == 3);
        assert!(colors.iter().filter(|c| *c == "#ff0000").count() == 3);
    }

    /// 1×1 opaque red PNG.
    fn tiny_png() -> String {
        use std::io::Cursor;
        let mut buf = Cursor::new(Vec::new());
        let img = image::RgbaImage::from_pixel(1, 1, image::Rgba([255, 0, 0, 255]));
        image::DynamicImage::ImageRgba8(img)
            .write_to(&mut buf, image::ImageFormat::Png)
            .unwrap();
        base64::engine::general_purpose::STANDARD.encode(buf.into_inner())
    }
}
