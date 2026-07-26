// SPDX-License-Identifier: GPL-2.0-or-later
//! Terminal output.
//!
//! Drawn from the module matrix rather than the scene: a terminal cell is the
//! smallest unit available, so module shapes, gradients and sub-module geometry
//! have nowhere to go. What matters here is that the result actually scans off
//! a screen, which means honest module aspect ratio and a real quiet zone.

use super::OutputFormat;
use crate::color::Rgba;
use crate::encode::Symbol;
use crate::error::{BarqError, Result};
use crate::style::{Rotation, Style};
use crate::symbology::SymbolKind;
use std::fmt::Write;

/// Terminal cells are about twice as tall as they are wide, so an ASCII module
/// needs two characters to come out square.
const ASCII_CELL: &str = "  ";
const ASCII_DARK: &str = "##";

/// Bar height for linear symbologies, in module rows. Their real height is
/// meaningless on a terminal; this is just tall enough to aim a scanner at.
const LINEAR_ROWS: u32 = 12;

/// Render a symbol as terminal text.
pub fn render(symbol: &Symbol, style: &Style, format: OutputFormat) -> Result<String> {
    let st = style.clone().sanitised(symbol.symbology);
    let quiet = st.effective_quiet_zone(symbol.symbology).round() as u32;
    let grid = Grid::build(symbol, quiet, st.invert).rotated(st.rotation);

    let mut out = match format {
        OutputFormat::Ascii => grid.render_blocks(ASCII_DARK, ASCII_CELL),
        OutputFormat::Unicode => grid.render_half_blocks(),
        OutputFormat::Ansi => {
            let (fg, bg) = st.resolved_paints();
            grid.render_ansi(fg.average(), bg.average())
        }
        other => {
            return Err(BarqError::unsupported(format!(
                "`{other}` is not a terminal format"
            )))
        }
    };

    // Human-readable text belongs under a linear symbol here just as it does in
    // print — without it a terminal EAN-13 is unverifiable by eye.
    if st.hri.show && !symbol.hri.is_empty() && st.rotation == Rotation::None {
        let width = grid.width as usize * if format == OutputFormat::Ascii { 2 } else { 1 };
        let text = &symbol.encoded_text;
        let pad = width.saturating_sub(text.chars().count()) / 2;
        let _ = writeln!(out, "{}{}", " ".repeat(pad), text);
    }

    Ok(out)
}

/// Foreground and background colour of one terminal cell.
type CellColours = ((u8, u8, u8), (u8, u8, u8));

/// A padded, light/dark grid ready to be turned into characters.
struct Grid {
    width: u32,
    height: u32,
    dark: Vec<bool>,
}

impl Grid {
    fn build(symbol: &Symbol, quiet: u32, invert: bool) -> Grid {
        let rows = if symbol.kind == SymbolKind::Linear {
            LINEAR_ROWS
        } else {
            symbol.height
        };
        let width = symbol.width + quiet * 2;
        let height = rows + quiet * 2;
        let mut dark = vec![false; (width * height) as usize];

        for y in 0..rows {
            for x in 0..symbol.width {
                // Linear symbols repeat their single row down the bar.
                let src_y = if symbol.kind == SymbolKind::Linear {
                    0
                } else {
                    y
                };
                if symbol.get(x, src_y) {
                    let (gx, gy) = (x + quiet, y + quiet);
                    dark[(gy * width + gx) as usize] = true;
                }
            }
        }

        if invert {
            for d in &mut dark {
                *d = !*d;
            }
        }

        Grid {
            width,
            height,
            dark,
        }
    }

    /// Quarter-turn the grid, so `--rotate` means the same thing here as it
    /// does for the image backends rather than being silently ignored.
    fn rotated(self, rotation: Rotation) -> Grid {
        if rotation == Rotation::None {
            return self;
        }
        let (w, h) = (self.width, self.height);
        let (nw, nh) = if rotation.swaps_axes() {
            (h, w)
        } else {
            (w, h)
        };
        let mut dark = vec![false; (nw * nh) as usize];
        for y in 0..h {
            for x in 0..w {
                if !self.at(x, y) {
                    continue;
                }
                let (nx, ny) = match rotation {
                    Rotation::None => unreachable!(),
                    Rotation::Cw90 => (h - 1 - y, x),
                    Rotation::Cw180 => (w - 1 - x, h - 1 - y),
                    Rotation::Cw270 => (y, w - 1 - x),
                };
                dark[(ny * nw + nx) as usize] = true;
            }
        }
        Grid {
            width: nw,
            height: nh,
            dark,
        }
    }

    #[inline]
    fn at(&self, x: u32, y: u32) -> bool {
        if x >= self.width || y >= self.height {
            return false;
        }
        self.dark[(y * self.width + x) as usize]
    }

    /// One text row per module row, `dark`/`light` repeated per module.
    fn render_blocks(&self, dark: &str, light: &str) -> String {
        let mut out = String::with_capacity((self.width * self.height * 2 + self.height) as usize);
        for y in 0..self.height {
            for x in 0..self.width {
                out.push_str(if self.at(x, y) { dark } else { light });
            }
            out.push('\n');
        }
        out
    }

    /// Two module rows per text row using upper/lower half blocks, which gives
    /// square modules in a single-width cell.
    fn render_half_blocks(&self) -> String {
        let mut out = String::with_capacity((self.width * self.height) as usize);
        let mut y = 0;
        while y < self.height {
            for x in 0..self.width {
                let top = self.at(x, y);
                let bottom = y + 1 < self.height && self.at(x, y + 1);
                out.push(match (top, bottom) {
                    (true, true) => '█',
                    (true, false) => '▀',
                    (false, true) => '▄',
                    (false, false) => ' ',
                });
            }
            out.push('\n');
            y += 2;
        }
        out
    }

    /// Half blocks plus 24-bit colour, so styled palettes survive to the
    /// terminal. The foreground carries the top half and the background the
    /// bottom, which is why every cell sets both.
    fn render_ansi(&self, dark: Rgba, light: Rgba) -> String {
        let mut out = String::with_capacity((self.width * self.height * 8) as usize);
        let colour = |c: Rgba| (c.r, c.g, c.b);
        let mut y = 0;
        while y < self.height {
            let mut last: Option<CellColours> = None;
            for x in 0..self.width {
                let top = if self.at(x, y) { dark } else { light };
                let bottom = if y + 1 < self.height && self.at(x, y + 1) {
                    dark
                } else {
                    light
                };
                let pair = (colour(top), colour(bottom));
                if last != Some(pair) {
                    let _ = write!(
                        out,
                        "\x1b[38;2;{};{};{}m\x1b[48;2;{};{};{}m",
                        pair.0 .0, pair.0 .1, pair.0 .2, pair.1 .0, pair.1 .1, pair.1 .2
                    );
                    last = Some(pair);
                }
                // The upper half block paints in the foreground colour and
                // leaves the lower half showing the background.
                out.push('▀');
            }
            out.push_str("\x1b[0m\n");
            y += 2;
        }
        out
    }
}

/// The module matrix as JSON, for callers that want to draw it themselves.
pub fn matrix_json(symbol: &Symbol) -> String {
    let rows: Vec<String> = (0..symbol.height)
        .map(|y| {
            (0..symbol.width)
                .map(|x| if symbol.get(x, y) { '1' } else { '0' })
                .collect()
        })
        .collect();
    serde_json::json!({
        "symbology": symbol.symbology,
        "text": symbol.encoded_text,
        "width": symbol.width,
        "height": symbol.height,
        "rows": rows,
    })
    .to_string()
}

/// Unicode block output for the `barq` banner and quick previews, without
/// needing a [`Style`].
pub fn quick_preview(symbol: &Symbol) -> String {
    Grid::build(symbol, 2, false).render_half_blocks()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::encode::{encode, EncodeOptions};
    use crate::symbology::Symbology;

    fn qr() -> Symbol {
        encode("HELLO", Symbology::Qr, &EncodeOptions::default()).unwrap()
    }

    fn ean() -> Symbol {
        encode("5901234123457", Symbology::Ean13, &EncodeOptions::default()).unwrap()
    }

    fn style(quiet: f64) -> Style {
        Style {
            quiet_zone: Some(quiet),
            ..Default::default()
        }
    }

    #[test]
    fn ascii_output_is_rectangular_and_two_cells_per_module() {
        let s = qr();
        let out = render(&s, &style(2.0), OutputFormat::Ascii).unwrap();
        let lines: Vec<&str> = out.lines().collect();
        let expected_modules = s.width as usize + 4;
        assert_eq!(lines.len(), s.height as usize + 4);
        for l in &lines {
            assert_eq!(l.chars().count(), expected_modules * 2, "ragged row {l:?}");
        }
    }

    #[test]
    fn ascii_uses_only_plain_ascii() {
        let out = render(&qr(), &style(2.0), OutputFormat::Ascii).unwrap();
        assert!(out.is_ascii(), "ASCII output contained non-ASCII bytes");
        assert!(out.contains("##"));
    }

    #[test]
    fn unicode_output_packs_two_module_rows_per_line() {
        let s = qr();
        let out = render(&s, &style(2.0), OutputFormat::Unicode).unwrap();
        let lines: Vec<&str> = out.lines().collect();
        let rows = s.height as usize + 4;
        assert_eq!(lines.len(), rows.div_ceil(2));
        for l in &lines {
            assert_eq!(l.chars().count(), s.width as usize + 4);
        }
    }

    #[test]
    fn unicode_output_uses_the_four_half_block_glyphs() {
        let out = render(&qr(), &style(2.0), OutputFormat::Unicode).unwrap();
        assert!(out.contains('█'));
        assert!(out.contains('▀') || out.contains('▄'));
    }

    #[test]
    fn the_quiet_zone_is_actually_blank() {
        let s = qr();
        let out = render(&s, &style(4.0), OutputFormat::Ascii).unwrap();
        let lines: Vec<&str> = out.lines().collect();
        // Four blank rows top and bottom.
        for l in lines.iter().take(4).chain(lines.iter().rev().take(4)) {
            assert!(l.trim().is_empty(), "quiet zone row was not blank: {l:?}");
        }
        // Four blank module columns (eight characters) at each edge.
        for l in &lines {
            assert!(
                l.starts_with(&" ".repeat(8)),
                "left margin missing in {l:?}"
            );
            assert!(l.ends_with(&" ".repeat(8)), "right margin missing in {l:?}");
        }
    }

    #[test]
    fn ansi_output_sets_and_resets_colour_on_every_row() {
        let out = render(&qr(), &style(2.0), OutputFormat::Ansi).unwrap();
        assert!(out.contains("\x1b[38;2;0;0;0m"));
        assert!(out.contains("\x1b[48;2;255;255;255m"));
        for line in out.lines() {
            assert!(line.ends_with("\x1b[0m"), "row did not reset: {line:?}");
        }
    }

    #[test]
    fn ansi_honours_a_styled_palette() {
        let st = Style {
            quiet_zone: Some(1.0),
            foreground: crate::color::Paint::solid(Rgba::rgb(10, 20, 30)),
            background: crate::color::Paint::solid(Rgba::rgb(200, 210, 220)),
            ..Default::default()
        };
        let out = render(&qr(), &st, OutputFormat::Ansi).unwrap();
        assert!(out.contains("38;2;10;20;30"));
        assert!(out.contains("48;2;200;210;220"));
    }

    #[test]
    fn linear_symbols_get_a_usable_bar_height() {
        let out = render(&ean(), &style(2.0), OutputFormat::Ascii).unwrap();
        // 12 bar rows plus the quiet zone, then the HRI line.
        let block: Vec<&str> = out.lines().collect();
        assert_eq!(block.len(), (LINEAR_ROWS + 4) as usize + 1);
    }

    #[test]
    fn linear_symbols_print_their_human_readable_text() {
        let out = render(&ean(), &style(2.0), OutputFormat::Ascii).unwrap();
        assert!(out.lines().last().unwrap().contains("5901234123457"));
    }

    #[test]
    fn matrix_symbols_print_no_trailing_text() {
        let out = render(&qr(), &style(2.0), OutputFormat::Ascii).unwrap();
        assert!(out.lines().all(|l| l.chars().all(|c| c == ' ' || c == '#')));
    }

    #[test]
    fn inverting_flips_every_cell() {
        let normal = render(&qr(), &style(2.0), OutputFormat::Ascii).unwrap();
        let inverted = render(
            &qr(),
            &Style {
                invert: true,
                ..style(2.0)
            },
            OutputFormat::Ascii,
        )
        .unwrap();
        assert_eq!(normal.len(), inverted.len());
        assert_ne!(normal, inverted);
        // The quiet zone becomes solid when inverted.
        assert!(inverted.lines().next().unwrap().contains('#'));
    }

    #[test]
    fn rotation_turns_the_grid_a_quarter_at_a_time() {
        let s = ean();
        let flat = render(&s, &style(2.0), OutputFormat::Ascii).unwrap();
        let turned = render(
            &s,
            &Style {
                rotation: Rotation::Cw90,
                ..style(2.0)
            },
            OutputFormat::Ascii,
        )
        .unwrap();

        // The bars run the other way, so rows and columns swap.
        let flat_rows = flat.lines().count();
        let turned_rows = turned.lines().count();
        let flat_cols = flat.lines().next().unwrap().chars().count() / 2;
        assert_eq!(turned_rows, flat_cols);
        // Minus the HRI line, which is dropped when the symbol is not upright.
        assert_eq!(
            turned.lines().next().unwrap().chars().count() / 2,
            flat_rows - 1
        );

        // A half turn keeps the shape but changes the content.
        let half = render(
            &s,
            &Style {
                rotation: Rotation::Cw180,
                ..style(2.0)
            },
            OutputFormat::Ascii,
        )
        .unwrap();
        assert_eq!(half.lines().count(), flat_rows - 1);
        assert_ne!(half, flat);
    }

    #[test]
    fn a_full_turn_of_quarters_returns_the_original() {
        let s = qr();
        let base = render(&s, &style(2.0), OutputFormat::Unicode).unwrap();
        let grid = Grid::build(&s, 2, false);
        let round = grid
            .rotated(Rotation::Cw90)
            .rotated(Rotation::Cw90)
            .rotated(Rotation::Cw180);
        assert_eq!(round.render_half_blocks(), base);
    }

    #[test]
    fn non_terminal_formats_are_rejected() {
        for f in [OutputFormat::Png, OutputFormat::Svg, OutputFormat::Pdf] {
            assert!(render(&qr(), &Style::default(), f).is_err());
        }
    }

    #[test]
    fn matrix_json_round_trips_the_module_grid() {
        let s = qr();
        let json: serde_json::Value = serde_json::from_str(&matrix_json(&s)).unwrap();
        assert_eq!(json["width"], s.width);
        assert_eq!(json["symbology"], "qr");
        assert_eq!(json["text"], "HELLO");
        let rows = json["rows"].as_array().unwrap();
        assert_eq!(rows.len(), s.height as usize);
        for (y, row) in rows.iter().enumerate() {
            let row = row.as_str().unwrap();
            assert_eq!(row.len(), s.width as usize);
            for (x, c) in row.chars().enumerate() {
                assert_eq!(c == '1', s.get(x as u32, y as u32));
            }
        }
    }

    #[test]
    fn quick_preview_needs_no_style() {
        let out = quick_preview(&qr());
        assert!(!out.is_empty());
        assert!(out.contains('█'));
    }
}
