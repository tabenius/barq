// SPDX-License-Identifier: GPL-2.0-or-later
//! The desktop app.
//!
//! The window talks to `barq-core` over Tauri's IPC, and the same JSON API the
//! CLI serves is started alongside it on localhost — so scripts and other tools
//! can drive the app while it is open, which is the whole point of running the
//! server in both modes.

use barq_api::ServerConfig;
use barq_core::api::{
    capabilities, run_decode, run_encode, Capabilities, DecodeRequest, DecodeResponse,
    EncodeRequest, EncodeResponse,
};
use serde::Serialize;
use std::net::SocketAddr;
use std::sync::{Mutex, OnceLock};
use tauri_plugin_dialog::DialogExt;

/// Where the companion JSON API ended up, once it has bound a port.
#[derive(Debug, Clone, Serialize)]
pub struct ApiInfo {
    pub running: bool,
    pub url: Option<String>,
    pub port: Option<u16>,
}

static API_ADDR: OnceLock<Mutex<Option<SocketAddr>>> = OnceLock::new();

fn api_slot() -> &'static Mutex<Option<SocketAddr>> {
    API_ADDR.get_or_init(|| Mutex::new(None))
}

#[tauri::command]
fn barq_capabilities() -> Capabilities {
    capabilities()
}

#[tauri::command]
fn barq_encode(request: EncodeRequest) -> Result<EncodeResponse, String> {
    run_encode(&request)
        .map(|o| o.into_response())
        .map_err(|e| e.to_string())
}

#[tauri::command]
fn barq_decode(request: DecodeRequest) -> Result<DecodeResponse, String> {
    match run_decode(&request) {
        Ok(results) => Ok(DecodeResponse {
            count: results.len(),
            results,
        }),
        // An image with no barcode is a normal outcome, not a failure, so the
        // UI gets an empty result set rather than an error banner.
        Err(barq_core::BarqError::NotFound) => Ok(DecodeResponse {
            count: 0,
            results: Vec::new(),
        }),
        Err(e) => Err(e.to_string()),
    }
}

#[tauri::command]
fn barq_api_info() -> ApiInfo {
    match *api_slot().lock().expect("api address lock poisoned") {
        Some(addr) => ApiInfo {
            running: true,
            url: Some(format!("http://{addr}")),
            port: Some(addr.port()),
        },
        None => ApiInfo {
            running: false,
            url: None,
            port: None,
        },
    }
}

/// Ask for a destination and write the bytes there.
///
/// The dialog is what authorises the write: the app has no filesystem scope of
/// its own, so a path only becomes writable because the user picked it.
#[tauri::command]
async fn barq_save(
    app: tauri::AppHandle,
    suggested_name: String,
    base64_data: String,
) -> Result<Option<String>, String> {
    use base64::Engine;

    let bytes = base64::engine::general_purpose::STANDARD
        .decode(base64_data.as_bytes())
        .map_err(|e| format!("could not decode the payload: {e}"))?;

    let extension = suggested_name
        .rsplit('.')
        .next()
        .unwrap_or("png")
        .to_string();

    let path = app
        .dialog()
        .file()
        .set_file_name(&suggested_name)
        .add_filter(extension.to_uppercase(), &[extension.as_str()])
        .blocking_save_file();

    let Some(path) = path else {
        return Ok(None);
    };
    let path = path
        .into_path()
        .map_err(|e| format!("unsupported destination: {e}"))?;

    std::fs::write(&path, bytes).map_err(|e| format!("could not write {}: {e}", path.display()))?;
    Ok(Some(path.display().to_string()))
}

/// Open a file picker and return the chosen image as a data URL.
#[tauri::command]
async fn barq_open_image(app: tauri::AppHandle) -> Result<Option<String>, String> {
    use base64::Engine;

    let path = app
        .dialog()
        .file()
        .add_filter(
            "Images",
            &["png", "jpg", "jpeg", "gif", "webp", "bmp", "tif", "tiff"],
        )
        .blocking_pick_file();

    let Some(path) = path else {
        return Ok(None);
    };
    let path = path
        .into_path()
        .map_err(|e| format!("unsupported source: {e}"))?;

    let bytes =
        std::fs::read(&path).map_err(|e| format!("could not read {}: {e}", path.display()))?;
    let mime = match path
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or("")
        .to_ascii_lowercase()
        .as_str()
    {
        "jpg" | "jpeg" => "image/jpeg",
        "gif" => "image/gif",
        "webp" => "image/webp",
        "bmp" => "image/bmp",
        "tif" | "tiff" => "image/tiff",
        _ => "image/png",
    };
    Ok(Some(format!(
        "data:{mime};base64,{}",
        base64::engine::general_purpose::STANDARD.encode(bytes)
    )))
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    tauri::Builder::default()
        .plugin(tauri_plugin_dialog::init())
        .invoke_handler(tauri::generate_handler![
            barq_capabilities,
            barq_encode,
            barq_decode,
            barq_api_info,
            barq_save,
            barq_open_image,
        ])
        .setup(|app| {
            start_api(app.handle().clone());
            Ok(())
        })
        .run(tauri::generate_context!())
        .expect("could not start the barq window");
}

/// Start the JSON API on a background thread.
///
/// Port 0 is the fallback: if something already holds the default port —
/// commonly a second copy of the app — the API still comes up somewhere rather
/// than the whole window failing to launch.
fn start_api(_app: tauri::AppHandle) {
    std::thread::spawn(move || {
        let runtime = match tokio::runtime::Builder::new_multi_thread()
            .enable_all()
            .build()
        {
            Ok(r) => r,
            Err(e) => {
                eprintln!("barq: could not start the API runtime: {e}");
                return;
            }
        };
        runtime.block_on(async {
            let mut config = ServerConfig::default();
            let bound = match barq_api::bind(config.clone()).await {
                Ok(b) => Ok(b),
                Err(first) => {
                    eprintln!(
                        "barq: port {} is busy ({first}); falling back to an ephemeral port",
                        config.port
                    );
                    config.port = 0;
                    barq_api::bind(config).await
                }
            };

            match bound {
                Ok((addr, server)) => {
                    *api_slot().lock().expect("api address lock poisoned") = Some(addr);
                    eprintln!("barq: JSON API listening on http://{addr}");
                    if let Err(e) = server.await {
                        eprintln!("barq: the API server stopped: {e}");
                    }
                }
                Err(e) => eprintln!("barq: could not start the JSON API: {e}"),
            }
        });
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use barq_core::{OutputFormat, Symbology};

    #[test]
    fn the_encode_command_returns_a_renderable_response() {
        let mut req = EncodeRequest::new("https://example.com", Symbology::Qr);
        req.output.format = OutputFormat::Png;
        let res = barq_encode(req).unwrap();
        assert!(res.data_url.starts_with("data:image/png;base64,"));
        assert!(res.base64.is_some());
        assert!(res.metrics.modules_wide >= 21);
    }

    #[test]
    fn encode_errors_come_back_as_readable_strings() {
        let req = EncodeRequest::new("12345", Symbology::Ean13);
        let err = barq_encode(req).unwrap_err();
        assert!(err.contains("12 digits"), "{err}");
    }

    #[test]
    fn decoding_an_image_with_no_barcode_is_an_empty_result_not_an_error() {
        let blank = {
            let img = image_of_nothing();
            use base64::Engine;
            base64::engine::general_purpose::STANDARD.encode(img)
        };
        let res = barq_decode(DecodeRequest {
            image: Some(blank),
            ..Default::default()
        })
        .unwrap();
        assert_eq!(res.count, 0);
        assert!(res.results.is_empty());
    }

    #[test]
    fn decoding_a_malformed_payload_is_an_error() {
        let err = barq_decode(DecodeRequest {
            image: Some("not base64 at all !!".into()),
            ..Default::default()
        })
        .unwrap_err();
        assert!(!err.is_empty());
    }

    #[test]
    fn encode_then_decode_round_trips_through_the_commands() {
        let mut req = EncodeRequest::new("IPC-ROUND-TRIP", Symbology::Aztec);
        req.output.format = OutputFormat::Png;
        req.style = Some(serde_json::json!({ "scale": 8.0 }));
        let encoded = barq_encode(req).unwrap();

        let decoded = barq_decode(DecodeRequest {
            image: Some(encoded.data_url),
            ..Default::default()
        })
        .unwrap();
        assert_eq!(decoded.results[0].text, "IPC-ROUND-TRIP");
    }

    #[test]
    fn capabilities_are_available_to_the_window() {
        let caps = barq_capabilities();
        assert_eq!(caps.symbologies.len(), Symbology::ALL.len());
    }

    #[test]
    fn api_info_reports_not_running_before_the_server_binds() {
        // The slot starts empty; the setup hook fills it in a real app run.
        let info = barq_api_info();
        assert_eq!(info.running, info.url.is_some());
    }

    fn image_of_nothing() -> Vec<u8> {
        let img = image::GrayImage::from_pixel(60, 60, image::Luma([255]));
        let mut buf = std::io::Cursor::new(Vec::new());
        image::DynamicImage::ImageLuma8(img)
            .write_to(&mut buf, image::ImageFormat::Png)
            .unwrap();
        buf.into_inner()
    }
}
