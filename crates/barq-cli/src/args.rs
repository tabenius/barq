// SPDX-License-Identifier: GPL-2.0-or-later
//! Command-line surface.
//!
//! Style flags are collected into a JSON patch rather than a `Style` struct, so
//! that only the flags actually given override the preset — the same merge
//! semantics the HTTP API offers.

use anyhow::{Context, Result};
use barq_core::encode::{Code128Set, DataMatrixShape, EncodeOptions};
use barq_core::render::{OutputFormat, RasterOptions};
use barq_core::{Preset, Symbology};
use clap::{Args, Parser, Subcommand, ValueEnum};
use std::io::Read;
use std::net::{IpAddr, Ipv4Addr};
use std::path::PathBuf;

#[derive(Parser, Debug)]
#[command(
    name = "barq",
    version,
    about = "Generate and scan QR codes, Data Matrix, Aztec, PDF417, EAN/UPC and more",
    long_about = "barq generates and scans barcodes.\n\n\
                  Encoding covers QR Code, Data Matrix, Aztec, PDF417 and the linear \
                  symbologies (EAN-13/8, UPC-A/E, Code 128/39/93, ITF, Codabar, Telepen), \
                  with output as SVG, PDF, EPS, PNG, WebP, GIF, JPEG, or straight into \
                  your terminal.\n\n\
                  Scanning reads all of those plus MaxiCode, Micro QR and GS1 DataBar.\n\n\
                  `barq serve` exposes the same functionality as a JSON API on localhost; \
                  the desktop app starts that server automatically."
)]
pub struct Cli {
    #[command(subcommand)]
    pub command: Command,
}

#[derive(Subcommand, Debug)]
pub enum Command {
    /// Create a barcode.
    #[command(visible_alias = "e")]
    // Boxed because the argument set is much larger than the other variants.
    Encode(Box<EncodeArgs>),

    /// Read barcodes out of an image.
    #[command(visible_alias = "d")]
    Decode(DecodeArgs),

    /// Run the JSON API on localhost.
    Serve(ServeArgs),

    /// List the supported symbologies and what they accept.
    Formats(FormatsArgs),

    /// List the built-in style presets.
    Presets {
        /// Emit JSON instead of a table.
        #[arg(long)]
        json: bool,
    },
}

#[derive(Args, Debug)]
pub struct EncodeArgs {
    /// The payload. Use `-` to read it from standard input.
    #[arg(value_name = "DATA")]
    pub data: String,

    /// Symbology: qr, data_matrix, aztec, pdf417, ean13, ean8, upca, upce,
    /// code128, code39, code93, itf, codabar, telepen.
    #[arg(short, long, default_value = "qr", value_parser = parse_symbology)]
    pub symbology: Symbology,

    /// Write to this file. Defaults to standard output.
    #[arg(short, long, value_name = "FILE")]
    pub output: Option<PathBuf>,

    /// Output format. Inferred from the output file's extension, or from
    /// whether standard output is a terminal.
    #[arg(short, long, value_parser = parse_format)]
    pub format: Option<OutputFormat>,

    /// Emit the full JSON response (metrics, warnings and a data URL) instead
    /// of the image itself.
    #[arg(long)]
    pub json: bool,

    /// Suppress the warning and progress messages on standard error.
    #[arg(short, long)]
    pub quiet: bool,

    /// Keep the JSON API running after writing the symbol.
    #[arg(long)]
    pub serve: bool,

    // ---- encoder options ------------------------------------------------
    /// Error correction. QR takes L/M/Q/H, Aztec a percentage (5-95), PDF417 a
    /// level (0-8). Ignored by symbologies with fixed correction.
    #[arg(long)]
    pub ecc: Option<String>,

    /// Character set for the payload bytes, e.g. UTF-8, ISO-8859-1, Shift_JIS.
    #[arg(long)]
    pub charset: Option<String>,

    /// Encode as GS1 (QR, Data Matrix and Code 128).
    #[arg(long)]
    pub gs1: bool,

    /// Pin the QR version (1-40) instead of auto-sizing.
    #[arg(long, value_name = "1-40")]
    pub qr_version: Option<u32>,

    /// Pin the QR mask pattern (0-7).
    #[arg(long, value_name = "0-7")]
    pub qr_mask: Option<u32>,

    /// Data Matrix symbol shape.
    #[arg(long, value_enum, default_value_t = DmShapeArg::Auto)]
    pub dm_shape: DmShapeArg,

    /// Aztec layers: 1-32 for full symbols, -1..-4 for compact ones.
    #[arg(long, allow_negative_numbers = true)]
    pub aztec_layers: Option<i32>,

    /// PDF417 column range, as MIN,MAX within 1-30.
    #[arg(long, value_name = "MIN,MAX")]
    pub pdf417_columns: Option<String>,

    /// PDF417 row range, as MIN,MAX within 3-90.
    #[arg(long, value_name = "MIN,MAX")]
    pub pdf417_rows: Option<String>,

    /// Force a Code 128 code set.
    #[arg(long, value_enum, default_value_t = Code128Arg::Auto)]
    pub code128_set: Code128Arg,

    // ---- styling --------------------------------------------------------
    /// Start from a named style: classic, soft, dots, fluid, midnight, sunset,
    /// ocean, thermal.
    #[arg(long, value_parser = parse_preset)]
    pub preset: Option<Preset>,

    /// Output units per module. For raster output this is pixels per module.
    #[arg(long)]
    pub scale: Option<f64>,

    /// Quiet zone in modules. Defaults to each specification's minimum.
    #[arg(long)]
    pub quiet_zone: Option<f64>,

    /// Bar height in modules, for the linear symbologies.
    #[arg(long)]
    pub bar_height: Option<f64>,

    /// Module colour: a hex code, an `rgb()` value, a CSS colour name, or
    /// `transparent`.
    #[arg(long, value_name = "COLOR")]
    pub fg: Option<String>,

    /// Background colour.
    #[arg(long, value_name = "COLOR")]
    pub bg: Option<String>,

    /// Two-stop foreground gradient, as `COLOR,COLOR[,ANGLE]`.
    #[arg(long, value_name = "A,B[,DEG]")]
    pub gradient: Option<String>,

    /// Module shape: square, rounded, circle, dot, diamond, squircle, cross,
    /// star, fluid, horizontal, vertical.
    #[arg(long)]
    pub shape: Option<String>,

    /// Shrink each module by this fraction of its cell (0.0-0.4).
    #[arg(long)]
    pub gap: Option<f64>,

    /// Corner radius as a fraction of a module (0.0-0.5).
    #[arg(long)]
    pub radius: Option<f64>,

    /// QR eye shape: match, square, rounded, circle, leaf.
    #[arg(long)]
    pub finder_shape: Option<String>,

    /// QR eye ring colour.
    #[arg(long, value_name = "COLOR")]
    pub finder_ring: Option<String>,

    /// QR eye pupil colour.
    #[arg(long, value_name = "COLOR")]
    pub finder_center: Option<String>,

    /// Overlay this image at the centre (QR only).
    #[arg(long, value_name = "FILE")]
    pub logo: Option<PathBuf>,

    /// Logo width as a fraction of the symbol (0.02-0.5). Above 0.25 you want
    /// `--ecc H`.
    #[arg(long)]
    pub logo_scale: Option<f64>,

    /// Swap the foreground and background.
    #[arg(long)]
    pub invert: bool,

    /// Rotate the finished symbol.
    #[arg(long, value_enum, default_value_t = RotateArg::None)]
    pub rotate: RotateArg,

    /// Do not draw the human-readable text under a linear symbol.
    #[arg(long)]
    pub no_hri: bool,

    /// Human-readable text size, in modules.
    #[arg(long)]
    pub hri_size: Option<f64>,

    /// Human-readable text font family.
    #[arg(long)]
    pub hri_font: Option<String>,

    /// Draw a card behind the symbol, with this padding in modules.
    #[arg(long, value_name = "MODULES")]
    pub frame: Option<f64>,

    /// Caption drawn under the card. Implies `--frame`.
    #[arg(long)]
    pub caption: Option<String>,

    /// Raw style JSON, merged last. Either inline JSON or `@path/to/file.json`.
    /// Everything the API accepts is available here.
    #[arg(long, value_name = "JSON")]
    pub style_json: Option<String>,

    // ---- raster sizing --------------------------------------------------
    /// Output width in pixels. Preserves the aspect ratio unless `--height` is
    /// also given.
    #[arg(long)]
    pub width: Option<u32>,

    /// Output height in pixels.
    #[arg(long)]
    pub height: Option<u32>,

    /// Multiply the natural output size, e.g. 2 for a @2x asset.
    #[arg(long, value_name = "FACTOR")]
    pub raster_scale: Option<f64>,

    /// JPEG quality, 1-100.
    #[arg(long, value_name = "1-100")]
    pub quality: Option<u8>,

    // ---- server ---------------------------------------------------------
    /// Port for `--serve`.
    #[arg(long, default_value_t = barq_api::DEFAULT_PORT)]
    pub port: u16,

    /// Bearer token required by the API started with `--serve`.
    #[arg(long)]
    pub token: Option<String>,
}

#[derive(Copy, Clone, Debug, PartialEq, Eq, ValueEnum)]
pub enum DmShapeArg {
    Auto,
    Square,
    Rectangle,
}

#[derive(Copy, Clone, Debug, PartialEq, Eq, ValueEnum)]
pub enum Code128Arg {
    Auto,
    A,
    B,
    C,
}

#[derive(Copy, Clone, Debug, PartialEq, Eq, ValueEnum)]
pub enum RotateArg {
    None,
    #[value(name = "90")]
    Cw90,
    #[value(name = "180")]
    Cw180,
    #[value(name = "270")]
    Cw270,
}

impl EncodeArgs {
    /// The payload, reading standard input when it is `-`.
    pub fn read_data(&self) -> Result<String> {
        if self.data != "-" {
            return Ok(self.data.clone());
        }
        let mut buf = String::new();
        std::io::stdin()
            .read_to_string(&mut buf)
            .context("could not read the payload from standard input")?;
        // A trailing newline from `echo` is almost never meant to be encoded.
        Ok(buf.trim_end_matches(['\n', '\r']).to_string())
    }

    pub fn encode_options(&self) -> Result<EncodeOptions> {
        Ok(EncodeOptions {
            ecc: self.ecc.clone(),
            charset: self.charset.clone(),
            gs1: self.gs1,
            qr_version: self.qr_version,
            qr_mask: self.qr_mask,
            data_matrix_shape: match self.dm_shape {
                DmShapeArg::Auto => DataMatrixShape::Auto,
                DmShapeArg::Square => DataMatrixShape::Square,
                DmShapeArg::Rectangle => DataMatrixShape::Rectangle,
            },
            aztec_layers: self.aztec_layers,
            pdf417_columns: parse_pair(self.pdf417_columns.as_deref(), "--pdf417-columns")?,
            pdf417_rows: parse_pair(self.pdf417_rows.as_deref(), "--pdf417-rows")?,
            code128_set: match self.code128_set {
                Code128Arg::Auto => Code128Set::Auto,
                Code128Arg::A => Code128Set::A,
                Code128Arg::B => Code128Set::B,
                Code128Arg::C => Code128Set::C,
            },
            ..Default::default()
        })
    }

    pub fn raster_options(&self) -> RasterOptions {
        RasterOptions {
            width: self.width,
            height: self.height,
            scale: self.raster_scale,
            quality: self.quality,
        }
    }

    /// Collect the style flags into a JSON patch.
    ///
    /// Returning `None` when nothing was set is what lets `--preset` come
    /// through untouched.
    pub fn style_overrides(&self) -> Result<Option<serde_json::Value>> {
        use serde_json::{json, Map, Value};
        let mut m = Map::new();

        let mut set = |k: &str, v: Value| {
            m.insert(k.to_string(), v);
        };

        if let Some(v) = self.scale {
            set("scale", json!(v));
        }
        if let Some(v) = self.quiet_zone {
            set("quiet_zone", json!(v));
        }
        if let Some(v) = self.bar_height {
            set("bar_height", json!(v));
        }
        if let Some(v) = self.gap {
            set("module_gap", json!(v));
        }
        if let Some(v) = self.radius {
            set("corner_radius", json!(v));
        }
        if let Some(v) = &self.shape {
            set("module_shape", json!(v));
        }
        if self.invert {
            set("invert", json!(true));
        }
        if self.no_hri {
            set("hri", json!({ "show": false }));
        }
        if self.rotate != RotateArg::None {
            let v = match self.rotate {
                RotateArg::None => unreachable!(),
                RotateArg::Cw90 => "90",
                RotateArg::Cw180 => "180",
                RotateArg::Cw270 => "270",
            };
            set("rotation", json!(v));
        }

        if let Some(c) = &self.fg {
            set("foreground", solid(c)?);
        }
        if let Some(c) = &self.bg {
            set("background", solid(c)?);
        }
        if let Some(spec) = &self.gradient {
            set("foreground", gradient(spec)?);
        }

        let mut finder = Map::new();
        if let Some(s) = &self.finder_shape {
            finder.insert("shape".into(), json!(s));
        }
        if let Some(c) = &self.finder_ring {
            finder.insert("ring".into(), solid(c)?);
        }
        if let Some(c) = &self.finder_center {
            finder.insert("center".into(), solid(c)?);
        }
        if !finder.is_empty() {
            set("finder", Value::Object(finder));
        }

        if let Some(path) = &self.logo {
            use base64::Engine;
            let bytes = std::fs::read(path)
                .with_context(|| format!("could not read the logo {}", path.display()))?;
            let mut logo = Map::new();
            logo.insert(
                "image_base64".into(),
                json!(base64::engine::general_purpose::STANDARD.encode(bytes)),
            );
            if let Some(s) = self.logo_scale {
                logo.insert("scale".into(), json!(s));
            }
            set("logo", Value::Object(logo));
        }

        let mut hri = Map::new();
        if self.no_hri {
            hri.insert("show".into(), json!(false));
        }
        if let Some(v) = self.hri_size {
            hri.insert("font_size".into(), json!(v));
        }
        if let Some(v) = &self.hri_font {
            hri.insert("font_family".into(), json!(v));
        }
        if !hri.is_empty() {
            set("hri", Value::Object(hri));
        }

        if self.frame.is_some() || self.caption.is_some() {
            let mut frame = Map::new();
            if let Some(p) = self.frame {
                frame.insert("padding".into(), json!(p));
            }
            if let Some(c) = &self.caption {
                frame.insert("caption".into(), json!(c));
            }
            set("frame", Value::Object(frame));
        }

        // Raw JSON is merged last so it can override anything above.
        if let Some(raw) = &self.style_json {
            let text = match raw.strip_prefix('@') {
                Some(path) => std::fs::read_to_string(path)
                    .with_context(|| format!("could not read the style file {path}"))?,
                None => raw.clone(),
            };
            let parsed: Value =
                serde_json::from_str(&text).context("--style-json is not valid JSON")?;
            let obj = parsed
                .as_object()
                .context("--style-json must be a JSON object")?;
            for (k, v) in obj {
                m.insert(k.clone(), v.clone());
            }
        }

        Ok(if m.is_empty() {
            None
        } else {
            Some(Value::Object(m))
        })
    }

    pub fn server_args(&self) -> ServeArgs {
        ServeArgs {
            host: IpAddr::V4(Ipv4Addr::LOCALHOST),
            port: self.port,
            token: self.token.clone(),
            allow_origin: Vec::new(),
        }
    }
}

fn solid(spec: &str) -> Result<serde_json::Value> {
    let color = barq_core::parse_color(spec)?;
    Ok(serde_json::json!({ "type": "solid", "color": color }))
}

fn gradient(spec: &str) -> Result<serde_json::Value> {
    let parts: Vec<&str> = spec.split(',').map(str::trim).collect();
    if parts.len() < 2 || parts.len() > 3 {
        anyhow::bail!("--gradient takes `COLOR,COLOR` or `COLOR,COLOR,ANGLE`, got `{spec}`");
    }
    let a = barq_core::parse_color(parts[0])?;
    let b = barq_core::parse_color(parts[1])?;
    let angle: f64 = match parts.get(2) {
        Some(v) => v
            .parse()
            .with_context(|| format!("`{v}` is not a valid gradient angle"))?,
        None => 45.0,
    };
    Ok(serde_json::json!({
        "type": "linear",
        "angle": angle,
        "stops": [ { "at": 0.0, "color": a }, { "at": 1.0, "color": b } ]
    }))
}

fn parse_pair(spec: Option<&str>, flag: &str) -> Result<Option<[u32; 2]>> {
    let Some(spec) = spec else {
        return Ok(None);
    };
    let parts: Vec<&str> = spec.split(',').map(str::trim).collect();
    if parts.len() != 2 {
        anyhow::bail!("{flag} takes `MIN,MAX`, got `{spec}`");
    }
    let min = parts[0]
        .parse()
        .with_context(|| format!("{flag}: `{}` is not a number", parts[0]))?;
    let max = parts[1]
        .parse()
        .with_context(|| format!("{flag}: `{}` is not a number", parts[1]))?;
    Ok(Some([min, max]))
}

#[derive(Args, Debug)]
pub struct DecodeArgs {
    /// Image file to scan. Use `-`, or omit it, to read from standard input.
    #[arg(value_name = "FILE")]
    pub input: Option<PathBuf>,

    /// Only look for these symbologies. Repeat the flag or separate by commas.
    #[arg(long, value_delimiter = ',')]
    pub formats: Vec<String>,

    /// Stop at the first symbol found.
    #[arg(long)]
    pub single: bool,

    /// Skip the slower recovery passes for rotated or low-contrast images.
    #[arg(long)]
    pub fast: bool,

    /// Treat the image as a clean, cropped symbol with nothing around it.
    #[arg(long)]
    pub pure: bool,

    /// Character set to decode the payload bytes with.
    #[arg(long)]
    pub charset: Option<String>,

    /// Emit JSON.
    #[arg(long)]
    pub json: bool,

    /// Include the decoder metadata and locator points.
    #[arg(short, long)]
    pub verbose: bool,
}

#[derive(Args, Debug, Clone)]
pub struct ServeArgs {
    /// Address to bind. Anything other than a loopback address exposes the API
    /// to your network.
    #[arg(long, default_value = "127.0.0.1")]
    pub host: IpAddr,

    #[arg(long, short, default_value_t = barq_api::DEFAULT_PORT)]
    pub port: u16,

    /// Require `Authorization: Bearer <token>` on every route except /healthz.
    #[arg(long)]
    pub token: Option<String>,

    /// Extra browser origin allowed to call the API. Repeatable.
    #[arg(long, value_name = "ORIGIN")]
    pub allow_origin: Vec<String>,
}

#[derive(Args, Debug)]
pub struct FormatsArgs {
    /// Emit JSON instead of a table.
    #[arg(long)]
    pub json: bool,

    /// Describe just this symbology, in full.
    #[arg(value_name = "SYMBOLOGY", value_parser = parse_symbology)]
    pub symbology: Option<Symbology>,
}

fn parse_symbology(s: &str) -> Result<Symbology, String> {
    Symbology::parse(s).map_err(|e| e.to_string())
}

fn parse_format(s: &str) -> Result<OutputFormat, String> {
    OutputFormat::parse(s).map_err(|e| e.to_string())
}

fn parse_preset(s: &str) -> Result<Preset, String> {
    Preset::parse(s).ok_or_else(|| {
        format!(
            "unknown preset `{s}` (try one of: {})",
            Preset::ALL
                .iter()
                .map(|p| p.slug())
                .collect::<Vec<_>>()
                .join(", ")
        )
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use clap::Parser;

    fn encode_args(args: &[&str]) -> EncodeArgs {
        let cli = Cli::try_parse_from(
            ["barq", "encode"]
                .iter()
                .copied()
                .chain(args.iter().copied()),
        )
        .unwrap_or_else(|e| panic!("parse failed for {args:?}: {e}"));
        match cli.command {
            Command::Encode(a) => *a,
            _ => unreachable!(),
        }
    }

    #[test]
    fn no_style_flags_means_no_override_so_presets_survive() {
        let a = encode_args(&["hello", "--preset", "ocean"]);
        assert!(a.style_overrides().unwrap().is_none());
        assert_eq!(a.preset, Some(Preset::Ocean));
    }

    #[test]
    fn style_flags_become_a_json_patch() {
        let a = encode_args(&[
            "hello", "--scale", "12", "--shape", "circle", "--gap", "0.1",
        ]);
        let v = a.style_overrides().unwrap().unwrap();
        assert_eq!(v["scale"], 12.0);
        assert_eq!(v["module_shape"], "circle");
        assert_eq!(v["module_gap"], 0.1);
        // Untouched fields must not appear, or they would clobber the preset.
        assert!(v.get("corner_radius").is_none());
    }

    #[test]
    fn colours_become_solid_paints() {
        let a = encode_args(&["hello", "--fg", "#112233", "--bg", "transparent"]);
        let v = a.style_overrides().unwrap().unwrap();
        assert_eq!(v["foreground"]["type"], "solid");
        assert_eq!(v["foreground"]["color"]["r"], 0x11);
        assert_eq!(v["background"]["color"]["a"], 0);
    }

    #[test]
    fn an_invalid_colour_is_an_error() {
        let a = encode_args(&["hello", "--fg", "octarine"]);
        assert!(a.style_overrides().is_err());
    }

    #[test]
    fn gradients_accept_an_optional_angle() {
        let a = encode_args(&["hello", "--gradient", "red,blue"]);
        let v = a.style_overrides().unwrap().unwrap();
        assert_eq!(v["foreground"]["type"], "linear");
        assert_eq!(v["foreground"]["angle"], 45.0);

        let a = encode_args(&["hello", "--gradient", "red, blue, 120"]);
        let v = a.style_overrides().unwrap().unwrap();
        assert_eq!(v["foreground"]["angle"], 120.0);

        let a = encode_args(&["hello", "--gradient", "red"]);
        assert!(a.style_overrides().is_err());
    }

    #[test]
    fn finder_flags_nest_under_one_object() {
        let a = encode_args(&["hello", "--finder-shape", "leaf", "--finder-ring", "navy"]);
        let v = a.style_overrides().unwrap().unwrap();
        assert_eq!(v["finder"]["shape"], "leaf");
        assert_eq!(v["finder"]["ring"]["type"], "solid");
        assert!(v["finder"].get("center").is_none());
    }

    #[test]
    fn raw_style_json_is_merged_last_and_wins() {
        let a = encode_args(&["hello", "--scale", "4", "--style-json", r#"{"scale": 99}"#]);
        let v = a.style_overrides().unwrap().unwrap();
        assert_eq!(v["scale"], 99);
    }

    #[test]
    fn malformed_raw_style_json_is_reported() {
        let a = encode_args(&["hello", "--style-json", "{nope"]);
        assert!(a.style_overrides().is_err());
        let a = encode_args(&["hello", "--style-json", "[1,2]"]);
        assert!(a.style_overrides().is_err());
    }

    #[test]
    fn rotation_maps_onto_the_style_enum_spelling() {
        let a = encode_args(&["hello", "--rotate", "90"]);
        let v = a.style_overrides().unwrap().unwrap();
        assert_eq!(v["rotation"], "90");
        // The value must be one the Style deserialiser accepts.
        let merged = barq_core::api::resolve_style(None, Some(&v)).unwrap();
        assert_eq!(merged.rotation, barq_core::Rotation::Cw90);
    }

    #[test]
    fn every_style_patch_the_cli_can_produce_deserialises() {
        let a = encode_args(&[
            "hello",
            "--scale",
            "9",
            "--quiet-zone",
            "3",
            "--bar-height",
            "40",
            "--gap",
            "0.05",
            "--radius",
            "0.3",
            "--shape",
            "fluid",
            "--fg",
            "black",
            "--bg",
            "white",
            "--finder-shape",
            "rounded",
            "--finder-ring",
            "navy",
            "--finder-center",
            "teal",
            "--invert",
            "--rotate",
            "180",
            "--no-hri",
            "--hri-size",
            "6",
            "--hri-font",
            "Courier",
            "--frame",
            "2",
            "--caption",
            "Scan me",
        ]);
        let v = a.style_overrides().unwrap().unwrap();
        let style = barq_core::api::resolve_style(Some(Preset::Soft), Some(&v))
            .expect("CLI produced a style the core rejects");
        assert!(style.invert);
        assert_eq!(
            style.frame.as_ref().unwrap().caption.as_deref(),
            Some("Scan me")
        );
        assert!(!style.hri.show);
    }

    #[test]
    fn encoder_option_pairs_are_parsed_and_validated() {
        let a = encode_args(&["x", "-s", "pdf417", "--pdf417-columns", "2,6"]);
        assert_eq!(a.encode_options().unwrap().pdf417_columns, Some([2, 6]));

        let a = encode_args(&["x", "-s", "pdf417", "--pdf417-rows", "3"]);
        assert!(a.encode_options().is_err());

        let a = encode_args(&["x", "-s", "pdf417", "--pdf417-rows", "a,b"]);
        assert!(a.encode_options().is_err());
    }

    #[test]
    fn negative_aztec_layers_are_accepted() {
        let a = encode_args(&["x", "-s", "aztec", "--aztec-layers", "-2"]);
        assert_eq!(a.encode_options().unwrap().aztec_layers, Some(-2));
    }

    #[test]
    fn raster_flags_map_onto_raster_options() {
        let a = encode_args(&[
            "x",
            "--width",
            "512",
            "--quality",
            "70",
            "--raster-scale",
            "2",
        ]);
        let r = a.raster_options();
        assert_eq!(r.width, Some(512));
        assert_eq!(r.quality, Some(70));
        assert_eq!(r.scale, Some(2.0));
    }

    #[test]
    fn decode_formats_split_on_commas_and_repeats() {
        let cli = Cli::try_parse_from([
            "barq",
            "decode",
            "x.png",
            "--formats",
            "qr,ean13",
            "--formats",
            "aztec",
        ])
        .unwrap();
        match cli.command {
            Command::Decode(a) => assert_eq!(a.formats, ["qr", "ean13", "aztec"]),
            _ => panic!(),
        }
    }

    #[test]
    fn an_unknown_preset_lists_the_real_ones() {
        let err = Cli::try_parse_from(["barq", "encode", "x", "--preset", "neon"])
            .unwrap_err()
            .to_string();
        assert!(err.contains("midnight"), "{err}");
    }
}
