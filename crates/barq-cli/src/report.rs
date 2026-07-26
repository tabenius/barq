// SPDX-License-Identifier: GPL-2.0-or-later
//! Human-readable console output.
//!
//! Everything here goes to standard error, except the tables and decode results
//! that *are* the answer — so `barq encode ... > code.png` stays clean while
//! still telling you when the symbol is unlikely to scan.

use anyhow::Result;
use barq_core::api::capabilities;
use barq_core::symbology::EccScale;
use barq_core::{DecodeResult, Preset, Severity, Symbology, Warning};

/// Print scannability warnings to standard error.
pub fn warnings(list: &[Warning]) {
    for w in list {
        let label = match w.severity {
            Severity::Warning => "warning",
            Severity::Info => "note",
        };
        eprintln!("barq: {label}: {} [{}]", w.message, w.code);
    }
}

/// Print decode results.
pub fn decoded(results: &[DecodeResult], verbose: bool) {
    for (i, r) in results.iter().enumerate() {
        if results.len() > 1 {
            println!("--- {} of {} ---", i + 1, results.len());
        }
        println!("{}", r.text);
        if verbose {
            eprintln!("  format:    {}", r.format);
            if let Some(s) = r.symbology {
                eprintln!("  symbology: {s}");
            }
            if let Some(b) = &r.bytes_base64 {
                eprintln!("  raw bytes: {b}");
            }
            if !r.points.is_empty() {
                let pts: Vec<String> = r
                    .points
                    .iter()
                    .map(|p| format!("({:.0},{:.0})", p[0], p[1]))
                    .collect();
                eprintln!("  points:    {}", pts.join(" "));
            }
            for (k, v) in &r.metadata {
                eprintln!("  {k}: {v}");
            }
        }
    }
}

/// The symbology table, or one symbology in detail.
pub fn formats(json: bool, only: Option<Symbology>) -> Result<()> {
    if json {
        let list: Vec<_> = match only {
            Some(s) => vec![s.info()],
            None => Symbology::ALL.iter().map(|s| s.info()).collect(),
        };
        println!("{}", serde_json::to_string_pretty(&list)?);
        return Ok(());
    }

    if let Some(sym) = only {
        let i = sym.info();
        println!("{}  ({})", i.name, i.slug);
        println!();
        println!("{}", wrap(i.description, 76, "  "));
        println!();
        println!("  kind:      {:?}", i.kind);
        println!(
            "  accepts:   {}",
            wrap(i.input_rule, 66, "             ").trim_start()
        );
        println!("  example:   {}", i.example);
        println!("  ecc:       {}", describe_ecc(&i.ecc));
        if !i.aliases.is_empty() {
            println!("  aliases:   {}", i.aliases.join(", "));
        }
        let mut caps = Vec::new();
        if i.supports_binary {
            caps.push("binary payloads");
        }
        if i.supports_gs1 {
            caps.push("GS1");
        }
        if i.supports_module_styling {
            caps.push("module styling");
        }
        if i.supports_logo {
            caps.push("logo overlay");
        }
        if i.has_hri {
            caps.push("human-readable text");
        }
        println!("  supports:  {}", caps.join(", "));
        return Ok(());
    }

    println!("{:<13} {:<22} {:<8} ACCEPTS", "SLUG", "NAME", "KIND");
    for sym in Symbology::ALL {
        let i = sym.info();
        let kind = format!("{:?}", i.kind).to_lowercase();
        println!(
            "{:<13} {:<22} {:<8} {}",
            i.slug,
            i.name,
            kind,
            truncate(i.input_rule, 46)
        );
    }
    println!();
    println!("`barq formats <SLUG>` describes one in full.");
    Ok(())
}

fn describe_ecc(scale: &EccScale) -> String {
    match scale {
        EccScale::Levels {
            values,
            default,
            recovery_percent,
        } => {
            let pairs: Vec<String> = values
                .iter()
                .zip(recovery_percent)
                .map(|(v, p)| format!("{v} (~{p}%)"))
                .collect();
            format!("{} — default {default}", pairs.join(", "))
        }
        EccScale::Range {
            min,
            max,
            default,
            note,
        } => format!("{min}-{max}, default {default}. {note}"),
        EccScale::Fixed { note } => note.to_string(),
    }
}

/// The preset table.
pub fn presets(json: bool) -> Result<()> {
    let caps = capabilities();
    if json {
        println!("{}", serde_json::to_string_pretty(&caps.presets)?);
        return Ok(());
    }
    println!("{:<10} {:<12} STYLE", "SLUG", "NAME");
    for p in Preset::ALL {
        let s = p.style();
        let shape = format!("{:?}", s.module_shape).to_lowercase();
        let gradient = matches!(s.foreground, barq_core::Paint::Linear { .. });
        let mut notes = vec![format!("{shape} modules")];
        if gradient {
            notes.push("gradient".into());
        }
        if s.module_gap > 0.0 {
            notes.push(format!("gap {:.2}", s.module_gap));
        }
        if s.invert || s.background.average().relative_luminance() < 0.5 {
            notes.push("dark background".into());
        }
        println!("{:<10} {:<12} {}", p.slug(), p.label(), notes.join(", "));
    }
    Ok(())
}

fn truncate(s: &str, max: usize) -> String {
    let flat: String = s.split_whitespace().collect::<Vec<_>>().join(" ");
    if flat.chars().count() <= max {
        return flat;
    }
    let cut: String = flat.chars().take(max.saturating_sub(1)).collect();
    format!("{}…", cut.trim_end())
}

/// Wrap text to `width`, prefixing every line with `indent`.
fn wrap(s: &str, width: usize, indent: &str) -> String {
    let mut out = String::new();
    let mut line = String::new();
    for word in s.split_whitespace() {
        if !line.is_empty() && line.chars().count() + 1 + word.chars().count() > width {
            out.push_str(indent);
            out.push_str(&line);
            out.push('\n');
            line.clear();
        }
        if !line.is_empty() {
            line.push(' ');
        }
        line.push_str(word);
    }
    if !line.is_empty() {
        out.push_str(indent);
        out.push_str(&line);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn truncate_collapses_whitespace_and_marks_elision() {
        assert_eq!(truncate("a  b\n c", 20), "a b c");
        let long = truncate("the quick brown fox jumps over the lazy dog", 12);
        assert!(long.ends_with('…'));
        assert!(long.chars().count() <= 12);
    }

    #[test]
    fn wrap_respects_the_width_and_indents_every_line() {
        let text = "one two three four five six seven eight nine ten eleven twelve";
        let wrapped = wrap(text, 20, ">>");
        for line in wrapped.lines() {
            assert!(line.starts_with(">>"), "{line:?}");
            assert!(line.chars().count() <= 22, "{line:?}");
        }
        // No words may be lost.
        let joined: Vec<&str> = wrapped.split_whitespace().filter(|w| *w != ">>").collect();
        assert_eq!(joined.join(" ").replace(">>", ""), text);
    }

    #[test]
    fn ecc_descriptions_cover_all_three_scale_kinds() {
        let qr = describe_ecc(&Symbology::Qr.info().ecc);
        assert!(qr.contains("L (~7%)") && qr.contains("default M"), "{qr}");

        let pdf = describe_ecc(&Symbology::Pdf417.info().ecc);
        assert!(pdf.contains("0-8") && pdf.contains("default 2"), "{pdf}");

        let ean = describe_ecc(&Symbology::Ean13.info().ecc);
        assert!(ean.contains("check digit"), "{ean}");
    }

    #[test]
    fn the_tables_render_for_every_symbology_and_preset() {
        // Exercised for panics rather than exact layout, which is cosmetic.
        formats(false, None).unwrap();
        for sym in Symbology::ALL {
            formats(false, Some(*sym)).unwrap();
        }
        formats(true, None).unwrap();
        presets(false).unwrap();
        presets(true).unwrap();
    }
}
