use std::sync::Arc;

use axum::{
    extract::{Multipart, State},
    http::StatusCode,
    response::Json,
    routing::{get, post},
    Router,
};
use nsfwrs_core::{Device, ModelType, NsfwDetector};
use serde_json::{json, Value};

struct AppState {
    detector: NsfwDetector,
}

pub async fn run_server(
    host: &str,
    port: u16,
    model_path: Option<&str>,
    model_type: ModelType,
    device: Device,
) -> Result<(), String> {
    println!("Starting NSFW API server on {}:{}", host, port);
    println!("Loading model ({}) ...", model_type);
    let _ = std::io::Write::flush(&mut std::io::stdout());

    let detector = NsfwDetector::new(model_path, model_type, device)
        .map_err(|e| format!("Failed to initialize detector: {}", e))?;

    let state = Arc::new(AppState { detector });

    let app = Router::new()
        .route("/", get(root))
        .route("/docs", get(docs))
        .route("/classify", post(classify))
        .route("/classify-many", post(classify_many))
        .route("/classify-video", post(classify_video))
        .route("/cleanup-cache", post(cleanup_cache))
        .route("/health", get(health))
        .layer(tower_http::cors::CorsLayer::permissive())
        .with_state(state);

    let addr = format!("{}:{}", host, port);
    let listener = tokio::net::TcpListener::bind(&addr)
        .await
        .map_err(|e| format!("Failed to bind {}: {}", addr, e))?;
    let local = if host == "0.0.0.0" || host == "::" {
        format!("127.0.0.1:{}", port)
    } else {
        addr.clone()
    };
    println!("Listening on http://{}", addr);
    println!("Open http://{}/docs", local);
    let _ = std::io::Write::flush(&mut std::io::stdout());
    axum::serve(listener, app)
        .await
        .map_err(|e| format!("Server error: {}", e))
}

async fn root() -> Json<Value> {
    Json(json!({
        "name": "NSFW内容检测API",
        "version": env!("CARGO_PKG_VERSION"),
        "endpoints": [
            "POST /classify",
            "POST /classify-many",
            "POST /classify-video",
            "POST /cleanup-cache",
            "GET /health",
            "GET /docs"
        ]
    }))
}

async fn docs() -> Json<Value> {
    Json(json!({
        "title": "NSFW内容检测API",
        "description": "基于onnx的NSFW内容检测API，兼容nsfwjs接口",
        "version": env!("CARGO_PKG_VERSION"),
        "paths": {
            "/classify": {
                "method": "POST",
                "form": {"image": "file"}
            },
            "/classify-many": {
                "method": "POST",
                "form": {"images": "file[]"}
            },
            "/classify-video": {
                "method": "POST",
                "form": {
                    "video": "file",
                    "sample_rate": "float, default 0.1",
                    "max_frames": "int, optional"
                }
            },
            "/cleanup-cache": {"method": "POST"},
            "/health": {"method": "GET"}
        }
    }))
}

type ApiError = (StatusCode, Json<Value>);

fn api_err(status: StatusCode, msg: impl ToString) -> ApiError {
    (status, Json(json!({"detail": msg.to_string()})))
}

async fn classify(
    State(state): State<Arc<AppState>>,
    mut multipart: Multipart,
) -> Result<Json<Value>, ApiError> {
    while let Some(field) = multipart
        .next_field()
        .await
        .map_err(|e| api_err(StatusCode::BAD_REQUEST, e.to_string()))?
    {
        let data = field
            .bytes()
            .await
            .map_err(|e| api_err(StatusCode::BAD_REQUEST, e.to_string()))?;
        let result = state
            .detector
            .predict_bytes(&data)
            .map_err(|e| api_err(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;
        return Ok(Json(json!(result)));
    }
    Err(api_err(StatusCode::BAD_REQUEST, "image is required"))
}

async fn classify_many(
    State(state): State<Arc<AppState>>,
    mut multipart: Multipart,
) -> Result<Json<Value>, ApiError> {
    let mut results = Vec::new();
    while let Some(field) = multipart
        .next_field()
        .await
        .map_err(|e| api_err(StatusCode::BAD_REQUEST, e.to_string()))?
    {
        let data = field
            .bytes()
            .await
            .map_err(|e| api_err(StatusCode::BAD_REQUEST, e.to_string()))?;
        match state.detector.predict_bytes(&data) {
            Ok(r) => results.push(json!(r)),
            Err(e) => results.push(json!({"error": e.to_string()})),
        }
    }
    Ok(Json(json!(results)))
}

async fn classify_video(
    State(state): State<Arc<AppState>>,
    mut multipart: Multipart,
) -> Result<Json<Value>, ApiError> {
    let mut video_data = None;
    let mut sample_rate = 0.1f64;
    let mut max_frames: Option<usize> = None;

    while let Some(field) = multipart
        .next_field()
        .await
        .map_err(|e| api_err(StatusCode::BAD_REQUEST, e.to_string()))?
    {
        let name = field.name().unwrap_or("").to_string();
        match name.as_str() {
            "sample_rate" => {
                let text = field
                    .text()
                    .await
                    .map_err(|e| api_err(StatusCode::BAD_REQUEST, e.to_string()))?;
                if let Ok(v) = text.parse() {
                    sample_rate = v;
                }
            }
            "max_frames" => {
                let text = field
                    .text()
                    .await
                    .map_err(|e| api_err(StatusCode::BAD_REQUEST, e.to_string()))?;
                if !text.is_empty() {
                    max_frames = text.parse().ok();
                }
            }
            "video" | _ => {
                if name == "video" || video_data.is_none() {
                    video_data = Some(
                        field
                            .bytes()
                            .await
                            .map_err(|e| api_err(StatusCode::BAD_REQUEST, e.to_string()))?,
                    );
                }
            }
        }
    }

    let video_data = video_data.ok_or_else(|| api_err(StatusCode::BAD_REQUEST, "video is required"))?;
    let tmp = std::env::temp_dir().join(format!(
        "nsfwrs_upload_{}_{}.mp4",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0)
    ));
    std::fs::write(&tmp, &video_data)
        .map_err(|e| api_err(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;

    let result = state
        .detector
        .predict_video(
            tmp.to_str().unwrap_or(""),
            sample_rate,
            max_frames,
        );
    let _ = std::fs::remove_file(&tmp);
    let result = result.map_err(|e| api_err(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;
    Ok(Json(json!(result)))
}

async fn cleanup_cache(State(state): State<Arc<AppState>>) -> Json<Value> {
    state.detector.cleanup_session_cache();
    Json(json!({
        "status": "success",
        "message": "缓存已清理",
        "inference_count": state.detector.inference_count()
    }))
}

async fn health(State(state): State<Arc<AppState>>) -> Json<Value> {
    Json(json!({
        "status": "healthy",
        "inference_count": state.detector.inference_count(),
        "cleanup_interval": state.detector.cleanup_interval(),
        "providers": state.detector.providers(),
        "model_type": state.detector.model_type().to_string(),
        "device": state.detector.device().to_string(),
    }))
}
