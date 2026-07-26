// SPDX-License-Identifier: GPL-2.0-or-later
//! Payload → module matrix.
//!
//! This layer is deliberately resolution-free: it produces a [`Symbol`] whose
//! matrix is exactly one bit per module with no quiet zone, so styling and
//! rendering downstream are free to choose any scale.

use crate::error::{BarqError, Result};
use crate::symbology::{gtin_check_digit, SymbolKind, Symbology};
use rxing::{EncodeHints, MultiFormatWriter, Writer};
use serde::{Deserialize, Serialize};

/// Data Matrix symbol shape preference.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DataMatrixShape {
    /// Let the encoder pick whichever is smallest.
    #[default]
    Auto,
    Square,
    Rectangle,
}

/// Which Code 128 code set to force. `Auto` lets the encoder switch freely,
/// which is almost always what you want.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Code128Set {
    #[default]
    Auto,
    A,
    B,
    C,
}

/// Symbology-specific encoder settings. Every field is optional; defaults
/// produce a valid symbol for any supported payload.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct EncodeOptions {
    /// Error correction, interpreted per [`crate::symbology::EccScale`].
    /// QR takes `L`/`M`/`Q`/`H`, Aztec a percentage, PDF417 a level 0-8.
    pub ecc: Option<String>,
    /// Character set for the encoded bytes, e.g. `UTF-8`, `ISO-8859-1`, `Shift_JIS`.
    pub charset: Option<String>,
    /// Encode as GS1 (FNC1 in the first position). QR, Data Matrix, Code 128.
    pub gs1: bool,

    /// Pin the QR version (symbol size) to 1-40 instead of auto-sizing.
    pub qr_version: Option<u32>,
    /// Pin the QR mask pattern to 0-7 instead of choosing the optimal one.
    pub qr_mask: Option<u32>,
    /// Use QR compact encoding (smaller symbols, slightly less scanner support).
    pub qr_compact: bool,

    pub data_matrix_shape: DataMatrixShape,
    /// Data Matrix compact mode; enables ECI for non-Latin-1 input.
    pub data_matrix_compact: Option<bool>,
    /// Force C40 encoding for Data Matrix. Mutually exclusive with compact mode.
    pub data_matrix_force_c40: bool,

    /// Aztec layer count: 1-32 for full symbols, -1..-4 for compact ones,
    /// `None`/0 for the automatic minimum.
    pub aztec_layers: Option<i32>,

    pub pdf417_compact: bool,
    /// `[min_cols, max_cols]`, each 1-30.
    pub pdf417_columns: Option<[u32; 2]>,
    /// `[min_rows, max_rows]`, each 3-90.
    pub pdf417_rows: Option<[u32; 2]>,
    /// Insert ECIs automatically for characters outside Latin-1.
    pub pdf417_auto_eci: bool,

    pub code128_set: Code128Set,
    /// Slightly smaller Code 128 symbols. Mutually exclusive with `code128_set`.
    pub code128_compact: bool,

    /// Treat Telepen input as numeric pairs rather than ASCII.
    pub telepen_numeric: bool,
}

/// Where a run of human-readable text sits relative to the bars.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "at", rename_all = "snake_case")]
pub enum HriPlacement {
    /// In the left quiet zone, outside the symbol (EAN-13's leading digit).
    LeadingQuietZone,
    /// In the right quiet zone (UPC-A's check digit).
    TrailingQuietZone,
    /// Centred under modules `[start, end)`.
    Span { start: u32, end: u32 },
    /// Centred under the whole symbol.
    FullWidth,
}

/// One positioned run of human-readable interpretation text.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HriRun {
    pub text: String,
    pub placement: HriPlacement,
}

/// A resolution-free symbol: one bit per module, no quiet zone.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Symbol {
    pub symbology: Symbology,
    pub kind: SymbolKind,
    /// Modules across.
    pub width: u32,
    /// Module rows. Always 1 for [`SymbolKind::Linear`].
    pub height: u32,
    /// Row-major, `width * height` entries; `true` is a dark module.
    pub modules: Vec<bool>,
    /// The payload as actually encoded, after check digits were filled in.
    pub encoded_text: String,
    /// Human-readable text runs, empty when the symbology has no HRI.
    pub hri: Vec<HriRun>,
    /// Module ranges whose bars extend below the others (EAN/UPC guard bars).
    pub guard_bars: Vec<[u32; 2]>,
}

impl Symbol {
    #[inline]
    pub fn get(&self, x: u32, y: u32) -> bool {
        if x >= self.width || y >= self.height {
            return false;
        }
        self.modules[(y * self.width + x) as usize]
    }

    /// Count of dark modules — used for the density readout in the UI.
    pub fn dark_count(&self) -> usize {
        self.modules.iter().filter(|m| **m).count()
    }
}

/// Encode `data` into a [`Symbol`].
pub fn encode(data: &str, symbology: Symbology, opts: &EncodeOptions) -> Result<Symbol> {
    let payload = prepare_payload(data, symbology)?;
    let hints = build_hints(symbology, opts)?;

    // Width 0 / height 1 makes every rxing writer emit its natural module grid
    // with no scaling, which combined with Margin=0 gives us a bare matrix.
    let (req_w, req_h) = match symbology.kind() {
        SymbolKind::Linear => (0, 1),
        _ => (0, 0),
    };

    let matrix = MultiFormatWriter
        .encode_with_hints(&payload, &symbology.barcode_format(), req_w, req_h, &hints)
        .map_err(|e| BarqError::Unencodable {
            symbology: symbology.name(),
            reason: clean_rxing_error(&e.to_string()),
        })?;

    let (width, height) = (matrix.getWidth(), matrix.getHeight());
    if width == 0 || height == 0 {
        return Err(BarqError::Unencodable {
            symbology: symbology.name(),
            reason: "encoder produced an empty symbol".into(),
        });
    }

    let mut modules = Vec::with_capacity((width * height) as usize);
    for y in 0..height {
        for x in 0..width {
            modules.push(matrix.get(x, y));
        }
    }

    Ok(Symbol {
        symbology,
        kind: symbology.kind(),
        width,
        height,
        modules,
        hri: hri_runs(symbology, &payload),
        guard_bars: guard_bars(symbology),
        encoded_text: payload,
    })
}

/// Fill in check digits and reject obviously invalid input before handing it
/// to rxing, whose messages are terse and Java-flavoured.
fn prepare_payload(data: &str, symbology: Symbology) -> Result<String> {
    let unencodable = |reason: String| BarqError::Unencodable {
        symbology: symbology.name(),
        reason,
    };

    if data.is_empty() {
        return Err(unencodable("nothing to encode".into()));
    }

    let digits_only = |s: &str| s.bytes().all(|b| b.is_ascii_digit());

    match symbology {
        Symbology::Ean13 => complete_gtin(data, 12, 13, symbology),
        Symbology::Ean8 => complete_gtin(data, 7, 8, symbology),
        Symbology::UpcA => complete_gtin(data, 11, 12, symbology),
        Symbology::UpcE => {
            let s = complete_gtin(data, 7, 8, symbology)?;
            if !matches!(s.as_bytes()[0], b'0' | b'1') {
                return Err(unencodable(
                    "UPC-E codes must begin with number system 0 or 1".into(),
                ));
            }
            Ok(s)
        }
        Symbology::Itf => {
            if !digits_only(data) {
                return Err(unencodable("Interleaved 2 of 5 accepts digits only".into()));
            }
            if data.len() % 2 != 0 {
                return Err(unencodable(format!(
                    "Interleaved 2 of 5 needs an even number of digits (got {})",
                    data.len()
                )));
            }
            Ok(data.to_string())
        }
        Symbology::Codabar => {
            let bytes = data.as_bytes();
            let is_guard = |b: u8| matches!(b.to_ascii_uppercase(), b'A'..=b'D');
            if bytes.len() < 3 || !is_guard(bytes[0]) || !is_guard(bytes[bytes.len() - 1]) {
                return Err(unencodable(
                    "Codabar payloads must start and end with a letter A-D, e.g. `A123456A`".into(),
                ));
            }
            Ok(data.to_string())
        }
        _ => Ok(data.to_string()),
    }
}

/// Accept the payload either with or without its trailing check digit, and
/// always return the full-length form.
fn complete_gtin(data: &str, without_check: usize, full: usize, sym: Symbology) -> Result<String> {
    let unencodable = |reason: String| BarqError::Unencodable {
        symbology: sym.name(),
        reason,
    };
    if !data.bytes().all(|b| b.is_ascii_digit()) {
        return Err(unencodable(format!("{} accepts digits only", sym.name())));
    }
    match data.len() {
        n if n == without_check => {
            let cd = gtin_check_digit(data)?;
            Ok(format!("{data}{cd}"))
        }
        n if n == full => {
            let body = &data[..without_check];
            let given = data.as_bytes()[without_check] - b'0';
            let expected = gtin_check_digit(body)?;
            if given != expected {
                return Err(unencodable(format!(
                    "check digit is {given} but should be {expected} for `{body}`"
                )));
            }
            Ok(data.to_string())
        }
        n => Err(unencodable(format!(
            "{} needs {without_check} digits (check digit calculated) or {full} digits, got {n}",
            sym.name()
        ))),
    }
}

fn build_hints(sym: Symbology, opts: &EncodeOptions) -> Result<EncodeHints> {
    let mut h = EncodeHints {
        // We add our own quiet zone during layout, so suppress the encoder's.
        Margin: Some("0".into()),
        ..Default::default()
    };

    if let Some(ecc) = &opts.ecc {
        h.ErrorCorrection = Some(validate_ecc(sym, ecc)?);
    }
    if let Some(cs) = &opts.charset {
        h.CharacterSet = Some(cs.clone());
    }
    if opts.gs1 {
        h.Gs1Format = Some(true);
    }

    match sym {
        Symbology::Qr => {
            if let Some(v) = opts.qr_version {
                if !(1..=40).contains(&v) {
                    return Err(BarqError::invalid("qr_version must be 1-40"));
                }
                h.QrVersion = Some(v.to_string());
            }
            if let Some(m) = opts.qr_mask {
                if m > 7 {
                    return Err(BarqError::invalid("qr_mask must be 0-7"));
                }
                h.QrMaskPattern = Some(m.to_string());
            }
            if opts.qr_compact {
                h.QrCompact = Some("true".into());
            }
        }
        Symbology::DataMatrix => {
            use rxing::datamatrix::encoder::SymbolShapeHint as S;
            h.DataMatrixShape = Some(match opts.data_matrix_shape {
                DataMatrixShape::Auto => S::FORCE_NONE,
                DataMatrixShape::Square => S::FORCE_SQUARE,
                DataMatrixShape::Rectangle => S::FORCE_RECTANGLE,
            });
            if opts.data_matrix_force_c40 && opts.data_matrix_compact == Some(true) {
                return Err(BarqError::unsupported(
                    "data_matrix_force_c40 and data_matrix_compact cannot both be set",
                ));
            }
            if let Some(c) = opts.data_matrix_compact {
                h.DataMatrixCompact = Some(c);
            }
            if opts.data_matrix_force_c40 {
                h.ForceC40 = Some(true);
            }
        }
        Symbology::Aztec => {
            if let Some(l) = opts.aztec_layers {
                if !(-4..=32).contains(&l) {
                    return Err(BarqError::invalid(
                        "aztec_layers must be 1-32 (full) or -1..-4 (compact), or 0 for automatic",
                    ));
                }
                h.AztecLayers = Some(l);
            }
        }
        Symbology::Pdf417 => {
            if opts.pdf417_compact {
                h.Pdf417Compact = Some("true".into());
            }
            if opts.pdf417_auto_eci {
                h.Pdf417AutoEci = Some("true".into());
            }
            if opts.pdf417_columns.is_some() || opts.pdf417_rows.is_some() {
                let [min_c, max_c] = opts.pdf417_columns.unwrap_or([1, 30]);
                let [min_r, max_r] = opts.pdf417_rows.unwrap_or([3, 90]);
                if !(1..=30).contains(&min_c) || !(1..=30).contains(&max_c) || min_c > max_c {
                    return Err(BarqError::invalid(
                        "pdf417_columns must be [min, max] within 1-30 and ascending",
                    ));
                }
                if !(3..=90).contains(&min_r) || !(3..=90).contains(&max_r) || min_r > max_r {
                    return Err(BarqError::invalid(
                        "pdf417_rows must be [min, max] within 3-90 and ascending",
                    ));
                }
                h.Pdf417Dimensions = Some(rxing::pdf417::encoder::Dimensions::new(
                    min_c as usize,
                    max_c as usize,
                    min_r as usize,
                    max_r as usize,
                ));
            }
        }
        Symbology::Code128 => {
            if opts.code128_compact && opts.code128_set != Code128Set::Auto {
                return Err(BarqError::unsupported(
                    "code128_compact and a forced code128_set are mutually exclusive",
                ));
            }
            if opts.code128_compact {
                h.Code128Compact = Some(true);
            }
            match opts.code128_set {
                Code128Set::Auto => {}
                Code128Set::A => h.ForceCodeSet = Some("A".into()),
                Code128Set::B => h.ForceCodeSet = Some("B".into()),
                Code128Set::C => h.ForceCodeSet = Some("C".into()),
            }
        }
        Symbology::Telepen => {
            if opts.telepen_numeric {
                h.TelepenAsNumeric = Some(true);
            }
        }
        _ => {}
    }

    Ok(h)
}

/// Reject ECC values the symbology cannot use, before rxing silently ignores
/// them or panics on a parse.
fn validate_ecc(sym: Symbology, ecc: &str) -> Result<String> {
    use crate::symbology::EccScale;
    let ecc = ecc.trim();
    match sym.info().ecc {
        EccScale::Levels { ref values, .. } => {
            let up = ecc.to_ascii_uppercase();
            if values.contains(&up.as_str()) {
                Ok(up)
            } else {
                Err(BarqError::invalid(format!(
                    "{} error correction must be one of {}",
                    sym.name(),
                    values.join(", ")
                )))
            }
        }
        EccScale::Range { min, max, .. } => {
            let v: i32 = ecc.parse().map_err(|_| {
                BarqError::invalid(format!(
                    "{} error correction must be a number between {min} and {max}",
                    sym.name()
                ))
            })?;
            if !(min..=max).contains(&v) {
                return Err(BarqError::invalid(format!(
                    "{} error correction must be between {min} and {max}, got {v}",
                    sym.name()
                )));
            }
            Ok(v.to_string())
        }
        EccScale::Fixed { .. } => Err(BarqError::unsupported(format!(
            "{} has fixed error correction and ignores the `ecc` option",
            sym.name()
        ))),
    }
}

/// rxing surfaces Java-style exception text; trim it to the useful sentence.
fn clean_rxing_error(msg: &str) -> String {
    let m = msg
        .trim()
        .trim_start_matches("IllegalArgumentException")
        .trim_start_matches("IllegalArgument")
        .trim_start_matches("Exception")
        .trim_start_matches([' ', ':', '(', '-'])
        .trim_end_matches(')')
        .trim();
    if m.is_empty() {
        msg.trim().to_string()
    } else {
        m.to_string()
    }
}

/// EAN/UPC guard bars extend below the digit bars. Ranges are `[start, end)`
/// in module coordinates.
fn guard_bars(sym: Symbology) -> Vec<[u32; 2]> {
    match sym {
        // 3 | 6x7 | 5 | 6x7 | 3  = 95 modules
        Symbology::Ean13 => vec![[0, 3], [45, 50], [92, 95]],
        // 3 | 4x7 | 5 | 4x7 | 3  = 67 modules
        Symbology::Ean8 => vec![[0, 3], [31, 36], [64, 67]],
        // As EAN-13, but the outermost digit bars are full height too.
        Symbology::UpcA => vec![[0, 10], [45, 50], [85, 95]],
        // 3 | 6x7 | 6 = 51 modules
        Symbology::UpcE => vec![[0, 3], [45, 51]],
        _ => Vec::new(),
    }
}

/// Split the payload into positioned HRI runs following each symbology's
/// conventional print layout.
fn hri_runs(sym: Symbology, payload: &str) -> Vec<HriRun> {
    if !sym.info().has_hri {
        return Vec::new();
    }
    let span = |text: &str, start: u32, end: u32| HriRun {
        text: text.to_string(),
        placement: HriPlacement::Span { start, end },
    };
    let d = payload;

    match sym {
        // 1 | 6 | 6  →  "5 901234 123457"
        Symbology::Ean13 if d.len() == 13 => vec![
            HriRun {
                text: d[0..1].into(),
                placement: HriPlacement::LeadingQuietZone,
            },
            span(&d[1..7], 3, 45),
            span(&d[7..13], 50, 92),
        ],
        // 4 | 4  →  "9638 5074"
        Symbology::Ean8 if d.len() == 8 => {
            vec![span(&d[0..4], 3, 31), span(&d[4..8], 36, 64)]
        }
        // 1 | 5 | 5 | 1  →  "0 36000 29145 2"
        Symbology::UpcA if d.len() == 12 => vec![
            HriRun {
                text: d[0..1].into(),
                placement: HriPlacement::LeadingQuietZone,
            },
            span(&d[1..6], 10, 45),
            span(&d[6..11], 50, 85),
            HriRun {
                text: d[11..12].into(),
                placement: HriPlacement::TrailingQuietZone,
            },
        ],
        // 1 | 6 | 1  →  "0 123456 5"
        Symbology::UpcE if d.len() == 8 => vec![
            HriRun {
                text: d[0..1].into(),
                placement: HriPlacement::LeadingQuietZone,
            },
            span(&d[1..7], 3, 45),
            HriRun {
                text: d[7..8].into(),
                placement: HriPlacement::TrailingQuietZone,
            },
        ],
        _ => vec![HriRun {
            text: d.to_string(),
            placement: HriPlacement::FullWidth,
        }],
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn enc(data: &str, sym: Symbology) -> Symbol {
        encode(data, sym, &EncodeOptions::default())
            .unwrap_or_else(|e| panic!("{sym} failed on `{data}`: {e}"))
    }

    #[test]
    fn every_symbology_encodes_its_own_example() {
        for sym in Symbology::ALL {
            let s = enc(sym.info().example, *sym);
            assert!(
                s.width > 0 && s.height > 0,
                "{sym} produced an empty matrix"
            );
            assert_eq!(
                s.modules.len(),
                (s.width * s.height) as usize,
                "{sym} matrix length mismatch"
            );
            assert!(s.dark_count() > 0, "{sym} produced an all-light matrix");
        }
    }

    #[test]
    fn linear_symbols_are_a_single_module_row() {
        for sym in Symbology::ALL {
            if sym.kind() != SymbolKind::Linear {
                continue;
            }
            assert_eq!(enc(sym.info().example, *sym).height, 1, "{sym}");
        }
    }

    #[test]
    fn matrix_symbols_have_no_encoder_quiet_zone() {
        // A quiet zone would show up as fully-light outer rows or columns.
        let s = enc("https://example.com", Symbology::Qr);
        let top_row_dark = (0..s.width).any(|x| s.get(x, 0));
        let left_col_dark = (0..s.height).any(|y| s.get(0, y));
        assert!(
            top_row_dark && left_col_dark,
            "quiet zone leaked into matrix"
        );
    }

    #[test]
    fn ean13_fills_in_a_missing_check_digit() {
        let s = enc("590123412345", Symbology::Ean13);
        assert_eq!(s.encoded_text, "5901234123457");
        assert_eq!(s.width, 95);
    }

    #[test]
    fn ean13_rejects_a_wrong_check_digit_with_the_right_one() {
        let err = encode("5901234123450", Symbology::Ean13, &EncodeOptions::default())
            .unwrap_err()
            .to_string();
        assert!(err.contains("should be 7"), "{err}");
    }

    #[test]
    fn ean13_hri_splits_one_plus_six_plus_six() {
        let s = enc("5901234123457", Symbology::Ean13);
        assert_eq!(s.hri.len(), 3);
        assert_eq!(s.hri[0].text, "5");
        assert_eq!(s.hri[0].placement, HriPlacement::LeadingQuietZone);
        assert_eq!(s.hri[1].text, "901234");
        assert_eq!(s.hri[1].placement, HriPlacement::Span { start: 3, end: 45 });
        assert_eq!(s.hri[2].text, "123457");
    }

    #[test]
    fn upca_hri_splits_one_five_five_one() {
        let s = enc("036000291452", Symbology::UpcA);
        let texts: Vec<&str> = s.hri.iter().map(|r| r.text.as_str()).collect();
        assert_eq!(texts, ["0", "36000", "29145", "2"]);
        assert_eq!(s.hri[3].placement, HriPlacement::TrailingQuietZone);
    }

    #[test]
    fn guard_bar_ranges_stay_inside_the_symbol() {
        for sym in [
            Symbology::Ean13,
            Symbology::Ean8,
            Symbology::UpcA,
            Symbology::UpcE,
        ] {
            let s = enc(sym.info().example, sym);
            for [a, b] in &s.guard_bars {
                assert!(
                    a < b && *b <= s.width,
                    "{sym} guard {a}..{b} vs {}",
                    s.width
                );
            }
        }
    }

    #[test]
    fn itf_requires_an_even_digit_count() {
        let err = encode("12345", Symbology::Itf, &EncodeOptions::default())
            .unwrap_err()
            .to_string();
        assert!(err.contains("even number"), "{err}");
    }

    #[test]
    fn codabar_requires_start_and_stop_letters() {
        assert!(encode("123456", Symbology::Codabar, &EncodeOptions::default()).is_err());
        assert!(encode("A123456B", Symbology::Codabar, &EncodeOptions::default()).is_ok());
    }

    #[test]
    fn empty_payload_is_rejected_for_every_symbology() {
        for sym in Symbology::ALL {
            assert!(
                encode("", *sym, &EncodeOptions::default()).is_err(),
                "{sym} accepted an empty payload"
            );
        }
    }

    #[test]
    fn qr_error_correction_changes_symbol_size() {
        let mk = |ecc: &str| {
            encode(
                "https://example.com/a-reasonably-long-url-for-testing",
                Symbology::Qr,
                &EncodeOptions {
                    ecc: Some(ecc.into()),
                    ..Default::default()
                },
            )
            .unwrap()
            .width
        };
        assert!(mk("H") > mk("L"), "higher ECC should need a bigger symbol");
    }

    #[test]
    fn qr_rejects_an_unknown_ecc_level() {
        let err = encode(
            "hi",
            Symbology::Qr,
            &EncodeOptions {
                ecc: Some("Z".into()),
                ..Default::default()
            },
        )
        .unwrap_err()
        .to_string();
        assert!(err.contains("L, M, Q, H"), "{err}");
    }

    #[test]
    fn ecc_is_rejected_for_fixed_correction_symbologies() {
        let err = encode(
            "5901234123457",
            Symbology::Ean13,
            &EncodeOptions {
                ecc: Some("H".into()),
                ..Default::default()
            },
        )
        .unwrap_err()
        .to_string();
        assert!(err.contains("fixed error correction"), "{err}");
    }

    #[test]
    fn data_matrix_shape_is_honoured() {
        let mk = |shape| {
            encode(
                "HELLO WORLD",
                Symbology::DataMatrix,
                &EncodeOptions {
                    data_matrix_shape: shape,
                    ..Default::default()
                },
            )
            .unwrap()
        };
        let sq = mk(DataMatrixShape::Square);
        assert_eq!(
            sq.width, sq.height,
            "forced square was {}x{}",
            sq.width, sq.height
        );
        let rect = mk(DataMatrixShape::Rectangle);
        assert_ne!(rect.width, rect.height, "forced rectangle came out square");
    }

    #[test]
    fn qr_version_pins_the_symbol_size() {
        let s = encode(
            "hi",
            Symbology::Qr,
            &EncodeOptions {
                qr_version: Some(10),
                ..Default::default()
            },
        )
        .unwrap();
        // Version N is 17 + 4N modules across.
        assert_eq!(s.width, 57);
    }

    #[test]
    fn contradictory_code128_options_are_rejected() {
        let err = encode(
            "TEST",
            Symbology::Code128,
            &EncodeOptions {
                code128_compact: true,
                code128_set: Code128Set::C,
                ..Default::default()
            },
        )
        .unwrap_err()
        .to_string();
        assert!(err.contains("mutually exclusive"), "{err}");
    }

    #[test]
    fn upce_rejects_a_bad_number_system_digit() {
        let err = encode("2123456", Symbology::UpcE, &EncodeOptions::default())
            .unwrap_err()
            .to_string();
        assert!(err.contains("number system"), "{err}");
    }
}
