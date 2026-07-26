// SPDX-License-Identifier: GPL-2.0-or-later
//! Visual styling options.
//!
//! All lengths are expressed in *modules*, not pixels, so a style is resolution
//! independent: `scale` is the only thing that converts modules to output units.

use crate::color::{Paint, Rgba, BLACK, WHITE};
use crate::symbology::{SymbolKind, Symbology};
use serde::{Deserialize, Serialize};

/// Shape drawn for each dark module.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ModuleShape {
    #[default]
    Square,
    /// Square with rounded corners; radius from [`Style::corner_radius`].
    Rounded,
    /// Circle inscribed in the module cell.
    Circle,
    /// Smaller circle, leaving visible gaps.
    Dot,
    Diamond,
    /// Superellipse — rounder than `Rounded`, squarer than `Circle`.
    Squircle,
    Cross,
    Star,
    /// Rounds only the corners that have no dark neighbour, so runs of modules
    /// merge into smooth ribbons. Reads well and stays scannable.
    Fluid,
    /// Merge horizontally adjacent modules into continuous rounded bars.
    Horizontal,
    /// Merge vertically adjacent modules into continuous rounded bars.
    Vertical,
}

impl ModuleShape {
    /// Shapes that leave more light area than a filled square, which reduces
    /// the effective print contrast and can hurt marginal scanners.
    pub fn reduces_module_coverage(self) -> bool {
        matches!(
            self,
            ModuleShape::Circle
                | ModuleShape::Dot
                | ModuleShape::Diamond
                | ModuleShape::Cross
                | ModuleShape::Star
        )
    }
}

/// Shape of the QR position-detection patterns ("eyes").
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FinderShape {
    /// Follow [`Style::module_shape`].
    #[default]
    Match,
    Square,
    Rounded,
    Circle,
    /// Rounded on the outer diagonal corners only.
    Leaf,
}

/// Independent styling for the three QR eyes.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct FinderStyle {
    pub shape: FinderShape,
    /// Outer 7×7 ring colour. Falls back to [`Style::foreground`].
    pub ring: Option<Paint>,
    /// Inner 3×3 pupil colour. Falls back to `ring`, then `foreground`.
    pub center: Option<Paint>,
}

/// How the logo is masked.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LogoShape {
    #[default]
    Square,
    Rounded,
    Circle,
}

/// An image overlaid at the centre of a matrix symbol.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Logo {
    /// PNG/JPEG/GIF/WebP/BMP bytes, base64 encoded, or a `data:` URL.
    pub image_base64: String,
    /// Logo width as a fraction of the symbol width. Above ~0.25 you are
    /// relying on ECC level H to still scan.
    #[serde(default = "logo_default_scale")]
    pub scale: f64,
    /// Padding between the logo and the surrounding modules, in modules.
    #[serde(default = "logo_default_padding")]
    pub padding: f64,
    #[serde(default)]
    pub shape: LogoShape,
    /// Plate drawn behind the logo. `None` leaves the modules showing through.
    #[serde(default = "logo_default_backdrop")]
    pub backdrop: Option<Rgba>,
    /// Clear the modules underneath rather than drawing over them. Keeps the
    /// symbol's light/dark statistics honest for picky decoders.
    #[serde(default = "default_true")]
    pub excavate: bool,
}

fn logo_default_scale() -> f64 {
    0.2
}
fn logo_default_padding() -> f64 {
    0.5
}
fn logo_default_backdrop() -> Option<Rgba> {
    Some(WHITE)
}
fn default_true() -> bool {
    true
}

/// Human-readable interpretation text under a linear symbol.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct HriStyle {
    pub show: bool,
    /// Generic family name. PDF and EPS map this onto a base-14 font;
    /// SVG and raster output resolve it against installed fonts.
    pub font_family: String,
    /// Cap height in modules.
    pub font_size: f64,
    pub color: Option<Rgba>,
    /// Gap between the bars and the text baseline block, in modules.
    pub gap: f64,
    pub bold: bool,
    /// Extra tracking in modules, spread between characters.
    pub letter_spacing: f64,
}

impl Default for HriStyle {
    fn default() -> Self {
        Self {
            show: true,
            font_family: "Helvetica".into(),
            font_size: 8.0,
            color: None,
            gap: 1.0,
            bold: false,
            letter_spacing: 0.0,
        }
    }
}

/// Quarter-turn rotation applied to the finished symbol.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Rotation {
    #[default]
    None,
    #[serde(rename = "90")]
    Cw90,
    #[serde(rename = "180")]
    Cw180,
    #[serde(rename = "270")]
    Cw270,
}

impl Rotation {
    pub fn degrees(self) -> f64 {
        match self {
            Rotation::None => 0.0,
            Rotation::Cw90 => 90.0,
            Rotation::Cw180 => 180.0,
            Rotation::Cw270 => 270.0,
        }
    }

    /// True when the rotation swaps width and height.
    pub fn swaps_axes(self) -> bool {
        matches!(self, Rotation::Cw90 | Rotation::Cw270)
    }
}

/// A card drawn behind the symbol and quiet zone.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Frame {
    /// Extra padding outside the quiet zone, in modules.
    pub padding: f64,
    /// Corner radius in modules.
    pub radius: f64,
    pub fill: Option<Paint>,
    pub stroke: Option<Rgba>,
    /// Stroke width in modules.
    pub stroke_width: f64,
    /// Caption drawn under the card, e.g. a product name.
    pub caption: Option<String>,
    pub caption_size: f64,
    pub caption_color: Option<Rgba>,
}

impl Default for Frame {
    fn default() -> Self {
        Self {
            padding: 2.0,
            radius: 2.0,
            fill: None,
            stroke: None,
            stroke_width: 0.25,
            caption: None,
            caption_size: 4.0,
            caption_color: None,
        }
    }
}

/// The complete visual description of a rendered symbol.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Style {
    /// Output units per module. For raster output this is pixels per module.
    pub scale: f64,
    /// Quiet zone in modules on every side. `None` uses the symbology's
    /// specified minimum.
    pub quiet_zone: Option<f64>,
    /// Bar height for linear symbologies, in modules.
    pub bar_height: f64,
    /// How far guard bars drop below the other bars, in modules.
    pub guard_extension: f64,

    pub foreground: Paint,
    pub background: Paint,

    pub module_shape: ModuleShape,
    /// Shrink each module by this fraction of a cell, 0.0-0.4. Creates airy
    /// grids; above ~0.15 scanability starts to suffer.
    pub module_gap: f64,
    /// Corner radius as a fraction of the cell, 0.0-0.5.
    pub corner_radius: f64,

    pub finder: FinderStyle,
    pub logo: Option<Logo>,
    pub hri: HriStyle,
    pub frame: Option<Frame>,

    /// Swap foreground and background. Most scanners require dark-on-light, so
    /// this is off by default.
    pub invert: bool,
    pub rotation: Rotation,
}

impl Default for Style {
    fn default() -> Self {
        Self {
            scale: 8.0,
            quiet_zone: None,
            bar_height: 60.0,
            guard_extension: 5.0,
            foreground: Paint::solid(BLACK),
            background: Paint::solid(WHITE),
            module_shape: ModuleShape::Square,
            module_gap: 0.0,
            corner_radius: 0.25,
            finder: FinderStyle::default(),
            logo: None,
            hri: HriStyle::default(),
            frame: None,
            invert: false,
            rotation: Rotation::None,
        }
    }
}

impl Style {
    /// Quiet zone actually used, honouring each specification's minimum when
    /// the caller did not choose one.
    pub fn effective_quiet_zone(&self, sym: Symbology) -> f64 {
        self.quiet_zone.unwrap_or_else(|| default_quiet_zone(sym))
    }

    /// Clamp free-form numbers into ranges the renderer can honour, so a bad
    /// value degrades instead of producing a broken symbol.
    pub fn sanitised(mut self, sym: Symbology) -> Self {
        self.scale = self.scale.clamp(0.1, 200.0);
        self.bar_height = self.bar_height.clamp(1.0, 1000.0);
        self.guard_extension = self.guard_extension.clamp(0.0, 100.0);
        self.module_gap = self.module_gap.clamp(0.0, 0.4);
        self.corner_radius = self.corner_radius.clamp(0.0, 0.5);
        self.hri.font_size = self.hri.font_size.clamp(1.0, 200.0);
        self.hri.gap = self.hri.gap.clamp(0.0, 100.0);
        self.hri.letter_spacing = self.hri.letter_spacing.clamp(-2.0, 10.0);
        if let Some(q) = self.quiet_zone {
            self.quiet_zone = Some(q.clamp(0.0, 100.0));
        }
        if let Some(l) = &mut self.logo {
            l.scale = l.scale.clamp(0.02, 0.5);
            l.padding = l.padding.clamp(0.0, 10.0);
        }
        if let Some(f) = &mut self.frame {
            f.padding = f.padding.clamp(0.0, 100.0);
            f.radius = f.radius.clamp(0.0, 100.0);
            f.stroke_width = f.stroke_width.clamp(0.0, 20.0);
            f.caption_size = f.caption_size.clamp(1.0, 100.0);
        }

        // Stacked and linear symbologies lose their bar structure if modules
        // are reshaped or separated, so those knobs are ignored rather than
        // silently producing an unscannable symbol.
        if !sym.info().supports_module_styling {
            self.module_shape = ModuleShape::Square;
            self.module_gap = 0.0;
        }
        if !sym.info().supports_logo {
            self.logo = None;
        }
        if sym.kind() != SymbolKind::Linear {
            self.hri.show = false;
        }
        self
    }

    /// Effective foreground/background after [`Style::invert`].
    pub fn resolved_paints(&self) -> (&Paint, &Paint) {
        if self.invert {
            (&self.background, &self.foreground)
        } else {
            (&self.foreground, &self.background)
        }
    }
}

/// Minimum quiet zone from each specification, in modules.
pub fn default_quiet_zone(sym: Symbology) -> f64 {
    match sym {
        Symbology::Qr => 4.0,
        Symbology::DataMatrix => 1.0,
        // Aztec needs none, but a little breathing room helps camera scanners.
        Symbology::Aztec => 1.0,
        Symbology::Pdf417 => 2.0,
        // EAN/UPC specify 11 modules leading, 7 trailing; 9 is a safe uniform
        // value that also leaves room for the outset HRI digits.
        Symbology::Ean13 | Symbology::UpcA => 9.0,
        Symbology::Ean8 | Symbology::UpcE => 7.0,
        _ => 10.0,
    }
}

/// A named starting point for styling, so callers get something good-looking
/// without setting a dozen fields.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Preset {
    /// Maximum contrast, square modules — the safest thing to print.
    Classic,
    /// Softly rounded modules and eyes.
    Soft,
    /// Circular modules with visible gaps.
    Dots,
    /// Connected ribbons.
    Fluid,
    /// Light modules on a dark card.
    Midnight,
    /// Warm two-stop gradient.
    Sunset,
    /// Cool two-stop gradient with rounded eyes.
    Ocean,
    /// Thermal-printer friendly: pure black, no gaps, generous quiet zone.
    Thermal,
    /// RAGBAZ house style: full-contrast data modules with the brand's orange
    /// ember in the finder eyes.
    Ragbaz,
}

impl Preset {
    pub const ALL: &'static [Preset] = &[
        Preset::Classic,
        Preset::Soft,
        Preset::Dots,
        Preset::Fluid,
        Preset::Midnight,
        Preset::Sunset,
        Preset::Ocean,
        Preset::Thermal,
        Preset::Ragbaz,
    ];

    pub fn slug(self) -> &'static str {
        match self {
            Preset::Classic => "classic",
            Preset::Soft => "soft",
            Preset::Dots => "dots",
            Preset::Fluid => "fluid",
            Preset::Midnight => "midnight",
            Preset::Sunset => "sunset",
            Preset::Ocean => "ocean",
            Preset::Thermal => "thermal",
            Preset::Ragbaz => "ragbaz",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Preset::Classic => "Classic",
            Preset::Soft => "Soft",
            Preset::Dots => "Dots",
            Preset::Fluid => "Fluid",
            Preset::Midnight => "Midnight",
            Preset::Sunset => "Sunset",
            Preset::Ocean => "Ocean",
            Preset::Thermal => "Thermal",
            Preset::Ragbaz => "RAGBAZ",
        }
    }

    pub fn parse(s: &str) -> Option<Preset> {
        let n = s.trim().to_ascii_lowercase();
        Self::ALL.iter().copied().find(|p| p.slug() == n)
    }

    pub fn style(self) -> Style {
        use crate::color::Stop;
        let grad = |angle: f32, a: Rgba, b: Rgba| Paint::Linear {
            angle,
            stops: vec![Stop { at: 0.0, color: a }, Stop { at: 1.0, color: b }],
        };
        let base = Style::default();
        match self {
            Preset::Classic => base,
            Preset::Soft => Style {
                module_shape: ModuleShape::Rounded,
                corner_radius: 0.3,
                module_gap: 0.04,
                finder: FinderStyle {
                    shape: FinderShape::Rounded,
                    ..Default::default()
                },
                ..base
            },
            Preset::Dots => Style {
                module_shape: ModuleShape::Circle,
                module_gap: 0.08,
                finder: FinderStyle {
                    shape: FinderShape::Circle,
                    ..Default::default()
                },
                ..base
            },
            Preset::Fluid => Style {
                module_shape: ModuleShape::Fluid,
                corner_radius: 0.5,
                finder: FinderStyle {
                    shape: FinderShape::Rounded,
                    ..Default::default()
                },
                ..base
            },
            Preset::Midnight => Style {
                foreground: Paint::solid(Rgba::rgb(0xF2, 0xF5, 0xFF)),
                background: Paint::solid(Rgba::rgb(0x0B, 0x0E, 0x1A)),
                module_shape: ModuleShape::Rounded,
                corner_radius: 0.25,
                finder: FinderStyle {
                    shape: FinderShape::Rounded,
                    center: Some(Paint::solid(Rgba::rgb(0x7C, 0xE7, 0xFF))),
                    ..Default::default()
                },
                ..base
            },
            Preset::Sunset => Style {
                foreground: grad(
                    55.0,
                    Rgba::rgb(0xFF, 0x6B, 0x2C),
                    Rgba::rgb(0xB3, 0x18, 0x6D),
                ),
                module_shape: ModuleShape::Rounded,
                corner_radius: 0.3,
                finder: FinderStyle {
                    shape: FinderShape::Rounded,
                    ..Default::default()
                },
                ..base
            },
            Preset::Ocean => Style {
                foreground: grad(
                    120.0,
                    Rgba::rgb(0x0E, 0x6B, 0xA8),
                    Rgba::rgb(0x0A, 0xD1, 0xC8),
                ),
                module_shape: ModuleShape::Squircle,
                module_gap: 0.05,
                finder: FinderStyle {
                    shape: FinderShape::Rounded,
                    ring: Some(Paint::solid(Rgba::rgb(0x0E, 0x6B, 0xA8))),
                    center: Some(Paint::solid(Rgba::rgb(0x0A, 0xD1, 0xC8))),
                },
                ..base
            },
            Preset::Thermal => Style {
                foreground: Paint::solid(BLACK),
                background: Paint::solid(WHITE),
                module_shape: ModuleShape::Square,
                module_gap: 0.0,
                quiet_zone: Some(6.0),
                ..base
            },
            // Deep ember on warm cream: recognisably RAGBAZ, and dark enough
            // everywhere that it still reads.
            //
            // The obvious version of this preset put the brand's orange into the
            // finder eyes. It does not scan, and the test suite caught it: the
            // finder pattern's alternating dark/light run lengths *are* the
            // detection signal, so a low-contrast eye is not decoration, it is a
            // missing landmark. Colour goes in the data modules, where error
            // correction and per-module sampling can absorb it.
            Preset::Ragbaz => Style {
                foreground: Paint::solid(Rgba::rgb(0x6E, 0x2F, 0x12)),
                background: Paint::solid(Rgba::rgb(0xFF, 0xFC, 0xF7)),
                module_shape: ModuleShape::Rounded,
                corner_radius: 0.25,
                module_gap: 0.04,
                finder: FinderStyle {
                    shape: FinderShape::Rounded,
                    ..Default::default()
                },
                ..base
            },
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sanitise_clamps_out_of_range_numbers() {
        let s = Style {
            scale: -5.0,
            module_gap: 9.0,
            corner_radius: 3.0,
            ..Default::default()
        }
        .sanitised(Symbology::Qr);
        assert!(s.scale >= 0.1);
        assert_eq!(s.module_gap, 0.4);
        assert_eq!(s.corner_radius, 0.5);
    }

    #[test]
    fn linear_symbologies_lose_module_styling() {
        let s = Style {
            module_shape: ModuleShape::Circle,
            module_gap: 0.2,
            ..Default::default()
        }
        .sanitised(Symbology::Ean13);
        assert_eq!(s.module_shape, ModuleShape::Square);
        assert_eq!(s.module_gap, 0.0);
    }

    #[test]
    fn pdf417_keeps_rectangular_modules() {
        let s = Style {
            module_shape: ModuleShape::Circle,
            ..Default::default()
        }
        .sanitised(Symbology::Pdf417);
        assert_eq!(s.module_shape, ModuleShape::Square);
    }

    #[test]
    fn logos_are_dropped_for_symbologies_that_cannot_carry_them() {
        let with_logo = Style {
            logo: Some(Logo {
                image_base64: "AAAA".into(),
                scale: 0.2,
                padding: 0.5,
                shape: LogoShape::Square,
                backdrop: None,
                excavate: true,
            }),
            ..Default::default()
        };
        assert!(with_logo.clone().sanitised(Symbology::Qr).logo.is_some());
        assert!(with_logo.sanitised(Symbology::Aztec).logo.is_none());
    }

    #[test]
    fn hri_only_applies_to_linear_symbologies() {
        assert!(Style::default().sanitised(Symbology::Ean13).hri.show);
        assert!(!Style::default().sanitised(Symbology::Qr).hri.show);
    }

    #[test]
    fn invert_swaps_the_resolved_paints() {
        let s = Style {
            invert: true,
            ..Default::default()
        };
        let (fg, _bg) = s.resolved_paints();
        assert_eq!(fg.average(), WHITE);
    }

    #[test]
    fn the_ragbaz_preset_holds_enough_contrast_to_detect() {
        // Guards against reintroducing coloured finder eyes: they look good and
        // they do not scan, because the eye's alternating run lengths *are* the
        // detection signal. Modules and eyes alike must clear the threshold.
        let s = Preset::Ragbaz.style();
        let bg = s.background.average();
        let contrast = s.foreground.average().contrast_ratio(bg);
        assert!(contrast > 6.0, "module contrast was only {contrast:.1}:1");
        for p in [s.finder.ring.as_ref(), s.finder.center.as_ref()]
            .into_iter()
            .flatten()
        {
            let c = p.average().contrast_ratio(bg);
            assert!(c > 6.0, "finder contrast was only {c:.1}:1");
        }
    }

    #[test]
    fn every_preset_parses_from_its_own_slug() {
        for p in Preset::ALL {
            assert_eq!(Preset::parse(p.slug()), Some(*p));
        }
        assert_eq!(Preset::parse("nope"), None);
    }

    #[test]
    fn style_round_trips_through_json() {
        let s = Preset::Ocean.style();
        let json = serde_json::to_string(&s).unwrap();
        let back: Style = serde_json::from_str(&json).unwrap();
        assert_eq!(back.module_shape, s.module_shape);
        assert_eq!(back.finder.shape, s.finder.shape);
    }

    #[test]
    fn unknown_style_fields_are_rejected_rather_than_ignored() {
        let err = serde_json::from_str::<Style>(r#"{"scal": 4}"#).unwrap_err();
        assert!(err.to_string().contains("unknown field"), "{err}");
    }
}
