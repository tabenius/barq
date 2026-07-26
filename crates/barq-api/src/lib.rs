// SPDX-License-Identifier: GPL-2.0-or-later
//! The localhost JSON API.
//!
//! The same server runs whether `barq` was started as a GUI or from the command
//! line, so scripts and other tools always have the same interface to talk to.
//!
//! # Security posture
//!
//! This binds to a loopback address only and never touches the filesystem: the
//! encode endpoints return bytes, and the decode endpoints accept bytes. There
//! is no path parameter anywhere in the surface, which removes traversal and
//! arbitrary-read as a category rather than trying to filter for them.
//!
//! An optional bearer token guards every route except `/healthz`. It matters
//! because loopback is not a trust boundary on a shared machine — any local
//! process, including a browser page via a cross-origin request, can reach it.

use axum::body::Bytes;
use axum::extract::{DefaultBodyLimit, Query, State};
use axum::http::{header, HeaderMap, HeaderValue, Method, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use barq_core::api::{
    capabilities, run_decode, run_encode, DecodeRequest, DecodeResponse, EncodeRequest,
};
use barq_core::error::BarqError;
use barq_core::{OutputFormat, Symbology};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::sync::Arc;
use tower_http::cors::CorsLayer;

/// Default port. Loopback only; see [`ServerConfig::host`].
pub const DEFAULT_PORT: u16 = 8731;

/// Requests larger than this are refused before being buffered — a decode of a
/// 40 MB photo is legitimate, a 200 MB one is not.
const MAX_BODY_BYTES: usize = 48 * 1024 * 1024;

#[derive(Debug, Clone)]
pub struct ServerConfig {
    /// Address to bind. Defaults to loopback; binding elsewhere is possible but
    /// [`ServerConfig::is_loopback`] lets callers warn about it.
    pub host: IpAddr,
    pub port: u16,
    /// When set, every route except `/healthz` requires
    /// `Authorization: Bearer <token>`.
    pub token: Option<String>,
    /// Extra origins allowed to call the API from a browser. The Tauri webview
    /// origins are always permitted.
    pub allowed_origins: Vec<String>,
}

impl Default for ServerConfig {
    fn default() -> Self {
        Self {
            host: IpAddr::V4(Ipv4Addr::LOCALHOST),
            port: DEFAULT_PORT,
            token: None,
            allowed_origins: Vec::new(),
        }
    }
}

impl ServerConfig {
    pub fn addr(&self) -> SocketAddr {
        SocketAddr::new(self.host, self.port)
    }

    pub fn is_loopback(&self) -> bool {
        self.host.is_loopback()
    }
}

#[derive(Clone)]
struct AppState {
    token: Option<Arc<str>>,
}

/// Build the router. Exposed separately from [`serve`] so tests and the Tauri
/// app can mount it without opening a socket.
pub fn router(config: &ServerConfig) -> Router {
    let mut cors = CorsLayer::new()
        .allow_methods([Method::GET, Method::POST, Method::OPTIONS])
        .allow_headers([header::CONTENT_TYPE, header::AUTHORIZATION]);

    // Tauri serves the UI from these origins depending on platform.
    let mut origins: Vec<HeaderValue> = ["tauri://localhost", "http://tauri.localhost"]
        .iter()
        .filter_map(|o| HeaderValue::from_str(o).ok())
        .collect();
    origins.extend(
        config
            .allowed_origins
            .iter()
            .filter_map(|o| HeaderValue::from_str(o).ok()),
    );
    cors = cors.allow_origin(origins);

    let state = AppState {
        token: config.token.as_deref().map(Arc::from),
    };

    Router::new()
        .route("/healthz", get(healthz))
        .route("/v1/capabilities", get(get_capabilities))
        .route("/v1/symbologies", get(get_symbologies))
        .route("/v1/encode", post(post_encode).get(get_encode))
        .route("/v1/encode/raw", post(post_encode_raw))
        .route("/v1/decode", post(post_decode))
        .route("/v1/decode/raw", post(post_decode_raw))
        .layer(DefaultBodyLimit::max(MAX_BODY_BYTES))
        .layer(cors)
        .with_state(state)
}

/// Bind and serve until the process is interrupted.
pub async fn serve(config: ServerConfig) -> std::io::Result<()> {
    let listener = tokio::net::TcpListener::bind(config.addr()).await?;
    axum::serve(listener, router(&config)).await
}

/// Bind now and return the real address, then serve in the background.
///
/// Binding before returning is what lets a caller print a working URL, and
/// what makes `port: 0` usable for tests and for the GUI when the default port
/// is already taken.
pub async fn bind(
    config: ServerConfig,
) -> std::io::Result<(
    SocketAddr,
    impl std::future::Future<Output = std::io::Result<()>>,
)> {
    let listener = tokio::net::TcpListener::bind(config.addr()).await?;
    let addr = listener.local_addr()?;
    let app = router(&config);
    Ok((addr, async move { axum::serve(listener, app).await }))
}

// ---------------------------------------------------------------------------
// errors
// ---------------------------------------------------------------------------

#[derive(Debug, Serialize)]
struct ApiError {
    error: ErrorBody,
}

#[derive(Debug, Serialize)]
struct ErrorBody {
    code: String,
    message: String,
}

struct Failure(StatusCode, String, String);

impl IntoResponse for Failure {
    fn into_response(self) -> Response {
        (
            self.0,
            Json(ApiError {
                error: ErrorBody {
                    code: self.1,
                    message: self.2,
                },
            }),
        )
            .into_response()
    }
}

impl From<BarqError> for Failure {
    fn from(e: BarqError) -> Self {
        let status = match e {
            // A missing barcode is a legitimate answer to a well-formed
            // question, so it is 404 rather than 400.
            BarqError::NotFound => StatusCode::NOT_FOUND,
            BarqError::Unsupported(_) => StatusCode::UNPROCESSABLE_ENTITY,
            BarqError::Render(_) | BarqError::Io(_) => StatusCode::INTERNAL_SERVER_ERROR,
            _ => StatusCode::BAD_REQUEST,
        };
        Failure(status, e.code().to_string(), e.to_string())
    }
}

fn bad_request(msg: impl Into<String>) -> Failure {
    Failure(StatusCode::BAD_REQUEST, "invalid_input".into(), msg.into())
}

/// Check the bearer token, when one is configured.
fn authorise(state: &AppState, headers: &HeaderMap) -> Result<(), Failure> {
    let Some(expected) = &state.token else {
        return Ok(());
    };
    let supplied = headers
        .get(header::AUTHORIZATION)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.strip_prefix("Bearer "))
        .unwrap_or("");
    if constant_time_eq(supplied.as_bytes(), expected.as_bytes()) {
        Ok(())
    } else {
        Err(Failure(
            StatusCode::UNAUTHORIZED,
            "unauthorized".into(),
            "a valid `Authorization: Bearer <token>` header is required".into(),
        ))
    }
}

/// Compare without an early exit, so a caller cannot learn the token one byte
/// at a time from response timing.
fn constant_time_eq(a: &[u8], b: &[u8]) -> bool {
    if a.len() != b.len() {
        return false;
    }
    a.iter().zip(b).fold(0u8, |acc, (x, y)| acc | (x ^ y)) == 0
}

// ---------------------------------------------------------------------------
// handlers
// ---------------------------------------------------------------------------

#[derive(Serialize)]
struct Health {
    status: &'static str,
    service: &'static str,
    version: &'static str,
}

async fn healthz() -> Json<Health> {
    Json(Health {
        status: "ok",
        service: "barq",
        version: barq_core::VERSION,
    })
}

async fn get_capabilities(
    State(state): State<AppState>,
    headers: HeaderMap,
) -> Result<Response, Failure> {
    authorise(&state, &headers)?;
    Ok(Json(capabilities()).into_response())
}

async fn get_symbologies(
    State(state): State<AppState>,
    headers: HeaderMap,
) -> Result<Response, Failure> {
    authorise(&state, &headers)?;
    let list: Vec<_> = Symbology::ALL.iter().map(|s| s.info()).collect();
    Ok(Json(list).into_response())
}

async fn post_encode(
    State(state): State<AppState>,
    headers: HeaderMap,
    body: Bytes,
) -> Result<Response, Failure> {
    authorise(&state, &headers)?;
    let req = parse_json::<EncodeRequest>(&body)?;
    let out = run_encode(&req)?;
    Ok(Json(out.into_response()).into_response())
}

/// Same request, but the image itself comes back rather than a JSON envelope —
/// which is what makes `<img src="...">` and `curl -o` work directly.
async fn post_encode_raw(
    State(state): State<AppState>,
    headers: HeaderMap,
    body: Bytes,
) -> Result<Response, Failure> {
    authorise(&state, &headers)?;
    let req = parse_json::<EncodeRequest>(&body)?;
    Ok(raw_response(run_encode(&req)?))
}

/// A query-string encode, for embedding a code straight into a page or a
/// shell one-liner. Only the common knobs are exposed; anything richer wants
/// the JSON body.
async fn get_encode(
    State(state): State<AppState>,
    headers: HeaderMap,
    Query(params): Query<HashMap<String, String>>,
) -> Result<Response, Failure> {
    authorise(&state, &headers)?;

    let data = params
        .get("data")
        .or_else(|| params.get("text"))
        .ok_or_else(|| bad_request("`data` query parameter is required"))?;

    let symbology = match params.get("symbology").or_else(|| params.get("type")) {
        Some(s) => Symbology::parse(s).map_err(Failure::from)?,
        None => Symbology::Qr,
    };

    let mut req = EncodeRequest::new(data.clone(), symbology);

    if let Some(f) = params.get("format") {
        req.output.format = OutputFormat::parse(f).map_err(Failure::from)?;
    }
    if let Some(p) = params.get("preset") {
        req.preset = Some(
            barq_core::Preset::parse(p)
                .ok_or_else(|| bad_request(format!("unknown preset `{p}`")))?,
        );
    }
    if let Some(e) = params.get("ecc") {
        req.options.ecc = Some(e.clone());
    }

    // Style knobs that are worth having in a URL.
    let mut style = serde_json::Map::new();
    let num = |k: &str| -> Result<Option<f64>, Failure> {
        match params.get(k) {
            None => Ok(None),
            Some(v) => v
                .parse::<f64>()
                .map(Some)
                .map_err(|_| bad_request(format!("`{k}` must be a number, got `{v}`"))),
        }
    };
    if let Some(v) = num("scale")? {
        style.insert("scale".into(), v.into());
    }
    if let Some(v) = num("quiet_zone")? {
        style.insert("quiet_zone".into(), v.into());
    }
    if let Some(v) = num("bar_height")? {
        style.insert("bar_height".into(), v.into());
    }
    for (key, field) in [("fg", "foreground"), ("bg", "background")] {
        if let Some(v) = params.get(key) {
            let color = barq_core::parse_color(v).map_err(Failure::from)?;
            style.insert(
                field.into(),
                serde_json::json!({ "type": "solid", "color": color }),
            );
        }
    }
    if let Some(v) = params.get("shape") {
        style.insert("module_shape".into(), serde_json::Value::String(v.clone()));
    }
    if !style.is_empty() {
        req.style = Some(serde_json::Value::Object(style));
    }

    // Raster sizing.
    let uint = |k: &str| -> Result<Option<u32>, Failure> {
        match params.get(k) {
            None => Ok(None),
            Some(v) => v
                .parse::<u32>()
                .map(Some)
                .map_err(|_| bad_request(format!("`{k}` must be a whole number, got `{v}`"))),
        }
    };
    req.output.raster.width = uint("width")?;
    req.output.raster.height = uint("height")?;

    Ok(raw_response(run_encode(&req)?))
}

fn raw_response(out: barq_core::api::EncodeOutcome) -> Response {
    let format = out.rendered.format;
    let mut headers = HeaderMap::new();
    headers.insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static(format.mime()),
    );
    // Generated images are deterministic for a given request but cheap to make;
    // let a browser reuse one within a session without pinning it forever.
    headers.insert(
        header::CACHE_CONTROL,
        HeaderValue::from_static("private, max-age=60"),
    );
    // Warnings would otherwise be invisible on this endpoint.
    if !out.warnings.is_empty() {
        if let Ok(v) = HeaderValue::from_str(
            &out.warnings
                .iter()
                .map(|w| w.code.as_str())
                .collect::<Vec<_>>()
                .join(","),
        ) {
            headers.insert("x-barq-warnings", v);
        }
    }
    if let Ok(v) = HeaderValue::from_str(&out.symbol.encoded_text) {
        headers.insert("x-barq-encoded-text", v);
    }
    (headers, out.rendered.bytes).into_response()
}

async fn post_decode(
    State(state): State<AppState>,
    headers: HeaderMap,
    body: Bytes,
) -> Result<Response, Failure> {
    authorise(&state, &headers)?;
    let req = parse_json::<DecodeRequest>(&body)?;
    let results = run_decode(&req)?;
    Ok(Json(DecodeResponse {
        count: results.len(),
        results,
    })
    .into_response())
}

/// Decode from a raw image body, so `curl --data-binary @photo.jpg` works.
/// Decode options come from the query string.
async fn post_decode_raw(
    State(state): State<AppState>,
    headers: HeaderMap,
    Query(params): Query<HashMap<String, String>>,
    body: Bytes,
) -> Result<Response, Failure> {
    authorise(&state, &headers)?;
    if body.is_empty() {
        return Err(bad_request("request body is empty"));
    }

    let mut options = barq_core::DecodeOptions::default();
    if let Some(list) = params.get("formats") {
        let mut formats = Vec::new();
        for name in list.split(',').filter(|s| !s.trim().is_empty()) {
            formats.push(Symbology::parse(name).map_err(Failure::from)?);
        }
        options.formats = formats;
    }
    if let Some(v) = params.get("multiple") {
        options.multiple = v != "false" && v != "0";
    }
    if let Some(v) = params.get("try_harder") {
        options.try_harder = v != "false" && v != "0";
    }

    let results = barq_core::decode::decode_image_bytes(&body, &options)?;
    Ok(Json(DecodeResponse {
        count: results.len(),
        results,
    })
    .into_response())
}

/// Parse a JSON body, reporting the parse error rather than a bare 400 — a
/// mistyped field name should tell you which one.
fn parse_json<T: for<'de> Deserialize<'de>>(body: &Bytes) -> Result<T, Failure> {
    if body.is_empty() {
        return Err(bad_request("request body is empty"));
    }
    serde_json::from_slice(body).map_err(|e| bad_request(format!("invalid JSON body: {e}")))
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::body::Body;
    use axum::http::Request;

    // axum's Router implements tower::Service; `oneshot` drives one request
    // through it without binding a socket.
    use tower::ServiceExt;

    fn app() -> Router {
        router(&ServerConfig::default())
    }

    fn app_with_token(token: &str) -> Router {
        router(&ServerConfig {
            token: Some(token.into()),
            ..Default::default()
        })
    }

    async fn body_bytes(res: Response) -> Vec<u8> {
        axum::body::to_bytes(res.into_body(), usize::MAX)
            .await
            .unwrap()
            .to_vec()
    }

    async fn body_json(res: Response) -> serde_json::Value {
        serde_json::from_slice(&body_bytes(res).await).unwrap()
    }

    fn post(uri: &str, json: serde_json::Value) -> Request<Body> {
        Request::builder()
            .method("POST")
            .uri(uri)
            .header("content-type", "application/json")
            .body(Body::from(json.to_string()))
            .unwrap()
    }

    #[tokio::test]
    async fn healthz_reports_the_service_and_version() {
        let res = app()
            .oneshot(
                Request::builder()
                    .uri("/healthz")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(res.status(), StatusCode::OK);
        let json = body_json(res).await;
        assert_eq!(json["status"], "ok");
        assert_eq!(json["version"], barq_core::VERSION);
    }

    #[tokio::test]
    async fn capabilities_lists_the_full_catalogue() {
        let res = app()
            .oneshot(
                Request::builder()
                    .uri("/v1/capabilities")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        let json = body_json(res).await;
        assert_eq!(
            json["symbologies"].as_array().unwrap().len(),
            Symbology::ALL.len()
        );
        assert!(!json["presets"].as_array().unwrap().is_empty());
    }

    #[tokio::test]
    async fn encode_returns_an_svg_and_the_encoded_text() {
        let res = app()
            .oneshot(post(
                "/v1/encode",
                serde_json::json!({"data": "590123412345", "symbology": "ean13"}),
            ))
            .await
            .unwrap();
        assert_eq!(res.status(), StatusCode::OK);
        let json = body_json(res).await;
        assert_eq!(json["encoded_text"], "5901234123457");
        assert!(json["text"].as_str().unwrap().starts_with("<svg"));
        assert!(json["data_url"]
            .as_str()
            .unwrap()
            .starts_with("data:image/svg+xml"));
    }

    #[tokio::test]
    async fn encode_raw_returns_the_image_bytes_with_the_right_content_type() {
        let res = app()
            .oneshot(post(
                "/v1/encode/raw",
                serde_json::json!({"data": "hello", "output": {"format": "png"}}),
            ))
            .await
            .unwrap();
        assert_eq!(res.headers()[header::CONTENT_TYPE], "image/png");
        let bytes = body_bytes(res).await;
        assert_eq!(&bytes[..8], b"\x89PNG\r\n\x1a\n");
    }

    #[tokio::test]
    async fn the_raw_endpoint_surfaces_warnings_in_a_header() {
        let res = app()
            .oneshot(post(
                "/v1/encode/raw",
                serde_json::json!({"data": "hello", "preset": "midnight"}),
            ))
            .await
            .unwrap();
        let warnings = res.headers()["x-barq-warnings"].to_str().unwrap();
        assert!(warnings.contains("inverted_polarity"), "{warnings}");
    }

    #[tokio::test]
    async fn get_encode_works_from_a_query_string() {
        let res = app()
            .oneshot(
                Request::builder()
                    .uri("/v1/encode?data=hello&format=png&scale=4&fg=%23112233&width=200")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(res.status(), StatusCode::OK);
        assert_eq!(res.headers()[header::CONTENT_TYPE], "image/png");
        let img = image::load_from_memory(&body_bytes(res).await).unwrap();
        assert_eq!(img.width(), 200);
    }

    #[tokio::test]
    async fn get_encode_requires_data_and_validates_its_parameters() {
        let cases = [
            ("/v1/encode?format=png", "data"),
            ("/v1/encode?data=x&format=nope", "unknown output format"),
            ("/v1/encode?data=x&symbology=nope", "unknown symbology"),
            ("/v1/encode?data=x&scale=huge", "must be a number"),
            ("/v1/encode?data=x&fg=chartreusey", "unknown colour"),
        ];
        for (uri, needle) in cases {
            let res = app()
                .oneshot(Request::builder().uri(uri).body(Body::empty()).unwrap())
                .await
                .unwrap();
            assert_eq!(res.status(), StatusCode::BAD_REQUEST, "{uri}");
            let json = body_json(res).await;
            let msg = json["error"]["message"].as_str().unwrap();
            assert!(msg.contains(needle), "{uri}: {msg}");
        }
    }

    #[tokio::test]
    async fn a_mistyped_field_reports_which_field() {
        let res = app()
            .oneshot(post("/v1/encode", serde_json::json!({"dat": "hello"})))
            .await
            .unwrap();
        assert_eq!(res.status(), StatusCode::BAD_REQUEST);
        let msg = body_json(res).await["error"]["message"]
            .as_str()
            .unwrap()
            .to_string();
        assert!(
            msg.contains("unknown field") || msg.contains("missing field"),
            "{msg}"
        );
    }

    #[tokio::test]
    async fn an_unencodable_payload_is_a_400_with_a_specific_reason() {
        let res = app()
            .oneshot(post(
                "/v1/encode",
                serde_json::json!({"data": "12345", "symbology": "ean13"}),
            ))
            .await
            .unwrap();
        assert_eq!(res.status(), StatusCode::BAD_REQUEST);
        let json = body_json(res).await;
        assert_eq!(json["error"]["code"], "unencodable");
        assert!(json["error"]["message"]
            .as_str()
            .unwrap()
            .contains("12 digits"));
    }

    #[tokio::test]
    async fn encode_then_decode_round_trips_over_the_api() {
        let png = {
            let res = app()
                .oneshot(post(
                    "/v1/encode/raw",
                    serde_json::json!({
                        "data": "API-ROUND-TRIP",
                        "symbology": "data_matrix",
                        "output": {"format": "png"},
                        "style": {"scale": 8.0}
                    }),
                ))
                .await
                .unwrap();
            body_bytes(res).await
        };

        let res = app()
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/v1/decode/raw")
                    .body(Body::from(png))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(res.status(), StatusCode::OK);
        let json = body_json(res).await;
        assert_eq!(json["count"], 1);
        assert_eq!(json["results"][0]["text"], "API-ROUND-TRIP");
        assert_eq!(json["results"][0]["symbology"], "data_matrix");
    }

    #[tokio::test]
    async fn decoding_an_image_with_no_barcode_is_a_404() {
        let blank = {
            let img = image::GrayImage::from_pixel(60, 60, image::Luma([255]));
            let mut buf = std::io::Cursor::new(Vec::new());
            image::DynamicImage::ImageLuma8(img)
                .write_to(&mut buf, image::ImageFormat::Png)
                .unwrap();
            buf.into_inner()
        };
        let res = app()
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/v1/decode/raw")
                    .body(Body::from(blank))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(res.status(), StatusCode::NOT_FOUND);
        assert_eq!(body_json(res).await["error"]["code"], "not_found");
    }

    #[tokio::test]
    async fn decode_accepts_a_data_url_in_a_json_body() {
        let res = app()
            .oneshot(post(
                "/v1/encode",
                serde_json::json!({"data": "DATA-URL", "output": {"format": "png"}}),
            ))
            .await
            .unwrap();
        let data_url = body_json(res).await["data_url"]
            .as_str()
            .unwrap()
            .to_string();

        let res = app()
            .oneshot(post("/v1/decode", serde_json::json!({ "image": data_url })))
            .await
            .unwrap();
        assert_eq!(body_json(res).await["results"][0]["text"], "DATA-URL");
    }

    #[tokio::test]
    async fn empty_bodies_are_rejected_before_parsing() {
        for uri in ["/v1/encode", "/v1/decode", "/v1/decode/raw"] {
            let res = app()
                .oneshot(
                    Request::builder()
                        .method("POST")
                        .uri(uri)
                        .body(Body::empty())
                        .unwrap(),
                )
                .await
                .unwrap();
            assert_eq!(res.status(), StatusCode::BAD_REQUEST, "{uri}");
        }
    }

    #[tokio::test]
    async fn a_token_guards_every_route_except_health() {
        let res = app_with_token("s3cret")
            .oneshot(
                Request::builder()
                    .uri("/healthz")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(res.status(), StatusCode::OK, "health must stay reachable");

        let res = app_with_token("s3cret")
            .oneshot(
                Request::builder()
                    .uri("/v1/capabilities")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(res.status(), StatusCode::UNAUTHORIZED);

        let res = app_with_token("s3cret")
            .oneshot(
                Request::builder()
                    .uri("/v1/capabilities")
                    .header("authorization", "Bearer s3cret")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(res.status(), StatusCode::OK);
    }

    #[tokio::test]
    async fn a_wrong_or_truncated_token_is_rejected() {
        for supplied in ["Bearer s3cre", "Bearer s3crets", "Bearer ", "s3cret", ""] {
            let res = app_with_token("s3cret")
                .oneshot(
                    Request::builder()
                        .uri("/v1/symbologies")
                        .header("authorization", supplied)
                        .body(Body::empty())
                        .unwrap(),
                )
                .await
                .unwrap();
            assert_eq!(res.status(), StatusCode::UNAUTHORIZED, "{supplied:?}");
        }
    }

    #[test]
    fn constant_time_comparison_still_compares_correctly() {
        assert!(constant_time_eq(b"abc", b"abc"));
        assert!(!constant_time_eq(b"abc", b"abd"));
        assert!(!constant_time_eq(b"abc", b"ab"));
        assert!(constant_time_eq(b"", b""));
    }

    #[test]
    fn the_default_bind_address_is_loopback() {
        let c = ServerConfig::default();
        assert!(c.is_loopback());
        assert_eq!(c.addr().port(), DEFAULT_PORT);
    }

    #[tokio::test]
    async fn binding_to_port_zero_reports_the_real_port() {
        let (addr, _serve) = bind(ServerConfig {
            port: 0,
            ..Default::default()
        })
        .await
        .unwrap();
        assert!(addr.port() > 0);
        assert!(addr.ip().is_loopback());
    }
}
