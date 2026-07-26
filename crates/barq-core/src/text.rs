// SPDX-License-Identifier: GPL-2.0-or-later
//! Base-14 font metrics.
//!
//! PDF and PostScript can use the standard 14 fonts without embedding anything,
//! but they also do not centre text for you — the writer has to position each
//! string itself. These width tables make that possible, and let the layout
//! stage widen a quiet zone when outset HRI digits would not otherwise fit.

/// A base-14 font family, which is all the SVG/PDF/EPS backends promise to
/// resolve identically.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BaseFont {
    Helvetica,
    HelveticaBold,
    Courier,
    CourierBold,
    Times,
    TimesBold,
}

impl BaseFont {
    /// Map a loose family name onto a base-14 font.
    pub fn resolve(family: &str, bold: bool) -> BaseFont {
        let f = family.trim().to_ascii_lowercase();
        let mono = f.contains("courier") || f.contains("mono") || f.contains("ocr");
        let serif = f.contains("times") || f.contains("serif") && !f.contains("sans-serif");
        match (mono, serif, bold) {
            (true, _, false) => BaseFont::Courier,
            (true, _, true) => BaseFont::CourierBold,
            (_, true, false) => BaseFont::Times,
            (_, true, true) => BaseFont::TimesBold,
            (_, _, false) => BaseFont::Helvetica,
            (_, _, true) => BaseFont::HelveticaBold,
        }
    }

    /// PostScript name, used verbatim in PDF `/BaseFont` and EPS `findfont`.
    pub fn postscript_name(self) -> &'static str {
        match self {
            BaseFont::Helvetica => "Helvetica",
            BaseFont::HelveticaBold => "Helvetica-Bold",
            BaseFont::Courier => "Courier",
            BaseFont::CourierBold => "Courier-Bold",
            BaseFont::Times => "Times-Roman",
            BaseFont::TimesBold => "Times-Bold",
        }
    }

    /// A CSS font stack that resolves to something close in a browser or
    /// `fontdb`, so SVG and raster output match the vector backends.
    pub fn css_stack(self) -> &'static str {
        match self {
            BaseFont::Helvetica | BaseFont::HelveticaBold => {
                "Helvetica, Arial, 'Liberation Sans', 'DejaVu Sans', sans-serif"
            }
            BaseFont::Courier | BaseFont::CourierBold => {
                "'Courier New', Courier, 'Liberation Mono', 'DejaVu Sans Mono', monospace"
            }
            BaseFont::Times | BaseFont::TimesBold => {
                "'Times New Roman', Times, 'Liberation Serif', 'DejaVu Serif', serif"
            }
        }
    }

    pub fn is_bold(self) -> bool {
        matches!(
            self,
            BaseFont::HelveticaBold | BaseFont::CourierBold | BaseFont::TimesBold
        )
    }

    /// Advance width of one character, in units of 1/1000 em.
    pub fn char_width(self, c: char) -> u16 {
        let table: &[u16; 95] = match self {
            BaseFont::Helvetica => &HELVETICA,
            BaseFont::HelveticaBold => &HELVETICA_BOLD,
            BaseFont::Courier | BaseFont::CourierBold => return 600,
            BaseFont::Times => &TIMES,
            BaseFont::TimesBold => &TIMES_BOLD,
        };
        let cp = c as u32;
        if (0x20..0x7F).contains(&cp) {
            table[(cp - 0x20) as usize]
        } else {
            // Anything outside Latin ASCII is approximated by the digit width;
            // HRI text is ASCII in every symbology that has it.
            table[('0' as u32 - 0x20) as usize]
        }
    }

    /// Width of `text` at `size`, in the same units as `size`.
    pub fn measure(self, text: &str, size: f64, letter_spacing: f64) -> f64 {
        if text.is_empty() {
            return 0.0;
        }
        let sum: f64 = text
            .chars()
            .map(|c| self.char_width(c) as f64 / 1000.0 * size)
            .sum();
        // Tracking sits between glyphs, so one fewer gap than characters.
        sum + letter_spacing * (text.chars().count() as f64 - 1.0)
    }
}

// Widths for ASCII 0x20..=0x7E, from the Adobe Core 14 AFM metrics.
#[rustfmt::skip]
const HELVETICA: [u16; 95] = [
    278, 278, 355, 556, 556, 889, 667, 191, 333, 333, 389, 584, 278, 333, 278, 278,
    556, 556, 556, 556, 556, 556, 556, 556, 556, 556, 278, 278, 584, 584, 584, 556,
    1015, 667, 667, 722, 722, 667, 611, 778, 722, 278, 500, 667, 556, 833, 722, 778,
    667, 778, 722, 667, 611, 722, 667, 944, 667, 667, 611, 278, 278, 278, 469, 556,
    333, 556, 556, 500, 556, 556, 278, 556, 556, 222, 222, 500, 222, 833, 556, 556,
    556, 556, 333, 500, 278, 556, 500, 722, 500, 500, 500, 334, 260, 334, 584,
];

#[rustfmt::skip]
const HELVETICA_BOLD: [u16; 95] = [
    278, 333, 474, 556, 556, 889, 722, 238, 333, 333, 389, 584, 278, 333, 278, 278,
    556, 556, 556, 556, 556, 556, 556, 556, 556, 556, 333, 333, 584, 584, 584, 611,
    975, 722, 722, 722, 722, 667, 611, 778, 722, 278, 556, 722, 611, 833, 722, 778,
    667, 778, 722, 667, 611, 722, 667, 944, 667, 667, 611, 333, 278, 333, 584, 556,
    333, 556, 611, 556, 611, 556, 333, 611, 611, 278, 278, 556, 278, 889, 611, 611,
    611, 611, 389, 556, 333, 611, 556, 778, 556, 556, 500, 389, 280, 389, 584,
];

#[rustfmt::skip]
const TIMES: [u16; 95] = [
    250, 333, 408, 500, 500, 833, 778, 180, 333, 333, 500, 564, 250, 333, 250, 278,
    500, 500, 500, 500, 500, 500, 500, 500, 500, 500, 278, 278, 564, 564, 564, 444,
    921, 722, 667, 667, 722, 611, 556, 722, 722, 333, 389, 722, 611, 889, 722, 722,
    556, 722, 667, 556, 611, 722, 722, 944, 722, 722, 611, 333, 278, 333, 469, 500,
    333, 444, 500, 444, 500, 444, 333, 500, 500, 278, 278, 500, 278, 778, 500, 500,
    500, 500, 333, 389, 278, 500, 500, 722, 500, 500, 444, 480, 200, 480, 541,
];

#[rustfmt::skip]
const TIMES_BOLD: [u16; 95] = [
    250, 333, 555, 500, 500, 1000, 833, 278, 333, 333, 500, 570, 250, 333, 250, 278,
    500, 500, 500, 500, 500, 500, 500, 500, 500, 500, 333, 333, 570, 570, 570, 500,
    930, 722, 667, 722, 722, 667, 611, 778, 778, 389, 500, 778, 667, 944, 722, 778,
    611, 778, 722, 556, 667, 722, 722, 1000, 722, 722, 667, 333, 278, 333, 581, 500,
    333, 500, 556, 444, 556, 444, 333, 500, 556, 278, 333, 556, 278, 833, 556, 500,
    556, 556, 444, 389, 333, 556, 500, 722, 500, 500, 444, 394, 220, 394, 520,
];

/// Escape a string for a PDF or PostScript literal `(...)`.
pub fn escape_postscript(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 8);
    for c in s.chars() {
        match c {
            '(' => out.push_str("\\("),
            ')' => out.push_str("\\)"),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            // WinAnsi covers Latin-1; anything above that is transliterated to
            // `?` rather than emitting bytes the viewer would misread.
            c if (c as u32) < 0x20 => out.push('?'),
            c if (c as u32) < 0x80 => out.push(c),
            c if (c as u32) <= 0xFF => out.push_str(&format!("\\{:03o}", c as u32)),
            _ => out.push('?'),
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_width_table_covers_printable_ascii() {
        for f in [
            BaseFont::Helvetica,
            BaseFont::HelveticaBold,
            BaseFont::Times,
            BaseFont::TimesBold,
            BaseFont::Courier,
        ] {
            for c in ' '..='~' {
                assert!(f.char_width(c) > 0, "{f:?} has no width for {c:?}");
            }
        }
    }

    #[test]
    fn helvetica_digits_are_all_the_same_width() {
        // Tabular figures are what make EAN digit groups line up under the bars.
        let w = BaseFont::Helvetica.char_width('0');
        assert_eq!(w, 556);
        for c in '0'..='9' {
            assert_eq!(BaseFont::Helvetica.char_width(c), w);
        }
    }

    #[test]
    fn courier_is_monospaced() {
        assert_eq!(BaseFont::Courier.char_width('i'), 600);
        assert_eq!(BaseFont::Courier.char_width('W'), 600);
    }

    #[test]
    fn measure_scales_linearly_with_size() {
        let a = BaseFont::Helvetica.measure("123456", 10.0, 0.0);
        let b = BaseFont::Helvetica.measure("123456", 20.0, 0.0);
        assert!((b - a * 2.0).abs() < 1e-9);
        // Six digits at 556/1000 em.
        assert!((a - 6.0 * 5.56).abs() < 1e-9, "{a}");
    }

    #[test]
    fn letter_spacing_adds_gaps_between_glyphs_only() {
        let plain = BaseFont::Helvetica.measure("abc", 10.0, 0.0);
        let spaced = BaseFont::Helvetica.measure("abc", 10.0, 2.0);
        assert!((spaced - plain - 4.0).abs() < 1e-9);
        // A single glyph has no gaps at all.
        let one = BaseFont::Helvetica.measure("a", 10.0, 2.0);
        assert!((one - BaseFont::Helvetica.measure("a", 10.0, 0.0)).abs() < 1e-9);
    }

    #[test]
    fn empty_text_measures_zero() {
        assert_eq!(BaseFont::Helvetica.measure("", 12.0, 3.0), 0.0);
    }

    #[test]
    fn family_names_resolve_to_the_right_base_font() {
        assert_eq!(BaseFont::resolve("Helvetica", false), BaseFont::Helvetica);
        assert_eq!(BaseFont::resolve("Arial", true), BaseFont::HelveticaBold);
        assert_eq!(BaseFont::resolve("OCR-B", false), BaseFont::Courier);
        assert_eq!(BaseFont::resolve("monospace", true), BaseFont::CourierBold);
        assert_eq!(BaseFont::resolve("Times New Roman", false), BaseFont::Times);
    }

    #[test]
    fn postscript_escaping_protects_delimiters() {
        assert_eq!(escape_postscript("a(b)c\\d"), "a\\(b\\)c\\\\d");
        assert_eq!(escape_postscript("é"), "\\351");
        assert_eq!(escape_postscript("日"), "?");
    }
}
