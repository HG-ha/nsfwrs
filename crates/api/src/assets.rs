//! Embedded Vite + React + TypeScript console assets served under `/ui`.
//! Features content-addressed ETags (`304 Not Modified`) and long-lived immutable
//! caching for Vite-hashed `/ui/assets/*` files.

use axum::body::Body;
use axum::extract::Path as AxumPath;
use axum::http::{header, HeaderMap, HeaderValue, StatusCode};
use axum::response::{IntoResponse, Response};
use rust_embed::RustEmbed;

#[derive(RustEmbed)]
#[folder = "../../web/dist"]
struct WebAssets;

fn hex_etag(bytes: &[u8]) -> String {
    let mut s = String::with_capacity(2 + 2 * bytes.len().min(16));
    s.push('"');
    for b in bytes.iter().take(16) {
        use std::fmt::Write;
        let _ = write!(s, "{:02x}", b);
    }
    s.push('"');
    s
}

fn mime_for_path(path: &str) -> &'static str {
    let ext = path.rsplit('.').next().unwrap_or("").to_ascii_lowercase();
    match ext.as_str() {
        "html" => "text/html; charset=utf-8",
        "js" | "mjs" => "application/javascript; charset=utf-8",
        "css" => "text/css; charset=utf-8",
        "svg" => "image/svg+xml",
        "json" => "application/json; charset=utf-8",
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "webp" => "image/webp",
        "ico" => "image/x-icon",
        "woff2" => "font/woff2",
        "wasm" => "application/wasm",
        _ => "application/octet-stream",
    }
}

fn serve_file(path: &str, headers: &HeaderMap, immutable: bool) -> Response {
    let Some(file) = WebAssets::get(path) else {
        return (StatusCode::NOT_FOUND, "asset not found").into_response();
    };
    let etag = hex_etag(&file.metadata.sha256_hash());
    if let Some(inm) = headers.get(header::IF_NONE_MATCH).and_then(|v| v.to_str().ok()) {
        let matched = inm.split(',').any(|cand| {
            let t = cand.trim();
            t == "*" || t == etag || t.strip_prefix("W/") == Some(etag.as_str())
        });
        if matched {
            let mut resp = StatusCode::NOT_MODIFIED.into_response();
            if let Ok(v) = HeaderValue::from_str(&etag) {
                resp.headers_mut().insert(header::ETAG, v);
            }
            return resp;
        }
    }
    let cache_ctrl = if immutable {
        "public, max-age=31536000, immutable"
    } else {
        "no-cache"
    };
    let mut resp = Response::builder()
        .status(StatusCode::OK)
        .header(header::CONTENT_TYPE, mime_for_path(path))
        .header(header::CACHE_CONTROL, cache_ctrl)
        .header(header::HeaderName::from_static("x-content-type-options"), "nosniff")
        .body(Body::from(file.data.into_owned()))
        .unwrap_or_else(|_| StatusCode::INTERNAL_SERVER_ERROR.into_response());
    if let Ok(v) = HeaderValue::from_str(&etag) {
        resp.headers_mut().insert(header::ETAG, v);
    }
    resp
}

pub(crate) async fn serve_index(headers: HeaderMap) -> Response {
    serve_file("index.html", &headers, false)
}

pub(crate) async fn serve_spa_or_asset(
    AxumPath(path): AxumPath<String>,
    headers: HeaderMap,
) -> Response {
    let clean = path.trim_start_matches('/');
    if clean.is_empty() {
        return serve_file("index.html", &headers, false);
    }
    if WebAssets::get(clean).is_some() {
        let immutable = clean.starts_with("assets/");
        return serve_file(clean, &headers, immutable);
    }
    // SPA fallback for client-side paths under /ui/*
    if !clean.contains('.') {
        return serve_file("index.html", &headers, false);
    }
    (StatusCode::NOT_FOUND, "not found").into_response()
}
