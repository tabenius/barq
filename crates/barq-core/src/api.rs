// SPDX-License-Identifier: GPL-2.0-or-later
//! The request/response shapes shared by the HTTP API, the CLI and the Tauri
//! commands, plus the two entry points that execute them.
//!
//! Keeping one definition of "an encode request" here is what makes the three
//! front ends genuinely equivalent rather than three drifting implementations.

use crate::color::Paint;
use crate::decode::{decode_image_bytes, decode_luma, decode_rgba, DecodeOptions, DecodeResult};
use crate::encode::{encode, EncodeOptions, Symbol};
use crate::error::{BarqError, Result};
use crate::layout::{layout, Metrics, Warning};
use crate::render::{render_scene, terminal, OutputFormat, RasterOptions, Rendered};
use crate::style::{Preset, Style};
use crate::symbology::{Symbology, SymbologyInfo};
use base64::Engine;
use serde::{Deserialize, Serialize};

/// What to render and how big.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct OutputSpec {
    pub format: OutputFormat,
    #[serde(flatten)]
    pub raster: RasterOptions,
}

impl Default for OutputSpec {
    fn default() -> Self {
        Self {
            format: OutputFormat::Svg,
            raster: RasterOptions::default(),
        }
    }
}

/// A complete "make me a barcode" request.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct EncodeRequest {
    /// The payload to encode.
    pub data: String,
    #[serde(default = "default_symbology")]
    pub symbology: Symbology,
    #[serde(default)]
    pub options: EncodeOptions,
    /// Named starting point for the styling.
    #[serde(default)]
    pub preset: Option<Preset>,
    /// Style fields to override, merged over `preset` (or over the defaults).
    /// Partial objects are fine: `{"foreground":{"type":"solid",...}}` changes
    /// only the foreground.
    #[serde(default)]
    pub style: Option<serde_json::Value>,
    #[serde(default)]
    pub output: OutputSpec,
}

fn default_symbology() -> Symbology {
    Symbology::Qr
}

impl EncodeRequest {
    pub fn new(data: impl Into<String>, symbology: Symbology) -> Self {
        Self {
            data: data.into(),
            symbology,
            options: EncodeOptions::default(),
            preset: None,
            style: None,
            output: OutputSpec::default(),
        }
    }
}

/// Everything produced by an encode, before it is shaped for a transport.
pub struct EncodeOutcome {
    pub symbol: Symbol,
    pub style: Style,
    pub rendered: Rendered,
    pub metrics: Metrics,
    pub warnings: Vec<Warning>,
}

/// The JSON body returned by `POST /v1/encode`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct EncodeResponse {
    pub symbology: Symbology,
    pub format: OutputFormat,
    pub mime: String,
    /// The payload as actually encoded, with any check digit filled in.
    pub encoded_text: String,
    /// Present for the text formats (SVG, EPS, terminal, JSON).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub text: Option<String>,
    /// Present for the binary formats.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub base64: Option<String>,
    /// Ready to drop into an `<img src>`.
    pub data_url: String,
    pub metrics: Metrics,
    pub warnings: Vec<Warning>,
}

/// Run an encode request end to end.
pub fn run_encode(req: &EncodeRequest) -> Result<EncodeOutcome> {
    let symbol = encode(&req.data, req.symbology, &req.options)?;
    let style = resolve_style(req.preset, req.style.as_ref())?;

    // Layout always runs, even for the matrix-only outputs: it is what
    // validates the logo and produces the scannability warnings, and those are
    // just as relevant when you are about to print an ASCII code.
    let laid_out = layout(&symbol, &style)?;

    let rendered = match req.output.format {
        OutputFormat::Ascii | OutputFormat::Unicode | OutputFormat::Ansi => Rendered {
            format: req.output.format,
            bytes: terminal::render(&symbol, &style, req.output.format)?.into_bytes(),
            pixel_size: None,
        },
        OutputFormat::Json => Rendered {
            format: OutputFormat::Json,
            bytes: terminal::matrix_json(&symbol).into_bytes(),
            pixel_size: None,
        },
        other => render_scene(&laid_out.scene, other, &req.output.raster)?,
    };

    Ok(EncodeOutcome {
        symbol,
        style,
        rendered,
        metrics: laid_out.metrics,
        warnings: laid_out.warnings,
    })
}

impl EncodeOutcome {
    /// Shape the outcome for a JSON transport.
    pub fn into_response(self) -> EncodeResponse {
        let format = self.rendered.format;
        let b64 = base64::engine::general_purpose::STANDARD.encode(&self.rendered.bytes);
        let text = if format.is_text() {
            String::from_utf8(self.rendered.bytes.clone()).ok()
        } else {
            None
        };
        EncodeResponse {
            symbology: self.symbol.symbology,
            format,
            mime: format.mime().to_string(),
            encoded_text: self.symbol.encoded_text,
            data_url: format!("data:{};base64,{}", format.mime(), b64),
            base64: if text.is_some() { None } else { Some(b64) },
            text,
            metrics: self.metrics,
            warnings: self.warnings,
        }
    }
}

/// Merge a style override object over a preset (or over the defaults).
///
/// Overrides are merged key by key rather than replacing the whole object, so
/// `{"module_gap": 0.1}` on top of the Ocean preset keeps Ocean's gradient.
pub fn resolve_style(
    preset: Option<Preset>,
    overrides: Option<&serde_json::Value>,
) -> Result<Style> {
    let base = preset.map(|p| p.style()).unwrap_or_default();
    let Some(over) = overrides else {
        return Ok(base);
    };
    if over.is_null() {
        return Ok(base);
    }
    if !over.is_object() {
        return Err(BarqError::invalid("`style` must be an object"));
    }

    let mut merged = serde_json::to_value(&base)
        .map_err(|e| BarqError::invalid(format!("could not serialise the base style: {e}")))?;
    merge(&mut merged, over);
    serde_json::from_value(merged).map_err(|e| BarqError::invalid(format!("invalid style: {e}")))
}

fn merge(target: &mut serde_json::Value, patch: &serde_json::Value) {
    match (target, patch) {
        (serde_json::Value::Object(t), serde_json::Value::Object(p)) => {
            for (k, v) in p {
                match t.get_mut(k) {
                    // Recurse only into objects; arrays and scalars replace
                    // wholesale, which is what you want for gradient stops.
                    Some(existing) if existing.is_object() && v.is_object() => merge(existing, v),
                    _ => {
                        t.insert(k.clone(), v.clone());
                    }
                }
            }
        }
        (t, p) => *t = p.clone(),
    }
}

/// A frame handed over from a camera preview.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FrameInput {
    /// Base64 of the raw pixel buffer.
    pub base64: String,
    pub width: u32,
    pub height: u32,
    /// `true` when the buffer is 8-bit greyscale rather than RGBA.
    #[serde(default)]
    pub greyscale: bool,
}

/// A "read this barcode" request. Exactly one source must be supplied.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct DecodeRequest {
    /// An encoded image (PNG/JPEG/GIF/WebP/BMP/TIFF) as base64 or a `data:` URL.
    pub image: Option<String>,
    /// A raw pixel frame, which is what the camera path uses.
    pub frame: Option<FrameInput>,
    #[serde(default)]
    pub options: DecodeOptions,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DecodeResponse {
    pub count: usize,
    pub results: Vec<DecodeResult>,
}

pub fn run_decode(req: &DecodeRequest) -> Result<Vec<DecodeResult>> {
    match (&req.image, &req.frame) {
        (Some(_), Some(_)) => Err(BarqError::invalid(
            "provide either `image` or `frame`, not both",
        )),
        (Some(image), None) => {
            let bytes = decode_base64_payload(image)?;
            decode_image_bytes(&bytes, &req.options)
        }
        (None, Some(frame)) => {
            let bytes = decode_base64_payload(&frame.base64)?;
            if frame.greyscale {
                decode_luma(&bytes, frame.width, frame.height, &req.options)
            } else {
                decode_rgba(&bytes, frame.width, frame.height, &req.options)
            }
        }
        (None, None) => Err(BarqError::invalid(
            "nothing to decode: supply `image` or `frame`",
        )),
    }
}

/// Accept bare base64 or a full `data:` URL, tolerating embedded whitespace
/// from JSON pretty-printers and shell here-docs.
pub fn decode_base64_payload(src: &str) -> Result<Vec<u8>> {
    let payload = match src.find("base64,") {
        Some(i) => &src[i + 7..],
        None => src,
    };
    let cleaned: String = payload.chars().filter(|c| !c.is_whitespace()).collect();
    if cleaned.is_empty() {
        return Err(BarqError::invalid("empty image payload"));
    }
    let engine = base64::engine::general_purpose::STANDARD;
    engine
        .decode(cleaned.as_bytes())
        .or_else(|_| base64::engine::general_purpose::STANDARD_NO_PAD.decode(cleaned.as_bytes()))
        .or_else(|_| base64::engine::general_purpose::URL_SAFE_NO_PAD.decode(cleaned.as_bytes()))
        .map_err(|e| BarqError::invalid(format!("not valid base64: {e}")))
}

/// The `GET /v1/capabilities` body: everything a client needs to build its UI
/// without hard-coding this crate's tables.
#[derive(Debug, Clone, Serialize)]
pub struct Capabilities {
    pub version: &'static str,
    pub symbologies: Vec<SymbologyInfo>,
    pub output_formats: Vec<FormatInfo>,
    pub presets: Vec<PresetInfo>,
    pub module_shapes: Vec<&'static str>,
    pub finder_shapes: Vec<&'static str>,
    pub named_colors: Vec<&'static str>,
}

#[derive(Debug, Clone, Serialize)]
pub struct FormatInfo {
    pub id: OutputFormat,
    pub slug: &'static str,
    pub mime: &'static str,
    pub extension: &'static str,
    pub is_text: bool,
    pub supports_alpha: bool,
    pub is_vector: bool,
}

#[derive(Debug, Clone, Serialize)]
pub struct PresetInfo {
    pub slug: &'static str,
    pub label: &'static str,
    /// The style the preset expands to, so a UI can preview it.
    pub style: Style,
}

pub fn capabilities() -> Capabilities {
    Capabilities {
        version: env!("CARGO_PKG_VERSION"),
        symbologies: Symbology::ALL.iter().map(|s| s.info()).collect(),
        output_formats: OutputFormat::ALL
            .iter()
            .map(|f| FormatInfo {
                id: *f,
                slug: f.slug(),
                mime: f.mime(),
                extension: f.extension(),
                is_text: f.is_text(),
                supports_alpha: f.supports_alpha(),
                is_vector: matches!(f, OutputFormat::Svg | OutputFormat::Pdf | OutputFormat::Eps),
            })
            .collect(),
        presets: Preset::ALL
            .iter()
            .map(|p| PresetInfo {
                slug: p.slug(),
                label: p.label(),
                style: p.style(),
            })
            .collect(),
        module_shapes: vec![
            "square",
            "rounded",
            "circle",
            "dot",
            "diamond",
            "squircle",
            "cross",
            "star",
            "fluid",
            "horizontal",
            "vertical",
        ],
        finder_shapes: vec!["match", "square", "rounded", "circle", "leaf"],
        named_colors: crate::color::NAMED_COLORS.iter().map(|(n, _)| *n).collect(),
    }
}

/// Convenience for the CLI and quick calls: a solid-colour paint from a string.
pub fn paint_from_str(s: &str) -> Result<Paint> {
    Ok(Paint::solid(crate::color::parse_color(s)?))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::color::{Rgba, WHITE};
    use crate::style::ModuleShape;

    #[test]
    fn a_minimal_request_needs_only_data() {
        let req: EncodeRequest = serde_json::from_str(r#"{"data":"hello"}"#).unwrap();
        assert_eq!(req.symbology, Symbology::Qr);
        assert_eq!(req.output.format, OutputFormat::Svg);
        let out = run_encode(&req).unwrap();
        assert!(out.rendered.as_text().unwrap().starts_with("<svg"));
    }

    #[test]
    fn unknown_request_fields_are_rejected_rather_than_ignored() {
        // A typo in a field name should fail loudly, not silently do nothing.
        let err = serde_json::from_str::<EncodeRequest>(r#"{"data":"x","symbolgy":"qr"}"#)
            .unwrap_err()
            .to_string();
        assert!(err.contains("unknown field"), "{err}");
    }

    #[test]
    fn style_overrides_merge_into_a_preset_instead_of_replacing_it() {
        let over = serde_json::json!({ "module_gap": 0.1 });
        let merged = resolve_style(Some(Preset::Ocean), Some(&over)).unwrap();
        assert_eq!(merged.module_gap, 0.1);
        // Ocean's gradient foreground and squircle modules survive.
        assert_eq!(merged.module_shape, ModuleShape::Squircle);
        assert!(matches!(merged.foreground, Paint::Linear { .. }));
    }

    #[test]
    fn nested_style_overrides_merge_key_by_key() {
        let over = serde_json::json!({ "finder": { "shape": "leaf" } });
        let merged = resolve_style(Some(Preset::Ocean), Some(&over)).unwrap();
        assert_eq!(merged.finder.shape, crate::style::FinderShape::Leaf);
        // The preset's finder colours are untouched.
        assert!(merged.finder.ring.is_some());
    }

    #[test]
    fn gradient_stop_arrays_replace_rather_than_merge() {
        let over = serde_json::json!({
            "foreground": { "type": "solid", "color": {"r":1,"g":2,"b":3,"a":255} }
        });
        let merged = resolve_style(Some(Preset::Sunset), Some(&over)).unwrap();
        assert!(matches!(merged.foreground, Paint::Solid { color } if color == Rgba::rgb(1, 2, 3)));
    }

    #[test]
    fn an_invalid_style_override_is_an_error_with_a_useful_message() {
        let over = serde_json::json!({ "module_shape": "hexagon" });
        let err = resolve_style(None, Some(&over)).unwrap_err().to_string();
        assert!(err.contains("invalid style"), "{err}");

        let err = resolve_style(None, Some(&serde_json::json!([1, 2])))
            .unwrap_err()
            .to_string();
        assert!(err.contains("must be an object"), "{err}");
    }

    #[test]
    fn a_null_style_leaves_the_preset_intact() {
        let merged = resolve_style(Some(Preset::Dots), Some(&serde_json::Value::Null)).unwrap();
        assert_eq!(merged.module_shape, ModuleShape::Circle);
    }

    #[test]
    fn responses_carry_text_for_text_formats_and_base64_for_binary_ones() {
        let mut req = EncodeRequest::new("hello", Symbology::Qr);
        req.output.format = OutputFormat::Svg;
        let svg = run_encode(&req).unwrap().into_response();
        assert!(svg.text.is_some() && svg.base64.is_none());
        assert!(svg.data_url.starts_with("data:image/svg+xml;base64,"));

        req.output.format = OutputFormat::Png;
        let png = run_encode(&req).unwrap().into_response();
        assert!(png.text.is_none() && png.base64.is_some());
        assert!(png.data_url.starts_with("data:image/png;base64,"));
    }

    #[test]
    fn the_response_reports_the_payload_actually_encoded() {
        let req = EncodeRequest::new("590123412345", Symbology::Ean13);
        let res = run_encode(&req).unwrap().into_response();
        assert_eq!(res.encoded_text, "5901234123457");
    }

    #[test]
    fn warnings_reach_the_response() {
        let mut req = EncodeRequest::new("hello", Symbology::Qr);
        req.preset = Some(Preset::Midnight);
        let res = run_encode(&req).unwrap().into_response();
        assert!(res.warnings.iter().any(|w| w.code == "inverted_polarity"));
    }

    #[test]
    fn every_output_format_renders_from_the_same_request() {
        for f in OutputFormat::ALL {
            let mut req = EncodeRequest::new("5901234123457", Symbology::Ean13);
            req.output.format = *f;
            let out = run_encode(&req).unwrap_or_else(|e| panic!("{f} failed: {e}"));
            assert!(!out.rendered.bytes.is_empty(), "{f} produced no bytes");
            assert_eq!(out.rendered.format, *f);
        }
    }

    #[test]
    fn raster_options_flatten_into_the_output_object() {
        let req: EncodeRequest = serde_json::from_str(
            r#"{"data":"hi","output":{"format":"png","width":256,"quality":80}}"#,
        )
        .unwrap();
        assert_eq!(req.output.raster.width, Some(256));
        assert_eq!(req.output.raster.quality, Some(80));
        let out = run_encode(&req).unwrap();
        assert_eq!(out.rendered.pixel_size.unwrap().0, 256);
    }

    #[test]
    fn base64_payloads_accept_data_urls_and_stray_whitespace() {
        let plain = base64::engine::general_purpose::STANDARD.encode(b"hello");
        assert_eq!(decode_base64_payload(&plain).unwrap(), b"hello");
        let url = format!("data:image/png;base64,{plain}");
        assert_eq!(decode_base64_payload(&url).unwrap(), b"hello");
        let wrapped = format!("{}\n{}", &plain[..4], &plain[4..]);
        assert_eq!(decode_base64_payload(&wrapped).unwrap(), b"hello");
        assert!(decode_base64_payload("").is_err());
        assert!(decode_base64_payload("!!!!").is_err());
    }

    #[test]
    fn a_decode_request_needs_exactly_one_source() {
        assert!(run_decode(&DecodeRequest::default()).is_err());
        let both = DecodeRequest {
            image: Some("AAAA".into()),
            frame: Some(FrameInput {
                base64: "AAAA".into(),
                width: 1,
                height: 1,
                greyscale: false,
            }),
            ..Default::default()
        };
        let err = run_decode(&both).unwrap_err().to_string();
        assert!(err.contains("not both"), "{err}");
    }

    #[test]
    fn encode_then_decode_round_trips_through_the_request_types() {
        let mut req = EncodeRequest::new("ROUND-TRIP", Symbology::DataMatrix);
        req.output.format = OutputFormat::Png;
        req.style = Some(serde_json::json!({ "scale": 8.0 }));
        let png = run_encode(&req).unwrap().rendered.bytes;

        let decoded = run_decode(&DecodeRequest {
            image: Some(base64::engine::general_purpose::STANDARD.encode(&png)),
            ..Default::default()
        })
        .unwrap();
        assert_eq!(decoded[0].text, "ROUND-TRIP");
        assert_eq!(decoded[0].symbology, Some(Symbology::DataMatrix));
    }

    #[test]
    fn capabilities_describe_every_symbology_format_and_preset() {
        let caps = capabilities();
        assert_eq!(caps.symbologies.len(), Symbology::ALL.len());
        assert_eq!(caps.output_formats.len(), OutputFormat::ALL.len());
        assert_eq!(caps.presets.len(), Preset::ALL.len());
        assert!(caps.named_colors.contains(&"white"));
        // The shape lists must match what the deserialiser actually accepts.
        for shape in &caps.module_shapes {
            let json = format!(r#"{{"module_shape":"{shape}"}}"#);
            serde_json::from_str::<Style>(&json)
                .unwrap_or_else(|e| panic!("module shape `{shape}` is not accepted: {e}"));
        }
        for shape in &caps.finder_shapes {
            let json = format!(r#"{{"finder":{{"shape":"{shape}"}}}}"#);
            serde_json::from_str::<Style>(&json)
                .unwrap_or_else(|e| panic!("finder shape `{shape}` is not accepted: {e}"));
        }
    }

    #[test]
    fn capabilities_serialise_to_json() {
        let json = serde_json::to_string(&capabilities()).unwrap();
        assert!(json.contains("\"data_matrix\""));
        assert!(json.contains("\"Data Matrix\""));
    }

    #[test]
    fn paint_from_str_accepts_the_usual_colour_spellings() {
        assert!(matches!(
            paint_from_str("white").unwrap(),
            Paint::Solid { color } if color == WHITE
        ));
        assert!(paint_from_str("#0a0").is_ok());
        assert!(paint_from_str("nope").is_err());
    }
}
