// SPDX-License-Identifier: GPL-2.0-or-later
//! A tiny resolution-independent vector scene.
//!
//! Every renderer — SVG, PDF, EPS and (via SVG) the rasterisers — consumes this
//! same structure, which is why they agree pixel for pixel. Gradients are
//! already resolved to flat colours by the layout stage, so a backend only ever
//! has to fill a path with one solid colour, draw an image, or set some text.

use crate::color::{Paint, Rgba};

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Point {
    pub x: f64,
    pub y: f64,
}

pub const fn pt(x: f64, y: f64) -> Point {
    Point { x, y }
}

/// One segment of a subpath, always relative to the current point.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Seg {
    Line(Point),
    /// Cubic Bézier: two control points then the end point.
    Cubic(Point, Point, Point),
}

#[derive(Debug, Clone, PartialEq)]
pub struct SubPath {
    pub start: Point,
    pub segs: Vec<Seg>,
    pub closed: bool,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Path {
    pub subpaths: Vec<SubPath>,
}

/// Circular-arc control-point ratio: a cubic with handles at `KAPPA * r`
/// approximates a quarter circle to within 0.02%.
const KAPPA: f64 = 0.552_284_749_830_793_4;

impl Path {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn is_empty(&self) -> bool {
        self.subpaths.is_empty()
    }

    pub fn push(&mut self, sp: SubPath) {
        self.subpaths.push(sp);
    }

    pub fn extend(&mut self, other: Path) {
        self.subpaths.extend(other.subpaths);
    }

    /// Axis-aligned rectangle.
    pub fn rect(x: f64, y: f64, w: f64, h: f64) -> Path {
        Path {
            subpaths: vec![SubPath {
                start: pt(x, y),
                segs: vec![
                    Seg::Line(pt(x + w, y)),
                    Seg::Line(pt(x + w, y + h)),
                    Seg::Line(pt(x, y + h)),
                ],
                closed: true,
            }],
        }
    }

    /// Rectangle with independent corner radii, clockwise from the top-left.
    pub fn rounded_rect(x: f64, y: f64, w: f64, h: f64, radii: [f64; 4]) -> Path {
        let max_r = (w.min(h)) / 2.0;
        let [tl, tr, br, bl] = radii.map(|r| r.clamp(0.0, max_r));
        if tl <= 0.0 && tr <= 0.0 && br <= 0.0 && bl <= 0.0 {
            return Path::rect(x, y, w, h);
        }
        let (x1, y1) = (x + w, y + h);
        let k = KAPPA;
        let mut segs = Vec::with_capacity(8);

        // Top edge, then the top-right corner.
        segs.push(Seg::Line(pt(x1 - tr, y)));
        if tr > 0.0 {
            segs.push(Seg::Cubic(
                pt(x1 - tr + tr * k, y),
                pt(x1, y + tr - tr * k),
                pt(x1, y + tr),
            ));
        }
        segs.push(Seg::Line(pt(x1, y1 - br)));
        if br > 0.0 {
            segs.push(Seg::Cubic(
                pt(x1, y1 - br + br * k),
                pt(x1 - br + br * k, y1),
                pt(x1 - br, y1),
            ));
        }
        segs.push(Seg::Line(pt(x + bl, y1)));
        if bl > 0.0 {
            segs.push(Seg::Cubic(
                pt(x + bl - bl * k, y1),
                pt(x, y1 - bl + bl * k),
                pt(x, y1 - bl),
            ));
        }
        segs.push(Seg::Line(pt(x, y + tl)));
        if tl > 0.0 {
            segs.push(Seg::Cubic(
                pt(x, y + tl - tl * k),
                pt(x + tl - tl * k, y),
                pt(x + tl, y),
            ));
        }

        Path {
            subpaths: vec![SubPath {
                start: pt(x + tl, y),
                segs,
                closed: true,
            }],
        }
    }

    /// Ellipse inscribed in the given box.
    pub fn ellipse(cx: f64, cy: f64, rx: f64, ry: f64) -> Path {
        Self::superellipse(cx, cy, rx, ry, KAPPA)
    }

    /// Superellipse-ish shape. `k` is the Bézier handle ratio: [`KAPPA`] gives
    /// a true ellipse, larger values approach a square.
    pub fn superellipse(cx: f64, cy: f64, rx: f64, ry: f64, k: f64) -> Path {
        let (ox, oy) = (rx * k, ry * k);
        Path {
            subpaths: vec![SubPath {
                start: pt(cx, cy - ry),
                segs: vec![
                    Seg::Cubic(pt(cx + ox, cy - ry), pt(cx + rx, cy - oy), pt(cx + rx, cy)),
                    Seg::Cubic(pt(cx + rx, cy + oy), pt(cx + ox, cy + ry), pt(cx, cy + ry)),
                    Seg::Cubic(pt(cx - ox, cy + ry), pt(cx - rx, cy + oy), pt(cx - rx, cy)),
                    Seg::Cubic(pt(cx - rx, cy - oy), pt(cx - ox, cy - ry), pt(cx, cy - ry)),
                ],
                closed: true,
            }],
        }
    }

    /// Closed polygon through `points`.
    pub fn polygon(points: &[Point]) -> Path {
        if points.len() < 3 {
            return Path::new();
        }
        Path {
            subpaths: vec![SubPath {
                start: points[0],
                segs: points[1..].iter().copied().map(Seg::Line).collect(),
                closed: true,
            }],
        }
    }

    /// `n`-pointed star inscribed in `outer`, with valleys at `inner`.
    pub fn star(cx: f64, cy: f64, outer: f64, inner: f64, n: usize) -> Path {
        let n = n.max(3);
        let mut points = Vec::with_capacity(n * 2);
        for i in 0..n * 2 {
            let r = if i % 2 == 0 { outer } else { inner };
            // Start at the top so the star sits upright.
            let a = std::f64::consts::PI * (i as f64) / (n as f64) - std::f64::consts::FRAC_PI_2;
            points.push(pt(cx + r * a.cos(), cy + r * a.sin()));
        }
        Path::polygon(&points)
    }

    /// Plus sign centred in the box, with arms `thickness` wide.
    pub fn cross(cx: f64, cy: f64, half: f64, thickness: f64) -> Path {
        let t = (thickness / 2.0).clamp(0.01, half);
        Path::polygon(&[
            pt(cx - t, cy - half),
            pt(cx + t, cy - half),
            pt(cx + t, cy - t),
            pt(cx + half, cy - t),
            pt(cx + half, cy + t),
            pt(cx + t, cy + t),
            pt(cx + t, cy + half),
            pt(cx - t, cy + half),
            pt(cx - t, cy + t),
            pt(cx - half, cy + t),
            pt(cx - half, cy - t),
            pt(cx - t, cy - t),
        ])
    }

    /// Axis-aligned bounding box as `(min_x, min_y, max_x, max_y)`.
    ///
    /// Control points are included, so the box is conservative — fine for the
    /// uses here (deciding whether a path is on-canvas), not for tight fitting.
    pub fn bounds(&self) -> Option<(f64, f64, f64, f64)> {
        let mut b: Option<(f64, f64, f64, f64)> = None;
        let mut add = |p: Point| {
            b = Some(match b {
                None => (p.x, p.y, p.x, p.y),
                Some((x0, y0, x1, y1)) => (x0.min(p.x), y0.min(p.y), x1.max(p.x), y1.max(p.y)),
            });
        };
        for sp in &self.subpaths {
            add(sp.start);
            for seg in &sp.segs {
                match seg {
                    Seg::Line(p) => add(*p),
                    Seg::Cubic(c1, c2, p) => {
                        add(*c1);
                        add(*c2);
                        add(*p);
                    }
                }
            }
        }
        b
    }

    /// Reverse the winding direction of every subpath.
    ///
    /// Under the non-zero fill rule — which SVG, PDF, PostScript and tiny-skia
    /// all default to — a subpath wound opposite to the one enclosing it
    /// becomes a hole. That is how ring shapes are built here.
    pub fn reversed(&self) -> Path {
        let mut out = Path::new();
        for sp in &self.subpaths {
            // Walk the on-curve points forwards, then emit them backwards,
            // swapping each cubic's control points as we go.
            let mut on_curve = vec![sp.start];
            for seg in &sp.segs {
                on_curve.push(match seg {
                    Seg::Line(p) | Seg::Cubic(_, _, p) => *p,
                });
            }
            let last = *on_curve.last().unwrap_or(&sp.start);
            let mut segs = Vec::with_capacity(sp.segs.len());
            for (i, seg) in sp.segs.iter().enumerate().rev() {
                let target = on_curve[i];
                segs.push(match seg {
                    Seg::Line(_) => Seg::Line(target),
                    Seg::Cubic(c1, c2, _) => Seg::Cubic(*c2, *c1, target),
                });
            }
            out.push(SubPath {
                start: last,
                segs,
                closed: sp.closed,
            });
        }
        out
    }

    /// Translate every point by `(dx, dy)`.
    pub fn translated(mut self, dx: f64, dy: f64) -> Path {
        let mv = |p: &mut Point| {
            p.x += dx;
            p.y += dy;
        };
        for sp in &mut self.subpaths {
            mv(&mut sp.start);
            for seg in &mut sp.segs {
                match seg {
                    Seg::Line(p) => mv(p),
                    Seg::Cubic(a, b, c) => {
                        mv(a);
                        mv(b);
                        mv(c);
                    }
                }
            }
        }
        self
    }
}

/// Horizontal alignment of a text item relative to its anchor point.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TextAnchor {
    Start,
    Middle,
    End,
}

/// A decoded raster image ready for embedding.
#[derive(Debug, Clone)]
pub struct RasterImage {
    pub width: u32,
    pub height: u32,
    /// Row-major RGBA8, `width * height * 4` bytes.
    pub rgba: Vec<u8>,
}

#[derive(Debug, Clone)]
pub enum Item {
    /// Fill a path with a flat colour using the non-zero winding rule.
    Fill { path: Path, color: Rgba },
    /// Stroke a path with a flat colour.
    Stroke { path: Path, color: Rgba, width: f64 },
    /// Draw an image into the given box, optionally clipped.
    Image {
        x: f64,
        y: f64,
        w: f64,
        h: f64,
        image: RasterImage,
        clip: Option<Path>,
    },
    /// A single line of text. `y` is the baseline.
    Text {
        x: f64,
        y: f64,
        text: String,
        family: String,
        size: f64,
        bold: bool,
        anchor: TextAnchor,
        color: Rgba,
        letter_spacing: f64,
    },
}

/// A complete drawing in output units, origin top-left, y growing downwards.
#[derive(Debug, Clone)]
pub struct Scene {
    /// Final canvas size, after [`Scene::transform`] is applied.
    pub width: f64,
    pub height: f64,
    /// Painted first, edge to edge, in *canvas* space — so a background
    /// gradient keeps its orientation regardless of symbol rotation. Kept as a
    /// [`Paint`] rather than pre-quantised because it is genuinely smooth.
    pub background: Option<Paint>,
    /// Affine `[a, b, c, d, e, f]` applied to every item:
    /// `x' = a·x + c·y + e`, `y' = b·x + d·y + f`. Used for rotation.
    pub transform: Option<[f64; 6]>,
    pub items: Vec<Item>,
}

impl Scene {
    pub fn new(width: f64, height: f64) -> Self {
        Self {
            width,
            height,
            background: None,
            transform: None,
            items: Vec::new(),
        }
    }

    pub fn push(&mut self, item: Item) {
        self.items.push(item);
    }

    pub fn fill(&mut self, path: Path, color: Rgba) {
        if color.is_transparent() || path.is_empty() {
            return;
        }
        self.items.push(Item::Fill { path, color });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn approx(a: f64, b: f64) -> bool {
        (a - b).abs() < 1e-9
    }

    #[test]
    fn rect_bounds_are_exact() {
        let b = Path::rect(10.0, 20.0, 30.0, 40.0).bounds().unwrap();
        assert!(approx(b.0, 10.0) && approx(b.1, 20.0));
        assert!(approx(b.2, 40.0) && approx(b.3, 60.0));
    }

    #[test]
    fn rounded_rect_with_zero_radius_is_a_plain_rect() {
        assert_eq!(
            Path::rounded_rect(0.0, 0.0, 10.0, 10.0, [0.0; 4]),
            Path::rect(0.0, 0.0, 10.0, 10.0)
        );
    }

    #[test]
    fn rounded_rect_clamps_radius_to_half_the_shortest_side() {
        let p = Path::rounded_rect(0.0, 0.0, 10.0, 4.0, [99.0; 4]);
        let b = p.bounds().unwrap();
        // Clamping must not push any geometry outside the box.
        assert!(b.0 >= -1e-9 && b.1 >= -1e-9);
        assert!(b.2 <= 10.0 + 1e-9 && b.3 <= 4.0 + 1e-9);
    }

    #[test]
    fn every_shape_stays_within_its_declared_box() {
        let shapes = [
            Path::ellipse(5.0, 5.0, 5.0, 5.0),
            Path::superellipse(5.0, 5.0, 5.0, 5.0, 0.85),
            Path::star(5.0, 5.0, 5.0, 2.0, 5),
            Path::cross(5.0, 5.0, 5.0, 3.0),
            Path::polygon(&[pt(0.0, 5.0), pt(5.0, 0.0), pt(10.0, 5.0), pt(5.0, 10.0)]),
        ];
        for (i, s) in shapes.iter().enumerate() {
            let b = s.bounds().unwrap();
            assert!(
                b.0 >= -1e-9 && b.1 >= -1e-9 && b.2 <= 10.0 + 1e-9 && b.3 <= 10.0 + 1e-9,
                "shape {i} escaped its box: {b:?}"
            );
        }
    }

    #[test]
    fn ellipse_is_closed_and_has_four_arcs() {
        let p = Path::ellipse(0.0, 0.0, 1.0, 1.0);
        assert_eq!(p.subpaths.len(), 1);
        assert!(p.subpaths[0].closed);
        assert_eq!(p.subpaths[0].segs.len(), 4);
    }

    #[test]
    fn polygon_needs_at_least_three_points() {
        assert!(Path::polygon(&[pt(0.0, 0.0), pt(1.0, 1.0)]).is_empty());
        assert!(!Path::polygon(&[pt(0.0, 0.0), pt(1.0, 0.0), pt(0.0, 1.0)]).is_empty());
    }

    #[test]
    fn translation_shifts_bounds_without_resizing() {
        let p = Path::rounded_rect(0.0, 0.0, 8.0, 8.0, [2.0; 4]);
        let before = p.bounds().unwrap();
        let after = p.translated(3.0, -4.0).bounds().unwrap();
        assert!(approx(after.0, before.0 + 3.0));
        assert!(approx(after.1, before.1 - 4.0));
        assert!(approx(after.2 - after.0, before.2 - before.0));
    }

    #[test]
    fn transparent_fills_are_dropped() {
        let mut s = Scene::new(10.0, 10.0);
        s.fill(Path::rect(0.0, 0.0, 1.0, 1.0), crate::color::TRANSPARENT);
        s.fill(Path::rect(0.0, 0.0, 1.0, 1.0), crate::color::BLACK);
        assert_eq!(s.items.len(), 1);
    }

    #[test]
    fn reversing_preserves_geometry_but_flips_direction() {
        let p = Path::rect(0.0, 0.0, 10.0, 6.0);
        let r = p.reversed();
        assert_eq!(p.bounds(), r.bounds());
        assert_eq!(p.subpaths[0].segs.len(), r.subpaths[0].segs.len());
        // The forward path starts top-left and turns right; the reverse starts
        // at the last on-curve point instead.
        assert_eq!(p.subpaths[0].start, pt(0.0, 0.0));
        assert_eq!(r.subpaths[0].start, pt(0.0, 6.0));
    }

    #[test]
    fn reversing_twice_is_the_identity_for_bounds_and_length() {
        let p = Path::rounded_rect(1.0, 2.0, 9.0, 7.0, [1.0, 2.0, 0.0, 3.0]);
        let back = p.reversed().reversed();
        assert_eq!(p.bounds(), back.bounds());
        assert_eq!(p.subpaths[0].segs.len(), back.subpaths[0].segs.len());
    }

    #[test]
    fn star_alternates_outer_and_inner_radii() {
        let p = Path::star(0.0, 0.0, 10.0, 4.0, 5);
        let sp = &p.subpaths[0];
        let radius = |pnt: Point| (pnt.x * pnt.x + pnt.y * pnt.y).sqrt();
        assert!(approx(radius(sp.start), 10.0));
        let second = match sp.segs[0] {
            Seg::Line(p) => p,
            _ => panic!("star should be all lines"),
        };
        assert!(approx(radius(second), 4.0));
        assert_eq!(sp.segs.len(), 9); // 10 points, minus the implicit start
    }
}
