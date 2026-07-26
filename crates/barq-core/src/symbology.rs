// SPDX-License-Identifier: GPL-2.0-or-later
//! The symbology catalogue: identity, capabilities and content rules.
//!
//! Everything a caller needs to build a sensible UI (which knobs apply, what
//! the error-correction scale means, what input is legal) is declared here and
//! exposed verbatim over the JSON API, so clients never hard-code the table.

use crate::error::{BarqError, Result};
use rxing::BarcodeFormat;
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Symbology {
    /// QR Code (ISO/IEC 18004).
    Qr,
    /// Data Matrix (ISO/IEC 16022) — the small square/rectangular block code.
    DataMatrix,
    /// Aztec Code (ISO/IEC 24778).
    Aztec,
    /// PDF417 (ISO/IEC 15438), a stacked linear symbology.
    Pdf417,
    Ean13,
    Ean8,
    UpcA,
    UpcE,
    Code128,
    Code39,
    Code93,
    /// Interleaved 2 of 5.
    Itf,
    Codabar,
    Telepen,
}

/// Geometry class, which decides how a symbol is laid out and styled.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SymbolKind {
    /// Two-dimensional module grid: free to restyle module shapes.
    Matrix,
    /// One-dimensional bars, drawn at a caller-chosen bar height.
    Linear,
    /// Stacked linear (PDF417): a grid, but modules must stay rectangular and
    /// gapless or scanners lose the row structure.
    Stacked,
}

/// What the `ecc` field means for a given symbology.
///
/// Serialise-only: the descriptions are compiled-in `&'static str`, and this
/// type is a capability report rather than an input.
#[derive(Debug, Clone, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum EccScale {
    /// Named levels, e.g. QR's `L`/`M`/`Q`/`H`.
    Levels {
        values: Vec<&'static str>,
        default: &'static str,
        /// Approximate recoverable damage per level, same order as `values`.
        recovery_percent: Vec<u8>,
    },
    /// Integer range, e.g. PDF417 security level 0..=8.
    Range {
        min: i32,
        max: i32,
        default: i32,
        note: &'static str,
    },
    /// Error correction is fixed by the specification.
    Fixed { note: &'static str },
}

/// Everything a client needs to render the right controls for a symbology.
///
/// Serialise-only, for the same reason as [`EccScale`].
#[derive(Debug, Clone, Serialize)]
pub struct SymbologyInfo {
    pub id: Symbology,
    /// Stable string id used in JSON and on the CLI, e.g. `"data_matrix"`.
    pub slug: &'static str,
    pub name: &'static str,
    pub kind: SymbolKind,
    pub description: &'static str,
    pub ecc: EccScale,
    /// Legal input, in prose, for error messages and tooltips.
    pub input_rule: &'static str,
    pub example: &'static str,
    /// Accepts arbitrary bytes / non-ASCII text rather than a restricted set.
    pub supports_binary: bool,
    /// Honours the GS1 application-identifier flag.
    pub supports_gs1: bool,
    /// Module shape, gaps and finder styling may be applied.
    pub supports_module_styling: bool,
    /// A logo can be safely overlaid (needs reserve capacity from ECC).
    pub supports_logo: bool,
    /// Has human-readable interpretation text drawn beneath the bars.
    pub has_hri: bool,
    /// Aliases accepted when parsing, beyond `slug`.
    pub aliases: &'static [&'static str],
}

impl Symbology {
    pub const ALL: &'static [Symbology] = &[
        Symbology::Qr,
        Symbology::DataMatrix,
        Symbology::Aztec,
        Symbology::Pdf417,
        Symbology::Ean13,
        Symbology::Ean8,
        Symbology::UpcA,
        Symbology::UpcE,
        Symbology::Code128,
        Symbology::Code39,
        Symbology::Code93,
        Symbology::Itf,
        Symbology::Codabar,
        Symbology::Telepen,
    ];

    pub fn slug(self) -> &'static str {
        self.info().slug
    }

    pub fn name(self) -> &'static str {
        self.info().name
    }

    pub fn kind(self) -> SymbolKind {
        self.info().kind
    }

    pub fn barcode_format(self) -> BarcodeFormat {
        match self {
            Symbology::Qr => BarcodeFormat::QR_CODE,
            Symbology::DataMatrix => BarcodeFormat::DATA_MATRIX,
            Symbology::Aztec => BarcodeFormat::AZTEC,
            Symbology::Pdf417 => BarcodeFormat::PDF_417,
            Symbology::Ean13 => BarcodeFormat::EAN_13,
            Symbology::Ean8 => BarcodeFormat::EAN_8,
            Symbology::UpcA => BarcodeFormat::UPC_A,
            Symbology::UpcE => BarcodeFormat::UPC_E,
            Symbology::Code128 => BarcodeFormat::CODE_128,
            Symbology::Code39 => BarcodeFormat::CODE_39,
            Symbology::Code93 => BarcodeFormat::CODE_93,
            Symbology::Itf => BarcodeFormat::ITF,
            Symbology::Codabar => BarcodeFormat::CODABAR,
            Symbology::Telepen => BarcodeFormat::TELEPEN,
        }
    }

    /// Reverse mapping for decode results. Formats that can be *read* but not
    /// written (MaxiCode, RSS, Micro QR, ...) have no `Symbology` and are
    /// reported by their rxing name instead.
    pub fn from_barcode_format(f: &BarcodeFormat) -> Option<Symbology> {
        Some(match f {
            BarcodeFormat::QR_CODE => Symbology::Qr,
            BarcodeFormat::DATA_MATRIX => Symbology::DataMatrix,
            BarcodeFormat::AZTEC => Symbology::Aztec,
            BarcodeFormat::PDF_417 => Symbology::Pdf417,
            BarcodeFormat::EAN_13 => Symbology::Ean13,
            BarcodeFormat::EAN_8 => Symbology::Ean8,
            BarcodeFormat::UPC_A => Symbology::UpcA,
            BarcodeFormat::UPC_E => Symbology::UpcE,
            BarcodeFormat::CODE_128 => Symbology::Code128,
            BarcodeFormat::CODE_39 => Symbology::Code39,
            BarcodeFormat::CODE_93 => Symbology::Code93,
            BarcodeFormat::ITF => Symbology::Itf,
            BarcodeFormat::CODABAR => Symbology::Codabar,
            BarcodeFormat::TELEPEN => Symbology::Telepen,
            _ => return None,
        })
    }

    pub fn info(self) -> SymbologyInfo {
        use EccScale::*;
        use SymbolKind::*;
        match self {
            Symbology::Qr => SymbologyInfo {
                id: self,
                slug: "qr",
                name: "QR Code",
                kind: Matrix,
                description: "The ubiquitous square 2D code. Highest data capacity of the \
                              matrix formats and the only one with enough redundancy to \
                              comfortably carry a logo.",
                ecc: Levels {
                    values: vec!["L", "M", "Q", "H"],
                    default: "M",
                    recovery_percent: vec![7, 15, 25, 30],
                },
                input_rule: "Any text or binary payload, up to ~2953 bytes at ECC level L.",
                example: "https://example.com",
                supports_binary: true,
                supports_gs1: true,
                supports_module_styling: true,
                supports_logo: true,
                has_hri: false,
                aliases: &[],
            },
            Symbology::DataMatrix => SymbologyInfo {
                id: self,
                slug: "data_matrix",
                name: "Data Matrix",
                kind: Matrix,
                description: "Compact square or rectangular block code with an L-shaped solid \
                              finder on two edges. Standard for marking small parts, \
                              electronics and pharmaceutical packaging.",
                ecc: Fixed {
                    note: "Reed-Solomon ECC200 is fixed by the standard; capacity is chosen \
                           automatically from the payload size.",
                },
                input_rule: "Any text or binary payload, up to 2335 alphanumeric characters.",
                example: "PART-40219-REV-C",
                supports_binary: true,
                supports_gs1: true,
                supports_module_styling: true,
                supports_logo: false,
                has_hri: false,
                aliases: &["dm", "ecc200"],
            },
            Symbology::Aztec => SymbologyInfo {
                id: self,
                slug: "aztec",
                name: "Aztec Code",
                kind: Matrix,
                description: "Square 2D code with a bullseye finder at its centre. Needs no \
                              quiet zone, which is why transport tickets favour it.",
                ecc: Range {
                    min: 5,
                    max: 95,
                    default: 23,
                    note: "Percentage of the symbol given over to error-correction words. \
                           The standard recommends at least 25%.",
                },
                input_rule: "Any text or binary payload, up to ~3067 characters.",
                example: "BOARDING-PASS-9F2A",
                supports_binary: true,
                supports_gs1: false,
                supports_module_styling: true,
                supports_logo: false,
                has_hri: false,
                aliases: &["aztec_code"],
            },
            Symbology::Pdf417 => SymbologyInfo {
                id: self,
                slug: "pdf417",
                name: "PDF417",
                kind: Stacked,
                description: "Wide stacked symbology built from rows of 17-module codewords. \
                              Used on driving licences, boarding passes and shipping labels.",
                ecc: Range {
                    min: 0,
                    max: 8,
                    default: 2,
                    note: "Security level. Each step roughly doubles the correction codewords \
                           and the symbol size.",
                },
                input_rule: "Any text or binary payload, up to ~1850 text characters.",
                example: "SHIPMENT 4471-B",
                supports_binary: true,
                supports_gs1: false,
                supports_module_styling: false,
                supports_logo: false,
                has_hri: false,
                aliases: &[],
            },
            Symbology::Ean13 => SymbologyInfo {
                id: self,
                slug: "ean13",
                name: "EAN-13",
                kind: Linear,
                description: "The 13-digit retail product code used worldwide (GTIN-13).",
                ecc: Fixed {
                    note: "A single modulo-10 check digit; no error correction.",
                },
                input_rule: "12 digits (the check digit is calculated) or 13 digits (the \
                             13th must be the correct check digit).",
                example: "5901234123457",
                supports_binary: false,
                supports_gs1: false,
                supports_module_styling: false,
                supports_logo: false,
                has_hri: true,
                aliases: &["gtin13"],
            },
            Symbology::Ean8 => SymbologyInfo {
                id: self,
                slug: "ean8",
                name: "EAN-8",
                kind: Linear,
                description: "Short 8-digit retail code for packages too small for EAN-13.",
                ecc: Fixed {
                    note: "A single modulo-10 check digit; no error correction.",
                },
                input_rule: "7 digits (the check digit is calculated) or 8 digits.",
                example: "96385074",
                supports_binary: false,
                supports_gs1: false,
                supports_module_styling: false,
                supports_logo: false,
                has_hri: true,
                aliases: &["gtin8"],
            },
            Symbology::UpcA => SymbologyInfo {
                id: self,
                slug: "upca",
                name: "UPC-A",
                kind: Linear,
                description: "The 12-digit North American retail code (GTIN-12).",
                ecc: Fixed {
                    note: "A single modulo-10 check digit; no error correction.",
                },
                input_rule: "11 digits (the check digit is calculated) or 12 digits.",
                example: "036000291452",
                supports_binary: false,
                supports_gs1: false,
                supports_module_styling: false,
                supports_logo: false,
                has_hri: true,
                aliases: &["upc"],
            },
            Symbology::UpcE => SymbologyInfo {
                id: self,
                slug: "upce",
                name: "UPC-E",
                kind: Linear,
                description: "Zero-suppressed 8-digit UPC for small packages.",
                ecc: Fixed {
                    note: "A single modulo-10 check digit; no error correction.",
                },
                input_rule: "7 digits (the check digit is calculated) or 8 digits, \
                             beginning with 0 or 1.",
                example: "01234565",
                supports_binary: false,
                supports_gs1: false,
                supports_module_styling: false,
                supports_logo: false,
                has_hri: true,
                aliases: &[],
            },
            Symbology::Code128 => SymbologyInfo {
                id: self,
                slug: "code128",
                name: "Code 128",
                kind: Linear,
                description: "Dense variable-length code covering the full ASCII range. The \
                              default choice for logistics and GS1-128 labels.",
                ecc: Fixed {
                    note: "A modulo-103 check character; no error correction.",
                },
                input_rule: "ASCII characters 0-127 (Latin-1 via the extended code set).",
                example: "SHIP-1029384",
                supports_binary: false,
                supports_gs1: true,
                supports_module_styling: false,
                supports_logo: false,
                has_hri: true,
                aliases: &["c128"],
            },
            Symbology::Code39 => SymbologyInfo {
                id: self,
                slug: "code39",
                name: "Code 39",
                kind: Linear,
                description: "Self-checking alphanumeric code. Verbose but readable by almost \
                              any scanner ever made.",
                ecc: Fixed {
                    note: "Optional modulo-43 check character; no error correction.",
                },
                input_rule: "Digits, A-Z, space and - . $ / + %",
                example: "BARQ-39",
                supports_binary: false,
                supports_gs1: false,
                supports_module_styling: false,
                supports_logo: false,
                has_hri: true,
                aliases: &["c39", "3of9"],
            },
            Symbology::Code93 => SymbologyInfo {
                id: self,
                slug: "code93",
                name: "Code 93",
                kind: Linear,
                description: "A denser, higher-integrity successor to Code 39.",
                ecc: Fixed {
                    note: "Two check characters; no error correction.",
                },
                input_rule: "Digits, A-Z, space and - . $ / + %",
                example: "BARQ-93",
                supports_binary: false,
                supports_gs1: false,
                supports_module_styling: false,
                supports_logo: false,
                has_hri: true,
                aliases: &["c93"],
            },
            Symbology::Itf => SymbologyInfo {
                id: self,
                slug: "itf",
                name: "Interleaved 2 of 5",
                kind: Linear,
                description: "Compact numeric-only code, printed on corrugated shipping \
                              cartons as ITF-14.",
                ecc: Fixed {
                    note: "Optional modulo-10 check digit; no error correction.",
                },
                input_rule: "An even number of digits.",
                example: "1234567890",
                supports_binary: false,
                supports_gs1: false,
                supports_module_styling: false,
                supports_logo: false,
                has_hri: true,
                aliases: &["itf14", "i2of5"],
            },
            Symbology::Codabar => SymbologyInfo {
                id: self,
                slug: "codabar",
                name: "Codabar",
                kind: Linear,
                description: "Numeric code with letter start/stop characters. Still used by \
                              blood banks, libraries and photo labs.",
                ecc: Fixed {
                    note: "No check character by default; no error correction.",
                },
                input_rule: "Digits and - $ : / . +, wrapped in a start and stop letter A-D.",
                example: "A123456789B",
                supports_binary: false,
                supports_gs1: false,
                supports_module_styling: false,
                supports_logo: false,
                has_hri: true,
                aliases: &["nw7"],
            },
            Symbology::Telepen => SymbologyInfo {
                id: self,
                slug: "telepen",
                name: "Telepen",
                kind: Linear,
                description: "Full 7-bit ASCII code, common in UK libraries and education.",
                ecc: Fixed {
                    note: "A modulo-127 check character; no error correction.",
                },
                input_rule: "ASCII characters 0-127.",
                example: "BARQ123",
                supports_binary: false,
                supports_gs1: false,
                supports_module_styling: false,
                supports_logo: false,
                has_hri: true,
                aliases: &[],
            },
        }
    }

    /// Parse a slug, alias or display name, case- and separator-insensitive.
    pub fn parse(s: &str) -> Result<Symbology> {
        let norm = normalise(s);
        for sym in Self::ALL {
            let info = sym.info();
            if normalise(info.slug) == norm
                || normalise(info.name) == norm
                || info.aliases.iter().any(|a| normalise(a) == norm)
            {
                return Ok(*sym);
            }
        }
        Err(BarqError::invalid(format!(
            "unknown symbology `{s}` (try one of: {})",
            Self::ALL
                .iter()
                .map(|s| s.slug())
                .collect::<Vec<_>>()
                .join(", ")
        )))
    }
}

fn normalise(s: &str) -> String {
    s.chars()
        .filter(|c| c.is_ascii_alphanumeric())
        .map(|c| c.to_ascii_lowercase())
        .collect()
}

impl std::fmt::Display for Symbology {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.slug())
    }
}

impl std::str::FromStr for Symbology {
    type Err = BarqError;
    fn from_str(s: &str) -> Result<Self> {
        Symbology::parse(s)
    }
}

/// Modulo-10 check digit used by EAN-13, EAN-8, UPC-A and UPC-E.
///
/// `digits` must be the payload *without* the check digit.
pub fn gtin_check_digit(digits: &str) -> Result<u8> {
    if digits.is_empty() || !digits.bytes().all(|b| b.is_ascii_digit()) {
        return Err(BarqError::invalid("check digit input must be digits only"));
    }
    // Weights alternate 3,1,3,1... reading right to left from the check position.
    let sum: u32 = digits
        .bytes()
        .rev()
        .enumerate()
        .map(|(i, b)| {
            let d = (b - b'0') as u32;
            if i % 2 == 0 {
                d * 3
            } else {
                d
            }
        })
        .sum();
    Ok(((10 - (sum % 10)) % 10) as u8)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_slugs_aliases_and_names_loosely() {
        assert_eq!(Symbology::parse("qr").unwrap(), Symbology::Qr);
        assert_eq!(Symbology::parse("QR Code").unwrap(), Symbology::Qr);
        assert_eq!(
            Symbology::parse("data-matrix").unwrap(),
            Symbology::DataMatrix
        );
        assert_eq!(
            Symbology::parse("DataMatrix").unwrap(),
            Symbology::DataMatrix
        );
        assert_eq!(Symbology::parse("ecc200").unwrap(), Symbology::DataMatrix);
        assert_eq!(Symbology::parse("EAN_13").unwrap(), Symbology::Ean13);
        assert_eq!(
            Symbology::parse("interleaved 2 of 5").unwrap(),
            Symbology::Itf
        );
    }

    #[test]
    fn rejects_unknown_symbology_with_a_helpful_list() {
        let err = Symbology::parse("qrz").unwrap_err().to_string();
        assert!(err.contains("qrz"), "{err}");
        assert!(err.contains("data_matrix"), "{err}");
    }

    #[test]
    fn every_symbology_round_trips_through_rxing_format() {
        for sym in Symbology::ALL {
            let f = sym.barcode_format();
            assert_eq!(
                Symbology::from_barcode_format(&f),
                Some(*sym),
                "{sym} did not round-trip"
            );
        }
    }

    #[test]
    fn no_lookup_key_is_claimed_by_two_symbologies() {
        // Keys within one symbology may normalise to the same string — "qr" and
        // "QR Code", or "data_matrix" and "Data Matrix" — which is harmless.
        // What must never happen is two *different* symbologies claiming one.
        let mut owner: std::collections::HashMap<String, Symbology> =
            std::collections::HashMap::new();
        for sym in Symbology::ALL {
            let info = sym.info();
            for key in [info.slug, info.name]
                .into_iter()
                .chain(info.aliases.iter().copied())
            {
                if let Some(other) = owner.insert(normalise(key), *sym) {
                    assert_eq!(other, *sym, "`{key}` is claimed by {other} and {sym}");
                }
            }
        }
        // Every key must round-trip through the parser to its owner.
        for (key, sym) in owner {
            assert_eq!(Symbology::parse(&key).unwrap(), sym, "key `{key}`");
        }
    }

    #[test]
    fn gtin_check_digit_matches_known_codes() {
        // 5901234123457 — the canonical EAN-13 example.
        assert_eq!(gtin_check_digit("590123412345").unwrap(), 7);
        // 036000291452 — UPC-A for a real retail product.
        assert_eq!(gtin_check_digit("03600029145").unwrap(), 2);
        // 96385074 — canonical EAN-8 example.
        assert_eq!(gtin_check_digit("9638507").unwrap(), 4);
    }

    #[test]
    fn gtin_check_digit_rejects_non_digits() {
        assert!(gtin_check_digit("12345a").is_err());
        assert!(gtin_check_digit("").is_err());
    }
}
