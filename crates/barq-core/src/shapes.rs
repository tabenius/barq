// SPDX-License-Identifier: GPL-2.0-or-later
//! Module and finder-pattern geometry.
//!
//! Everything here maps a cell in the module grid onto a [`Path`] in output
//! units. Shapes never leave their cell, which is what keeps a styled symbol
//! scannable: the decoder samples the cell centre, and the centre is always
//! covered.

use crate::scene::{pt, Path};
use crate::style::{FinderShape, ModuleShape};

/// Which of a module's four orthogonal neighbours are also dark.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Neighbours {
    pub north: bool,
    pub east: bool,
    pub south: bool,
    pub west: bool,
}

/// Superellipse handle ratio for [`ModuleShape::Squircle`] — between a circle
/// (0.552) and a square (1.0).
const SQUIRCLE_K: f64 = 0.86;

/// Geometry for one dark module.
///
/// `x`/`y` is the cell's top-left corner and `cell` its side length, both in
/// output units. `gap` is the fraction of the cell to inset on each side, and
/// `radius` the corner radius as a fraction of the (inset) cell.
pub fn module_path(
    shape: ModuleShape,
    x: f64,
    y: f64,
    cell: f64,
    gap: f64,
    radius: f64,
    nb: Neighbours,
) -> Path {
    // Insetting by half the gap on each side keeps the module centred.
    let inset = cell * gap.clamp(0.0, 0.45) / 2.0;
    let (px, py) = (x + inset, y + inset);
    let size = (cell - inset * 2.0).max(0.0);
    if size <= 0.0 {
        return Path::new();
    }
    let half = size / 2.0;
    let (cx, cy) = (px + half, py + half);
    let r = (size * radius.clamp(0.0, 0.5)).min(half);

    match shape {
        ModuleShape::Square | ModuleShape::Horizontal | ModuleShape::Vertical => {
            // Horizontal/Vertical are assembled from runs by the layout stage;
            // if one reaches here it is an isolated module, so draw it plain.
            Path::rect(px, py, size, size)
        }
        ModuleShape::Rounded => Path::rounded_rect(px, py, size, size, [r; 4]),
        ModuleShape::Circle => Path::ellipse(cx, cy, half, half),
        ModuleShape::Dot => Path::ellipse(cx, cy, half * 0.74, half * 0.74),
        ModuleShape::Diamond => {
            Path::polygon(&[pt(cx, py), pt(px + size, cy), pt(cx, py + size), pt(px, cy)])
        }
        ModuleShape::Squircle => Path::superellipse(cx, cy, half, half, SQUIRCLE_K),
        ModuleShape::Cross => Path::cross(cx, cy, half, size * 0.44),
        ModuleShape::Star => Path::star(cx, cy, half, half * 0.45, 5),
        ModuleShape::Fluid => {
            // Round only the corners with no dark neighbour on either side, so
            // adjacent modules meet along a straight shared edge and runs read
            // as one continuous ribbon.
            let corner = |a: bool, b: bool| if a || b { 0.0 } else { half };
            Path::rounded_rect(
                px,
                py,
                size,
                size,
                [
                    corner(nb.north, nb.west),
                    corner(nb.north, nb.east),
                    corner(nb.south, nb.east),
                    corner(nb.south, nb.west),
                ],
            )
        }
    }
}

/// A capsule covering a run of `len` modules starting at `(x, y)`.
///
/// Used by [`ModuleShape::Horizontal`] and [`ModuleShape::Vertical`], where
/// merging the run into one shape is the whole point.
pub fn run_path(
    x: f64,
    y: f64,
    cell: f64,
    len: u32,
    vertical: bool,
    gap: f64,
    radius: f64,
) -> Path {
    let inset = cell * gap.clamp(0.0, 0.45) / 2.0;
    let long = cell * len as f64 - inset * 2.0;
    let short = cell - inset * 2.0;
    if long <= 0.0 || short <= 0.0 {
        return Path::new();
    }
    let (w, h) = if vertical {
        (short, long)
    } else {
        (long, short)
    };
    let r = (short * radius.clamp(0.0, 0.5) * 2.0).min(short / 2.0);
    Path::rounded_rect(x + inset, y + inset, w, h, [r; 4])
}

/// The three QR position-detection patterns, as `(col, row)` of their 7×7
/// top-left corner in module coordinates.
pub fn finder_origins(width: u32, height: u32) -> Vec<(u32, u32)> {
    if width < 21 || height < 21 {
        return Vec::new();
    }
    vec![(0, 0), (width - 7, 0), (0, height - 7)]
}

/// Outer ring and inner pupil of one 7×7 finder pattern.
///
/// The ring is an annulus built from an outer shape plus a reverse-wound inner
/// shape, so a single non-zero fill leaves the gap open and whatever is behind
/// shows through.
pub fn finder_paths(
    shape: FinderShape,
    module_shape: ModuleShape,
    ox: f64,
    oy: f64,
    cell: f64,
    radius: f64,
) -> (Path, Path) {
    let shape = resolve_finder_shape(shape, module_shape);
    let size = cell * 7.0;

    // Outer 7×7, the 5×5 hole inside it, and the 3×3 pupil.
    let outer = eye_shape(shape, ox, oy, size, radius);
    let hole = eye_shape(shape, ox + cell, oy + cell, cell * 5.0, radius);
    let pupil = eye_shape(shape, ox + cell * 2.0, oy + cell * 2.0, cell * 3.0, radius);

    let mut ring = outer;
    ring.extend(hole.reversed());
    (ring, pupil)
}

fn eye_shape(shape: FinderShape, x: f64, y: f64, size: f64, radius: f64) -> Path {
    let half = size / 2.0;
    match shape {
        FinderShape::Square | FinderShape::Match => Path::rect(x, y, size, size),
        FinderShape::Rounded => {
            let r = (size * radius.clamp(0.0, 0.5)).min(half);
            Path::rounded_rect(x, y, size, size, [r; 4])
        }
        FinderShape::Circle => Path::ellipse(x + half, y + half, half, half),
        // Two opposite corners fully rounded, two left square.
        FinderShape::Leaf => Path::rounded_rect(x, y, size, size, [half, 0.0, half, 0.0]),
    }
}

/// [`FinderShape::Match`] inherits whatever the module shape implies.
pub fn resolve_finder_shape(shape: FinderShape, module: ModuleShape) -> FinderShape {
    if shape != FinderShape::Match {
        return shape;
    }
    match module {
        ModuleShape::Circle | ModuleShape::Dot => FinderShape::Circle,
        ModuleShape::Rounded
        | ModuleShape::Squircle
        | ModuleShape::Fluid
        | ModuleShape::Horizontal
        | ModuleShape::Vertical => FinderShape::Rounded,
        _ => FinderShape::Square,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const CELL: f64 = 10.0;

    fn bounds_of(shape: ModuleShape) -> (f64, f64, f64, f64) {
        module_path(shape, 0.0, 0.0, CELL, 0.0, 0.25, Neighbours::default())
            .bounds()
            .expect("shape produced no geometry")
    }

    const ALL_SHAPES: &[ModuleShape] = &[
        ModuleShape::Square,
        ModuleShape::Rounded,
        ModuleShape::Circle,
        ModuleShape::Dot,
        ModuleShape::Diamond,
        ModuleShape::Squircle,
        ModuleShape::Cross,
        ModuleShape::Star,
        ModuleShape::Fluid,
        ModuleShape::Horizontal,
        ModuleShape::Vertical,
    ];

    #[test]
    fn no_module_shape_escapes_its_cell() {
        for shape in ALL_SHAPES {
            let (x0, y0, x1, y1) = bounds_of(*shape);
            assert!(
                x0 >= -1e-9 && y0 >= -1e-9 && x1 <= CELL + 1e-9 && y1 <= CELL + 1e-9,
                "{shape:?} escaped its cell: {:?}",
                (x0, y0, x1, y1)
            );
        }
    }

    #[test]
    fn every_module_shape_covers_the_cell_centre() {
        // Decoders sample the middle of a module, so any shape that missed the
        // centre would be unscannable no matter how pretty.
        for shape in ALL_SHAPES {
            let (x0, y0, x1, y1) = bounds_of(*shape);
            let (cx, cy) = (CELL / 2.0, CELL / 2.0);
            assert!(
                x0 < cx && x1 > cx && y0 < cy && y1 > cy,
                "{shape:?} does not span the cell centre"
            );
        }
    }

    #[test]
    fn a_gap_scales_every_shape_about_the_cell_centre() {
        // A gap must shrink the shape uniformly towards the middle of the cell,
        // never shift it — a shape drawn off-centre samples wrong.
        // Bounds are not tested for symmetry directly because some shapes (the
        // five-pointed star) legitimately have an asymmetric bounding box.
        const GAP: f64 = 0.2;
        let centre = CELL / 2.0;
        for shape in ALL_SHAPES {
            let full = module_path(*shape, 0.0, 0.0, CELL, 0.0, 0.25, Neighbours::default())
                .bounds()
                .unwrap();
            let inset = module_path(*shape, 0.0, 0.0, CELL, GAP, 0.25, Neighbours::default())
                .bounds()
                .unwrap();
            for (a, b) in [
                (full.0, inset.0),
                (full.1, inset.1),
                (full.2, inset.2),
                (full.3, inset.3),
            ] {
                let expected = centre + (a - centre) * (1.0 - GAP);
                assert!(
                    (b - expected).abs() < 1e-9,
                    "{shape:?}: bound {a} became {b}, expected {expected}"
                );
            }
            assert!(
                inset.0 > 0.5 && inset.1 > 0.5,
                "{shape:?} was not inset at all"
            );
        }
    }

    #[test]
    fn a_gap_of_one_still_leaves_geometry() {
        // The clamp inside module_path must stop a degenerate empty shape.
        for shape in ALL_SHAPES {
            let p = module_path(*shape, 0.0, 0.0, CELL, 1.0, 0.25, Neighbours::default());
            assert!(!p.is_empty(), "{shape:?} vanished at gap=1.0");
        }
    }

    #[test]
    fn fluid_rounds_only_corners_with_no_neighbour() {
        let isolated = module_path(
            ModuleShape::Fluid,
            0.0,
            0.0,
            CELL,
            0.0,
            0.5,
            Neighbours::default(),
        );
        // All four corners rounded collapses the square into a circle-like blob
        // of four arcs plus the connecting lines.
        let surrounded = module_path(
            ModuleShape::Fluid,
            0.0,
            0.0,
            CELL,
            0.0,
            0.5,
            Neighbours {
                north: true,
                east: true,
                south: true,
                west: true,
            },
        );
        assert_eq!(surrounded, Path::rect(0.0, 0.0, CELL, CELL));
        assert_ne!(isolated, surrounded);
    }

    #[test]
    fn horizontal_runs_span_their_whole_length() {
        let p = run_path(0.0, 0.0, CELL, 4, false, 0.0, 0.5);
        let (x0, y0, x1, y1) = p.bounds().unwrap();
        assert!((x1 - x0 - 4.0 * CELL).abs() < 1e-9);
        assert!((y1 - y0 - CELL).abs() < 1e-9);
    }

    #[test]
    fn vertical_runs_are_the_transpose_of_horizontal_ones() {
        let h = run_path(0.0, 0.0, CELL, 5, false, 0.0, 0.3)
            .bounds()
            .unwrap();
        let v = run_path(0.0, 0.0, CELL, 5, true, 0.0, 0.3)
            .bounds()
            .unwrap();
        assert!((h.2 - h.0 - (v.3 - v.1)).abs() < 1e-9);
        assert!((h.3 - h.1 - (v.2 - v.0)).abs() < 1e-9);
    }

    #[test]
    fn finder_origins_land_on_the_three_qr_corners() {
        assert_eq!(finder_origins(25, 25), vec![(0, 0), (18, 0), (0, 18)]);
        // Below QR's minimum version there are no finders to style.
        assert!(finder_origins(12, 12).is_empty());
    }

    #[test]
    fn finder_ring_is_an_annulus_and_the_pupil_sits_inside_it() {
        let (ring, pupil) = finder_paths(
            FinderShape::Square,
            ModuleShape::Square,
            0.0,
            0.0,
            CELL,
            0.3,
        );
        // Outer shape plus reverse-wound hole.
        assert_eq!(ring.subpaths.len(), 2);
        let rb = ring.bounds().unwrap();
        assert!((rb.2 - rb.0 - 7.0 * CELL).abs() < 1e-9);

        let pb = pupil.bounds().unwrap();
        assert!((pb.2 - pb.0 - 3.0 * CELL).abs() < 1e-9);
        assert!(pb.0 >= rb.0 && pb.2 <= rb.2 && pb.1 >= rb.1 && pb.3 <= rb.3);
    }

    #[test]
    fn match_finder_shape_follows_the_module_shape() {
        assert_eq!(
            resolve_finder_shape(FinderShape::Match, ModuleShape::Circle),
            FinderShape::Circle
        );
        assert_eq!(
            resolve_finder_shape(FinderShape::Match, ModuleShape::Fluid),
            FinderShape::Rounded
        );
        assert_eq!(
            resolve_finder_shape(FinderShape::Match, ModuleShape::Star),
            FinderShape::Square
        );
        // An explicit choice always wins.
        assert_eq!(
            resolve_finder_shape(FinderShape::Leaf, ModuleShape::Circle),
            FinderShape::Leaf
        );
    }
}
