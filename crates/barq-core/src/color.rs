// SPDX-License-Identifier: GPL-2.0-or-later
//! Colour parsing and paint evaluation.
//!
//! Paints are resolved to a flat [`Rgba`] *per module* by [`Paint::sample`].
//! Doing gradient evaluation at module granularity — rather than emitting
//! gradient definitions — is what lets SVG, PNG, PDF and EPS agree pixel for
//! pixel: every backend only ever has to fill a shape with one solid colour.

use crate::error::{BarqError, Result};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Rgba {
    pub r: u8,
    pub g: u8,
    pub b: u8,
    pub a: u8,
}

pub const BLACK: Rgba = Rgba::rgb(0, 0, 0);
pub const WHITE: Rgba = Rgba::rgb(255, 255, 255);
pub const TRANSPARENT: Rgba = Rgba {
    r: 0,
    g: 0,
    b: 0,
    a: 0,
};

impl Rgba {
    pub const fn rgb(r: u8, g: u8, b: u8) -> Self {
        Self { r, g, b, a: 255 }
    }

    // `Rgba::rgba(..)` reads better at every call site than the alternatives
    // clippy suggests, and pairs with `Rgba::rgb`.
    #[allow(clippy::self_named_constructors)]
    pub const fn rgba(r: u8, g: u8, b: u8, a: u8) -> Self {
        Self { r, g, b, a }
    }

    pub fn is_transparent(&self) -> bool {
        self.a == 0
    }

    pub fn is_opaque(&self) -> bool {
        self.a == 255
    }

    /// `#rrggbb`, or `#rrggbbaa` when the colour carries alpha.
    pub fn to_hex(&self) -> String {
        if self.is_opaque() {
            format!("#{:02x}{:02x}{:02x}", self.r, self.g, self.b)
        } else {
            format!("#{:02x}{:02x}{:02x}{:02x}", self.r, self.g, self.b, self.a)
        }
    }

    /// `#rrggbb` only — for backends with no alpha channel, paired with
    /// [`Rgba::over`] to flatten transparency first.
    pub fn to_hex_rgb(&self) -> String {
        format!("#{:02x}{:02x}{:02x}", self.r, self.g, self.b)
    }

    pub fn to_rgb_f64(&self) -> [f64; 3] {
        [
            self.r as f64 / 255.0,
            self.g as f64 / 255.0,
            self.b as f64 / 255.0,
        ]
    }

    /// Source-over composite of `self` onto an opaque `bg`.
    pub fn over(&self, bg: Rgba) -> Rgba {
        if self.is_opaque() {
            return *self;
        }
        let a = self.a as f32 / 255.0;
        let mix = |f: u8, b: u8| {
            (f as f32 * a + b as f32 * (1.0 - a))
                .round()
                .clamp(0.0, 255.0) as u8
        };
        Rgba::rgba(mix(self.r, bg.r), mix(self.g, bg.g), mix(self.b, bg.b), 255)
    }

    pub fn lerp(&self, other: Rgba, t: f32) -> Rgba {
        let t = t.clamp(0.0, 1.0);
        let m = |a: u8, b: u8| {
            (a as f32 + (b as f32 - a as f32) * t)
                .round()
                .clamp(0.0, 255.0) as u8
        };
        Rgba::rgba(
            m(self.r, other.r),
            m(self.g, other.g),
            m(self.b, other.b),
            m(self.a, other.a),
        )
    }

    /// Relative luminance per WCAG 2.x, used for the contrast check.
    pub fn relative_luminance(&self) -> f64 {
        let lin = |c: u8| {
            let s = c as f64 / 255.0;
            if s <= 0.04045 {
                s / 12.92
            } else {
                ((s + 0.055) / 1.055).powf(2.4)
            }
        };
        0.2126 * lin(self.r) + 0.7152 * lin(self.g) + 0.0722 * lin(self.b)
    }

    /// WCAG contrast ratio, 1.0 (identical) .. 21.0 (black on white).
    pub fn contrast_ratio(&self, other: Rgba) -> f64 {
        let (a, b) = (self.relative_luminance(), other.relative_luminance());
        let (hi, lo) = if a > b { (a, b) } else { (b, a) };
        (hi + 0.05) / (lo + 0.05)
    }
}

impl Default for Rgba {
    fn default() -> Self {
        BLACK
    }
}

/// Accepts `#rgb`, `#rgba`, `#rrggbb`, `#rrggbbaa`, `rgb()`, `rgba()`,
/// `transparent` and the CSS basic + extended colour names listed in
/// [`NAMED_COLORS`].
pub fn parse_color(s: &str) -> Result<Rgba> {
    let t = s.trim();
    if t.is_empty() {
        return Err(BarqError::invalid("empty colour"));
    }
    let lower = t.to_ascii_lowercase();

    if lower == "transparent" || lower == "none" {
        return Ok(TRANSPARENT);
    }

    if let Some(hex) = lower.strip_prefix('#') {
        return parse_hex(hex).ok_or_else(|| BarqError::invalid(format!("bad hex colour `{t}`")));
    }

    if let Some(rest) = lower
        .strip_prefix("rgba(")
        .or_else(|| lower.strip_prefix("rgb("))
    {
        let rest = rest
            .strip_suffix(')')
            .ok_or_else(|| BarqError::invalid(format!("unterminated colour `{t}`")))?;
        let parts: Vec<&str> = rest
            .split([',', '/', ' '])
            .filter(|p| !p.is_empty())
            .collect();
        if parts.len() < 3 || parts.len() > 4 {
            return Err(BarqError::invalid(format!("bad rgb() colour `{t}`")));
        }
        let chan = |p: &str| -> Result<u8> {
            let p = p.trim();
            let v = if let Some(pct) = p.strip_suffix('%') {
                pct.parse::<f32>()
                    .map_err(|_| BarqError::invalid(format!("bad channel `{p}`")))?
                    / 100.0
                    * 255.0
            } else {
                p.parse::<f32>()
                    .map_err(|_| BarqError::invalid(format!("bad channel `{p}`")))?
            };
            Ok(v.round().clamp(0.0, 255.0) as u8)
        };
        let r = chan(parts[0])?;
        let g = chan(parts[1])?;
        let b = chan(parts[2])?;
        let a = match parts.get(3) {
            Some(p) => {
                let p = p.trim();
                let v = if let Some(pct) = p.strip_suffix('%') {
                    pct.parse::<f32>()
                        .map_err(|_| BarqError::invalid(format!("bad alpha `{p}`")))?
                        / 100.0
                } else {
                    p.parse::<f32>()
                        .map_err(|_| BarqError::invalid(format!("bad alpha `{p}`")))?
                };
                (v * 255.0).round().clamp(0.0, 255.0) as u8
            }
            None => 255,
        };
        return Ok(Rgba::rgba(r, g, b, a));
    }

    // Bare hex without `#` is a common shorthand in CLI flags.
    if matches!(lower.len(), 3 | 6 | 8) && lower.chars().all(|c| c.is_ascii_hexdigit()) {
        if let Some(c) = parse_hex(&lower) {
            return Ok(c);
        }
    }

    NAMED_COLORS
        .iter()
        .find(|(name, _)| *name == lower)
        .map(|(_, c)| *c)
        .ok_or_else(|| BarqError::invalid(format!("unknown colour `{t}`")))
}

fn parse_hex(hex: &str) -> Option<Rgba> {
    let h = hex.trim();
    if !h.chars().all(|c| c.is_ascii_hexdigit()) {
        return None;
    }
    let d = |i: usize| u8::from_str_radix(&h[i..i + 1], 16).ok();
    let p = |i: usize| u8::from_str_radix(&h[i..i + 2], 16).ok();
    match h.len() {
        3 => Some(Rgba::rgb(d(0)? * 17, d(1)? * 17, d(2)? * 17)),
        4 => Some(Rgba::rgba(d(0)? * 17, d(1)? * 17, d(2)? * 17, d(3)? * 17)),
        6 => Some(Rgba::rgb(p(0)?, p(2)?, p(4)?)),
        8 => Some(Rgba::rgba(p(0)?, p(2)?, p(4)?, p(6)?)),
        _ => None,
    }
}

/// A colour stop at normalised offset `at` in `0.0..=1.0`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Stop {
    pub at: f32,
    pub color: Rgba,
}

/// How a region is filled.
///
/// Serialises as a tagged union so JSON callers write
/// `{"type":"linear","angle":45,"stops":[...]}`.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Paint {
    Solid {
        color: Rgba,
    },
    /// `angle` in degrees, clockwise from "left to right".
    Linear {
        #[serde(default = "default_angle")]
        angle: f32,
        stops: Vec<Stop>,
    },
    /// Centre and radius are fractions of the bounding box.
    Radial {
        #[serde(default = "half")]
        cx: f32,
        #[serde(default = "half")]
        cy: f32,
        #[serde(default = "one")]
        radius: f32,
        stops: Vec<Stop>,
    },
    /// Hue sweep around a centre; `stops` are sampled by angle.
    Conic {
        #[serde(default = "half")]
        cx: f32,
        #[serde(default = "half")]
        cy: f32,
        #[serde(default)]
        rotation: f32,
        stops: Vec<Stop>,
    },
}

fn default_angle() -> f32 {
    45.0
}
fn half() -> f32 {
    0.5
}
fn one() -> f32 {
    1.0
}

impl Paint {
    pub fn solid(color: Rgba) -> Self {
        Paint::Solid { color }
    }

    pub fn is_fully_transparent(&self) -> bool {
        match self {
            Paint::Solid { color } => color.is_transparent(),
            Paint::Linear { stops, .. }
            | Paint::Radial { stops, .. }
            | Paint::Conic { stops, .. } => {
                stops.is_empty() || stops.iter().all(|s| s.color.is_transparent())
            }
        }
    }

    /// Colour at normalised position `(u, v)` within the paint's bounding box,
    /// both in `0.0..=1.0`.
    pub fn sample(&self, u: f32, v: f32) -> Rgba {
        match self {
            Paint::Solid { color } => *color,
            Paint::Linear { angle, stops } => {
                // Project (u,v) onto the gradient axis, normalised so that the
                // full box diagonal maps to 0..1 regardless of angle.
                let rad = angle.to_radians();
                let (dx, dy) = (rad.cos(), rad.sin());
                let extent = dx.abs() + dy.abs();
                let t = if extent.abs() < f32::EPSILON {
                    0.5
                } else {
                    let proj = (u - 0.5) * dx + (v - 0.5) * dy;
                    proj / extent + 0.5
                };
                sample_stops(stops, t)
            }
            Paint::Radial {
                cx,
                cy,
                radius,
                stops,
            } => {
                let d = ((u - cx).powi(2) + (v - cy).powi(2)).sqrt();
                let r = if *radius <= 0.0 { 1e-6 } else { *radius };
                sample_stops(stops, d / r)
            }
            Paint::Conic {
                cx,
                cy,
                rotation,
                stops,
            } => {
                let ang = (v - cy).atan2(u - cx).to_degrees() - rotation;
                let t = (ang.rem_euclid(360.0)) / 360.0;
                sample_stops(stops, t)
            }
        }
    }

    /// Colour at gradient parameter `t` (0.0-1.0), bypassing the geometry.
    ///
    /// Backends that decompose a gradient into bands already know each band's
    /// position along the axis, so they sample by `t` directly.
    pub fn sample_axis(&self, t: f32) -> Rgba {
        match self {
            Paint::Solid { color } => *color,
            Paint::Linear { stops, .. }
            | Paint::Radial { stops, .. }
            | Paint::Conic { stops, .. } => sample_stops(stops, t),
        }
    }

    /// Average colour — the fallback for backends or contexts where a gradient
    /// cannot be represented (e.g. a single ANSI terminal colour).
    pub fn average(&self) -> Rgba {
        match self {
            Paint::Solid { color } => *color,
            Paint::Linear { stops, .. }
            | Paint::Radial { stops, .. }
            | Paint::Conic { stops, .. } => {
                if stops.is_empty() {
                    return BLACK;
                }
                let n = stops.len() as f32;
                let acc = stops.iter().fold([0f32; 4], |mut a, s| {
                    a[0] += s.color.r as f32;
                    a[1] += s.color.g as f32;
                    a[2] += s.color.b as f32;
                    a[3] += s.color.a as f32;
                    a
                });
                Rgba::rgba(
                    (acc[0] / n) as u8,
                    (acc[1] / n) as u8,
                    (acc[2] / n) as u8,
                    (acc[3] / n) as u8,
                )
            }
        }
    }
}

impl Default for Paint {
    fn default() -> Self {
        Paint::solid(BLACK)
    }
}

fn sample_stops(stops: &[Stop], t: f32) -> Rgba {
    if stops.is_empty() {
        return BLACK;
    }
    if stops.len() == 1 {
        return stops[0].color;
    }
    let t = t.clamp(0.0, 1.0);
    // Stops are expected sorted; guard against callers that do not sort.
    let mut sorted: Vec<&Stop> = stops.iter().collect();
    sorted.sort_by(|a, b| a.at.partial_cmp(&b.at).unwrap_or(std::cmp::Ordering::Equal));

    if t <= sorted[0].at {
        return sorted[0].color;
    }
    if t >= sorted[sorted.len() - 1].at {
        return sorted[sorted.len() - 1].color;
    }
    for w in sorted.windows(2) {
        let (a, b) = (w[0], w[1]);
        if t >= a.at && t <= b.at {
            let span = b.at - a.at;
            let local = if span.abs() < f32::EPSILON {
                0.0
            } else {
                (t - a.at) / span
            };
            return a.color.lerp(b.color, local);
        }
    }
    sorted[sorted.len() - 1].color
}

/// A compact CSS colour-name table: the 16 basic keywords plus the extended
/// names that come up in practice when styling codes.
pub const NAMED_COLORS: &[(&str, Rgba)] = &[
    ("black", Rgba::rgb(0, 0, 0)),
    ("white", Rgba::rgb(255, 255, 255)),
    ("red", Rgba::rgb(255, 0, 0)),
    ("lime", Rgba::rgb(0, 255, 0)),
    ("green", Rgba::rgb(0, 128, 0)),
    ("blue", Rgba::rgb(0, 0, 255)),
    ("yellow", Rgba::rgb(255, 255, 0)),
    ("cyan", Rgba::rgb(0, 255, 255)),
    ("aqua", Rgba::rgb(0, 255, 255)),
    ("magenta", Rgba::rgb(255, 0, 255)),
    ("fuchsia", Rgba::rgb(255, 0, 255)),
    ("silver", Rgba::rgb(192, 192, 192)),
    ("gray", Rgba::rgb(128, 128, 128)),
    ("grey", Rgba::rgb(128, 128, 128)),
    ("maroon", Rgba::rgb(128, 0, 0)),
    ("olive", Rgba::rgb(128, 128, 0)),
    ("purple", Rgba::rgb(128, 0, 128)),
    ("teal", Rgba::rgb(0, 128, 128)),
    ("navy", Rgba::rgb(0, 0, 128)),
    ("orange", Rgba::rgb(255, 165, 0)),
    ("pink", Rgba::rgb(255, 192, 203)),
    ("hotpink", Rgba::rgb(255, 105, 180)),
    ("gold", Rgba::rgb(255, 215, 0)),
    ("indigo", Rgba::rgb(75, 0, 130)),
    ("violet", Rgba::rgb(238, 130, 238)),
    ("brown", Rgba::rgb(165, 42, 42)),
    ("tan", Rgba::rgb(210, 180, 140)),
    ("beige", Rgba::rgb(245, 245, 220)),
    ("ivory", Rgba::rgb(255, 255, 240)),
    ("khaki", Rgba::rgb(240, 230, 140)),
    ("coral", Rgba::rgb(255, 127, 80)),
    ("salmon", Rgba::rgb(250, 128, 114)),
    ("crimson", Rgba::rgb(220, 20, 60)),
    ("tomato", Rgba::rgb(255, 99, 71)),
    ("orangered", Rgba::rgb(255, 69, 0)),
    ("darkred", Rgba::rgb(139, 0, 0)),
    ("darkgreen", Rgba::rgb(0, 100, 0)),
    ("darkblue", Rgba::rgb(0, 0, 139)),
    ("darkcyan", Rgba::rgb(0, 139, 139)),
    ("darkorange", Rgba::rgb(255, 140, 0)),
    ("darkviolet", Rgba::rgb(148, 0, 211)),
    ("darkslategray", Rgba::rgb(47, 79, 79)),
    ("dimgray", Rgba::rgb(105, 105, 105)),
    ("slategray", Rgba::rgb(112, 128, 144)),
    ("lightgray", Rgba::rgb(211, 211, 211)),
    ("lightgrey", Rgba::rgb(211, 211, 211)),
    ("gainsboro", Rgba::rgb(220, 220, 220)),
    ("whitesmoke", Rgba::rgb(245, 245, 245)),
    ("snow", Rgba::rgb(255, 250, 250)),
    ("steelblue", Rgba::rgb(70, 130, 180)),
    ("royalblue", Rgba::rgb(65, 105, 225)),
    ("dodgerblue", Rgba::rgb(30, 144, 255)),
    ("skyblue", Rgba::rgb(135, 206, 235)),
    ("midnightblue", Rgba::rgb(25, 25, 112)),
    ("seagreen", Rgba::rgb(46, 139, 87)),
    ("forestgreen", Rgba::rgb(34, 139, 34)),
    ("springgreen", Rgba::rgb(0, 255, 127)),
    ("turquoise", Rgba::rgb(64, 224, 208)),
    ("mediumpurple", Rgba::rgb(147, 112, 219)),
    ("rebeccapurple", Rgba::rgb(102, 51, 153)),
    ("plum", Rgba::rgb(221, 160, 221)),
    ("lavender", Rgba::rgb(230, 230, 250)),
    ("mintcream", Rgba::rgb(245, 255, 250)),
    ("chocolate", Rgba::rgb(210, 105, 30)),
    ("sienna", Rgba::rgb(160, 82, 45)),
    ("peru", Rgba::rgb(205, 133, 63)),
];

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_every_hex_shorthand() {
        assert_eq!(parse_color("#fff").unwrap(), WHITE);
        assert_eq!(parse_color("#ffffff").unwrap(), WHITE);
        assert_eq!(parse_color("#ff0000ff").unwrap(), Rgba::rgb(255, 0, 0));
        assert_eq!(parse_color("#f00c").unwrap(), Rgba::rgba(255, 0, 0, 204));
        assert_eq!(parse_color("112233").unwrap(), Rgba::rgb(0x11, 0x22, 0x33));
    }

    #[test]
    fn parses_functional_and_named_colors() {
        assert_eq!(parse_color("rgb(1,2,3)").unwrap(), Rgba::rgb(1, 2, 3));
        assert_eq!(
            parse_color("rgba(255, 0, 0, 0.5)").unwrap(),
            Rgba::rgba(255, 0, 0, 128)
        );
        assert_eq!(
            parse_color("  RebeccaPurple ").unwrap(),
            Rgba::rgb(102, 51, 153)
        );
        assert!(parse_color("transparent").unwrap().is_transparent());
    }

    #[test]
    fn rejects_unknown_colors() {
        assert!(parse_color("mauve-ish").is_err());
        assert!(parse_color("#12345").is_err());
        assert!(parse_color("").is_err());
    }

    #[test]
    fn linear_gradient_runs_end_to_end_across_the_box() {
        let p = Paint::Linear {
            angle: 0.0,
            stops: vec![
                Stop {
                    at: 0.0,
                    color: BLACK,
                },
                Stop {
                    at: 1.0,
                    color: WHITE,
                },
            ],
        };
        assert_eq!(p.sample(0.0, 0.5), BLACK);
        assert_eq!(p.sample(1.0, 0.5), WHITE);
        let mid = p.sample(0.5, 0.5);
        assert!((mid.r as i16 - 128).abs() <= 2, "midpoint was {mid:?}");
    }

    #[test]
    fn radial_gradient_is_centred() {
        let p = Paint::Radial {
            cx: 0.5,
            cy: 0.5,
            radius: 0.5,
            stops: vec![
                Stop {
                    at: 0.0,
                    color: WHITE,
                },
                Stop {
                    at: 1.0,
                    color: BLACK,
                },
            ],
        };
        assert_eq!(p.sample(0.5, 0.5), WHITE);
        assert_eq!(p.sample(0.5, 1.0), BLACK);
    }

    #[test]
    fn contrast_ratio_matches_wcag_reference_values() {
        let r = BLACK.contrast_ratio(WHITE);
        assert!((r - 21.0).abs() < 0.01, "expected 21, got {r}");
        assert!((WHITE.contrast_ratio(WHITE) - 1.0).abs() < 0.001);
    }

    #[test]
    fn alpha_composites_over_background() {
        let half_red = Rgba::rgba(255, 0, 0, 128);
        let on_white = half_red.over(WHITE);
        assert_eq!(on_white.a, 255);
        assert!(on_white.g > 120 && on_white.g < 135, "{on_white:?}");
    }
}
