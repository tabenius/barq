// SPDX-License-Identifier: GPL-2.0-or-later
//! Cross-checks the vector backends against renderers we did not write.
//!
//! The unit tests can only prove that the PDF and EPS writers emit the
//! operators we intended. That is not the same as proving a real RIP draws the
//! symbol correctly — a sign error in the page flip, a wrong winding rule or a
//! bad image matrix all produce plausible-looking output that no self-check
//! would catch.
//!
//! So each vector format is handed to an independent renderer, rasterised, and
//! scanned back with our own decoder. If the geometry is wrong the payload does
//! not come back.
//!
//! Ghostscript and librsvg are optional: when a tool is missing the case is
//! skipped with a note rather than failing, so the suite still runs on a
//! machine without them.

use barq_core::api::{run_encode, EncodeRequest};
use barq_core::{DecodeOptions, OutputFormat, Symbology};
use std::path::Path;
use std::process::Command;

fn have(tool: &str) -> bool {
    Command::new(tool)
        .arg("--version")
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .status()
        .map(|s| s.success())
        .unwrap_or(false)
}

/// Encode `data` and write it to `path` in the given format.
fn write(data: &str, sym: Symbology, format: OutputFormat, style: serde_json::Value, path: &Path) {
    let mut req = EncodeRequest::new(data, sym);
    req.output.format = format;
    req.style = Some(style);
    let out = run_encode(&req).unwrap_or_else(|e| panic!("{format} encode failed: {e}"));
    std::fs::write(path, &out.rendered.bytes).expect("could not write the temporary file");
}

/// Decode a rendered PNG and return the payloads found.
fn scan(path: &Path) -> Vec<String> {
    let bytes = std::fs::read(path).expect("renderer produced no output file");
    match barq_core::decode::decode_image_bytes(&bytes, &DecodeOptions::default()) {
        Ok(found) => found.into_iter().map(|r| r.text).collect(),
        Err(e) => panic!("could not scan {}: {e}", path.display()),
    }
}

fn tmp(name: &str) -> std::path::PathBuf {
    std::env::temp_dir().join(format!("barq-xrender-{}-{name}", std::process::id()))
}

fn ghostscript(input: &Path, output: &Path, eps: bool) -> bool {
    let mut cmd = Command::new("gs");
    cmd.args([
        "-q",
        "-dNOPAUSE",
        "-dBATCH",
        "-dSAFER",
        "-sDEVICE=pnggray",
        "-r150",
    ]);
    if eps {
        cmd.arg("-dEPSCrop");
    }
    cmd.arg(format!("-sOutputFile={}", output.display()));
    cmd.arg(input);
    cmd.status().map(|s| s.success()).unwrap_or(false)
}

#[test]
fn ghostscript_renders_our_pdf_into_a_scannable_symbol() {
    if !have("gs") {
        eprintln!("skipped: ghostscript is not installed");
        return;
    }
    let (src, png) = (tmp("pdf.pdf"), tmp("pdf.png"));
    write(
        "https://example.com/pdf-cross-check",
        Symbology::Qr,
        OutputFormat::Pdf,
        serde_json::json!({ "scale": 8.0 }),
        &src,
    );
    assert!(
        ghostscript(&src, &png, false),
        "ghostscript failed on the PDF"
    );
    assert!(
        scan(&png).contains(&"https://example.com/pdf-cross-check".to_string()),
        "the PDF did not survive a round trip through ghostscript"
    );
}

#[test]
fn ghostscript_renders_our_eps_into_a_scannable_symbol() {
    if !have("gs") {
        eprintln!("skipped: ghostscript is not installed");
        return;
    }
    let (src, png) = (tmp("eps.eps"), tmp("eps.png"));
    write(
        "https://example.com/eps-cross-check",
        Symbology::Qr,
        OutputFormat::Eps,
        serde_json::json!({ "scale": 8.0 }),
        &src,
    );
    assert!(
        ghostscript(&src, &png, true),
        "ghostscript failed on the EPS"
    );
    assert!(
        scan(&png).contains(&"https://example.com/eps-cross-check".to_string()),
        "the EPS did not survive a round trip through ghostscript"
    );
}

#[test]
fn librsvg_renders_our_svg_into_a_scannable_symbol() {
    if !have("rsvg-convert") {
        eprintln!("skipped: rsvg-convert is not installed");
        return;
    }
    let (src, png) = (tmp("svg.svg"), tmp("svg.png"));
    write(
        "https://example.com/svg-cross-check",
        Symbology::Qr,
        OutputFormat::Svg,
        // A styled symbol exercises the parts a plain grid would not: rounded
        // geometry, per-module gradient colours and the reverse-wound eye rings.
        serde_json::json!({
            "scale": 8.0,
            "module_shape": "rounded",
            "corner_radius": 0.35,
            "finder": { "shape": "circle" },
            "foreground": {
                "type": "linear",
                "angle": 45.0,
                "stops": [
                    { "at": 0.0, "color": { "r": 14, "g": 107, "b": 168, "a": 255 } },
                    { "at": 1.0, "color": { "r": 0,  "g": 0,   "b": 0,   "a": 255 } }
                ]
            }
        }),
        &src,
    );
    let ok = Command::new("rsvg-convert")
        .args(["-w", "600", "-o"])
        .arg(&png)
        .arg(&src)
        .status()
        .map(|s| s.success())
        .unwrap_or(false);
    assert!(ok, "rsvg-convert failed on the SVG");
    assert!(
        scan(&png).contains(&"https://example.com/svg-cross-check".to_string()),
        "the styled SVG did not survive a round trip through librsvg"
    );
}

#[test]
fn ghostscript_reads_the_human_readable_text_we_position_ourselves() {
    // EAN-13 is the strictest case for the vector backends: guard bars that
    // must extend below the others, and base-14 text we centre using our own
    // width tables rather than the renderer's.
    if !have("gs") {
        eprintln!("skipped: ghostscript is not installed");
        return;
    }
    for (format, eps, name) in [
        (OutputFormat::Pdf, false, "ean.pdf"),
        (OutputFormat::Eps, true, "ean.eps"),
    ] {
        let (src, png) = (tmp(name), tmp(&format!("{name}.png")));
        write(
            "5901234123457",
            Symbology::Ean13,
            format,
            serde_json::json!({ "scale": 4.0, "bar_height": 60.0 }),
            &src,
        );
        assert!(
            ghostscript(&src, &png, eps),
            "ghostscript failed on {format}"
        );
        assert!(
            scan(&png).contains(&"5901234123457".to_string()),
            "{format} EAN-13 did not survive ghostscript"
        );
    }
}
