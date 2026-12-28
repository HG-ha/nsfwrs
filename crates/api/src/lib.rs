#![recursion_limit = "256"]

mod asr;
mod assets;
mod auth;
mod cache;
mod cloud;
mod db;
#[cfg(feature = "mysql")]
mod db_mysql;
#[cfg(feature = "postgres")]
mod db_pg;
mod evidence;
mod jobs;
mod l2;
mod openapi;
mod platform_api;
mod settings;
mod video_scan;

use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;
use std::time::Instant;

use asr::AsrEngine;
use auth::{constant_time_eq as auth_ct_eq, extract_cookie, token_sha256_hex, AuthContext};
use axum::extract::{DefaultBodyLimit, Extension, Multipart, Path as AxumPath, Query, Request, State};
use axum::http::{header, HeaderMap, HeaderValue, Method, StatusCode};
use axum::middleware::{self, Next};
use axum::response::{IntoResponse, Json, Response};
use axum::routing::{delete, get, post, put};
use axum::Router;
use cache::RedisCache;
use cloud::{CloudCheckPayload, CloudModerationProvider, WebhookCloudProvider};
use db::AppStore;
use evidence::{
    encode_evidence_jpeg, encode_evidence_jpeg_from_image, evidence_ttl_secs_ex,
    extract_video_frame_jpeg, make_object_key,
};
use jobs::JobRegistry;
use settings::{RuntimeConfig, SystemSettings};
use nsfwrs::{
    compute_dhash_64, compute_sha256_bytes, compute_sha256_file, dhash_to_hex,
    is_offline_mode, scan_image, valid_pack_name, AuditFilter, AuditMode, CascadeDetector, Device,
    GuardPolicyOverrides, GuardResult, InjectionResult, ModelType, NewAuditLog, NewListEntry,
    NsfwDetector, OcrEngine, PolicyProfile, PolicyStore, PromptInjectionEngine, ReviewPolicy,
    Strictness, TextModerator, TrustLevel, VideoOptions, YuFengGuardEngine,
};
use serde::Deserialize;
use serde_json::{json, Value};
use tokio::io::AsyncWriteExt;
use tokio::sync::{Notify, Semaphore};
use tower_http::compression::CompressionLayer;
use tower_http::cors::{AllowHeaders, AllowMethods, AllowOrigin, CorsLayer};

const DEFAULT_MAX_IMAGE_BYTES: usize = 20 * 1024 * 1024; // 20 MiB
const DEFAULT_MAX_VIDEO_BYTES: usize = 500 * 1024 * 1024; // 500 MiB
const DEFAULT_MAX_CONCURRENCY: usize = 4;
const MAX_FORM_FIELD_BYTES: usize = 64 * 1024;

type InflightReceiver = tokio::sync::watch::Receiver<Option<Result<String, ()>>>;
type InflightMap = std::collections::HashMap<String, InflightReceiver>;

struct InflightGuard {
    map: Arc<tokio::sync::Mutex<InflightMap>>,
    key: String,
    tx: Option<tokio::sync::watch::Sender<Option<Result<String, ()>>>>,
}

impl InflightGuard {
    async fn finish(mut self, payload_json: String) {
        if let Some(tx) = self.tx.take() {
            let _ = tx.send(Some(Ok(payload_json)));
        }
        let key = std::mem::take(&mut self.key);
        self.map.lock().await.remove(&key);
    }
}

impl Drop for InflightGuard {
    fn drop(&mut self) {
        if let Some(tx) = self.tx.take() {
            let _ = tx.send(Some(Err(())));
            let map = Arc::clone(&self.map);
            let key = std::mem::take(&mut self.key);
            if let Ok(handle) = tokio::runtime::Handle::try_current() {
                handle.spawn(async move {
                    map.lock().await.remove(&key);
                });
            }
        }
    }
}

static TMP_COUNTER: AtomicU64 = AtomicU64::new(0);

pub(crate) struct AppState {
    detector: Arc<NsfwDetector>,
    cascade: Option<Arc<CascadeDetector>>,
    pub(crate) ocr: Option<Arc<OcrEngine>>,
    pub(crate) asr: Option<Arc<AsrEngine>>,
    pub(crate) guard: Option<Arc<YuFengGuardEngine>>,
    pub(crate) injection: Option<Arc<PromptInjectionEngine>>,
    pub(crate) runtime: std::sync::RwLock<RuntimeConfig>,
    policies: Arc<PolicyStore>,
    text_mod: Arc<TextModerator>,
    pub(crate) store: Arc<AppStore>,
    pub(crate) cache: Option<Arc<RedisCache>>,
    pub(crate) db_target: String,
    pub(crate) config_sync_db: bool,
    pub(crate) config_version: Arc<AtomicU64>,
    pub(crate) jobs: Arc<JobRegistry>,
    pub(crate) inflight: Arc<tokio::sync::Mutex<InflightMap>>,
    pub(crate) settings_lock: tokio::sync::Mutex<()>,
    permits: Arc<Semaphore>,
    guard_permits: Arc<Semaphore>,
    injection_permits: Arc<Semaphore>,
    max_image_bytes: usize,
    max_video_bytes: usize,
    pub(crate) api_key: Option<String>,
    pub(crate) auth_required_env: bool,
}

impl AppState {
    pub(crate) fn config_sync_mode(&self) -> &'static str {
        if self.config_sync_db && self.cache.is_some() {
            "db+redis-pubsub"
        } else if self.config_sync_db {
            "db-poll-5s"
        } else {
            "disk-local"
        }
    }

    pub(crate) async fn broadcast_config_change(&self) {
        if !self.config_sync_db {
            return;
        }
        match self.store.bump_config_version().await {
            Ok(ver) => {
                self.config_version.store(ver, Ordering::Relaxed);
                if let Some(ref c) = self.cache {
                    c.publish_config_reload(ver).await;
                }
            }
            Err(e) => eprintln!("[cluster] failed to bump config_version: {}", e),
        }
    }

    pub(crate) async fn seed_or_load_configs_from_db(&self) -> Result<(), String> {
        let db_profiles = self
            .store
            .list_db_profiles()
            .await
            .map_err(|e| format!("Failed to read policy_profiles from DB: {}", e))?;
        if db_profiles.is_empty() {
            for p in self.policies.list() {
                let raw = serde_json::to_string(&p)
                    .map_err(|e| format!("Failed to serialize profile {}: {}", p.name, e))?;
                self.store
                    .upsert_db_profile(&p.name, &raw)
                    .await
                    .map_err(|e| format!("Failed to seed profile {} to DB: {}", p.name, e))?;
            }
            println!(
                "Seeded {} policy profiles into {} DB",
                self.policies.len(),
                self.store.backend_name()
            );
        } else {
            let mut parsed = Vec::with_capacity(db_profiles.len());
            for raw in db_profiles {
                let p: PolicyProfile = serde_json::from_str(&raw)
                    .map_err(|e| format!("Invalid policy_profiles JSON in DB: {}", e))?;
                parsed.push(p);
            }
            let n = self
                .policies
                .replace_all(parsed)
                .map_err(|e| format!("Failed to apply DB profiles: {}", e))?;
            println!(
                "Loaded {} policy profiles from {} DB",
                n,
                self.store.backend_name()
            );
        }

        let db_wordlists = self
            .store
            .list_db_wordlists()
            .await
            .map_err(|e| format!("Failed to read wordlist_packs from DB: {}", e))?;
        if db_wordlists.is_empty() {
            let raw_map = self.text_mod.export_all_raw();
            let count = raw_map.len();
            for (name, (b, r, w)) in raw_map {
                let bj = serde_json::to_string(&b).map_err(|e| e.to_string())?;
                let rj = serde_json::to_string(&r).map_err(|e| e.to_string())?;
                let wj = serde_json::to_string(&w).map_err(|e| e.to_string())?;
                self.store
                    .upsert_db_wordlist(&name, &bj, &rj, &wj)
                    .await
                    .map_err(|e| format!("Failed to seed wordlist {} to DB: {}", name, e))?;
            }
            println!(
                "Seeded {} wordlist packs into {} DB",
                count,
                self.store.backend_name()
            );
        } else {
            let mut map = std::collections::HashMap::with_capacity(db_wordlists.len());
            for (name, bj, rj, wj) in db_wordlists {
                let b: Vec<String> = serde_json::from_str(&bj)
                    .map_err(|e| format!("Invalid block_json for {}: {}", name, e))?;
                let r: Vec<String> = serde_json::from_str(&rj)
                    .map_err(|e| format!("Invalid review_json for {}: {}", name, e))?;
                let w: Vec<String> = serde_json::from_str(&wj)
                    .map_err(|e| format!("Invalid white_json for {}: {}", name, e))?;
                map.insert(name, (b, r, w));
            }
            let n = self
                .text_mod
                .replace_all_raw(map)
                .map_err(|e| format!("Failed to compile DB wordlists: {}", e))?;
            println!(
                "Loaded {} wordlist packs from {} DB",
                n,
                self.store.backend_name()
            );
        }

        let ver = self.store.get_config_version().await.unwrap_or(1);
        self.config_version.store(ver, Ordering::Relaxed);
        Ok(())
    }

    pub(crate) async fn sync_configs_from_db(&self) -> Result<(usize, usize), String> {
        let db_profiles = self
            .store
            .list_db_profiles()
            .await
            .map_err(|e| e.to_string())?;
        let p_count = if !db_profiles.is_empty() {
            let mut parsed = Vec::with_capacity(db_profiles.len());
            for raw in db_profiles {
                let p: PolicyProfile = serde_json::from_str(&raw).map_err(|e| e.to_string())?;
                parsed.push(p);
            }
            self.policies.replace_all(parsed).map_err(|e| e.to_string())?
        } else {
            self.policies.len()
        };

        let db_wordlists = self
            .store
            .list_db_wordlists()
            .await
            .map_err(|e| e.to_string())?;
        let w_count = if !db_wordlists.is_empty() {
            let mut map = std::collections::HashMap::with_capacity(db_wordlists.len());
            for (name, bj, rj, wj) in db_wordlists {
                let b: Vec<String> = serde_json::from_str(&bj).map_err(|e| e.to_string())?;
                let r: Vec<String> = serde_json::from_str(&rj).map_err(|e| e.to_string())?;
                let w: Vec<String> = serde_json::from_str(&wj).map_err(|e| e.to_string())?;
                map.insert(name, (b, r, w));
            }
            self.text_mod
                .replace_all_raw(map)
                .map_err(|e| e.to_string())?
        } else {
            self.text_mod.len()
        };

        let latest_settings = SystemSettings::load_merged(&self.store).await;
        let current_json = self
            .runtime
            .read()
            .ok()
            .and_then(|g| serde_json::to_string(&g.settings).ok());
        let latest_json = serde_json::to_string(&latest_settings).ok();
        if current_json != latest_json {
            if let Ok(built) = RuntimeConfig::build(latest_settings) {
                if let Ok(mut guard) = self.runtime.write() {
                    *guard = built;
                }
            }
        }

        if let Ok(ver) = self.store.get_config_version().await {
            self.config_version.store(ver, Ordering::Relaxed);
        }
        Ok((p_count, w_count))
    }
}

/// RAII guard that removes temporary uploaded media even on error or panic.
struct TempFileGuard {
    path: PathBuf,
}

impl TempFileGuard {
    fn new(ext: &str) -> Self {
        let seq = TMP_COUNTER.fetch_add(1, Ordering::Relaxed);
        let ns = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let path = std::env::temp_dir().join(format!(
            "nsfwrs_upload_{}_{}_{}.{}",
            std::process::id(),
            ns,
            seq,
            ext
        ));
        Self { path }
    }
}

impl Drop for TempFileGuard {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.path);
    }
}

fn env_first(keys: &[&str]) -> Option<String> {
    keys.iter().find_map(|k| std::env::var(k).ok())
}

fn build_cors_layer() -> CorsLayer {
    let Some(raw) = env_first(&["NSFWRS_CORS_ORIGINS", "NSFWARS_CORS_ORIGINS"]) else {
        return CorsLayer::new();
    };
    let trimmed = raw.trim();
    if trimmed == "*" {
        return CorsLayer::permissive();
    }
    let origins: Vec<HeaderValue> = trimmed
        .split(',')
        .filter_map(|s| HeaderValue::from_str(s.trim()).ok())
        .collect();
    if origins.is_empty() {
        CorsLayer::new()
    } else {
        CorsLayer::new()
            .allow_origin(AllowOrigin::list(origins))
            .allow_methods(AllowMethods::any())
            .allow_headers(AllowHeaders::any())
    }
}

fn constant_time_eq(a: &[u8], b: &[u8]) -> bool {
    auth_ct_eq(a, b)
}

#[derive(Clone)]
pub(crate) struct ReviewCallbackClient {
    client: reqwest::Client,
    url: String,
    token: Option<String>,
}

impl ReviewCallbackClient {
    pub(crate) fn from_params(url: &str, token: Option<&str>) -> Result<Option<Self>, String> {
        let url = url.trim().to_string();
        if url.is_empty() {
            return Ok(None);
        }
        if is_offline_mode() && !l2::is_local_or_private_url(&url) {
            return Err(format!(
                "NSFWRS_OFFLINE=1 blocks non-local review callback URL: {}",
                url
            ));
        }
        let token = token
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string);
        let client = reqwest::Client::builder()
            .timeout(std::time::Duration::from_secs(8))
            .build()
            .map_err(|e| format!("Failed to build review callback client: {}", e))?;
        Ok(Some(Self { client, url, token }))
    }

    pub(crate) fn url(&self) -> &str {
        &self.url
    }

    async fn notify(&self, payload: &Value) -> Value {
        let mut req = self.client.post(&self.url).json(payload);
        if let Some(ref tok) = self.token {
            req = req.bearer_auth(tok);
        }
        match req.send().await {
            Ok(resp) => json!({
                "sent": resp.status().is_success(),
                "status_code": resp.status().as_u16(),
            }),
            Err(e) => json!({
                "sent": false,
                "error": e.to_string(),
            }),
        }
    }
}

async fn api_key_auth(
    State(state): State<Arc<AppState>>,
    mut req: Request,
    next: Next,
) -> Response {
    if req.method() == Method::OPTIONS {
        return next.run(req).await;
    }
    let path = req.uri().path().to_string();
    let is_public = path == "/ui"
        || path.starts_with("/ui/")
        || matches!(
            path.as_str(),
            "/" | "/demo"
                | "/health"
                | "/docs"
                | "/openapi.json"
                | "/v2/auth/me"
                | "/v2/auth/login"
                | "/v2/auth/setup"
                | "/v2/auth/logout"
        );

    let bearer = req
        .headers()
        .get(header::AUTHORIZATION)
        .and_then(|v| v.to_str().ok())
        .and_then(|s| s.strip_prefix("Bearer ").or_else(|| s.strip_prefix("bearer ")))
        .map(|s| s.trim().to_string());
    let x_api_key = req
        .headers()
        .get("x-api-key")
        .and_then(|v| v.to_str().ok())
        .map(|s| s.trim().to_string());
    let x_sess = req
        .headers()
        .get("x-session-token")
        .and_then(|v| v.to_str().ok())
        .map(|s| s.trim().to_string());
    let cookie_sess = extract_cookie(
        req.headers().get(header::COOKIE).and_then(|v| v.to_str().ok()),
        "nsfwrs_session",
    );

    let mut resolved: Option<AuthContext> = None;
    for candidate in [x_sess, bearer.clone(), cookie_sess].into_iter().flatten() {
        if candidate.starts_with("nsfws_") {
            if let Ok(Some(u)) = state
                .store
                .get_session_user(&token_sha256_hex(&candidate))
                .await
            {
                let is_admin = u.role == "admin";
                let def_pid = u.project_ids.first().copied().unwrap_or(0);
                resolved = Some(AuthContext {
                    actor: u.username.clone(),
                    role: u.role.clone(),
                    allowed_projects: (!is_admin).then_some(u.project_ids.clone()),
                    default_project_id: if is_admin { 1 } else { def_pid },
                    user_id: Some(u.id),
                    user_display: Some(u.display_name.clone()),
                    pinned_project: false,
                });
                break;
            }
        }
    }
    if resolved.is_none() {
        for candidate in [x_api_key.clone(), bearer.clone()].into_iter().flatten() {
            if candidate.starts_with("nsfwp_") {
                if let Ok(Some(p)) = state
                    .store
                    .get_project_by_key_hash(&token_sha256_hex(&candidate))
                    .await
                {
                    resolved = Some(AuthContext {
                        actor: format!("key:{}", p.slug),
                        role: "api_client".into(),
                        allowed_projects: Some(vec![p.id]),
                        default_project_id: p.id,
                        user_id: None,
                        user_display: Some(p.name),
                        pinned_project: true,
                    });
                    break;
                }
            }
        }
    }
    if resolved.is_none() {
        if let Some(ref expected) = state.api_key {
            for candidate in [x_api_key, bearer].into_iter().flatten() {
                if constant_time_eq(candidate.as_bytes(), expected.as_bytes()) {
                    resolved = Some(AuthContext::global_admin("env-api-key".into()));
                    break;
                }
            }
        }
    }

    if let Some(ctx) = resolved {
        req.extensions_mut().insert(ctx);
        return next.run(req).await;
    }

    if is_public {
        return next.run(req).await;
    }

    if !platform_api::auth_is_required(&state).await {
        req.extensions_mut()
            .insert(AuthContext::global_admin("local-open".into()));
        return next.run(req).await;
    }

    (
        StatusCode::UNAUTHORIZED,
        Json(json!({"detail": "需要登录或提供有效 API Key（X-API-Key / Bearer token / Session）"})),
    )
        .into_response()
}

fn resolve_db_path() -> PathBuf {
    if let Some(p) = env_first(&["NSFWRS_DB_PATH"]) {
        let trimmed = p.trim();
        if !trimmed.is_empty() {
            return PathBuf::from(trimmed);
        }
    }
    let default_data = PathBuf::from("/data");
    if default_data.is_dir() {
        return default_data.join("nsfwrs.db");
    }
    PathBuf::from("nsfwrs.db")
}

pub async fn run_server(
    host: &str,
    port: u16,
    model_path: Option<&str>,
    model_type: ModelType,
    device: Device,
) -> Result<(), String> {
    let manifest = env_first(&["NSFWRS_MANIFEST", "NSFWARS_MANIFEST"]);
    run_server_with_manifest(
        host,
        port,
        model_path,
        model_type,
        device,
        manifest.as_deref(),
    )
    .await
}

pub async fn run_server_with_manifest(
    host: &str,
    port: u16,
    model_path: Option<&str>,
    model_type: ModelType,
    device: Device,
    manifest_path: Option<&str>,
) -> Result<(), String> {
    println!("Starting NSFW moderation server v{} on {}:{}", env!("CARGO_PKG_VERSION"), host, port);
    println!("Loading primary model ({}) ...", model_type);
    let _ = std::io::Write::flush(&mut std::io::stdout());

    let ocr_device = env_first(&["NSFWRS_OCR_DEVICE"])
        .filter(|s| !s.trim().is_empty())
        .map(|v| Device::from_str(v.trim()))
        .unwrap_or_else(|| device.clone());
    let guard_device = env_first(&["NSFWRS_GUARD_DEVICE"])
        .filter(|s| !s.trim().is_empty())
        .map(|v| Device::from_str(v.trim()))
        .unwrap_or_else(|| device.clone());
    let injection_device = env_first(&["NSFWRS_INJECTION_DEVICE"])
        .filter(|s| !s.trim().is_empty())
        .map(|v| Device::from_str(v.trim()))
        .unwrap_or(Device::Cpu);
    let primary = Arc::new(
        NsfwDetector::new_with_manifest(model_path, model_type, device.clone(), manifest_path)
            .map_err(|e| format!("Failed to initialize detector: {}", e))?,
    );

    // Optional two-stage L1 cascade: fast screen (primary) -> refine model (e.g. Freepik 448).
    let cascade = if let Some(refine_model) =
        env_first(&["NSFWRS_REFINE_MODEL", "NSFWARS_REFINE_MODEL"])
    {
        let refine_type = env_first(&["NSFWRS_REFINE_MODEL_TYPE", "NSFWARS_REFINE_MODEL_TYPE"])
            .and_then(|v| ModelType::from_str(&v).ok())
            .unwrap_or(ModelType::Freepik);
        let refine_manifest = env_first(&["NSFWRS_REFINE_MANIFEST", "NSFWARS_REFINE_MANIFEST"]);
        let escalate_threshold: f64 = env_first(&["NSFWRS_CASCADE_THRESHOLD"])
            .and_then(|v| v.parse().ok())
            .unwrap_or(0.10);
        let auto_block_threshold: Option<f64> = env_first(&["NSFWRS_CASCADE_AUTO_BLOCK"])
            .and_then(|v| v.parse().ok())
            .filter(|&v: &f64| v > 0.0 && v <= 1.0);
        println!(
            "Loading cascade refine model ({}, escalate >= {:.2}) ...",
            refine_model, escalate_threshold
        );
        let refine = Arc::new(
            NsfwDetector::new_with_manifest(
                Some(&refine_model),
                refine_type,
                device,
                refine_manifest.as_deref(),
            )
            .map_err(|e| format!("Failed to initialize refine detector: {}", e))?,
        );
        Some(Arc::new(CascadeDetector::new(
            Arc::clone(&primary),
            refine,
            escalate_threshold,
            auto_block_threshold,
        )))
    } else {
        None
    };

    let policy_dir = env_first(&["NSFWRS_POLICY_DIR"])
        .filter(|s| !s.trim().is_empty())
        .map(PathBuf::from)
        .or_else(|| {
            let p = PathBuf::from("config/profiles");
            p.is_dir().then_some(p)
        });
    let policies = Arc::new(
        PolicyStore::load(policy_dir.clone())
            .map_err(|e| format!("Failed to load policy profiles: {}", e))?,
    );
    println!("Loaded {} policy profiles (dir={:?})", policies.len(), policy_dir);

    let wordlist_dir = env_first(&["NSFWRS_WORDLIST_DIR"])
        .filter(|s| !s.trim().is_empty())
        .map(PathBuf::from)
        .or_else(|| {
            let p = PathBuf::from("config/wordlists");
            p.is_dir().then_some(p)
        });
    let text_mod = Arc::new(
        TextModerator::load(wordlist_dir.clone())
            .map_err(|e| format!("Failed to load wordlists: {}", e))?,
    );
    println!("Loaded {} wordlist packs (dir={:?})", text_mod.len(), wordlist_dir);

    let db_path = resolve_db_path();
    let db_url = env_first(&["NSFWRS_DB_URL"]);
    let (store_inner, db_target) = AppStore::connect(db_url.as_deref(), &db_path)
        .await
        .map_err(|e| format!("Failed to open database ({:?}): {}", db_url.as_deref().map(db::redact_url), e))?;
    let store = Arc::new(store_inner);
    let config_sync_db = store.is_clustered()
        || env_first(&["NSFWRS_DB_CONFIG_SYNC"])
            .map(|v| matches!(v.trim().to_ascii_lowercase().as_str(), "1" | "true" | "yes"))
            .unwrap_or(false);

    let cache = match env_first(&["NSFWRS_REDIS_URL"]).filter(|s| !s.trim().is_empty()) {
        Some(redis_url) => {
            let c = RedisCache::connect(redis_url.trim()).await?;
            println!("Redis cluster cache connected: {}", db::redact_url(redis_url.trim()));
            Some(Arc::new(c))
        }
        None => None,
    };

    let runtime_settings = SystemSettings::load_merged(&store).await;
    let runtime_cfg = RuntimeConfig::build(runtime_settings)?;
    if let Some(ref reviewer) = runtime_cfg.l2 {
        println!(
            "L2 gray-zone review enabled: model={} url={}",
            reviewer.model(),
            db::redact_url(reviewer.url())
        );
    }
    if let Some(ref c) = runtime_cfg.cloud {
        println!(
            "Cloud webhook adapter configured: url={} (offline_lock={})",
            db::redact_url(c.url()),
            is_offline_mode()
        );
    }
    println!(
        "Evidence store initialized: backend={} local_dir={:?} s3={:?}",
        runtime_cfg.evidence.backend_name(),
        runtime_cfg.evidence.local_dir(),
        runtime_cfg.evidence.s3_endpoint().map(db::redact_url)
    );
    let _ = store.prune_expired(runtime_cfg.retention_days).await;
    let _ = purge_expired_evidence_loop(&store, &runtime_cfg.evidence).await;
    println!("Database store opened: backend={} target={}", store.backend_name(), db_target);

    // Optional bootstrap admin via environment variables (atomic).
    if store.count_users().await.unwrap_or(0) == 0 {
        if let (Some(u), Some(p)) = (env_first(&["NSFWRS_ADMIN_USER"]), env_first(&["NSFWRS_ADMIN_PASSWORD"])) {
            if let Ok(pw_hash) = auth::hash_password(&p) {
                if let Ok(Some(_)) = store.create_initial_admin(&u, &pw_hash, "管理员").await {
                    println!("Seeded initial admin user: {}", u);
                }
            }
        }
    }

    if let Some(ref cb) = runtime_cfg.review_callback {
        println!("Review callback webhook configured: url={}", db::redact_url(cb.url()));
    }

    let api_key = env_first(&["NSFWRS_API_KEY"])
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty());
    let auth_required_env = env_first(&["NSFWRS_AUTH_MODE"])
        .map(|v| v.trim().eq_ignore_ascii_case("required"))
        .unwrap_or(false);
    if api_key.is_some() || auth_required_env || runtime_cfg.require_auth || store.count_users().await.unwrap_or(0) > 0 {
        println!("Authentication ENABLED (session / project API key / env API key)");
    }

    let max_image_bytes = env_first(&["NSFWRS_MAX_IMAGE_BYTES", "NSFWARS_MAX_IMAGE_BYTES"])
        .and_then(|v| v.parse().ok())
        .unwrap_or(DEFAULT_MAX_IMAGE_BYTES);
    let max_video_bytes = env_first(&["NSFWRS_MAX_VIDEO_BYTES", "NSFWARS_MAX_VIDEO_BYTES"])
        .and_then(|v| v.parse().ok())
        .unwrap_or(DEFAULT_MAX_VIDEO_BYTES);
    let max_concurrency = env_first(&["NSFWRS_MAX_CONCURRENCY", "NSFWARS_MAX_CONCURRENCY"])
        .and_then(|v| v.parse().ok())
        .filter(|&v| v > 0)
        .unwrap_or(DEFAULT_MAX_CONCURRENCY);

    // For video classification, prefer the higher-accuracy refine model if configured.
    let video_detector = cascade
        .as_ref()
        .map(|c| Arc::clone(c.refine()))
        .unwrap_or_else(|| Arc::clone(&primary));

    let ocr = {
        let dir = &runtime_cfg.settings.ocr_model_dir;
        if !dir.trim().is_empty() && std::path::Path::new(dir.trim()).is_dir() {
            match OcrEngine::load(dir.trim(), &ocr_device) {
                Ok(e) => {
                    println!(
                        "OCR engine initialized (PP-OCRv5): dir={} dict={} providers={:?}",
                        dir,
                        e.dict_len(),
                        e.providers()
                    );
                    Some(Arc::new(e))
                }
                Err(e) => {
                    println!("OCR engine skipped (load failed): {}", e);
                    None
                }
            }
        } else {
            println!("OCR engine disabled (dir not found: {:?})", dir);
            None
        }
    };

    let asr = {
        let dir = &runtime_cfg.settings.asr_model_dir;
        if !dir.trim().is_empty() && std::path::Path::new(dir.trim()).is_dir() {
            match AsrEngine::load(dir.trim(), runtime_cfg.settings.asr_threads) {
                Ok(e) => {
                    println!(
                        "ASR engine initialized (Qwen3-ASR): dir={} threads={} opts={:?}",
                        dir,
                        e.threads(),
                        e.optimizations()
                    );
                    Some(Arc::new(e))
                }
                Err(e) => {
                    println!("ASR engine skipped: {}", e);
                    None
                }
            }
        } else {
            println!("ASR engine disabled (dir not found: {:?})", dir);
            None
        }
    };

    let guard = {
        let dir = &runtime_cfg.settings.guard_model_dir;
        if !dir.trim().is_empty() && std::path::Path::new(dir.trim()).is_dir() {
            match YuFengGuardEngine::load(dir.trim(), &guard_device) {
                Ok(e) => {
                    println!(
                        "Guard engine initialized ({}): dir={} device={} providers={:?}",
                        e.model_name(),
                        dir,
                        e.device(),
                        e.providers()
                    );
                    Some(Arc::new(e))
                }
                Err(e) => {
                    println!("Guard engine skipped (load failed): {}", e);
                    None
                }
            }
        } else {
            println!("Guard engine disabled (dir not found: {:?})", dir);
            None
        }
    };

    let injection = {
        let dir = &runtime_cfg.settings.injection_model_dir;
        if !dir.trim().is_empty() && std::path::Path::new(dir.trim()).is_dir() {
            match PromptInjectionEngine::load(dir.trim(), &injection_device) {
                Ok(e) => {
                    println!(
                        "Injection engine initialized ({}): dir={} device={} providers={:?}",
                        e.model_name(),
                        dir,
                        e.device(),
                        e.providers()
                    );
                    Some(Arc::new(e))
                }
                Err(e) => {
                    println!("Injection engine skipped (load failed): {}", e);
                    None
                }
            }
        } else {
            println!("Injection engine disabled (dir not found: {:?})", dir);
            None
        }
    };

    // Warm up inference sessions so the first real request does not absorb cold CUDA/cuDNN init.
    let skip_warmup = env_first(&["NSFWRS_DISABLE_WARMUP"])
        .map(|v| matches!(v.trim().to_ascii_lowercase().as_str(), "1" | "true" | "yes"))
        .unwrap_or(false);
    if !skip_warmup {
        if let Some(ref c) = cascade {
            match c.warmup() {
                Ok((fast_ms, refine_ms)) => println!(
                    "Warmup complete: primary={:.1}ms refine={:.1}ms",
                    fast_ms, refine_ms
                ),
                Err(e) => println!("Warmup skipped (cascade): {}", e),
            }
        } else {
            match primary.warmup() {
                Ok(ms) => println!("Warmup complete: primary={:.1}ms", ms),
                Err(e) => println!("Warmup skipped (primary): {}", e),
            }
        }
        if let Some(ref o) = ocr {
            match o.warmup() {
                Ok(ms) => println!("Warmup complete: ocr={:.1}ms", ms),
                Err(e) => println!("Warmup skipped (ocr): {}", e),
            }
        }
        if let Some(ref g) = guard {
            match g.warmup() {
                Ok(ms) => println!("Warmup complete: guard={:.1}ms", ms),
                Err(e) => println!("Warmup skipped (guard): {}", e),
            }
        }
        if let Some(ref inj) = injection {
            match inj.warmup() {
                Ok(ms) => println!("Warmup complete: injection={:.1}ms", ms),
                Err(e) => println!("Warmup skipped (injection): {}", e),
            }
        }
    }

    let guard_concurrency: usize = env_first(&["NSFWRS_GUARD_CONCURRENCY"])
        .and_then(|v| v.parse().ok())
        .filter(|&v| v > 0)
        .unwrap_or(2)
        .clamp(1, 16);
    let injection_concurrency: usize = env_first(&["NSFWRS_INJECTION_CONCURRENCY"])
        .and_then(|v| v.parse().ok())
        .filter(|&v| v > 0)
        .unwrap_or(2)
        .clamp(1, 16);
    let state = Arc::new(AppState {
        detector: video_detector,
        cascade,
        ocr,
        asr,
        guard,
        injection,
        runtime: std::sync::RwLock::new(runtime_cfg),
        policies,
        text_mod,
        store,
        cache,
        db_target,
        config_sync_db,
        config_version: Arc::new(AtomicU64::new(1)),
        jobs: JobRegistry::new(max_concurrency),
        inflight: Arc::new(tokio::sync::Mutex::new(std::collections::HashMap::new())),
        settings_lock: tokio::sync::Mutex::new(()),
        permits: Arc::new(Semaphore::new(max_concurrency)),
        guard_permits: Arc::new(Semaphore::new(guard_concurrency)),
        injection_permits: Arc::new(Semaphore::new(injection_concurrency)),
        max_image_bytes,
        max_video_bytes,
        api_key,
        auth_required_env,
    });

    if state.config_sync_db {
        state.seed_or_load_configs_from_db().await?;
        let sync_state = Arc::clone(&state);
        let notify = Arc::new(Notify::new());
        if let Some(ref c) = state.cache {
            c.spawn_config_subscriber(Arc::clone(&notify));
        }
        tokio::spawn(async move {
            let mut tick = tokio::time::interval(std::time::Duration::from_secs(5));
            tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
            loop {
                tokio::select! {
                    _ = notify.notified() => {}
                    _ = tick.tick() => {}
                }
                if let Ok(remote_ver) = sync_state.store.get_config_version().await {
                    let local_ver = sync_state.config_version.load(Ordering::Relaxed);
                    if remote_ver > local_ver {
                        match sync_state.sync_configs_from_db().await {
                            Ok((p, w)) => println!(
                                "[cluster] synced configs v{} -> v{} (profiles={}, wordlists={})",
                                local_ver, remote_ver, p, w
                            ),
                            Err(e) => eprintln!("[cluster] config sync failed: {}", e),
                        }
                    }
                }
            }
        });
        println!("Cluster config sync enabled: mode={}", state.config_sync_mode());
    }

    let app = Router::new()
        .route("/", get(root))
        .route("/ui", get(assets::serve_index))
        .route("/ui/", get(assets::serve_index))
        .route("/ui/*path", get(assets::serve_spa_or_asset))
        .route("/demo", get(assets::serve_index))
        .route("/docs", get(docs))
        .route("/openapi.json", get(openapi_json))
        .route("/health", get(health))
        .route("/v2/auth/me", get(platform_api::auth_me))
        .route("/v2/auth/setup", post(platform_api::auth_setup))
        .route("/v2/auth/login", post(platform_api::auth_login))
        .route("/v2/auth/logout", post(platform_api::auth_logout))
        .route("/v2/jobs", get(platform_api::get_jobs))
        .route("/v2/evidence/logs", get(platform_api::list_evidence_logs))
        .route(
            "/v2/evidence/:audit_id",
            get(platform_api::get_evidence).delete(platform_api::delete_evidence),
        )
        .route(
            "/v2/projects",
            get(platform_api::list_projects).post(platform_api::create_project),
        )
        .route(
            "/v2/projects/:id",
            put(platform_api::update_project).delete(platform_api::delete_project),
        )
        .route(
            "/v2/projects/:id/rotate-key",
            post(platform_api::rotate_project_key),
        )
        .route(
            "/v2/users",
            get(platform_api::list_users).post(platform_api::create_user),
        )
        .route(
            "/v2/users/:id",
            put(platform_api::update_user).delete(platform_api::delete_user),
        )
        .route(
            "/classify",
            post(classify).route_layer(DefaultBodyLimit::max(max_image_bytes.saturating_add(1024 * 1024))),
        )
        .route(
            "/v2/classify",
            post(classify_v2).route_layer(DefaultBodyLimit::max(max_image_bytes.saturating_add(1024 * 1024))),
        )
        .route("/v2/classify-text", post(classify_text))
        .route(
            "/v2/classify-guard",
            post(classify_guard).route_layer(DefaultBodyLimit::max(256 * 1024)),
        )
        .route(
            "/v2/classify-audio",
            post(classify_audio).route_layer(DefaultBodyLimit::max(max_video_bytes.min(100 * 1024 * 1024).saturating_add(1024 * 1024))),
        )
        .route(
            "/classify-many",
            post(classify_many).route_layer(DefaultBodyLimit::max(max_image_bytes.saturating_mul(10).min(max_video_bytes))),
        )
        .route(
            "/classify-video",
            post(classify_video).route_layer(DefaultBodyLimit::max(max_video_bytes.saturating_add(2 * 1024 * 1024))),
        )
        .route("/cleanup-cache", post(cleanup_cache))
        .route("/v2/profiles", get(list_profiles))
        .route("/v2/profiles/:name", put(save_profile).delete(delete_profile))
        .route("/v2/wordlists", get(list_wordlists))
        .route("/v2/wordlists/:pack", put(save_wordlist).delete(delete_wordlist))
        .route("/v2/admin/reload", post(reload_configs))
        .route("/v2/admin/prune", post(prune_store))
        .route(
            "/v2/settings",
            get(settings::get_settings).put(settings::save_settings),
        )
        .route("/v2/settings/test-storage", post(settings::test_storage))
        .route("/v2/settings/test-l2", post(settings::test_l2))
        .route("/v2/settings/test-webhook", post(settings::test_webhook))
        .route("/v2/lists", get(get_lists).post(add_list))
        .route("/v2/lists/:id", delete(delete_list))
        .route("/v2/review/queue", get(get_review_queue))
        .route("/v2/review/:id/resolve", post(resolve_review))
        .route("/v2/audit/logs", get(get_audit_logs))
        .route("/v2/stats", get(get_stats))
        .route("/v2/dashboard", get(get_dashboard))
        .layer(middleware::from_fn_with_state(state.clone(), api_key_auth))
        .layer(DefaultBodyLimit::max(2 * 1024 * 1024))
        .layer(CompressionLayer::new())
        .layer(build_cors_layer())
        .with_state(state.clone());

    // Periodic background retention/session/evidence pruner (every 15 minutes).
    let pruner_state = Arc::clone(&state);
    tokio::spawn(async move {
        let mut interval = tokio::time::interval(std::time::Duration::from_secs(900));
        interval.tick().await;
        loop {
            interval.tick().await;
            let rt = pruner_state.runtime.read().unwrap_or_else(|e| e.into_inner()).clone();
            if let Err(e) = pruner_state.store.prune_expired(rt.retention_days).await {
                tracing::warn!("periodic prune_expired failed: {}", e);
            }
            let _ = purge_expired_evidence_loop(&pruner_state.store, &rt.evidence).await;
        }
    });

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
    println!("Open http://{}/ui  (Moderation Workbench)", local);
    println!("Open http://{}/docs (API Spec)", local);
    let _ = std::io::Write::flush(&mut std::io::stdout());
    axum::serve(listener, app)
        .await
        .map_err(|e| format!("Server error: {}", e))
}

async fn openapi_json() -> Json<Value> {
    Json(openapi::build_openapi_spec(env!("CARGO_PKG_VERSION")))
}

async fn root() -> Json<Value> {
    Json(json!({
        "name": "nsfwrs 多领域内容审核系统",
        "version": env!("CARGO_PKG_VERSION"),
        "endpoints": [
            "GET /ui",
            "GET /health",
            "GET /docs",
            "POST /classify",
            "POST /v2/classify",
            "POST /v2/classify-text",
            "POST /classify-many",
            "POST /classify-video",
            "GET /v2/profiles",
            "GET /v2/wordlists",
            "PUT /v2/wordlists/:pack",
            "POST /v2/admin/reload",
            "POST /v2/admin/prune",
            "GET / POST /v2/lists",
            "DELETE /v2/lists/:id",
            "GET /v2/review/queue",
            "POST /v2/review/:id/resolve",
            "GET /v2/audit/logs",
            "GET /v2/stats"
        ]
    }))
}

async fn docs() -> Json<Value> {
    Json(json!({
        "title": "nsfwrs 多领域内容审核 API v0.2",
        "description": "离线优先的多领域内容审核系统：L0 SHA-256/dHash 黑白名单与缓存 + L1 i3/freepik 级联 + 文本规范化/词库/正则 + 可选 L2 VLM + 可插拔云端 Webhook + SQLite 审计与人工复核闭环。",
        "version": env!("CARGO_PKG_VERSION"),
        "auth": "当设置 NSFWRS_API_KEY 时，业务与管理接口需提供 X-API-Key 或 Authorization: Bearer <key>",
        "paths": {
            "/v2/classify": {
                "method": "POST",
                "form": {
                    "image": "file",
                    "profile": "string, optional (default/ecommerce/anime/gaming/medical/strict_public/aigc_gen)",
                    "trust_level": "string, optional (new/normal/trusted)",
                    "tile": "bool, optional",
                    "use_l2": "bool, optional",
                    "use_cache": "bool, optional (default true)",
                    "use_cloud": "bool, optional (default true; physically blocked in strict_offline)"
                }
            },
            "/v2/classify-text": {
                "method": "POST",
                "json": {
                    "text": "string",
                    "profile": "string, optional",
                    "trust_level": "string, optional",
                    "use_l2": "bool, optional",
                    "use_cloud": "bool, optional"
                }
            },
            "/classify-video": {
                "method": "POST",
                "form": {
                    "video": "file",
                    "profile": "string, optional",
                    "trust_level": "string, optional",
                    "sample_rate": "float, default 0.1",
                    "fps": "float, optional",
                    "max_frames": "int, optional",
                    "scene_threshold": "float, optional",
                    "batch_size": "int, optional",
                    "top_k": "int, default 5"
                }
            },
            "/v2/profiles": { "method": "GET" },
            "/v2/wordlists": { "method": "GET" },
            "/v2/wordlists/:pack": { "method": "PUT" },
            "/v2/admin/reload": { "method": "POST" },
            "/v2/lists": { "method": "GET / POST" },
            "/v2/lists/:id": { "method": "DELETE" },
            "/v2/review/queue": { "method": "GET" },
            "/v2/review/:id/resolve": { "method": "POST" },
            "/v2/audit/logs": { "method": "GET" },
            "/v2/stats": { "method": "GET" }
        }
    }))
}

type ApiError = (StatusCode, Json<Value>);

fn api_err(status: StatusCode, msg: impl ToString) -> ApiError {
    (status, Json(json!({"detail": msg.to_string()})))
}

fn parse_bool(text: &str, default: bool) -> bool {
    match text.trim().to_lowercase().as_str() {
        "1" | "true" | "yes" | "on" => true,
        "0" | "false" | "no" | "off" => false,
        _ => default,
    }
}

async fn read_field_limited(
    mut field: axum::extract::multipart::Field<'_>,
    limit: usize,
) -> Result<Vec<u8>, ApiError> {
    let mut out = Vec::new();
    while let Some(chunk) = field
        .chunk()
        .await
        .map_err(|e| api_err(StatusCode::BAD_REQUEST, e.to_string()))?
    {
        if out.len().saturating_add(chunk.len()) > limit {
            return Err(api_err(
                StatusCode::PAYLOAD_TOO_LARGE,
                format!("upload exceeds limit of {} bytes", limit),
            ));
        }
        out.extend_from_slice(&chunk);
    }
    Ok(out)
}

async fn read_field_text_limited(
    field: axum::extract::multipart::Field<'_>,
    limit: usize,
) -> Result<String, ApiError> {
    let bytes = read_field_limited(field, limit).await?;
    String::from_utf8(bytes).map_err(|e| api_err(StatusCode::BAD_REQUEST, format!("invalid UTF-8 field: {}", e)))
}

async fn classify(
    State(state): State<Arc<AppState>>,
    Extension(auth): Extension<AuthContext>,
    mut multipart: Multipart,
) -> Result<Json<Value>, ApiError> {
    if !auth.can_write_moderation() {
        return Err(api_err(StatusCode::FORBIDDEN, "只读角色无权调用审核接口"));
    }
    while let Some(field) = multipart
        .next_field()
        .await
        .map_err(|e| api_err(StatusCode::BAD_REQUEST, e.to_string()))?
    {
        let data = read_field_limited(field, state.max_image_bytes).await?;
        let _permit = state
            .permits
            .clone()
            .acquire_owned()
            .await
            .map_err(|e| api_err(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;
        let detector = Arc::clone(&state.detector);
        let cascade = state.cascade.clone();
        let result = tokio::task::spawn_blocking(move || match cascade {
            Some(c) => c.predict_bytes_detailed(&data, None).map(|o| o.result.labels),
            None => detector.predict_bytes(&data),
        })
        .await
        .map_err(|e| api_err(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?
        .map_err(|e| api_err(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;
        return Ok(Json(json!(result)));
    }
    Err(api_err(StatusCode::BAD_REQUEST, "image is required"))
}

fn validate_and_normalize_packs(
    items: Vec<String>,
    field_name: &str,
    available: &[nsfwrs::WordlistPackInfo],
) -> Result<Vec<String>, ApiError> {
    const MAX_OVERRIDE_PACKS: usize = 32;
    if items.len() > MAX_OVERRIDE_PACKS {
        return Err(api_err(
            StatusCode::BAD_REQUEST,
            format!("{} 最多指定 {} 个词库包", field_name, MAX_OVERRIDE_PACKS),
        ));
    }
    let mut set = std::collections::BTreeSet::new();
    for raw in items {
        let s = raw.trim();
        if s.is_empty() {
            continue;
        }
        if s == "*" {
            return Ok(vec!["*".to_string()]);
        }
        if !valid_pack_name(s) {
            return Err(api_err(
                StatusCode::BAD_REQUEST,
                format!("{} 包含非法词库包名 '{}'", field_name, s),
            ));
        }
        if !available.iter().any(|p| p.name == s) {
            return Err(api_err(
                StatusCode::BAD_REQUEST,
                format!("{} 引用了不存在的词库包 '{}'", field_name, s),
            ));
        }
        set.insert(s.to_string());
    }
    Ok(set.into_iter().collect())
}

fn parse_pack_list_field(
    raw: &str,
    field_name: &str,
    available: &[nsfwrs::WordlistPackInfo],
) -> Result<Option<Vec<String>>, ApiError> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Ok(None);
    }
    if trimmed.eq_ignore_ascii_case("none") {
        return Ok(Some(Vec::new()));
    }
    let items: Vec<String> = if trimmed.starts_with('[') {
        serde_json::from_str(trimmed).map_err(|e| {
            api_err(
                StatusCode::BAD_REQUEST,
                format!("{} JSON 数组格式无效: {}", field_name, e),
            )
        })?
    } else {
        trimmed.split(',').map(|s| s.trim().to_string()).collect()
    };
    Ok(Some(validate_and_normalize_packs(items, field_name, available)?))
}

fn pack_cache_token(opt: &Option<Vec<String>>) -> String {
    match opt {
        None => "-".to_string(),
        Some(v) if v.is_empty() => "_none".to_string(),
        Some(v) => v.join(","),
    }
}

fn resolve_active_packs(
    override_wl: Option<Vec<String>>,
    override_al: Option<Vec<String>>,
    profile: &nsfwrs::PolicyProfile,
) -> (Vec<String>, Vec<String>, bool) {
    let overridden = override_wl.is_some() || override_al.is_some();
    let wl = override_wl.unwrap_or_else(|| profile.wordlists.clone());
    let al = override_al.unwrap_or_else(|| profile.allowlists.clone());
    (wl, al, overridden)
}

async fn classify_v2(
    State(state): State<Arc<AppState>>,
    Extension(auth): Extension<AuthContext>,
    headers: HeaderMap,
    mut multipart: Multipart,
) -> Result<Json<Value>, ApiError> {
    let wall_start = Instant::now();
    let mut image_bytes: Option<Vec<u8>> = None;
    let mut filename = String::from("image");
    let mut tile: Option<bool> = None;
    let mut use_l2: bool = true;
    let mut use_cache: bool = true;
    let mut use_cloud: bool = true;
    let mut profile_name: Option<String> = None;
    let mut trust_raw: Option<String> = None;
    let mut review_policy_raw: Option<String> = None;
    let mut strictness_raw: Option<String> = None;
    let mut audit_mode_raw: Option<String> = None;
    let mut wordlists_raw: Option<String> = None;
    let mut allowlists_raw: Option<String> = None;
    let mut override_ocr: Option<bool> = None;
    let mut override_qr: Option<bool> = None;
    let mut override_guard: Option<bool> = None;
    let mut req_project_id: Option<i64> = headers
        .get("x-project-id")
        .and_then(|v| v.to_str().ok())
        .and_then(|s| s.trim().parse().ok());

    while let Some(field) = multipart
        .next_field()
        .await
        .map_err(|e| api_err(StatusCode::BAD_REQUEST, e.to_string()))?
    {
        let name = field.name().unwrap_or("").to_string();
        match name.as_str() {
            "tile" => {
                let text = read_field_text_limited(field, MAX_FORM_FIELD_BYTES).await?;
                tile = match text.trim().to_lowercase().as_str() {
                    "1" | "true" | "yes" => Some(true),
                    "0" | "false" | "no" => Some(false),
                    _ => None,
                };
            }
            "use_l2" => {
                let text = read_field_text_limited(field, MAX_FORM_FIELD_BYTES).await?;
                use_l2 = parse_bool(&text, true);
            }
            "use_cache" => {
                let text = read_field_text_limited(field, MAX_FORM_FIELD_BYTES).await?;
                use_cache = parse_bool(&text, true);
            }
            "use_cloud" => {
                let text = read_field_text_limited(field, MAX_FORM_FIELD_BYTES).await?;
                use_cloud = parse_bool(&text, true);
            }
            "profile" => {
                profile_name = Some(read_field_text_limited(field, MAX_FORM_FIELD_BYTES).await?);
            }
            "trust_level" => {
                trust_raw = Some(read_field_text_limited(field, MAX_FORM_FIELD_BYTES).await?);
            }
            "review_policy" => {
                review_policy_raw = Some(read_field_text_limited(field, MAX_FORM_FIELD_BYTES).await?);
            }
            "strictness" => {
                strictness_raw = Some(read_field_text_limited(field, MAX_FORM_FIELD_BYTES).await?);
            }
            "audit_mode" => {
                audit_mode_raw = Some(read_field_text_limited(field, MAX_FORM_FIELD_BYTES).await?);
            }
            "wordlists" => {
                wordlists_raw = Some(read_field_text_limited(field, MAX_FORM_FIELD_BYTES).await?);
            }
            "allowlists" => {
                allowlists_raw = Some(read_field_text_limited(field, MAX_FORM_FIELD_BYTES).await?);
            }
            "use_ocr" => {
                let text = read_field_text_limited(field, MAX_FORM_FIELD_BYTES).await?;
                override_ocr = Some(parse_bool(&text, true));
            }
            "use_qr" => {
                let text = read_field_text_limited(field, MAX_FORM_FIELD_BYTES).await?;
                override_qr = Some(parse_bool(&text, true));
            }
            "use_guard" => {
                let text = read_field_text_limited(field, MAX_FORM_FIELD_BYTES).await?;
                override_guard = Some(parse_bool(&text, true));
            }
            "project_id" => {
                let text = read_field_text_limited(field, MAX_FORM_FIELD_BYTES).await?;
                req_project_id = text.trim().parse().ok();
            }
            _ => {
                if name == "image" || image_bytes.is_none() {
                    if let Some(fname) = field.file_name() {
                        filename = fname.to_string();
                    }
                    image_bytes = Some(read_field_limited(field, state.max_image_bytes).await?);
                }
            }
        }
    }

    if !auth.can_write_moderation() {
        return Err(api_err(StatusCode::FORBIDDEN, "只读角色无权调用审核接口"));
    }
    let data: Arc<[u8]> = Arc::from(
        image_bytes.ok_or_else(|| api_err(StatusCode::BAD_REQUEST, "image is required"))?,
    );
    let (project_id, project_slug, project_default_profile, project_evidence_mode) =
        platform_api::resolve_project_for_request(&state, &auth, req_project_id).await?;
    let cfg_ver = state.config_version.load(Ordering::Relaxed);
    let profile_key = profile_name
        .as_deref()
        .filter(|s| !s.trim().is_empty())
        .unwrap_or(&project_default_profile);
    let profile = state.policies.get(Some(profile_key));
    let (override_wordlists, override_allowlists) = if wordlists_raw.is_some() || allowlists_raw.is_some() {
        let avail = state.text_mod.list_packs();
        let wl = match wordlists_raw.as_deref() {
            Some(raw) => parse_pack_list_field(raw, "wordlists", &avail)?,
            None => None,
        };
        let al = match allowlists_raw.as_deref() {
            Some(raw) => parse_pack_list_field(raw, "allowlists", &avail)?,
            None => None,
        };
        (wl, al)
    } else {
        (None, None)
    };
    let (active_wordlists, active_allowlists, packs_overridden) =
        resolve_active_packs(override_wordlists.clone(), override_allowlists.clone(), &profile);
    let trust = TrustLevel::from_opt_str(trust_raw.as_deref());
    let review_policy_override = ReviewPolicy::from_opt_str(review_policy_raw.as_deref());
    let active_review_policy = review_policy_override.unwrap_or(profile.review_policy);
    let active_strictness = Strictness::from_opt_str(strictness_raw.as_deref()).unwrap_or(profile.strictness);
    let requested_audit_mode = AuditMode::from_opt_str(audit_mode_raw.as_deref()).unwrap_or(profile.audit_mode);
    let (active_audit_mode, channels) =
        requested_audit_mode.resolve_channels(override_ocr, override_qr, None, None, profile.ocr_max_frames);
    let rt_img_pre = state.runtime.read().unwrap_or_else(|e| e.into_inner()).clone();
    let img_do_ocr = channels.ocr && rt_img_pre.ocr_enabled && state.ocr.is_some();
    let img_do_qr = channels.qr && rt_img_pre.qr_enabled;
    let img_do_guard = rt_img_pre.guard_enabled
        && override_guard.or(profile.guard.enabled).unwrap_or(true)
        && state.guard.is_some();
    let source = if headers
        .get("x-source")
        .and_then(|v| v.to_str().ok())
        .is_some_and(|v| v.eq_ignore_ascii_case("ui"))
    {
        "ui"
    } else {
        "api"
    };
    let mut job = state.jobs.start(
        source,
        project_id,
        &project_slug,
        &auth.actor,
        "image",
        &filename,
        &profile.name,
        "l0-hash",
    );

    // Step 1: Compute SHA-256 only (no image decode!) so exact list/cache hits return in ~1ms.
    let hash_data = Arc::clone(&data);
    let sha256 = tokio::task::spawn_blocking(move || compute_sha256_bytes(&hash_data))
        .await
        .map_err(|e| api_err(StatusCode::INTERNAL_SERVER_ERROR, e))?;

    // Capture Redis list generation BEFORE list lookup to prevent stale cache writes during concurrent list mutations.
    let captured_list_gen = match state.cache {
        Some(ref c) => Some(c.current_list_gen().await),
        None => None,
    };

    // Step 2a: L0 Exact SHA-256 Black/White List (zero image decode).
    if let Ok(Some(hit)) = state
        .store
        .check_hash_lists(&sha256, None, "image", &profile.name, 0, project_id)
        .await
    {
        let is_block = hit.entry.kind == "block";
        let decision = if is_block { "block" } else { "pass" };
        let action = if is_block {
            profile.actions.block.as_str()
        } else {
            profile.actions.pass.as_str()
        };
        let stage = if is_block { "l0-blacklist" } else { "l0-whitelist" };
        let risk = if is_block { 1.0 } else { 0.0 };
        let elapsed_ms = ms_since(wall_start);
        let summary = json!({
            "match_mode": hit.match_mode,
            "distance": hit.distance,
            "list_id": hit.entry.id,
            "reason": hit.entry.reason,
        });
        let audit_id = state
            .store
            .insert_audit(NewAuditLog {
                media_type: "image",
                sha256: &sha256,
                dhash: None,
                profile: &profile.name,
                trust_level: trust.as_str(),
                decision,
                action,
                l1_decision: Some(decision),
                risk_score: risk,
                stage,
                model: Some("l0-list"),
                cloud_request_id: None,
                summary_json: &summary.to_string(),
                project_id,
                actor: &auth.actor,
                evidence_id: None,
            })
            .await
            .ok();
        job.finish_ok(stage, decision, action, risk);

        return Ok(Json(json!({
            "labels": {},
            "risk_score": risk,
            "decision": decision,
            "raw_decision": decision,
            "strictness": active_strictness.as_str(),
            "review_policy": active_review_policy.as_str(),
            "audit_mode": active_audit_mode.as_str(),
            "action": action,
            "l1_decision": decision,
            "stage": stage,
            "tiles_checked": 0,
            "model": "l0-list",
            "elapsed_ms": elapsed_ms,
            "cache_hit": false,
            "list_match": hit,
            "sha256": sha256,
            "dhash": Value::Null,
            "profile": profile.name,
            "project_id": project_id,
            "project_slug": project_slug,
            "trust_level": trust.as_str(),
            "policy_mode": profile.policy_mode,
            "audit_id": audit_id,
        })));
    }

    // Step 3: L0 Result Cache (scoped by project, flags, and config_version captured before profile/runtime snapshot).
    let cache_key = format!(
        "p{}:v{}:{}:{}:{}:{}:{}:{}:{}{}{}{}{}{}{}",
        project_id,
        cfg_ver,
        sha256,
        profile.name,
        trust.as_str(),
        active_review_policy.as_str(),
        active_strictness.as_str(),
        active_audit_mode.as_str(),
        if img_do_ocr { "o1" } else { "o0" },
        if img_do_qr { "q1" } else { "q0" },
        if (img_do_ocr || img_do_qr) && img_do_guard { "g1" } else { "g0" },
        match tile { Some(true) => "t1", Some(false) => "t0", None => "ta" },
        if use_l2 { "l1" } else { "l0" },
        if use_cloud { "c1" } else { "c0" },
        if packs_overridden {
            format!(":wl={}:al={}", pack_cache_token(&override_wordlists), pack_cache_token(&override_allowlists))
        } else {
            String::new()
        },
    );
    if use_cache {
        let cached_opt: Option<(String, String, f64, String, String)> = if let Some(ref c) = state.cache {
            c.get_cached(&cache_key).await.and_then(|raw| {
                let v: Value = serde_json::from_str(&raw).ok()?;
                Some((
                    v["decision"].as_str().unwrap_or("pass").to_string(),
                    v["action"].as_str().unwrap_or("pass").to_string(),
                    v["risk_score"].as_f64().unwrap_or(0.0),
                    v["stage"].as_str().unwrap_or("l0-cache").to_string(),
                    raw,
                ))
            })
        } else {
            state.store.get_cached(&cache_key).await.ok().flatten().map(|c| {
                (c.decision, c.action, c.risk_score, c.stage, c.payload_json)
            })
        };
        if let Some((c_dec, c_act, c_risk, c_stage, c_payload)) = cached_opt {
            if let Ok(mut payload) = serde_json::from_str::<Value>(&c_payload) {
                let elapsed_ms = ms_since(wall_start);
                let cached_dhash = payload["dhash"].as_str().map(str::to_string);
                let origin_elapsed_ms = payload["elapsed_ms"].as_f64();
                let origin_evidence_id = payload["evidence_id"].as_i64();
                let audit_id = state
                    .store
                    .insert_audit(NewAuditLog {
                        media_type: "image",
                        sha256: &sha256,
                        dhash: cached_dhash.as_deref(),
                        profile: &profile.name,
                        trust_level: trust.as_str(),
                        decision: &c_dec,
                        action: &c_act,
                        l1_decision: payload["l1_decision"].as_str(),
                        risk_score: c_risk,
                        stage: "l0-cache",
                        model: payload["model"].as_str(),
                        cloud_request_id: payload["cloud_review"]["request_id"].as_str(),
                    summary_json: &json!({"cache_hit": true, "job_id": job.id()}).to_string(),
                    project_id,
                    actor: &auth.actor,
                    evidence_id: origin_evidence_id,
                })
                .await
                .ok();
                let mut linked_ev_url: Option<String> = None;
                if let Some(aid) = audit_id {
                    job.set_audit_id(aid);
                    if origin_evidence_id.is_some() {
                        linked_ev_url = Some(format!("/v2/evidence/{}", aid));
                    }
                }
                if let Some(obj) = payload.as_object_mut() {
                    obj.insert("cache_hit".into(), json!(true));
                    obj.insert("stage".into(), json!("l0-cache"));
                    obj.insert("origin_stage".into(), json!(c_stage));
                    if let Some(oe) = origin_elapsed_ms {
                        obj.insert("origin_elapsed_ms".into(), json!(oe));
                    }
                    if let Some(eu) = linked_ev_url {
                        obj.insert("evidence_url".into(), json!(eu));
                    }
                    obj.insert("elapsed_ms".into(), json!(elapsed_ms));
                    obj.insert("audit_id".into(), json!(audit_id));
                }
                job.finish_ok("l0-cache", &c_dec, &c_act, c_risk);
                return Ok(Json(payload));
            }
        }
    }

    // Step 3.5: Single-flight coalescing prevents duplicate concurrent inference on identical cache misses.
    let inflight_guard: Option<InflightGuard> = if use_cache {
        let mut wait_rx: Option<InflightReceiver> = None;
        let mut leader_guard: Option<InflightGuard> = None;
        {
            let mut map = state.inflight.lock().await;
            if let Some(existing) = map.get(&cache_key) {
                wait_rx = Some(existing.clone());
            } else {
                let (tx, rx) = tokio::sync::watch::channel(None);
                map.insert(cache_key.clone(), rx);
                leader_guard = Some(InflightGuard {
                    map: Arc::clone(&state.inflight),
                    key: cache_key.clone(),
                    tx: Some(tx),
                });
            }
        }
        if let Some(mut rx) = wait_rx {
            job.set_stage("queued", "single-flight-wait");
            let shared_json = rx
                .wait_for(|v| v.is_some())
                .await
                .ok()
                .and_then(|v| v.as_ref().and_then(|r| r.as_ref().ok()).cloned());
            if let Some(c_payload) = shared_json {
                if let Ok(mut payload) = serde_json::from_str::<Value>(&c_payload) {
                    let c_dec = payload["decision"].as_str().unwrap_or("pass").to_string();
                    let c_act = payload["action"].as_str().unwrap_or("pass").to_string();
                    let c_risk = payload["risk_score"].as_f64().unwrap_or(0.0);
                    let c_stage = payload["stage"].as_str().unwrap_or("l1-single").to_string();
                    let cached_dhash = payload["dhash"].as_str().map(str::to_string);
                    let origin_elapsed_ms = payload["elapsed_ms"].as_f64();
                    let origin_evidence_id = payload["evidence_id"].as_i64();
                    let elapsed_ms = ms_since(wall_start);
                    let audit_id = state
                        .store
                        .insert_audit(NewAuditLog {
                            media_type: "image",
                            sha256: &sha256,
                            dhash: cached_dhash.as_deref(),
                            profile: &profile.name,
                            trust_level: trust.as_str(),
                            decision: &c_dec,
                            action: &c_act,
                            l1_decision: payload["l1_decision"].as_str(),
                            risk_score: c_risk,
                            stage: "l0-inflight",
                            model: payload["model"].as_str(),
                            cloud_request_id: payload["cloud_review"]["request_id"].as_str(),
                            summary_json: r#"{"single_flight":true}"#,
                            project_id,
                            actor: &auth.actor,
                            evidence_id: origin_evidence_id,
                        })
                        .await
                        .ok();
                    let linked_ev_url: Option<String> = match (audit_id, origin_evidence_id) {
                        (Some(aid), Some(_)) => Some(format!("/v2/evidence/{}", aid)),
                        _ => None,
                    };
                    if let Some(obj) = payload.as_object_mut() {
                        obj.insert("cache_hit".into(), json!(true));
                        obj.insert("stage".into(), json!("l0-inflight"));
                        obj.insert("origin_stage".into(), json!(c_stage));
                        if let Some(oe) = origin_elapsed_ms {
                            obj.insert("origin_elapsed_ms".into(), json!(oe));
                        }
                        if let Some(eu) = linked_ev_url {
                            obj.insert("evidence_url".into(), json!(eu));
                        }
                        obj.insert("elapsed_ms".into(), json!(elapsed_ms));
                        obj.insert("audit_id".into(), json!(audit_id));
                    }
                    job.finish_ok("l0-inflight", &c_dec, &c_act, c_risk);
                    return Ok(Json(payload));
                }
            }
            None
        } else {
            leader_guard
        }
    } else {
        None
    };

    // Step 4: Decode static image ONCE and share across dHash, L1 vision, and OCR/QR.
    let is_gif = data.starts_with(b"GIF87a") || data.starts_with(b"GIF89a");
    let (decoded_img, dhash_pair): (Option<Arc<image::DynamicImage>>, Option<(u64, String)>) =
        if !is_gif {
            let dec_bytes = Arc::clone(&data);
            tokio::task::spawn_blocking(move || match nsfwrs::decode_image_safe(&dec_bytes) {
                Ok(img) => {
                    let h = compute_dhash_64(&img);
                    Ok((Some(Arc::new(img)), Some((h, dhash_to_hex(h)))))
                }
                Err(e) => Err(e),
            })
            .await
            .map_err(|e| api_err(StatusCode::INTERNAL_SERVER_ERROR, e))?
            .map_err(|e| api_err(StatusCode::BAD_REQUEST, e))?
        } else {
            (None, None)
        };
    let dhash_u64 = dhash_pair.as_ref().map(|(u, _)| *u);
    let dhash_hex = dhash_pair.as_ref().map(|(_, h)| h.as_str());

    // Step 2b: L0 approximate dHash list match (only reached on cache miss).
    if dhash_u64.is_some() && profile.thresholds.max_dhash_distance > 0 {
        if let Ok(Some(hit)) = state
            .store
            .check_hash_lists(
                &sha256,
                dhash_u64,
                "image",
                &profile.name,
                profile.thresholds.max_dhash_distance,
                project_id,
            )
            .await
        {
            drop(inflight_guard);
            let is_block = hit.entry.kind == "block";
            let decision = if is_block { "block" } else { "pass" };
            let action = if is_block {
                profile.actions.block.as_str()
            } else {
                profile.actions.pass.as_str()
            };
            let stage = if is_block { "l0-blacklist" } else { "l0-whitelist" };
            let risk = if is_block { 1.0 } else { 0.0 };
            let elapsed_ms = ms_since(wall_start);
            let summary = json!({
                "match_mode": hit.match_mode,
                "distance": hit.distance,
                "list_id": hit.entry.id,
                "reason": hit.entry.reason,
            });
            let audit_id = state
                .store
                .insert_audit(NewAuditLog {
                    media_type: "image",
                    sha256: &sha256,
                    dhash: dhash_hex,
                    profile: &profile.name,
                    trust_level: trust.as_str(),
                    decision,
                    action,
                    l1_decision: Some(decision),
                    risk_score: risk,
                    stage,
                    model: Some("l0-list"),
                    cloud_request_id: None,
                    summary_json: &summary.to_string(),
                    project_id,
                    actor: &auth.actor,
                    evidence_id: None,
                })
                .await
                .ok();
            job.finish_ok(stage, decision, action, risk);

            return Ok(Json(json!({
                "labels": {},
                "risk_score": risk,
                "decision": decision,
                "raw_decision": decision,
                "strictness": active_strictness.as_str(),
                "review_policy": active_review_policy.as_str(),
                "audit_mode": active_audit_mode.as_str(),
                "action": action,
                "l1_decision": decision,
                "stage": stage,
                "tiles_checked": 0,
                "model": "l0-list",
                "elapsed_ms": elapsed_ms,
                "cache_hit": false,
                "list_match": hit,
                "sha256": sha256,
                "dhash": dhash_hex,
                "profile": profile.name,
                "project_id": project_id,
                "project_slug": project_slug,
                "trust_level": trust.as_str(),
                "policy_mode": profile.policy_mode,
                "audit_id": audit_id,
            })));
        }
    }

    // Step 4 & 4.5: Run L1 vision inference and OCR/QR scan IN PARALLEL reusing decoded_img.
    let rt_snap = rt_img_pre;
    let data_for_l2 = if use_l2 && profile.l2_enabled && rt_snap.l2.is_some() {
        Some(Arc::clone(&data))
    } else {
        None
    };
    let data_for_evidence = if project_evidence_mode != "none" {
        Some(Arc::clone(&data))
    } else {
        None
    };
    let run_ocr_or_qr = img_do_ocr || img_do_qr;

    job.set_stage("queued", "waiting-slot");
    let _permit = state
        .permits
        .clone()
        .acquire_owned()
        .await
        .map_err(|e| {
            job.finish_err(&e.to_string());
            api_err(StatusCode::INTERNAL_SERVER_ERROR, e.to_string())
        })?;
    job.set_stage(
        "running",
        if run_ocr_or_qr { "l1+ocr-parallel" } else { "l1-inference" },
    );

    let detector = Arc::clone(&state.detector);
    let cascade = state.cascade.clone();
    let esc_override = Some(profile.thresholds.fast_escalate);
    let vis_img = decoded_img.clone();
    let vis_bytes = Arc::clone(&data);
    let vision_fut = tokio::task::spawn_blocking(move || match (cascade, vis_img) {
        (Some(c), Some(img)) => c
            .predict_image_data_with_thresholds(&img, tile, esc_override, None)
            .map(|o| (o.result, o.stage, Some(o.fast_result), o.refine_result)),
        (Some(c), None) => c
            .predict_bytes_detailed_with_thresholds(&vis_bytes, tile, esc_override, None)
            .map(|o| (o.result, o.stage, Some(o.fast_result), o.refine_result)),
        (None, Some(img)) => detector
            .predict_image_detailed(&img, tile)
            .map(|r| (r, "l1-single".to_string(), None, None)),
        (None, None) => detector
            .predict_bytes_detailed(&vis_bytes, tile)
            .map(|r| (r, "l1-single".to_string(), None, None)),
    });

    let ocr_fut = async {
        if !run_ocr_or_qr {
            return None;
        }
        let ocr_opt = state.ocr.clone();
        let do_ocr = img_do_ocr;
        let do_qr = img_do_qr;
        if let Some(img) = decoded_img.clone() {
            tokio::task::spawn_blocking(move || scan_image(&img, ocr_opt.as_deref(), do_ocr, do_qr))
                .await
                .ok()
        } else {
            let gif_bytes = Arc::clone(&data);
            tokio::task::spawn_blocking(move || {
                nsfwrs::decode_image_safe(&gif_bytes)
                    .map(|img| scan_image(&img, ocr_opt.as_deref(), do_ocr, do_qr))
                    .ok()
            })
            .await
            .ok()
            .flatten()
        }
    };

    let (vision_join, ocr_scan) = tokio::join!(vision_fut, ocr_fut);
    drop(_permit);

    let (l1_result, stage, fast_result, refine_result) = vision_join
        .map_err(|e| {
            job.finish_err(&e.to_string());
            api_err(StatusCode::INTERNAL_SERVER_ERROR, e.to_string())
        })?
        .map_err(|e| {
            job.finish_err(&e.to_string());
            api_err(StatusCode::INTERNAL_SERVER_ERROR, e.to_string())
        })?;

    let l1_profile_decision = profile.effective_decision(l1_result.risk_score, trust);
    let mut working_decision = l1_profile_decision.to_string();
    let mut combined_risk = l1_result.risk_score;
    let mut final_stage = stage;
    let mut l2_review = None;
    let mut cloud_review = None;

    // Fuse optional offline OCR (PP-OCRv5) + QR (rqrr) scan results into text moderation.
    let mut ocr_json: Option<Value> = None;
    let mut ocr_reason: Option<String> = None;
    let mut ocr_guard_failed = false;
    let mut ocr_force_block = false;
    if let Some(scan) = ocr_scan {
        let mut text_dec = "pass".to_string();
        let mut text_risk = 0.0f64;
        let mut hits = Vec::new();
        let mut suppressed_hits = Vec::new();
        let mut ocr_guard_res: Option<GuardResult> = None;
        if !scan.combined_text.is_empty() {
            let tres = state.text_mod.classify_with_allowlists(
                &scan.combined_text,
                &active_wordlists,
                &active_allowlists,
                profile.enable_regex_rules,
                profile.block_contact_info,
                0,
                0,
            );
            text_dec = tres.decision;
            text_risk = tres.risk_score;
            let mut ocr_guard_escalated = false;
            if !(text_dec == "block" && tres.deterministic) {
                let ge = eval_text_guards(
                    &state,
                    &rt_snap,
                    &profile,
                    &scan.combined_text,
                    Some(img_do_guard),
                    Some(false),
                    false,
                )
                .await;
                ocr_guard_failed |= ge.guard_failed || ge.injection_failed;
                ocr_force_block |= ge.force_block;
                if ge.decision != "pass" {
                    ocr_guard_escalated = true;
                    text_dec = escalate_decision(&text_dec, ge.decision).to_string();
                    text_risk = text_risk.max(ge.risk_score);
                }
                ocr_guard_res = ge.guard;
            } else {
                ocr_force_block = true;
            }
            if text_dec != "pass" {
                let summary_hits = if !tres.hits.is_empty() {
                    tres.hits
                        .iter()
                        .take(3)
                        .map(|h| format!("{}:{}", h.rule, h.snippet))
                        .collect::<Vec<_>>()
                        .join(", ")
                } else if let Some(ref gr) = ocr_guard_res {
                    format!("guard:{} ({:.0}%)", gr.top_label_zh, gr.unsafe_prob * 100.0)
                } else {
                    "风险命中".to_string()
                };
                ocr_reason = Some(format!(
                    "{}命中 {}",
                    if !scan.qr_contents.is_empty() && scan.ocr_full_text.is_empty() {
                        "二维码"
                    } else {
                        "OCR/二维码"
                    },
                    summary_hits
                ));
                working_decision = escalate_decision(&working_decision, &text_dec).to_string();
                combined_risk = combined_risk.max(text_risk);
                final_stage = if !scan.qr_contents.is_empty() && scan.ocr_full_text.is_empty() {
                    format!("{}+qr", final_stage)
                } else {
                    format!("{}+ocr", final_stage)
                };
                if ocr_guard_escalated {
                    final_stage = format!("{}+guard", final_stage);
                }
            }
            hits = tres.hits;
            suppressed_hits = tres.suppressed_hits;
        }
        ocr_json = Some(json!({
            "ocr_enabled": scan.ocr_enabled,
            "qr_enabled": scan.qr_enabled,
            "ocr_texts": scan.ocr_texts,
            "ocr_full_text": scan.ocr_full_text,
            "qr_contents": scan.qr_contents,
            "text_decision": text_dec,
            "text_risk_score": text_risk,
            "hits": hits,
            "suppressed_hits": suppressed_hits,
            "guard_result": ocr_guard_res,
            "scan_ms": scan.scan_ms,
        }));
    }

    // Step 5: Optional L2 VLM with domain-specific rubric & allowlist counter-examples.
    let l1_combined_risk = combined_risk;
    let mut img_l2_cleared = false;
    if let (Some(reviewer), Some(bytes)) = (&rt_snap.l2, data_for_l2) {
        if !ocr_force_block
            && reviewer.should_escalate_with_trigger(&working_decision, Some(&profile.l2_trigger))
        {
            job.set_stage("running", "l2-vlm");
            let review = reviewer
                .review_image_bytes_with_rubric(&bytes, Some(&profile.l2_rubric))
                .await;
            let (l2_dec, eff_risk, cleared) = resolve_l2_text_outcome(
                &working_decision,
                combined_risk,
                &review,
                false,
                profile.downgrade_llm_block_to_review,
                active_strictness,
                l1_profile_decision == "block",
            );
            working_decision = l2_dec;
            combined_risk = eff_risk;
            img_l2_cleared = cleared;
            final_stage = "l2-vlm".to_string();
            l2_review = Some(review);
        }
    }

    // Step 6: Optional Cloud webhook (physically skipped in strict_offline / NSFWRS_OFFLINE=1).
    let mut cloud_request_id: Option<String> = None;
    if use_cloud {
        if let Some(ref provider) = rt_snap.cloud {
            if WebhookCloudProvider::should_invoke(profile.policy_mode, &working_decision) {
                let scene = profile.cloud_scene.as_deref().unwrap_or(&profile.name);
                let cres = provider
                    .moderate(&CloudCheckPayload {
                        media_type: "image",
                        scene,
                        sha256: &sha256,
                        profile: &profile.name,
                        policy_mode: profile.policy_mode,
                        risk_score: l1_result.risk_score,
                        local_decision: &working_decision,
                        text_excerpt: None,
                    })
                    .await;
                if matches!(cres.decision.as_str(), "pass" | "review" | "block") {
                    if cres.decision != "pass" {
                        img_l2_cleared = false;
                    }
                    working_decision = cres.decision.clone();
                    final_stage = "cloud-webhook".to_string();
                }
                cloud_request_id = cres.request_id.clone();
                cloud_review = Some(cres);
            }
        }
    }

    // Step 7: Trust-level, action mapping, review policy, and final 3-tier strictness.
    let img_action_risk = if img_l2_cleared { 0.0 } else { combined_risk };
    let (raw_decision, raw_action) = profile.resolve_action_with_strictness(
        &working_decision,
        trust,
        img_action_risk,
        false,
        ocr_force_block,
        active_strictness,
    );
    let (rp_decision, rp_action, rp_enqueue) =
        profile.apply_review_policy(raw_decision, raw_action, review_policy_override);
    let (final_decision, action_enum, should_enqueue) =
        PolicyProfile::apply_strictness_from_raw(
            raw_decision,
            rp_decision,
            rp_action,
            rp_enqueue,
            active_strictness,
        );
    let action = action_enum.as_str();
    let total_elapsed = ms_since(wall_start);

    let summary = json!({
        "job_id": job.id(),
        "tiles_checked": l1_result.tiles_checked,
        "l1_profile_decision": l1_profile_decision,
        "l1_risk_score": l1_combined_risk,
        "l2_cleared": img_l2_cleared,
        "raw_decision": raw_decision,
        "strictness": active_strictness.as_str(),
        "review_policy": active_review_policy.as_str(),
        "l2_category": l2_review.as_ref().map(|r| r.category.as_str()),
        "l2_reason": l2_review.as_ref().map(|r| r.reason.as_str()),
        "ocr_reason": ocr_reason.as_deref(),
    });
    let audit_id = state
        .store
        .insert_audit(NewAuditLog {
            media_type: "image",
            sha256: &sha256,
            dhash: dhash_hex,
            profile: &profile.name,
            trust_level: trust.as_str(),
            decision: final_decision,
            action,
            l1_decision: Some(l1_profile_decision),
            risk_score: combined_risk,
            stage: &final_stage,
            model: Some(&l1_result.model),
            cloud_request_id: cloud_request_id.as_deref(),
            summary_json: &summary.to_string(),
            project_id,
            actor: &auth.actor,
            evidence_id: None,
        })
        .await
        .ok();
    if let Some(aid) = audit_id {
        job.set_audit_id(aid);
    }

    // Store compressed thumbnail according to `evidence_scope` (`all` or `flagged`), reusing decoded_img.
    let mut evidence_id_saved: Option<i64> = None;
    let mut evidence_url: Option<String> = None;
    let should_store_ev = project_evidence_mode != "none"
        && (rt_snap.settings.evidence_scope == "all"
            || final_decision == "review"
            || final_decision == "block");
    if let (Some(aid), Some(ev_bytes)) = (audit_id, data_for_evidence) {
        if should_store_ev {
            let mode = project_evidence_mode.clone();
            let ev_img = decoded_img.clone();
            let key = make_object_key(&project_slug, &sha256, aid);
            let encoded = tokio::task::spawn_blocking(move || match ev_img {
                Some(img) => encode_evidence_jpeg_from_image(&img, &mode),
                None => encode_evidence_jpeg(&ev_bytes, &mode),
            })
            .await;
            if let Ok(Ok(jpeg)) = encoded {
                let sz = jpeg.len() as u64;
                if let Ok(backend) = rt_snap.evidence.put_bytes(&key, jpeg, "image/jpeg").await {
                    let ttl = evidence_ttl_secs_ex(
                        final_decision,
                        rt_snap.retention_days,
                        rt_snap.settings.evidence_pass_retention_days,
                    );
                    if let Ok(eid) = state
                        .store
                        .insert_evidence(aid, project_id, &backend, &key, "image/jpeg", sz, &project_evidence_mode, ttl)
                        .await
                    {
                        evidence_id_saved = Some(eid);
                        evidence_url = Some(format!("/v2/evidence/{}", aid));
                    }
                }
            }
        }
    }

    let enqueue = if should_enqueue {
        let reason = l2_review
            .as_ref()
            .map(|r| format!("[{}] {}", r.category, r.reason))
            .or_else(|| ocr_reason.clone())
            .unwrap_or_else(|| format!("{} 风险分 {:.3}", final_stage, combined_risk));
        let out = state
            .store
            .enqueue_review_with_sla(
                audit_id,
                "image",
                &sha256,
                dhash_hex,
                &profile.name,
                trust.as_str(),
                combined_risk,
                &reason,
                profile.review_sla_secs,
                profile.review_timeout_action.as_str(),
            )
            .await
            .ok();
        if let Some(ref o) = out {
            state.store.tag_review_project(o.id, project_id).await;
        }
        out
    } else {
        None
    };

    job.finish_ok(&final_stage, final_decision, action, combined_risk);

    let response = json!({
        "labels": l1_result.labels,
        "risk_score": combined_risk,
        "l1_risk_score": l1_result.risk_score,
        "decision": final_decision,
        "raw_decision": raw_decision,
        "strictness": active_strictness.as_str(),
        "action": action,
        "review_policy": active_review_policy.as_str(),
        "audit_mode": active_audit_mode.as_str(),
        "channels_used": {
            "visual": true,
            "ocr": img_do_ocr,
            "qr": img_do_qr,
            "guard": img_do_guard,
        },
        "l1_decision": l1_profile_decision,
        "stage": final_stage,
        "tiles_checked": l1_result.tiles_checked,
        "model": l1_result.model,
        "elapsed_ms": total_elapsed,
        "inference_ms": l1_result.elapsed_ms,
        "ocr_result": ocr_json,
        "fast_result": fast_result,
        "refine_result": refine_result,
        "l2_review": l2_review,
        "cloud_review": cloud_review,
        "cache_hit": false,
        "sha256": sha256,
        "dhash": dhash_hex,
        "profile": profile.name,
        "wordlists": active_wordlists,
        "allowlists": active_allowlists,
        "project_id": project_id,
        "project_slug": project_slug,
        "trust_level": trust.as_str(),
        "policy_mode": profile.policy_mode,
        "audit_id": audit_id,
        "evidence_id": evidence_id_saved,
        "evidence_url": evidence_url,
        "review_id": enqueue.as_ref().map(|o| o.id),
        "review_deduped": enqueue.as_ref().map(|o| o.deduped).unwrap_or(false),
        "review_hit_count": enqueue.as_ref().map(|o| o.hit_count),
        "review_expires_at": enqueue.as_ref().and_then(|o| o.expires_at),
    });

    if use_cache && !ocr_guard_failed && state.config_version.load(Ordering::Relaxed) == cfg_ver {
        let ttl = if final_decision == "review" {
            profile.cache_ttl_secs.min(300)
        } else {
            profile.cache_ttl_secs
        };
        let payload_str = response.to_string();
        if let Some(ref c) = state.cache {
            c.set_cached_with_gen(&cache_key, &payload_str, ttl, captured_list_gen).await;
        } else {
            let _ = state
                .store
                .set_cached(
                    &cache_key,
                    &sha256,
                    &profile.name,
                    final_decision,
                    action,
                    combined_risk,
                    &final_stage,
                    &payload_str,
                    ttl,
                )
                .await;
        }
        if let Some(guard) = inflight_guard {
            guard.finish(payload_str).await;
        }
    }

    Ok(Json(response))
}

#[derive(Deserialize)]
struct TextClassifyRequest {
    text: String,
    profile: Option<String>,
    trust_level: Option<String>,
    strictness: Option<String>,
    review_policy: Option<String>,
    wordlists: Option<Vec<String>>,
    allowlists: Option<Vec<String>>,
    use_guard: Option<bool>,
    use_injection: Option<bool>,
    use_l2: Option<bool>,
    use_cloud: Option<bool>,
    dry_run: Option<bool>,
}

#[derive(Deserialize)]
struct GuardClassifyRequest {
    text: String,
    profile: Option<String>,
    trust_level: Option<String>,
    strictness: Option<String>,
    review_policy: Option<String>,
    use_guard: Option<bool>,
    use_injection: Option<bool>,
    dry_run: Option<bool>,
}

struct GuardEvalOutcome {
    guard: Option<GuardResult>,
    injection: Option<InjectionResult>,
    decision: &'static str,
    risk_score: f64,
    escalated_tags: Vec<&'static str>,
    guard_failed: bool,
    injection_failed: bool,
    force_block: bool,
}

async fn eval_text_guards(
    state: &AppState,
    rt: &RuntimeConfig,
    profile: &PolicyProfile,
    text: &str,
    override_guard: Option<bool>,
    override_injection: Option<bool>,
    default_injection: bool,
) -> GuardEvalOutcome {
    let trimmed = text.trim();
    if trimmed.chars().nth(1).is_none() {
        return GuardEvalOutcome {
            guard: None,
            injection: None,
            decision: "pass",
            risk_score: 0.0,
            escalated_tags: Vec::new(),
            guard_failed: false,
            injection_failed: false,
            force_block: false,
        };
    }

    let gp = &profile.guard;
    let want_guard = rt.guard_enabled && override_guard.or(gp.enabled).unwrap_or(true);
    let want_injection = rt.injection_enabled
        && override_injection
            .or(gp.injection_enabled)
            .unwrap_or(default_injection);

    let g_engine = if want_guard { state.guard.clone() } else { None };
    let i_engine = if want_injection { state.injection.clone() } else { None };
    if g_engine.is_none() && i_engine.is_none() {
        return GuardEvalOutcome {
            guard: None,
            injection: None,
            decision: "pass",
            risk_score: 0.0,
            escalated_tags: Vec::new(),
            guard_failed: false,
            injection_failed: false,
            force_block: false,
        };
    }

    let (g_rev, g_blk) = gp.resolve_thresholds(rt.guard_review_threshold, rt.guard_block_threshold);
    let (i_rev, i_blk) =
        gp.resolve_injection_thresholds(rt.injection_review_threshold, rt.injection_block_threshold);
    let ignore_codes = gp.ignore_codes.clone();
    let block_codes = gp.block_codes.clone();
    let dyn_policy = {
        let p = gp.policy_prompt.trim();
        if p.is_empty() { None } else { Some(p.to_string()) }
    };
    let shared_txt: Arc<str> = Arc::from(trimmed);
    let txt_g = Arc::clone(&shared_txt);
    let txt_i = shared_txt;
    let g_permits = Arc::clone(&state.guard_permits);
    let i_permits = Arc::clone(&state.injection_permits);
    let acquire_timeout = std::time::Duration::from_secs(15);

    let g_fut = async move {
        match g_engine {
            Some(eng) => {
                let permit = match tokio::time::timeout(acquire_timeout, g_permits.acquire_owned()).await {
                    Ok(Ok(p)) => p,
                    _ => {
                        tracing::warn!("YuFeng guard permit timeout/closed (failing closed to review)");
                        return (None, true);
                    }
                };
                match tokio::task::spawn_blocking(move || {
                    let _permit = permit;
                    let ov = GuardPolicyOverrides {
                        ignore_codes: &ignore_codes,
                        block_codes: &block_codes,
                        dynamic_policy: dyn_policy.as_deref(),
                    };
                    eng.classify_with_policy(&txt_g, g_rev, g_blk, &ov)
                })
                .await
                {
                    Ok(Ok(r)) => (Some(r), false),
                    Ok(Err(e)) => {
                        tracing::warn!("YuFeng guard inference failed (failing closed to review): {}", e);
                        (None, true)
                    }
                    Err(e) => {
                        tracing::warn!("YuFeng guard task panicked (failing closed to review): {}", e);
                        (None, true)
                    }
                }
            }
            None => (None, false),
        }
    };
    let i_fut = async move {
        match i_engine {
            Some(eng) => {
                let permit = match tokio::time::timeout(acquire_timeout, i_permits.acquire_owned()).await {
                    Ok(Ok(p)) => p,
                    _ => {
                        tracing::warn!("Prompt injection permit timeout/closed (failing closed to review)");
                        return (None, true);
                    }
                };
                match tokio::task::spawn_blocking(move || {
                    let _permit = permit;
                    eng.classify(&txt_i, i_rev, i_blk)
                })
                .await
                {
                    Ok(Ok(r)) => (Some(r), false),
                    Ok(Err(e)) => {
                        tracing::warn!("Prompt injection inference failed (failing closed to review): {}", e);
                        (None, true)
                    }
                    Err(e) => {
                        tracing::warn!("Prompt injection task panicked (failing closed to review): {}", e);
                        (None, true)
                    }
                }
            }
            None => (None, false),
        }
    };

    let ((guard, guard_failed), (injection, injection_failed)) = tokio::join!(g_fut, i_fut);
    let static_dec = |s: &str| -> &'static str {
        match s {
            "block" => "block",
            "review" => "review",
            _ => "pass",
        }
    };
    let mut decision: &'static str = "pass";
    let mut risk_score = 0.0f64;
    let mut escalated_tags = Vec::new();
    let mut force_block = false;
    if let Some(ref gr) = guard {
        if gr.force_block_code.is_some() {
            force_block = true;
        }
        if gr.decision != "pass" {
            decision = escalate_decision(decision, static_dec(gr.decision.as_str()));
            risk_score = risk_score.max(gr.unsafe_prob);
            escalated_tags.push("guard");
        } else if gr.truncated {
            decision = escalate_decision(decision, "review");
            escalated_tags.push("guard-trunc");
        }
    }
    if let Some(ref ir) = injection {
        if ir.decision != "pass" {
            decision = escalate_decision(decision, static_dec(ir.decision.as_str()));
            risk_score = risk_score.max(ir.injection_prob);
            escalated_tags.push("inj");
        } else if ir.truncated {
            decision = escalate_decision(decision, "review");
            escalated_tags.push("inj-trunc");
        }
    }
    if guard_failed {
        decision = escalate_decision(decision, "review");
        escalated_tags.push("guard-err");
    }
    if injection_failed {
        decision = escalate_decision(decision, "review");
        escalated_tags.push("inj-err");
    }

    GuardEvalOutcome {
        guard,
        injection,
        decision,
        risk_score,
        escalated_tags,
        guard_failed,
        injection_failed,
        force_block,
    }
}

fn can_escalate_text_to_l2(
    working_decision: &str,
    deterministic: bool,
    ge: &GuardEvalOutcome,
    profile: &PolicyProfile,
    reviewer: &l2::L2Reviewer,
) -> bool {
    let inj_blocked = ge
        .injection
        .as_ref()
        .is_some_and(|i| i.decision == "block");
    if (deterministic && working_decision == "block") || ge.force_block || inj_blocked {
        return false;
    }
    reviewer.should_escalate_with_trigger(working_decision, Some(&profile.l2_trigger))
}

fn resolve_l2_text_decision(
    working_decision: &str,
    review: &l2::L2ReviewResult,
    l2_truncated: bool,
    downgrade_llm_block_to_review: bool,
    strictness: Strictness,
    deterministic: bool,
) -> String {
    if review.category == "l2_fallback" {
        return working_decision.to_string();
    }
    if l2_truncated && working_decision == "block" && review.decision != "block" {
        return "block".to_string();
    }
    if review.decision == "block"
        && downgrade_llm_block_to_review
        && strictness != Strictness::Strict
        && !deterministic
    {
        "review".to_string()
    } else {
        review.decision.clone()
    }
}

fn resolve_l2_text_outcome(
    working_decision: &str,
    l1_risk: f64,
    review: &l2::L2ReviewResult,
    l2_truncated: bool,
    downgrade_llm_block_to_review: bool,
    strictness: Strictness,
    deterministic: bool,
) -> (String, f64, bool) {
    let dec = resolve_l2_text_decision(
        working_decision,
        review,
        l2_truncated,
        downgrade_llm_block_to_review,
        strictness,
        deterministic,
    );
    let cleared = dec == "pass" && review.category != "l2_fallback" && !l2_truncated;
    let eff_risk = if cleared {
        if review.confidence > 0.0 {
            ((1.0 - review.confidence.clamp(0.0, 1.0)) * 10_000.0).round() / 10_000.0
        } else {
            0.0
        }
    } else {
        l1_risk
    };
    (dec, eff_risk, cleared)
}

async fn classify_guard(
    State(state): State<Arc<AppState>>,
    Extension(auth): Extension<AuthContext>,
    headers: HeaderMap,
    Json(req): Json<GuardClassifyRequest>,
) -> Result<Json<Value>, ApiError> {
    if !auth.can_write_moderation() {
        return Err(api_err(StatusCode::FORBIDDEN, "只读角色无权调用护栏接口"));
    }
    let wall_start = Instant::now();
    if req.text.len() > 200_000 {
        return Err(api_err(StatusCode::PAYLOAD_TOO_LARGE, "text exceeds 200 KB limit"));
    }
    if state.guard.is_none() && state.injection.is_none() {
        return Err(api_err(
            StatusCode::SERVICE_UNAVAILABLE,
            "文本安全护栏未就绪（请确认模型已挂载并启用）",
        ));
    }
    let rt_snap = state.runtime.read().unwrap_or_else(|e| e.into_inner()).clone();

    let req_pid = headers
        .get("x-project-id")
        .and_then(|v| v.to_str().ok())
        .and_then(|s| s.trim().parse().ok());
    let (project_id, project_slug, project_default_profile, _) =
        platform_api::resolve_project_for_request(&state, &auth, req_pid).await?;
    let profile_key = req
        .profile
        .as_deref()
        .filter(|s| !s.trim().is_empty())
        .unwrap_or(&project_default_profile);
    let profile = state.policies.get(Some(profile_key));
    let explicit_both_off = req.use_guard == Some(false) && req.use_injection == Some(false);
    if !explicit_both_off && !rt_snap.guard_enabled && !rt_snap.injection_enabled {
        return Err(api_err(
            StatusCode::SERVICE_UNAVAILABLE,
            "文本安全护栏已在系统设置中全局关闭",
        ));
    }
    if req.use_guard == Some(true) && (state.guard.is_none() || !rt_snap.guard_enabled) {
        return Err(api_err(
            StatusCode::SERVICE_UNAVAILABLE,
            "YuFeng-0.6B 语义护栏未就绪或已在系统设置关闭",
        ));
    }
    if req.use_injection == Some(true) && (state.injection.is_none() || !rt_snap.injection_enabled) {
        return Err(api_err(
            StatusCode::SERVICE_UNAVAILABLE,
            "PI-CJK 提示词注入检测模型未就绪或已在系统设置关闭",
        ));
    }
    let want_guard = rt_snap.guard_enabled
        && req.use_guard.or(profile.guard.enabled).unwrap_or(true);
    let want_injection = rt_snap.injection_enabled
        && req
            .use_injection
            .or(profile.guard.injection_enabled)
            .unwrap_or(true);
    let will_run_guard = want_guard && state.guard.is_some();
    let will_run_inj = want_injection && state.injection.is_some();

    let trust = TrustLevel::from_opt_str(req.trust_level.as_deref());
    let review_policy_override = ReviewPolicy::from_opt_str(req.review_policy.as_deref());
    let active_review_policy = review_policy_override.unwrap_or(profile.review_policy);
    let active_strictness = Strictness::from_opt_str(req.strictness.as_deref()).unwrap_or(profile.strictness);
    let dry_run = req.dry_run.unwrap_or(false);
    let source = if headers
        .get("x-source")
        .and_then(|v| v.to_str().ok())
        .is_some_and(|v| v.eq_ignore_ascii_case("ui"))
    {
        "ui"
    } else {
        "api"
    };

    if !will_run_guard && !will_run_inj {
        return Ok(Json(json!({
            "decision": "pass",
            "raw_decision": "pass",
            "strictness": active_strictness.as_str(),
            "action": profile.actions.pass.as_str(),
            "dry_run": dry_run,
            "review_policy": active_review_policy.as_str(),
            "l1_decision": "pass",
            "risk_score": 0.0,
            "stage": "guard-skipped",
            "normalized_hash": "",
            "guard_result": Value::Null,
            "injection_result": Value::Null,
            "profile": profile.name,
            "project_id": project_id,
            "project_slug": project_slug,
            "trust_level": trust.as_str(),
            "policy_mode": profile.policy_mode,
            "elapsed_ms": ms_since(wall_start),
            "audit_id": Value::Null,
            "review_id": Value::Null,
            "review_deduped": false,
            "review_hit_count": Value::Null,
            "review_expires_at": Value::Null,
        })));
    }

    let mut job = state.jobs.start(
        source,
        project_id,
        &project_slug,
        &auth.actor,
        "text",
        &format!("guard ({} B)", req.text.len()),
        &profile.name,
        "text-guard",
    );

    let raw_for_norm = req.text;
    let (norm_readable, text_hash) = tokio::task::spawn_blocking(move || {
        let norm = nsfwrs::normalize_text(&raw_for_norm);
        let h = nsfwrs::sha256_text_hex(&norm.compact);
        (norm.readable, h)
    })
    .await
    .map_err(|e| {
        job.finish_err(&e.to_string());
        api_err(StatusCode::INTERNAL_SERVER_ERROR, e.to_string())
    })?;
    let ge = eval_text_guards(
        &state,
        &rt_snap,
        &profile,
        &norm_readable,
        req.use_guard,
        req.use_injection,
        rt_snap.injection_enabled,
    )
    .await;
    if (ge.guard_failed || ge.injection_failed) && ge.decision != "block" {
        job.finish_err("guard inference unavailable");
        return Err(api_err(
            StatusCode::SERVICE_UNAVAILABLE,
            "护栏推理暂时不可用，请稍后重试",
        ));
    }

    let mut stage_parts = Vec::new();
    if ge.guard.is_some() {
        stage_parts.push("guard");
    }
    if ge.injection.is_some() {
        stage_parts.push("inj");
    }
    let stage = if stage_parts.is_empty() {
        "guard-skipped".to_string()
    } else {
        stage_parts.join("+")
    };
    let raw_risk = ge
        .guard
        .as_ref()
        .map(|g| g.unsafe_prob)
        .unwrap_or(0.0)
        .max(ge.injection.as_ref().map(|i| i.injection_prob).unwrap_or(0.0));
    let combined_risk = if ge.decision == "pass" {
        raw_risk
    } else {
        ge.risk_score
    };
    let (raw_decision, raw_action) = profile.resolve_action_with_strictness(
        ge.decision,
        trust,
        combined_risk,
        true,
        ge.force_block,
        active_strictness,
    );
    let (rp_decision, rp_action, rp_enqueue) =
        profile.apply_review_policy(raw_decision, raw_action, review_policy_override);
    let (final_decision, action_enum, should_enqueue) =
        PolicyProfile::apply_strictness_from_raw(
            raw_decision,
            rp_decision,
            rp_action,
            rp_enqueue,
            active_strictness,
        );
    let action = action_enum.as_str();

    let model_tag = match (will_run_guard, will_run_inj) {
        (true, true) => "yufeng-0.6b+pi-cjk",
        (true, false) => "yufeng-0.6b",
        (false, true) => "pi-cjk",
        (false, false) => "none",
    };
    let summary = json!({
        "job_id": job.id(),
        "guard_top": ge.guard.as_ref().map(|g| &g.top_code),
        "guard_unsafe_prob": ge.guard.as_ref().map(|g| g.unsafe_prob),
        "injection_prob": ge.injection.as_ref().map(|i| i.injection_prob),
        "raw_decision": raw_decision,
        "strictness": active_strictness.as_str(),
        "review_policy": active_review_policy.as_str(),
    });
    let audit_id = if dry_run {
        None
    } else {
        let aid = state
            .store
            .insert_audit(NewAuditLog {
                media_type: "text",
                sha256: &text_hash,
                dhash: None,
                profile: &profile.name,
                trust_level: trust.as_str(),
                decision: final_decision,
                action,
                l1_decision: Some(ge.decision),
                risk_score: combined_risk,
                stage: &stage,
                model: Some(model_tag),
                cloud_request_id: None,
                summary_json: &summary.to_string(),
                project_id,
                actor: &auth.actor,
                evidence_id: None,
            })
            .await
            .ok();
        if let Some(id) = aid {
            job.set_audit_id(id);
        }
        aid
    };

    let enqueue = if should_enqueue && !dry_run {
        let mut r_parts = Vec::new();
        if let Some(ref gr) = ge.guard {
            if gr.decision != "pass" {
                r_parts.push(format!("护栏:{} ({:.0}%)", gr.top_label_zh, gr.unsafe_prob * 100.0));
            }
        }
        if let Some(ref ir) = ge.injection {
            if ir.decision != "pass" {
                r_parts.push(format!("注入:{:.0}%", ir.injection_prob * 100.0));
            }
        }
        let reason = if r_parts.is_empty() {
            "文本护栏命中".to_string()
        } else {
            r_parts.join(" · ")
        };
        let out = state
            .store
            .enqueue_review_with_sla(
                audit_id,
                "text",
                &text_hash,
                None,
                &profile.name,
                trust.as_str(),
                combined_risk,
                &reason,
                profile.review_sla_secs,
                profile.review_timeout_action.as_str(),
            )
            .await
            .ok();
        if let Some(ref o) = out {
            state.store.tag_review_project(o.id, project_id).await;
        }
        out
    } else {
        None
    };

    job.finish_ok(&stage, final_decision, action, combined_risk);

    Ok(Json(json!({
        "decision": final_decision,
        "raw_decision": raw_decision,
        "strictness": active_strictness.as_str(),
        "action": action,
        "dry_run": dry_run,
        "review_policy": active_review_policy.as_str(),
        "l1_decision": ge.decision,
        "risk_score": combined_risk,
        "stage": stage,
        "normalized_hash": text_hash,
        "guard_result": ge.guard,
        "injection_result": ge.injection,
        "profile": profile.name,
        "project_id": project_id,
        "project_slug": project_slug,
        "trust_level": trust.as_str(),
        "policy_mode": profile.policy_mode,
        "elapsed_ms": ms_since(wall_start),
        "audit_id": audit_id,
        "review_id": enqueue.as_ref().map(|o| o.id),
        "review_deduped": enqueue.as_ref().map(|o| o.deduped).unwrap_or(false),
        "review_hit_count": enqueue.as_ref().map(|o| o.hit_count),
        "review_expires_at": enqueue.as_ref().and_then(|o| o.expires_at),
    })))
}

async fn classify_text(
    State(state): State<Arc<AppState>>,
    Extension(auth): Extension<AuthContext>,
    headers: HeaderMap,
    Json(req): Json<TextClassifyRequest>,
) -> Result<Json<Value>, ApiError> {
    if !auth.can_write_moderation() {
        return Err(api_err(StatusCode::FORBIDDEN, "只读角色无权调用审核接口"));
    }
    let wall_start = Instant::now();
    if req.text.len() > 200_000 {
        return Err(api_err(
            StatusCode::PAYLOAD_TOO_LARGE,
            "text exceeds 200 KB limit",
        ));
    }
    let req_pid = headers
        .get("x-project-id")
        .and_then(|v| v.to_str().ok())
        .and_then(|s| s.trim().parse().ok());
    let (project_id, project_slug, project_default_profile, _) =
        platform_api::resolve_project_for_request(&state, &auth, req_pid).await?;
    let profile_key = req
        .profile
        .as_deref()
        .filter(|s| !s.trim().is_empty())
        .unwrap_or(&project_default_profile);
    let profile = state.policies.get(Some(profile_key));
    let (active_wordlists, active_allowlists) = if req.wordlists.is_some() || req.allowlists.is_some() {
        let avail = state.text_mod.list_packs();
        let wl = match req.wordlists.clone() {
            Some(items) => validate_and_normalize_packs(items, "wordlists", &avail)?,
            None => profile.wordlists.clone(),
        };
        let al = match req.allowlists.clone() {
            Some(items) => validate_and_normalize_packs(items, "allowlists", &avail)?,
            None => profile.allowlists.clone(),
        };
        (wl, al)
    } else {
        (profile.wordlists.clone(), profile.allowlists.clone())
    };
    let trust = TrustLevel::from_opt_str(req.trust_level.as_deref());
    let review_policy_override = ReviewPolicy::from_opt_str(req.review_policy.as_deref());
    let active_review_policy = review_policy_override.unwrap_or(profile.review_policy);
    let active_strictness = Strictness::from_opt_str(req.strictness.as_deref()).unwrap_or(profile.strictness);
    let source = if headers
        .get("x-source")
        .and_then(|v| v.to_str().ok())
        .is_some_and(|v| v.eq_ignore_ascii_case("ui"))
    {
        "ui"
    } else {
        "api"
    };
    let mut job = state.jobs.start(
        source,
        project_id,
        &project_slug,
        &auth.actor,
        "text",
        &format!("text ({} B)", req.text.len()),
        &profile.name,
        "text-rule",
    );
    let use_l2 = req.use_l2.unwrap_or(profile.l2_text_auto);
    let use_cloud = req.use_cloud.unwrap_or(true);
    let dry_run = req.dry_run.unwrap_or(false);

    let raw_for_norm = req.text.clone();
    let (norm, text_hash) = tokio::task::spawn_blocking(move || {
        let n = nsfwrs::normalize_text(&raw_for_norm);
        let h = nsfwrs::sha256_text_hex(&n.compact);
        (n, h)
    })
    .await
    .map_err(|e| {
        job.finish_err(&e.to_string());
        api_err(StatusCode::INTERNAL_SERVER_ERROR, e.to_string())
    })?;
    let recent_dups = if dry_run {
        state
            .store
            .count_recent_hash_scoped(&text_hash, project_id, 3600)
            .await
            .unwrap_or(0)
    } else if let Some(ref c) = state.cache {
        match c.incr_recent_hash(project_id, &text_hash, 3600).await {
            Some(n) => n.saturating_sub(1),
            None => state
                .store
                .count_recent_hash_scoped(&text_hash, project_id, 3600)
                .await
                .unwrap_or(0),
        }
    } else {
        state
            .store
            .count_recent_hash_scoped(&text_hash, project_id, 3600)
            .await
            .unwrap_or(0)
    };
    let effective_dups = if dry_run { 0 } else { recent_dups };

    // L0 text hash blacklist/whitelist.
    if let Ok(Some(hit)) = state
        .store
        .check_hash_lists(&text_hash, None, "text", &profile.name, 0, project_id)
        .await
    {
        let is_block = hit.entry.kind == "block";
        let decision = if is_block { "block" } else { "pass" };
        let action = if is_block {
            profile.actions.text_block.as_str()
        } else {
            profile.actions.pass.as_str()
        };
        let stage = if is_block { "l0-blacklist" } else { "l0-whitelist" };
        let risk = if is_block { 1.0 } else { 0.0 };
        let audit_id = if dry_run {
            None
        } else {
            let aid = state
                .store
                .insert_audit(NewAuditLog {
                    media_type: "text",
                    sha256: &text_hash,
                    dhash: None,
                    profile: &profile.name,
                    trust_level: trust.as_str(),
                    decision,
                    action,
                    l1_decision: Some(decision),
                    risk_score: risk,
                    stage,
                    model: Some("l0-list"),
                    cloud_request_id: None,
                    summary_json: &json!({"reason": hit.entry.reason}).to_string(),
                    project_id,
                    actor: &auth.actor,
                    evidence_id: None,
                })
                .await
                .ok();
            aid
        };
        job.finish_ok(stage, decision, action, risk);
        return Ok(Json(json!({
            "decision": decision,
            "raw_decision": decision,
            "strictness": active_strictness.as_str(),
            "review_policy": active_review_policy.as_str(),
            "l1_decision": decision,
            "action": action,
            "risk_score": risk,
            "stage": stage,
            "dry_run": dry_run,
            "normalized_text": norm.readable.chars().take(500).collect::<String>(),
            "normalized_hash": text_hash,
            "recent_dup_count": recent_dups,
            "hits": [],
            "suppressed_hits": [],
            "guard_result": Value::Null,
            "injection_result": Value::Null,
            "list_match": hit,
            "profile": profile.name,
            "project_id": project_id,
            "project_slug": project_slug,
            "trust_level": trust.as_str(),
            "policy_mode": profile.policy_mode,
            "elapsed_ms": ms_since(wall_start),
            "audit_id": audit_id,
        })));
    }

    let text_mod = Arc::clone(&state.text_mod);
    let text_for_mod = req.text.clone();
    let wl = active_wordlists.clone();
    let al = active_allowlists.clone();
    let enable_regex = profile.enable_regex_rules;
    let block_contact = profile.block_contact_info;
    let spam_thr = profile.spam_repeat_threshold;
    let text_res = tokio::task::spawn_blocking(move || {
        text_mod.classify_with_allowlists(
            &text_for_mod,
            &wl,
            &al,
            enable_regex,
            block_contact,
            effective_dups,
            spam_thr,
        )
    })
    .await
    .map_err(|e| {
        job.finish_err(&e.to_string());
        api_err(StatusCode::INTERNAL_SERVER_ERROR, e.to_string())
    })?;

    let mut working_decision = text_res.decision.clone();
    let mut combined_risk = text_res.risk_score;
    let mut stage = "text-rule".to_string();
    let mut l2_review = None;
    let mut cloud_review = None;

    let rt_snap = state.runtime.read().unwrap_or_else(|e| e.into_inner()).clone();
    let ge = if text_res.decision == "block" && text_res.deterministic {
        GuardEvalOutcome {
            guard: None,
            injection: None,
            decision: "pass",
            risk_score: 0.0,
            escalated_tags: Vec::new(),
            guard_failed: false,
            injection_failed: false,
            force_block: false,
        }
    } else {
        eval_text_guards(
            &state,
            &rt_snap,
            &profile,
            &norm.readable,
            req.use_guard,
            req.use_injection,
            false,
        )
        .await
    };
    if ge.decision != "pass" {
        working_decision = escalate_decision(&working_decision, ge.decision).to_string();
        combined_risk = combined_risk.max(ge.risk_score);
        for t in &ge.escalated_tags {
            stage = format!("{}+{}", stage, t);
        }
    }
    let l1_combined_decision = working_decision.clone();
    let l1_combined_risk = combined_risk;
    let mut l2_cleared = false;
    if use_l2 && profile.l2_enabled {
        if let Some(ref reviewer) = rt_snap.l2 {
            if can_escalate_text_to_l2(&working_decision, text_res.deterministic, &ge, &profile, reviewer) {
                job.set_stage("running", "l2-vlm-text");
                let (review, l2_truncated) = reviewer
                    .review_text_with_rubric_checked(&req.text, Some(&profile.l2_rubric))
                    .await;
                let (l2_dec, eff_risk, cleared) = resolve_l2_text_outcome(
                    &working_decision,
                    combined_risk,
                    &review,
                    l2_truncated,
                    profile.downgrade_llm_block_to_review,
                    active_strictness,
                    text_res.deterministic,
                );
                working_decision = l2_dec;
                combined_risk = eff_risk;
                l2_cleared = cleared;
                stage = "l2-vlm-text".to_string();
                l2_review = Some(review);
            }
        }
    }

    let mut cloud_request_id = None;
    if use_cloud {
        if let Some(ref provider) = rt_snap.cloud {
            if WebhookCloudProvider::should_invoke(profile.policy_mode, &working_decision) {
                let scene = profile.cloud_scene.as_deref().unwrap_or(&profile.name);
                let excerpt: String = norm.readable.chars().take(300).collect();
                let cres = provider
                    .moderate(&CloudCheckPayload {
                        media_type: "text",
                        scene,
                        sha256: &text_hash,
                        profile: &profile.name,
                        policy_mode: profile.policy_mode,
                        risk_score: combined_risk,
                        local_decision: &working_decision,
                        text_excerpt: Some(&excerpt),
                    })
                    .await;
                if matches!(cres.decision.as_str(), "pass" | "review" | "block") {
                    if cres.decision != "pass" {
                        l2_cleared = false;
                    }
                    working_decision = cres.decision.clone();
                    stage = "cloud-webhook".to_string();
                }
                cloud_request_id = cres.request_id.clone();
                cloud_review = Some(cres);
            }
        }
    }

    let action_risk = if l2_cleared { 0.0 } else { combined_risk };
    let (raw_decision, raw_action) = profile.resolve_action_with_strictness(
        &working_decision,
        trust,
        action_risk,
        true,
        text_res.deterministic || ge.force_block,
        active_strictness,
    );
    let (rp_decision, rp_action, rp_enqueue) =
        profile.apply_review_policy(raw_decision, raw_action, review_policy_override);
    let (final_decision, action_enum, should_enqueue) =
        PolicyProfile::apply_strictness_from_raw(
            raw_decision,
            rp_decision,
            rp_action,
            rp_enqueue,
            active_strictness,
        );
    let action = action_enum.as_str();

    let summary = json!({
        "hits_count": text_res.hits.len(),
        "suppressed_count": text_res.suppressed_hits.len(),
        "rules": text_res.hits.iter().map(|h| &h.rule).collect::<Vec<_>>(),
        "guard_top": ge.guard.as_ref().map(|g| &g.top_code),
        "guard_unsafe_prob": ge.guard.as_ref().map(|g| g.unsafe_prob),
        "injection_prob": ge.injection.as_ref().map(|i| i.injection_prob),
        "recent_dup_count": recent_dups,
        "l1_risk_score": l1_combined_risk,
        "l2_cleared": l2_cleared,
        "raw_decision": raw_decision,
        "strictness": active_strictness.as_str(),
        "review_policy": active_review_policy.as_str(),
    });
    let audit_id = if dry_run {
        None
    } else {
        let model_name = match (ge.guard.is_some(), ge.injection.is_some()) {
            (true, true) => "ac+regex+yufeng+pi",
            (true, false) => "ac+regex+yufeng",
            (false, true) => "ac+regex+pi",
            (false, false) => "aho-corasick+regex",
        };
        let aid = state
            .store
            .insert_audit(NewAuditLog {
                media_type: "text",
                sha256: &text_hash,
                dhash: None,
                profile: &profile.name,
                trust_level: trust.as_str(),
                decision: final_decision,
                action,
                l1_decision: Some(&l1_combined_decision),
                risk_score: combined_risk,
                stage: &stage,
                model: Some(model_name),
                cloud_request_id: cloud_request_id.as_deref(),
                summary_json: &summary.to_string(),
                project_id,
                actor: &auth.actor,
                evidence_id: None,
            })
            .await
            .ok();
        if let Some(id) = aid {
            job.set_audit_id(id);
        }
        aid
    };

    let enqueue = if should_enqueue && !dry_run {
        let mut r_parts: Vec<String> = text_res
            .hits
            .iter()
            .map(|h| format!("{}:{}", h.rule, h.snippet))
            .collect();
        if let Some(ref gr) = ge.guard {
            if gr.decision != "pass" {
                r_parts.push(format!("护栏:{} ({:.0}%)", gr.top_label_zh, gr.unsafe_prob * 100.0));
            }
        }
        if let Some(ref ir) = ge.injection {
            if ir.decision != "pass" {
                r_parts.push(format!("注入:{:.0}%", ir.injection_prob * 100.0));
            }
        }
        let reason = r_parts.join(", ");
        let out = state
            .store
            .enqueue_review_with_sla(
                audit_id,
                "text",
                &text_hash,
                None,
                &profile.name,
                trust.as_str(),
                combined_risk,
                &reason,
                profile.review_sla_secs,
                profile.review_timeout_action.as_str(),
            )
            .await
            .ok();
        if let Some(ref o) = out {
            state.store.tag_review_project(o.id, project_id).await;
        }
        out
    } else {
        None
    };

    job.finish_ok(&stage, final_decision, action, combined_risk);

    Ok(Json(json!({
        "decision": final_decision,
        "raw_decision": raw_decision,
        "strictness": active_strictness.as_str(),
        "action": action,
        "dry_run": dry_run,
        "review_policy": active_review_policy.as_str(),
        "l1_decision": l1_combined_decision,
        "risk_score": combined_risk,
        "deterministic": text_res.deterministic,
        "stage": stage,
        "normalized_text": text_res.normalized_text,
        "normalized_hash": text_res.normalized_hash,
        "chunks_checked": text_res.chunks_checked,
        "recent_dup_count": recent_dups,
        "hits": text_res.hits,
        "suppressed_hits": text_res.suppressed_hits,
        "guard_result": ge.guard,
        "injection_result": ge.injection,
        "l2_review": l2_review,
        "cloud_review": cloud_review,
        "profile": profile.name,
        "wordlists": active_wordlists,
        "allowlists": active_allowlists,
        "project_id": project_id,
        "project_slug": project_slug,
        "trust_level": trust.as_str(),
        "policy_mode": profile.policy_mode,
        "elapsed_ms": ms_since(wall_start),
        "audit_id": audit_id,
        "review_id": enqueue.as_ref().map(|o| o.id),
        "review_deduped": enqueue.as_ref().map(|o| o.deduped).unwrap_or(false),
        "review_hit_count": enqueue.as_ref().map(|o| o.hit_count),
        "review_expires_at": enqueue.as_ref().and_then(|o| o.expires_at),
    })))
}

async fn classify_many(
    State(state): State<Arc<AppState>>,
    Extension(auth): Extension<AuthContext>,
    mut multipart: Multipart,
) -> Result<Json<Value>, ApiError> {
    if !auth.can_write_moderation() {
        return Err(api_err(StatusCode::FORBIDDEN, "只读角色无权调用审核接口"));
    }
    const MAX_BATCH_IMAGES: usize = 32;
    let mut items: Vec<Vec<u8>> = Vec::new();
    while let Some(field) = multipart
        .next_field()
        .await
        .map_err(|e| api_err(StatusCode::BAD_REQUEST, e.to_string()))?
    {
        if items.len() >= MAX_BATCH_IMAGES {
            return Err(api_err(
                StatusCode::BAD_REQUEST,
                format!("单次批量审核最多 {} 张图片", MAX_BATCH_IMAGES),
            ));
        }
        let data = read_field_limited(field, state.max_image_bytes).await?;
        items.push(data);
    }
    if items.is_empty() {
        return Ok(Json(json!([])));
    }

    let _permit = state
        .permits
        .clone()
        .acquire_owned()
        .await
        .map_err(|e| api_err(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;
    let detector = Arc::clone(&state.detector);
    let results = tokio::task::spawn_blocking(move || {
        let refs: Vec<&[u8]> = items.iter().map(|v| v.as_slice()).collect();
        detector
            .predict_bytes_batch(&refs)
            .into_iter()
            .map(|r| match r {
                Ok(m) => json!(m),
                Err(e) => json!({"error": e.to_string()}),
            })
            .collect::<Vec<Value>>()
    })
    .await
    .map_err(|e| api_err(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;
    Ok(Json(json!(results)))
}

async fn classify_video(
    State(state): State<Arc<AppState>>,
    Extension(auth): Extension<AuthContext>,
    headers: HeaderMap,
    mut multipart: Multipart,
) -> Result<Json<Value>, ApiError> {
    let mut tmp_guard: Option<TempFileGuard> = None;
    let mut video_label = String::from("video");
    let mut opts = VideoOptions::default();
    let mut profile_name: Option<String> = None;
    let mut trust_raw: Option<String> = None;
    let mut review_policy_raw: Option<String> = None;
    let mut strictness_raw: Option<String> = None;
    let mut audit_mode_raw: Option<String> = None;
    let mut wordlists_raw: Option<String> = None;
    let mut allowlists_raw: Option<String> = None;
    let mut override_ocr: Option<bool> = None;
    let mut override_qr: Option<bool> = None;
    let mut override_subtitles: Option<bool> = None;
    let mut override_asr: Option<bool> = None;
    let mut override_guard: Option<bool> = None;
    let mut override_ocr_frames: Option<usize> = None;
    let req_pid: Option<i64> = headers
        .get("x-project-id")
        .and_then(|v| v.to_str().ok())
        .and_then(|s| s.trim().parse().ok());

    while let Some(mut field) = multipart
        .next_field()
        .await
        .map_err(|e| api_err(StatusCode::BAD_REQUEST, e.to_string()))?
    {
        let name = field.name().unwrap_or("").to_string();
        match name.as_str() {
            "profile" => {
                profile_name = Some(read_field_text_limited(field, MAX_FORM_FIELD_BYTES).await?);
            }
            "trust_level" => {
                trust_raw = Some(read_field_text_limited(field, MAX_FORM_FIELD_BYTES).await?);
            }
            "review_policy" => {
                review_policy_raw = Some(read_field_text_limited(field, MAX_FORM_FIELD_BYTES).await?);
            }
            "strictness" => {
                strictness_raw = Some(read_field_text_limited(field, MAX_FORM_FIELD_BYTES).await?);
            }
            "audit_mode" => {
                audit_mode_raw = Some(read_field_text_limited(field, MAX_FORM_FIELD_BYTES).await?);
            }
            "wordlists" => {
                wordlists_raw = Some(read_field_text_limited(field, MAX_FORM_FIELD_BYTES).await?);
            }
            "allowlists" => {
                allowlists_raw = Some(read_field_text_limited(field, MAX_FORM_FIELD_BYTES).await?);
            }
            "use_ocr" => {
                let text = read_field_text_limited(field, MAX_FORM_FIELD_BYTES).await?;
                override_ocr = Some(parse_bool(&text, true));
            }
            "use_qr" => {
                let text = read_field_text_limited(field, MAX_FORM_FIELD_BYTES).await?;
                override_qr = Some(parse_bool(&text, true));
            }
            "use_guard" => {
                let text = read_field_text_limited(field, MAX_FORM_FIELD_BYTES).await?;
                override_guard = Some(parse_bool(&text, true));
            }
            "use_subtitles" => {
                let text = read_field_text_limited(field, MAX_FORM_FIELD_BYTES).await?;
                override_subtitles = Some(parse_bool(&text, true));
            }
            "use_asr" => {
                let text = read_field_text_limited(field, MAX_FORM_FIELD_BYTES).await?;
                override_asr = Some(parse_bool(&text, true));
            }
            "ocr_max_frames" => {
                let text = read_field_text_limited(field, MAX_FORM_FIELD_BYTES).await?;
                override_ocr_frames = text.trim().parse().ok();
            }
            "sample_rate" => {
                let text = read_field_text_limited(field, MAX_FORM_FIELD_BYTES).await?;
                if let Ok(v) = text.parse() {
                    opts.sample_rate = v;
                }
            }
            "fps" => {
                let text = read_field_text_limited(field, MAX_FORM_FIELD_BYTES).await?;
                if let Ok(v) = text.parse::<f64>() {
                    if v > 0.0 {
                        opts.target_fps = Some(v);
                    }
                }
            }
            "max_frames" => {
                let text = read_field_text_limited(field, MAX_FORM_FIELD_BYTES).await?;
                if !text.is_empty() {
                    if let Ok(v) = text.trim().parse::<usize>() {
                        opts.max_frames = Some(v.clamp(1, 2000));
                    }
                }
            }
            "scene_threshold" => {
                let text = read_field_text_limited(field, MAX_FORM_FIELD_BYTES).await?;
                if let Ok(v) = text.parse::<f64>() {
                    if v.is_finite() && v > 0.0 && v < 1.0 {
                        opts.scene_threshold = Some(v);
                    }
                }
            }
            "batch_size" => {
                let text = read_field_text_limited(field, MAX_FORM_FIELD_BYTES).await?;
                if let Ok(v) = text.trim().parse::<usize>() {
                    if v > 0 {
                        opts.batch_size = v.clamp(1, 64);
                    }
                }
            }
            "top_k" => {
                let text = read_field_text_limited(field, MAX_FORM_FIELD_BYTES).await?;
                if let Ok(v) = text.trim().parse::<usize>() {
                    if v > 0 {
                        opts.top_k = v.clamp(1, 100);
                    }
                }
            }
            "keyframes_only" => {
                let text = read_field_text_limited(field, MAX_FORM_FIELD_BYTES).await?;
                opts.keyframes_only = parse_bool(&text, false);
            }
            _ => {
                if name == "video" || tmp_guard.is_none() {
                    if let Some(fname) = field.file_name() {
                        video_label = fname.to_string();
                    }
                    let ext = field
                        .file_name()
                        .and_then(|f| f.rsplit('.').next())
                        .filter(|e| e.len() <= 5 && e.chars().all(|c| c.is_ascii_alphanumeric()))
                        .unwrap_or("mp4")
                        .to_lowercase();
                    let guard = TempFileGuard::new(&ext);
                    let mut file = tokio::fs::File::create(&guard.path)
                        .await
                        .map_err(|e| api_err(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;
                    let mut written = 0usize;
                    while let Some(chunk) = field
                        .chunk()
                        .await
                        .map_err(|e| api_err(StatusCode::BAD_REQUEST, e.to_string()))?
                    {
                        written = written.saturating_add(chunk.len());
                        if written > state.max_video_bytes {
                            return Err(api_err(
                                StatusCode::PAYLOAD_TOO_LARGE,
                                format!("video exceeds limit of {} bytes", state.max_video_bytes),
                            ));
                        }
                        file.write_all(&chunk).await.map_err(|e| {
                            api_err(StatusCode::INTERNAL_SERVER_ERROR, e.to_string())
                        })?;
                    }
                    file.flush()
                        .await
                        .map_err(|e| api_err(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;
                    tmp_guard = Some(guard);
                }
            }
        }
    }

    if !auth.can_write_moderation() {
        return Err(api_err(StatusCode::FORBIDDEN, "只读角色无权调用审核接口"));
    }
    let guard = tmp_guard.ok_or_else(|| api_err(StatusCode::BAD_REQUEST, "video is required"))?;
    let (project_id, project_slug, project_default_profile, project_evidence_mode) =
        platform_api::resolve_project_for_request(&state, &auth, req_pid).await?;
    let profile_key = profile_name
        .as_deref()
        .filter(|s| !s.trim().is_empty())
        .unwrap_or(&project_default_profile);
    let profile = state.policies.get(Some(profile_key));
    let (override_wordlists, override_allowlists) = if wordlists_raw.is_some() || allowlists_raw.is_some() {
        let avail = state.text_mod.list_packs();
        let wl = match wordlists_raw.as_deref() {
            Some(raw) => parse_pack_list_field(raw, "wordlists", &avail)?,
            None => None,
        };
        let al = match allowlists_raw.as_deref() {
            Some(raw) => parse_pack_list_field(raw, "allowlists", &avail)?,
            None => None,
        };
        (wl, al)
    } else {
        (None, None)
    };
    let (active_wordlists, active_allowlists, _) =
        resolve_active_packs(override_wordlists.clone(), override_allowlists.clone(), &profile);
    let trust = TrustLevel::from_opt_str(trust_raw.as_deref());

    let hash_path = guard.path.clone();
    let sha256 = tokio::task::spawn_blocking(move || compute_sha256_file(&hash_path))
        .await
        .map_err(|e| api_err(StatusCode::INTERNAL_SERVER_ERROR, e))?
        .map_err(|e| api_err(StatusCode::INTERNAL_SERVER_ERROR, e))?;

    if let Ok(Some(hit)) = state
        .store
        .check_hash_lists(&sha256, None, "video", &profile.name, 0, project_id)
        .await
    {
        let is_block = hit.entry.kind == "block";
        let decision = if is_block { "block" } else { "pass" };
        let action = if is_block {
            profile.actions.block.as_str()
        } else {
            profile.actions.pass.as_str()
        };
        let stage = if is_block { "l0-blacklist" } else { "l0-whitelist" };
        let risk = if is_block { 1.0 } else { 0.0 };
        let audit_id = state
            .store
            .insert_audit(NewAuditLog {
                media_type: "video",
                sha256: &sha256,
                dhash: None,
                profile: &profile.name,
                trust_level: trust.as_str(),
                decision,
                action,
                l1_decision: Some(decision),
                risk_score: risk,
                stage,
                model: Some("l0-list"),
                cloud_request_id: None,
                summary_json: &json!({"reason": hit.entry.reason}).to_string(),
                project_id,
                actor: &auth.actor,
                evidence_id: None,
            })
            .await
            .ok();
        let l0_review_policy = ReviewPolicy::from_opt_str(review_policy_raw.as_deref())
            .unwrap_or(profile.review_policy);
        let l0_strictness = Strictness::from_opt_str(strictness_raw.as_deref())
            .unwrap_or(profile.strictness);
        return Ok(Json(json!({
            "average": {},
            "max": {},
            "top_k": [],
            "frames": [],
            "metadata": {},
            "risk_score": risk,
            "decision": decision,
            "raw_decision": decision,
            "l1_decision": decision,
            "strictness": l0_strictness.as_str(),
            "review_policy": l0_review_policy.as_str(),
            "action": action,
            "stage": stage,
            "sha256": sha256,
            "profile": profile.name,
            "project_id": project_id,
            "project_slug": project_slug,
            "policy_mode": profile.policy_mode,
            "trust_level": trust.as_str(),
            "list_match": hit,
            "audit_id": audit_id,
        })));
    }

    let source = if headers
        .get("x-source")
        .and_then(|v| v.to_str().ok())
        .is_some_and(|v| v.eq_ignore_ascii_case("ui"))
    {
        "ui"
    } else {
        "api"
    };
    let mut job = state.jobs.start(
        source,
        project_id,
        &project_slug,
        &auth.actor,
        "video",
        &video_label,
        &profile.name,
        "waiting-slot",
    );
    job.set_stage("queued", "waiting-slot");
    let _permit = state
        .permits
        .clone()
        .acquire_owned()
        .await
        .map_err(|e| {
            job.finish_err(&e.to_string());
            api_err(StatusCode::INTERNAL_SERVER_ERROR, e.to_string())
        })?;
    job.set_stage("running", "l1-video");
    let guard_arc = Arc::new(guard);
    let guard_keep = Arc::clone(&guard_arc);
    let detector = Arc::clone(&state.detector);
    let (result, media_probe) = tokio::task::spawn_blocking(move || {
        let probe = nsfwrs::probe_media(&guard_keep.path);
        let res = detector.predict_video_with_probe(&guard_keep.path, &opts, &probe)?;
        Ok::<_, nsfwrs::NsfwError>((res, probe))
    })
    .await
    .map_err(|e| {
        job.finish_err(&e.to_string());
        api_err(StatusCode::INTERNAL_SERVER_ERROR, e.to_string())
    })?
    .map_err(|e| {
        job.finish_err(&e.to_string());
        api_err(StatusCode::INTERNAL_SERVER_ERROR, e.to_string())
    })?;

    let review_policy_override = ReviewPolicy::from_opt_str(review_policy_raw.as_deref());
    let active_review_policy = review_policy_override.unwrap_or(profile.review_policy);
    let active_strictness = Strictness::from_opt_str(strictness_raw.as_deref()).unwrap_or(profile.strictness);
    let rt_vid = state.runtime.read().unwrap_or_else(|e| e.into_inner()).clone();
    let requested_audit_mode = AuditMode::from_opt_str(audit_mode_raw.as_deref()).unwrap_or(profile.audit_mode);
    let (active_audit_mode, vid_channels) = requested_audit_mode.resolve_channels(
        override_ocr,
        override_qr,
        override_subtitles,
        override_asr,
        override_ocr_frames.or(profile.ocr_max_frames),
    );
    let vid_do_ocr = vid_channels.ocr && rt_vid.ocr_enabled && state.ocr.is_some();
    let vid_do_qr = vid_channels.qr && rt_vid.qr_enabled;
    let vid_do_sub = vid_channels.subtitles;
    let vid_do_asr = vid_channels.asr && rt_vid.asr_enabled && state.asr.is_some();
    let vid_do_guard = rt_vid.guard_enabled
        && override_guard.or(profile.guard.enabled).unwrap_or(true)
        && state.guard.is_some();
    let l1_decision = profile.effective_decision(result.risk_score, trust);
    let mut working_decision = l1_decision.to_string();
    let mut combined_risk = result.risk_score;
    let mut final_stage = "l1-video".to_string();
    let mut extra_reasons: Vec<String> = Vec::new();
    let mut vid_force_block = false;

    // Channel 2: Multi-frame deduplicated hard-subtitle OCR + QR scan across timeline + visual peaks.
    let mut video_ocr_json: Option<Value> = None;
    let mut pending_ocr_guard: Option<(String, String, f64, bool)> = None;
    let peak_t = result.top_k.first().map(|f| f.time).unwrap_or(0.0);
    if vid_do_ocr || vid_do_qr {
        let vpath = guard_arc.path.clone();
        let ocr_opt = state.ocr.clone();
        let do_ocr = vid_do_ocr;
        let do_qr = vid_do_qr;
        let env_cap = env_first(&["NSFWRS_VIDEO_OCR_FRAMES"])
            .and_then(|v| v.parse().ok())
            .unwrap_or(10usize);
        let max_ocr_frames = if vid_channels.ocr_max_frames > 0 {
            vid_channels.ocr_max_frames
        } else {
            env_cap
        };
        let peak_times: Vec<f64> = result.top_k.iter().map(|f| f.time).collect();
        let timestamps =
            video_scan::sample_ocr_timestamps(result.metadata.duration, &peak_times, max_ocr_frames);
        let text_mod_early = Arc::clone(&state.text_mod);
        let prof_early = profile.clone();
        let wl_early = active_wordlists.clone();
        let al_early = active_allowlists.clone();
        let probe_ocr = media_probe.clone();
        job.set_stage("running", "video-ocr-qr");
        if let Ok(multi) = tokio::task::spawn_blocking(move || {
            video_scan::scan_video_multiframe_ocr_with_probe(
                &vpath,
                &probe_ocr,
                &timestamps,
                ocr_opt.as_deref(),
                do_ocr,
                do_qr,
                |txt| {
                    let t = text_mod_early.classify_with_allowlists(
                        txt,
                        &wl_early,
                        &al_early,
                        prof_early.enable_regex_rules,
                        prof_early.block_contact_info,
                        0,
                        0,
                    );
                    t.decision == "block"
                },
            )
        })
        .await
        {
            let mut text_dec = "pass".to_string();
            let mut text_risk = 0.0f64;
            let mut hits = Vec::new();
            if !multi.combined_text.is_empty() {
                let tres = state.text_mod.classify_with_allowlists(
                    &multi.combined_text,
                    &active_wordlists,
                    &active_allowlists,
                    profile.enable_regex_rules,
                    profile.block_contact_info,
                    0,
                    0,
                );
                text_dec = tres.decision;
                text_risk = tres.risk_score;
                let det_block = text_dec == "block" && tres.deterministic;
                if det_block {
                    vid_force_block = true;
                }
                if text_dec != "pass" && !tres.hits.is_empty() {
                    extra_reasons.push(format!("多帧OCR/二维码命中 {} 项 (扫{}帧)", tres.hits.len(), multi.frames_scanned));
                    working_decision = escalate_decision(&working_decision, &text_dec).to_string();
                    combined_risk = combined_risk.max(text_risk);
                    final_stage = format!("{}+ocr", final_stage);
                }
                pending_ocr_guard = Some((multi.combined_text.clone(), text_dec.clone(), text_risk, det_block));
                hits = tres.hits;
            }
            video_ocr_json = Some(json!({
                "frame_time": multi.frame_time,
                "frames_requested": multi.frames_requested,
                "frames_scanned": multi.frames_scanned,
                "frames_skipped_dup": multi.frames_skipped_dup,
                "early_stopped": multi.early_stopped,
                "frame_results": multi.frame_results,
                "ocr_full_text": multi.ocr_full_text,
                "qr_contents": multi.qr_contents,
                "text_decision": text_dec,
                "text_risk_score": text_risk,
                "hits": hits,
                "guard_result": Value::Null,
                "scan_ms": multi.scan_ms,
            }));
        }
    }

    // Channel 3: Embedded soft subtitle track (SRT / ASS / mov_text -> TextModerator, near-zero cost).
    let mut video_sub_json: Option<Value> = None;
    let mut pending_sub_guard: Option<(String, String, f64, bool)> = None;
    let has_candidate_subs =
        !media_probe.probed_via_ffprobe || !media_probe.text_subtitle_streams().is_empty();
    if vid_do_sub && has_candidate_subs {
        let vpath = guard_arc.path.clone();
        let probe_sub = media_probe.clone();
        job.set_stage("running", "video-subtitles");
        if let Ok(Ok(Some(sres))) = tokio::task::spawn_blocking(move || {
            video_scan::extract_soft_subtitles_with_probe(&vpath, &probe_sub)
        })
        .await
        {
            let mut text_dec = "pass".to_string();
            let mut text_risk = 0.0f64;
            let mut hits = Vec::new();
            if !sres.full_text.trim().is_empty() {
                let tres = state.text_mod.classify_with_allowlists(
                    &sres.full_text,
                    &active_wordlists,
                    &active_allowlists,
                    profile.enable_regex_rules,
                    profile.block_contact_info,
                    0,
                    0,
                );
                text_dec = tres.decision;
                text_risk = tres.risk_score;
                let det_block = text_dec == "block" && tres.deterministic;
                if det_block {
                    vid_force_block = true;
                }
                if text_dec != "pass" && !tres.hits.is_empty() {
                    extra_reasons.push(format!("软字幕命中 {} 项", tres.hits.len()));
                    working_decision = escalate_decision(&working_decision, &text_dec).to_string();
                    combined_risk = combined_risk.max(text_risk);
                    final_stage = format!("{}+sub", final_stage);
                }
                pending_sub_guard = Some((sres.full_text.clone(), text_dec.clone(), text_risk, det_block));
                hits = tres.hits;
            }
            // Match hit snippets back to cue timestamps for one-click seeking in UI.
            let matched_times: Vec<Value> = hits
                .iter()
                .filter_map(|h| {
                    let snip = h.snippet.trim();
                    if snip.is_empty() {
                        return None;
                    }
                    sres.cues
                        .iter()
                        .find(|c| c.text.contains(snip))
                        .map(|c| json!({ "rule": h.rule, "snippet": h.snippet, "time": c.start_secs }))
                })
                .take(20)
                .collect();
            video_sub_json = Some(json!({
                "has_subtitles": sres.has_subtitles,
                "cue_count": sres.cue_count,
                "full_text": sres.full_text,
                "extract_ms": sres.extract_ms,
                "text_decision": text_dec,
                "text_risk_score": text_risk,
                "hits": hits,
                "guard_result": Value::Null,
                "matched_times": matched_times,
            }));
        }
    }

    // Channel 4: Audio track ASR (Qwen3-ASR-0.6B, default cap 600s / 10 min).
    let mut video_audio_json: Option<Value> = None;
    let mut pending_asr_guard: Option<(String, String, f64, bool)> = None;
    let has_candidate_audio = !media_probe.probed_via_ffprobe || media_probe.has_audio;
    if vid_do_asr && has_candidate_audio {
        if let Some(asr_engine) = state.asr.clone() {
            let vpath = guard_arc.path.clone();
            let probe_asr = media_probe.clone();
            let max_asr_secs: u64 = env_first(&["NSFWRS_VIDEO_ASR_MAX_SECS"])
                .and_then(|v| v.parse().ok())
                .filter(|&v| v > 0)
                .unwrap_or(600);
            job.set_stage("running", "video-asr");
            if let Ok(Ok(Some(ares))) = tokio::task::spawn_blocking(move || {
                asr_engine.transcribe_file_with_probe(&vpath, Some(&probe_asr), None, max_asr_secs)
            })
            .await
            {
                let mut text_dec = "pass".to_string();
                let mut text_risk = 0.0f64;
                let mut hits = Vec::new();
                if !ares.transcript.trim().is_empty() {
                    let tres = state.text_mod.classify_with_allowlists(
                        &ares.transcript,
                        &active_wordlists,
                        &active_allowlists,
                        profile.enable_regex_rules,
                        profile.block_contact_info,
                        0,
                        0,
                    );
                    text_dec = tres.decision;
                    text_risk = tres.risk_score;
                    let det_block = text_dec == "block" && tres.deterministic;
                    if det_block {
                        vid_force_block = true;
                    }
                    if text_dec != "pass" && !tres.hits.is_empty() {
                        extra_reasons.push(format!("音轨ASR命中 {} 项", tres.hits.len()));
                        working_decision = escalate_decision(&working_decision, &text_dec).to_string();
                        combined_risk = combined_risk.max(text_risk);
                        final_stage = format!("{}+asr", final_stage);
                    }
                    pending_asr_guard = Some((ares.transcript.clone(), text_dec.clone(), text_risk, det_block));
                    hits = tres.hits;
                }
                video_audio_json = Some(json!({
                    "has_audio": ares.has_audio,
                    "transcript": ares.transcript,
                    "language": ares.language,
                    "duration_secs": ares.duration_secs,
                    "elapsed_ms": ares.elapsed_ms,
                    "rtf": ares.rtf,
                    "text_decision": text_dec,
                    "text_risk_score": text_risk,
                    "hits": hits,
                    "guard_result": Value::Null,
                }));
            }
        }
    }

    // Release vision/ASR slot BEFORE invoking guard semaphores (prevents priority inversion).
    drop(_permit);

    if vid_do_guard {
        for (channel_lbl, stage_tag, pending, target_json) in [
            ("多帧OCR", "+ocr", pending_ocr_guard, &mut video_ocr_json),
            ("软字幕", "+sub", pending_sub_guard, &mut video_sub_json),
            ("音轨ASR", "+asr", pending_asr_guard, &mut video_audio_json),
        ] {
            let Some((txt, mut text_dec, mut text_risk, det_block)) = pending else {
                continue;
            };
            if det_block || working_decision == "block" {
                continue;
            }
            let ge = eval_text_guards(&state, &rt_vid, &profile, &txt, Some(true), Some(false), false).await;
            vid_force_block |= ge.force_block;
            if ge.decision != "pass" {
                text_dec = escalate_decision(&text_dec, ge.decision).to_string();
                text_risk = text_risk.max(ge.risk_score);
                if let Some(ref gr) = ge.guard {
                    extra_reasons.push(format!("{}护栏命中 {} ({:.0}%)", channel_lbl, gr.top_label_zh, gr.unsafe_prob * 100.0));
                } else {
                    extra_reasons.push(format!("{}护栏异常复核", channel_lbl));
                }
                working_decision = escalate_decision(&working_decision, &text_dec).to_string();
                combined_risk = combined_risk.max(text_risk);
                if !final_stage.contains(stage_tag) {
                    final_stage = format!("{}{}", final_stage, stage_tag);
                }
                final_stage = format!("{}+guard", final_stage);
            }
            if let Some(Value::Object(ref mut obj)) = target_json {
                obj.insert("text_decision".into(), json!(text_dec));
                obj.insert("text_risk_score".into(), json!(text_risk));
                obj.insert("guard_result".into(), json!(ge.guard));
            }
        }
    }

    let (raw_decision, raw_action) = profile.resolve_action_with_strictness(
        &working_decision,
        trust,
        combined_risk,
        false,
        vid_force_block,
        active_strictness,
    );
    let (rp_decision, rp_action, rp_enqueue) =
        profile.apply_review_policy(raw_decision, raw_action, review_policy_override);
    let (final_decision, action_enum, should_enqueue) =
        PolicyProfile::apply_strictness_from_raw(
            raw_decision,
            rp_decision,
            rp_action,
            rp_enqueue,
            active_strictness,
        );
    let action = action_enum.as_str();

    let audit_id = state
        .store
        .insert_audit(NewAuditLog {
            media_type: "video",
            sha256: &sha256,
            dhash: None,
            profile: &profile.name,
            trust_level: trust.as_str(),
            decision: final_decision,
            action,
            l1_decision: Some(l1_decision),
            risk_score: combined_risk,
            stage: &final_stage,
            model: Some(&state.detector.spec().name),
            cloud_request_id: None,
            summary_json: &json!({
                "job_id": job.id(),
                "duration": result.metadata.duration,
                "processed_frames": result.metadata.processed_frames,
                "full_coverage": result.metadata.full_coverage,
                "raw_decision": raw_decision,
                "strictness": active_strictness.as_str(),
                "review_policy": active_review_policy.as_str(),
                "extra_reasons": extra_reasons,
            })
            .to_string(),
            project_id,
            actor: &auth.actor,
            evidence_id: None,
        })
        .await
        .ok();
    if let Some(aid) = audit_id {
        job.set_audit_id(aid);
    }

    // Extract single peak-risk frame thumbnail according to `evidence_scope` (`all` or `flagged`).
    let mut evidence_url: Option<String> = None;
    if let Some(aid) = audit_id {
        let rt_ev = state.runtime.read().unwrap_or_else(|e| e.into_inner()).clone();
        let should_store_ev = project_evidence_mode != "none"
            && (rt_ev.settings.evidence_scope == "all"
                || final_decision == "review"
                || final_decision == "block");
        if should_store_ev {
            let vpath = guard_arc.path.clone();
            let mode = project_evidence_mode.clone();
            let key = make_object_key(&project_slug, &sha256, aid);
            if let Ok(Ok(jpeg)) = tokio::task::spawn_blocking(move || extract_video_frame_jpeg(&vpath, peak_t, &mode)).await {
                let sz = jpeg.len() as u64;
                if let Ok(backend) = rt_ev.evidence.put_bytes(&key, jpeg, "image/jpeg").await {
                    let ttl = evidence_ttl_secs_ex(
                        final_decision,
                        rt_ev.retention_days,
                        rt_ev.settings.evidence_pass_retention_days,
                    );
                    let _ = state.store.insert_evidence(aid, project_id, &backend, &key, "image/jpeg", sz, &project_evidence_mode, ttl).await;
                    evidence_url = Some(format!("/v2/evidence/{}", aid));
                }
            }
        }
    }
    drop(guard_arc);

    let enqueue = if should_enqueue {
        let mut r_parts = vec![format!("视频峰值风险 {:.3}", result.risk_score)];
        r_parts.extend(extra_reasons.clone());
        let out = state
            .store
            .enqueue_review_with_sla(
                audit_id,
                "video",
                &sha256,
                None,
                &profile.name,
                trust.as_str(),
                combined_risk,
                &r_parts.join(" · "),
                profile.review_sla_secs,
                profile.review_timeout_action.as_str(),
            )
            .await
            .ok();
        if let Some(ref o) = out {
            state.store.tag_review_project(o.id, project_id).await;
        }
        out
    } else {
        None
    };

    job.finish_ok(&final_stage, final_decision, action, combined_risk);

    let mut val = json!(result);
    if let Some(obj) = val.as_object_mut() {
        obj.insert("risk_score".into(), json!(combined_risk));
        obj.insert("l1_risk_score".into(), json!(result.risk_score));
        obj.insert("decision".into(), json!(final_decision));
        obj.insert("raw_decision".into(), json!(raw_decision));
        obj.insert("strictness".into(), json!(active_strictness.as_str()));
        obj.insert("action".into(), json!(action));
        obj.insert("review_policy".into(), json!(active_review_policy.as_str()));
        obj.insert("audit_mode".into(), json!(active_audit_mode.as_str()));
        obj.insert("channels_used".into(), json!({
            "visual": true,
            "ocr": vid_do_ocr,
            "qr": vid_do_qr,
            "subtitles": vid_do_sub,
            "asr": vid_do_asr,
            "guard": vid_do_guard,
            "ocr_max_frames": vid_channels.ocr_max_frames,
        }));
        obj.insert("l1_decision".into(), json!(l1_decision));
        obj.insert("stage".into(), json!(final_stage));
        obj.insert("ocr_result".into(), json!(video_ocr_json));
        obj.insert("subtitle_result".into(), json!(video_sub_json));
        obj.insert("audio_result".into(), json!(video_audio_json));
        obj.insert("sha256".into(), json!(sha256));
        obj.insert("profile".into(), json!(profile.name));
        obj.insert("wordlists".into(), json!(active_wordlists));
        obj.insert("allowlists".into(), json!(active_allowlists));
        obj.insert("project_id".into(), json!(project_id));
        obj.insert("project_slug".into(), json!(project_slug));
        obj.insert("trust_level".into(), json!(trust.as_str()));
        obj.insert("audit_id".into(), json!(audit_id));
        obj.insert("evidence_url".into(), json!(evidence_url));
        obj.insert("review_id".into(), json!(enqueue.as_ref().map(|o| o.id)));
        obj.insert("review_deduped".into(), json!(enqueue.as_ref().map(|o| o.deduped).unwrap_or(false)));
        obj.insert("review_hit_count".into(), json!(enqueue.as_ref().map(|o| o.hit_count)));
        obj.insert("review_expires_at".into(), json!(enqueue.as_ref().and_then(|o| o.expires_at)));
    }
    Ok(Json(val))
}

async fn list_profiles(State(state): State<Arc<AppState>>) -> Json<Value> {
    Json(json!({
        "profiles": state.policies.list(),
    }))
}

async fn save_profile(
    State(state): State<Arc<AppState>>,
    Extension(auth): Extension<AuthContext>,
    AxumPath(name): AxumPath<String>,
    Json(mut profile): Json<PolicyProfile>,
) -> Result<Json<Value>, ApiError> {
    if !auth.is_admin() {
        return Err(api_err(StatusCode::FORBIDDEN, "仅管理员可修改全局策略"));
    }
    if !valid_pack_name(&name) {
        return Err(api_err(
            StatusCode::BAD_REQUEST,
            "profile name must match [a-z0-9_-]{1,32}",
        ));
    }
    profile.name = name;
    profile
        .validate()
        .map_err(|e| api_err(StatusCode::BAD_REQUEST, e))?;
    if state.config_sync_db {
        let raw = serde_json::to_string(&profile)
            .map_err(|e| api_err(StatusCode::INTERNAL_SERVER_ERROR, e))?;
        state
            .store
            .upsert_db_profile(&profile.name, &raw)
            .await
            .map_err(|e| api_err(StatusCode::INTERNAL_SERVER_ERROR, e))?;
        if !state.store.is_clustered() {
            state
                .policies
                .save_profile(&profile)
                .map_err(|e| api_err(StatusCode::INTERNAL_SERVER_ERROR, e))?;
        }
        state
            .sync_configs_from_db()
            .await
            .map_err(|e| api_err(StatusCode::INTERNAL_SERVER_ERROR, e))?;
        state.broadcast_config_change().await;
    } else {
        state
            .policies
            .save_profile(&profile)
            .map_err(|e| api_err(StatusCode::BAD_REQUEST, e))?;
        let ver = state
            .store
            .bump_config_version()
            .await
            .map_err(|e| api_err(StatusCode::INTERNAL_SERVER_ERROR, format!("递增 config_version 失败: {}", e)))?;
        state.config_version.store(ver, Ordering::Relaxed);
    }
    Ok(Json(json!({
        "status": "ok",
        "profile": profile,
    })))
}

async fn delete_profile(
    State(state): State<Arc<AppState>>,
    Extension(auth): Extension<AuthContext>,
    AxumPath(name): AxumPath<String>,
) -> Result<Json<Value>, ApiError> {
    if !auth.is_admin() {
        return Err(api_err(StatusCode::FORBIDDEN, "仅管理员可删除全局策略"));
    }
    if name == "default" {
        return Err(api_err(StatusCode::BAD_REQUEST, "默认策略 default 不允许删除"));
    }
    let deleted = if state.config_sync_db {
        let d = state
            .store
            .delete_db_profile(&name)
            .await
            .map_err(|e| api_err(StatusCode::INTERNAL_SERVER_ERROR, e))?;
        if !state.store.is_clustered() {
            state
                .policies
                .delete_profile(&name)
                .map_err(|e| api_err(StatusCode::INTERNAL_SERVER_ERROR, e))?;
        }
        state
            .sync_configs_from_db()
            .await
            .map_err(|e| api_err(StatusCode::INTERNAL_SERVER_ERROR, e))?;
        state.broadcast_config_change().await;
        d
    } else {
        let d = state
            .policies
            .delete_profile(&name)
            .map_err(|e| api_err(StatusCode::BAD_REQUEST, e))?;
        if d {
            let ver = state
                .store
                .bump_config_version()
                .await
                .map_err(|e| api_err(StatusCode::INTERNAL_SERVER_ERROR, format!("递增 config_version 失败: {}", e)))?;
            state.config_version.store(ver, Ordering::Relaxed);
        }
        d
    };
    if !deleted {
        return Err(api_err(StatusCode::NOT_FOUND, format!("策略 '{}' 不存在", name)));
    }
    Ok(Json(json!({
        "status": "ok",
        "deleted": name,
        "profiles_count": state.policies.len(),
    })))
}

async fn list_wordlists(State(state): State<Arc<AppState>>) -> Json<Value> {
    Json(json!({
        "dir": state.text_mod.dir().map(|p| p.to_string_lossy().into_owned()),
        "packs": state.text_mod.list_packs(),
    }))
}

#[derive(Deserialize)]
struct SaveWordlistReq {
    #[serde(default)]
    block: Vec<String>,
    #[serde(default)]
    review: Vec<String>,
    #[serde(default)]
    white: Vec<String>,
}

async fn save_wordlist(
    State(state): State<Arc<AppState>>,
    Extension(auth): Extension<AuthContext>,
    AxumPath(pack): AxumPath<String>,
    Json(req): Json<SaveWordlistReq>,
) -> Result<Json<Value>, ApiError> {
    if !auth.is_admin() {
        return Err(api_err(StatusCode::FORBIDDEN, "仅管理员可修改全局词库"));
    }
    if !valid_pack_name(&pack) {
        return Err(api_err(
            StatusCode::BAD_REQUEST,
            "pack name must match [a-z0-9_-]{1,32}",
        ));
    }
    if state.config_sync_db {
        let bj = serde_json::to_string(&req.block)
            .map_err(|e| api_err(StatusCode::INTERNAL_SERVER_ERROR, e))?;
        let rj = serde_json::to_string(&req.review)
            .map_err(|e| api_err(StatusCode::INTERNAL_SERVER_ERROR, e))?;
        let wj = serde_json::to_string(&req.white)
            .map_err(|e| api_err(StatusCode::INTERNAL_SERVER_ERROR, e))?;
        state
            .store
            .upsert_db_wordlist(&pack, &bj, &rj, &wj)
            .await
            .map_err(|e| api_err(StatusCode::INTERNAL_SERVER_ERROR, e))?;
        if !state.store.is_clustered() {
            state
                .text_mod
                .save_pack(&pack, &req.block, &req.review, &req.white)
                .map_err(|e| api_err(StatusCode::INTERNAL_SERVER_ERROR, e))?;
        }
        state
            .sync_configs_from_db()
            .await
            .map_err(|e| api_err(StatusCode::INTERNAL_SERVER_ERROR, e))?;
        state.broadcast_config_change().await;
    } else {
        state
            .text_mod
            .save_pack(&pack, &req.block, &req.review, &req.white)
            .map_err(|e| api_err(StatusCode::BAD_REQUEST, e))?;
    }
    Ok(Json(json!({
        "status": "ok",
        "pack": pack,
        "packs_count": state.text_mod.len(),
    })))
}

async fn delete_wordlist(
    State(state): State<Arc<AppState>>,
    Extension(auth): Extension<AuthContext>,
    AxumPath(pack): AxumPath<String>,
) -> Result<Json<Value>, ApiError> {
    if !auth.is_admin() {
        return Err(api_err(StatusCode::FORBIDDEN, "仅管理员可删除全局词库"));
    }
    if pack == "common" {
        return Err(api_err(StatusCode::BAD_REQUEST, "基础词库包 common 不允许删除"));
    }
    if state.config_sync_db {
        state
            .sync_configs_from_db()
            .await
            .map_err(|e| api_err(StatusCode::INTERNAL_SERVER_ERROR, format!("同步最新配置失败: {}", e)))?;
    }
    let refs: Vec<String> = state
        .policies
        .list()
        .into_iter()
        .filter(|p| p.wordlists.iter().any(|w| w == &pack) || p.allowlists.iter().any(|a| a == &pack))
        .map(|p| p.name)
        .collect();
    if !refs.is_empty() {
        return Err(api_err(
            StatusCode::BAD_REQUEST,
            format!("该词库包正被策略 [{}] 引用，请先在策略中移除后再删除", refs.join(", ")),
        ));
    }
    let deleted = if state.config_sync_db {
        let d = state
            .store
            .delete_db_wordlist(&pack)
            .await
            .map_err(|e| api_err(StatusCode::INTERNAL_SERVER_ERROR, e))?;
        let disk_deleted = if !state.store.is_clustered() {
            state
                .text_mod
                .delete_pack(&pack)
                .map_err(|e| api_err(StatusCode::INTERNAL_SERVER_ERROR, e))?
        } else {
            false
        };
        state
            .sync_configs_from_db()
            .await
            .map_err(|e| api_err(StatusCode::INTERNAL_SERVER_ERROR, e))?;
        if d || disk_deleted {
            state.broadcast_config_change().await;
        }
        d || disk_deleted
    } else {
        state
            .text_mod
            .delete_pack(&pack)
            .map_err(|e| api_err(StatusCode::BAD_REQUEST, e))?
    };
    if !deleted {
        return Err(api_err(StatusCode::NOT_FOUND, format!("词库包 '{}' 不存在", pack)));
    }
    Ok(Json(json!({
        "status": "ok",
        "deleted": pack,
        "packs_count": state.text_mod.len(),
    })))
}

async fn reload_configs(
    State(state): State<Arc<AppState>>,
    Extension(auth): Extension<AuthContext>,
) -> Result<Json<Value>, ApiError> {
    if !auth.is_admin() {
        return Err(api_err(StatusCode::FORBIDDEN, "仅管理员可执行热重载"));
    }
    let (p_count, w_count) = if state.store.is_clustered() {
        let counts = state
            .sync_configs_from_db()
            .await
            .map_err(|e| api_err(StatusCode::INTERNAL_SERVER_ERROR, e))?;
        state.broadcast_config_change().await;
        counts
    } else {
        let p = state
            .policies
            .reload()
            .map_err(|e| api_err(StatusCode::INTERNAL_SERVER_ERROR, e))?;
        let w = state
            .text_mod
            .reload()
            .map_err(|e| api_err(StatusCode::INTERNAL_SERVER_ERROR, e))?;
        if state.config_sync_db {
            for prof in state.policies.list() {
                if let Ok(raw) = serde_json::to_string(&prof) {
                    let _ = state.store.upsert_db_profile(&prof.name, &raw).await;
                }
            }
            for (name, (b, r, wh)) in state.text_mod.export_all_raw() {
                if let (Ok(bj), Ok(rj), Ok(wj)) = (
                    serde_json::to_string(&b),
                    serde_json::to_string(&r),
                    serde_json::to_string(&wh),
                ) {
                    let _ = state.store.upsert_db_wordlist(&name, &bj, &rj, &wj).await;
                }
            }
            state.broadcast_config_change().await;
        }
        (p, w)
    };
    Ok(Json(json!({
        "status": "reloaded",
        "profiles_count": p_count,
        "wordlists_count": w_count,
        "config_sync_mode": state.config_sync_mode(),
        "config_version": state.config_version.load(Ordering::Relaxed),
    })))
}

async fn purge_expired_evidence_loop(store: &db::AppStore, ev: &evidence::EvidenceStore) -> usize {
    let mut deleted = 0usize;
    for _ in 0..50 {
        let Ok(batch) = store.take_expired_evidence().await else {
            break;
        };
        if batch.is_empty() {
            break;
        }
        let mut progressed = 0usize;
        for rec in batch {
            match ev.delete_object(&rec.backend, &rec.object_key).await {
                Ok(()) => {
                    let _ = store.delete_evidence_record(rec.id).await;
                    deleted += 1;
                    progressed += 1;
                }
                Err(e) => {
                    tracing::warn!("expired evidence delete failed id={}: {}", rec.id, e);
                }
            }
        }
        if progressed == 0 {
            break;
        }
    }
    deleted
}

async fn prune_store(
    State(state): State<Arc<AppState>>,
    Extension(auth): Extension<AuthContext>,
) -> Result<Json<Value>, ApiError> {
    if !auth.is_admin() {
        return Err(api_err(StatusCode::FORBIDDEN, "仅管理员可执行清理"));
    }
    let rt_snap = state.runtime.read().unwrap_or_else(|e| e.into_inner()).clone();
    let (cache_del, audit_del, reviews_expired) = state
        .store
        .prune_expired(rt_snap.retention_days)
        .await
        .map_err(|e| api_err(StatusCode::INTERNAL_SERVER_ERROR, e))?;
    let evidence_deleted = purge_expired_evidence_loop(&state.store, &rt_snap.evidence).await;
    Ok(Json(json!({
        "status": "ok",
        "cache_deleted": cache_del,
        "audit_deleted": audit_del,
        "reviews_expired": reviews_expired,
        "evidence_deleted": evidence_deleted,
        "retention_days": rt_snap.retention_days,
    })))
}

#[derive(Deserialize)]
struct ListQuery {
    kind: Option<String>,
    limit: Option<usize>,
    offset: Option<usize>,
}

async fn get_lists(
    State(state): State<Arc<AppState>>,
    Extension(auth): Extension<AuthContext>,
    Query(q): Query<ListQuery>,
) -> Result<Json<Value>, ApiError> {
    let limit = q.limit.unwrap_or(50).clamp(1, 500);
    let offset = q.offset.unwrap_or(0);
    let allowed = auth.allowed_projects.as_deref();
    let total = state
        .store
        .count_entries_scoped(q.kind.as_deref(), allowed)
        .await
        .map_err(|e| api_err(StatusCode::INTERNAL_SERVER_ERROR, e))?;
    let entries = state
        .store
        .list_entries_scoped(q.kind.as_deref(), allowed, limit, offset)
        .await
        .map_err(|e| api_err(StatusCode::INTERNAL_SERVER_ERROR, e))?;
    let items: Vec<Value> = entries
        .into_iter()
        .map(|(e, pid)| {
            let mut v = json!(e);
            if let Some(obj) = v.as_object_mut() {
                obj.insert("project_id".into(), json!(pid));
            }
            v
        })
        .collect();
    Ok(Json(json!({
        "items": items,
        "total": total,
        "limit": limit,
        "offset": offset,
    })))
}

#[derive(Deserialize)]
struct AddListReq {
    kind: String,
    sha256: Option<String>,
    dhash: Option<String>,
    media_type: Option<String>,
    profile: Option<String>,
    reason: Option<String>,
    source: Option<String>,
    ttl_secs: Option<i64>,
}

async fn add_list(
    State(state): State<Arc<AppState>>,
    Extension(auth): Extension<AuthContext>,
    headers: HeaderMap,
    Json(req): Json<AddListReq>,
) -> Result<Json<Value>, ApiError> {
    if !auth.can_write_moderation() {
        return Err(api_err(StatusCode::FORBIDDEN, "只读角色无权修改黑白名单"));
    }
    let req_pid = headers
        .get("x-project-id")
        .and_then(|v| v.to_str().ok())
        .and_then(|s| s.trim().parse().ok());
    let (project_id, _, _, _) =
        platform_api::resolve_project_for_request(&state, &auth, req_pid).await?;
    let sha = req
        .sha256
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty());
    let dh = req
        .dhash
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty());
    let expires_at = req
        .ttl_secs
        .filter(|&v| v > 0)
        .map(|s| nsfwrs::now_unix_secs().saturating_add(s));
    let id = state
        .store
        .add_list_entry(NewListEntry {
            kind: req.kind.trim(),
            sha256: sha,
            dhash: dh,
            media_type: req.media_type.as_deref().unwrap_or("any"),
            profile: req.profile.as_deref().unwrap_or("*"),
            reason: req.reason.as_deref().unwrap_or(""),
            source: req.source.as_deref().unwrap_or("manual"),
            expires_at,
        })
        .await
        .map_err(|e| api_err(StatusCode::BAD_REQUEST, e))?;
    state.store.tag_list_project(id, project_id).await;
    if let Some(ref c) = state.cache {
        c.bump_list_gen().await;
    }
    Ok(Json(json!({ "status": "ok", "id": id, "project_id": project_id })))
}

async fn delete_list(
    State(state): State<Arc<AppState>>,
    Extension(auth): Extension<AuthContext>,
    AxumPath(id): AxumPath<i64>,
) -> Result<Json<Value>, ApiError> {
    if !auth.can_write_moderation() {
        return Err(api_err(StatusCode::FORBIDDEN, "只读角色无权删除黑白名单"));
    }
    if let Ok(Some(pid)) = state.store.get_list_project_id(id).await {
        if !auth.can_access_project(pid) {
            return Err(api_err(StatusCode::FORBIDDEN, "无权操作其他项目的名单"));
        }
    }
    let deleted = state
        .store
        .delete_list_entry(id)
        .await
        .map_err(|e| api_err(StatusCode::INTERNAL_SERVER_ERROR, e))?;
    if !deleted {
        return Err(api_err(StatusCode::NOT_FOUND, "list entry not found"));
    }
    if let Some(ref c) = state.cache {
        c.bump_list_gen().await;
    }
    Ok(Json(json!({ "status": "deleted", "id": id })))
}

#[derive(Deserialize)]
struct ReviewQuery {
    status: Option<String>,
    limit: Option<usize>,
    offset: Option<usize>,
}

async fn get_review_queue(
    State(state): State<Arc<AppState>>,
    Extension(auth): Extension<AuthContext>,
    Query(q): Query<ReviewQuery>,
) -> Result<Json<Value>, ApiError> {
    let status = q.status.as_deref().filter(|s| !s.is_empty() && *s != "all");
    let limit = q.limit.unwrap_or(50).clamp(1, 500);
    let offset = q.offset.unwrap_or(0);
    let allowed = auth.allowed_projects.as_deref();
    let rows = state
        .store
        .list_reviews_scoped(status, allowed, limit, offset)
        .await
        .map_err(|e| api_err(StatusCode::INTERNAL_SERVER_ERROR, e))?;
    let total = state
        .store
        .count_reviews_scoped(status, allowed)
        .await
        .map_err(|e| api_err(StatusCode::INTERNAL_SERVER_ERROR, e))?;
    let items: Vec<Value> = rows
        .into_iter()
        .map(|(item, pid, ev_id)| {
            let ev_url = ev_id.and(item.audit_id).map(|aid| format!("/v2/evidence/{}", aid));
            let mut v = json!(item);
            if let Some(obj) = v.as_object_mut() {
                obj.insert("project_id".into(), json!(pid));
                obj.insert("evidence_id".into(), json!(ev_id));
                obj.insert("evidence_url".into(), json!(ev_url));
            }
            v
        })
        .collect();
    Ok(Json(json!({
        "items": items,
        "total": total,
        "limit": limit,
        "offset": offset,
    })))
}

#[derive(Deserialize)]
struct ResolveReviewReq {
    action: String, // "approve" | "block"
    #[serde(default = "default_true")]
    add_to_list: bool,
    resolved_by: Option<String>,
    note: Option<String>,
}

fn default_true() -> bool {
    true
}

async fn resolve_review(
    State(state): State<Arc<AppState>>,
    Extension(auth): Extension<AuthContext>,
    AxumPath(id): AxumPath<i64>,
    Json(req): Json<ResolveReviewReq>,
) -> Result<Json<Value>, ApiError> {
    if !auth.can_write_moderation() {
        return Err(api_err(StatusCode::FORBIDDEN, "只读角色无权执行复核结单"));
    }
    if let Ok(Some(pid)) = state.store.get_review_project_id(id).await {
        if !auth.can_access_project(pid) {
            return Err(api_err(StatusCode::FORBIDDEN, "无权操作其他项目的复核记录"));
        }
    }
    let item = state
        .store
        .resolve_review(
            id,
            req.action.trim(),
            req.add_to_list,
            req.resolved_by.as_deref().unwrap_or(&auth.actor),
            req.note.as_deref(),
        )
        .await
        .map_err(|e| api_err(StatusCode::BAD_REQUEST, e))?;
    match item {
        Some(updated) => {
            if req.add_to_list {
                if let Some(ref c) = state.cache {
                    c.bump_list_gen().await;
                }
            }
            let cb_opt = state.runtime.read().unwrap_or_else(|e| e.into_inner()).review_callback.clone();
            let callback = if let Some(ref cb) = cb_opt {
                let payload = json!({
                    "event": "review_resolved",
                    "review_id": updated.id,
                    "audit_id": updated.audit_id,
                    "media_type": updated.media_type,
                    "sha256": updated.sha256,
                    "dhash": updated.dhash,
                    "profile": updated.profile,
                    "action": req.action.trim(),
                    "status": updated.status,
                    "add_to_list": req.add_to_list,
                    "resolved_by": updated.resolved_by,
                    "note": updated.resolution_note,
                    "resolved_at": updated.resolved_at,
                });
                Some(cb.notify(&payload).await)
            } else {
                None
            };
            Ok(Json(json!({ "status": "resolved", "item": updated, "callback": callback })))
        }
        None => Err(api_err(StatusCode::NOT_FOUND, "review item not found")),
    }
}

#[derive(Deserialize)]
struct AuditQuery {
    profile: Option<String>,
    decision: Option<String>,
    media_type: Option<String>,
    stage: Option<String>,
    ts_from: Option<i64>,
    has_evidence: Option<bool>,
    q: Option<String>,
    limit: Option<usize>,
    offset: Option<usize>,
}

async fn get_audit_logs(
    State(state): State<Arc<AppState>>,
    Extension(auth): Extension<AuthContext>,
    Query(q): Query<AuditQuery>,
) -> Result<Json<Value>, ApiError> {
    let limit = q.limit.unwrap_or(50).clamp(1, 500);
    let offset = q.offset.unwrap_or(0);
    let filter = AuditFilter {
        profile: q.profile.filter(|s| !s.is_empty() && s != "all"),
        decision: q.decision.filter(|s| !s.is_empty() && s != "all"),
        media_type: q.media_type.filter(|s| !s.is_empty() && s != "all"),
        stage: q.stage.filter(|s| !s.is_empty() && s != "all"),
        ts_from: q.ts_from.filter(|&t| t > 0),
        has_evidence: q.has_evidence,
        q: q.q.map(|s| s.trim().to_string()).filter(|s| !s.is_empty()),
        limit,
        offset,
    };
    let allowed = auth.allowed_projects.as_deref();
    let total = state
        .store
        .count_audit_scoped(&filter, allowed)
        .await
        .map_err(|e| api_err(StatusCode::INTERNAL_SERVER_ERROR, e))?;
    let rows = state
        .store
        .query_audit_scoped(&filter, allowed)
        .await
        .map_err(|e| api_err(StatusCode::INTERNAL_SERVER_ERROR, e))?;
    let items: Vec<Value> = rows
        .into_iter()
        .map(|(entry, pid, actor, ev_id)| {
            let aid = entry.id;
            let mut v = json!(entry);
            if let Some(obj) = v.as_object_mut() {
                obj.insert("project_id".into(), json!(pid));
                obj.insert("actor".into(), json!(actor));
                obj.insert("evidence_id".into(), json!(ev_id));
                obj.insert("evidence_url".into(), json!(ev_id.map(|_| format!("/v2/evidence/{}", aid))));
            }
            v
        })
        .collect();
    Ok(Json(json!({
        "items": items,
        "total": total,
        "limit": limit,
        "offset": offset,
    })))
}

#[derive(Debug, Deserialize)]
struct DashboardQuery {
    days: Option<u32>,
    project_id: Option<i64>,
    tz_offset_min: Option<i64>,
}

async fn get_dashboard(
    State(state): State<Arc<AppState>>,
    Extension(auth): Extension<AuthContext>,
    Query(q): Query<DashboardQuery>,
) -> Result<Json<Value>, ApiError> {
    let scoped_vec: Option<Vec<i64>> = match (q.project_id, auth.allowed_projects.as_deref()) {
        (Some(pid), None) => Some(vec![pid]),
        (Some(pid), Some(allowed)) => Some(if allowed.contains(&pid) {
            vec![pid]
        } else {
            vec![]
        }),
        (None, Some(allowed)) => Some(allowed.to_vec()),
        (None, None) => None,
    };
    let scoped = scoped_vec.as_deref();
    let days = q.days.unwrap_or(7).clamp(1, 90);
    let tz_offset_min = q.tz_offset_min.unwrap_or(0);

    let stats = state
        .store
        .stats_scoped(scoped)
        .await
        .map_err(|e| api_err(StatusCode::INTERNAL_SERVER_ERROR, e))?;
    let evidence_count = state.store.evidence_count_scoped(scoped).await;
    let metrics = state
        .store
        .dashboard_metrics_scoped(scoped, days, tz_offset_min)
        .await
        .map_err(|e| api_err(StatusCode::INTERNAL_SERVER_ERROR, e))?;

    let mut totals = json!(stats);
    if let Some(obj) = totals.as_object_mut() {
        obj.insert("evidence_count".into(), json!(evidence_count));
        obj.insert("active_jobs".into(), json!(state.jobs.active_count()));
    }
    Ok(Json(json!({
        "totals": totals,
        "metrics": metrics,
    })))
}

async fn get_stats(
    State(state): State<Arc<AppState>>,
    Extension(auth): Extension<AuthContext>,
) -> Result<Json<Value>, ApiError> {
    let stats = state
        .store
        .stats_scoped(auth.allowed_projects.as_deref())
        .await
        .map_err(|e| api_err(StatusCode::INTERNAL_SERVER_ERROR, e))?;
    let evidence_count = state
        .store
        .evidence_count_scoped(auth.allowed_projects.as_deref())
        .await;
    let mut v = json!(stats);
    if let Some(obj) = v.as_object_mut() {
        obj.insert("evidence_count".into(), json!(evidence_count));
        obj.insert("active_jobs".into(), json!(state.jobs.active_count()));
    }
    Ok(Json(v))
}

async fn cleanup_cache(
    State(state): State<Arc<AppState>>,
    Extension(auth): Extension<AuthContext>,
) -> Result<Json<Value>, ApiError> {
    if !auth.is_admin() {
        return Err(api_err(StatusCode::FORBIDDEN, "仅管理员可执行缓存清理"));
    }
    state.detector.cleanup_session_cache();
    let retention_days = state.runtime.read().unwrap_or_else(|e| e.into_inner()).retention_days;
    let (cache_del, audit_del, reviews_expired) = state
        .store
        .prune_expired(retention_days)
        .await
        .unwrap_or((0, 0, 0));
    Ok(Json(json!({
        "status": "success",
        "message": "缓存清理完成（ONNX Arena 复用 + 数据库过期记录清理 + SLA 结算）",
        "inference_count": state.detector.inference_count(),
        "cache_deleted": cache_del,
        "audit_deleted": audit_del,
        "reviews_expired": reviews_expired,
    })))
}

async fn health(
    State(state): State<Arc<AppState>>,
    auth_ext: Option<Extension<AuthContext>>,
) -> Json<Value> {
    let auth_required = platform_api::auth_is_required(&state).await;
    let is_authed = auth_ext
        .as_ref()
        .is_some_and(|Extension(a)| !matches!(a.actor.as_str(), "anonymous" | "public"));
    if auth_required && !is_authed {
        return Json(json!({
            "status": "healthy",
            "auth_required": true,
            "version": env!("CARGO_PKG_VERSION"),
        }));
    }
    let spec = state.detector.spec();
    let stats = state.store.stats().await.ok();
    let projects_count = state.store.list_projects(None).await.map(|v| v.len()).unwrap_or(1);
    let users_count = state.store.count_users().await.unwrap_or(0);
    let rt = state.runtime.read().unwrap_or_else(|e| e.into_inner()).clone();
    Json(json!({
        "status": "healthy",
        "version": env!("CARGO_PKG_VERSION"),
        "inference_count": state.detector.inference_count(),
        "cleanup_interval": state.detector.cleanup_interval(),
        "providers": state.detector.providers(),
        "model_type": state.detector.model_type().to_string(),
        "model_name": spec.name,
        "input_size": spec.input_size,
        "layout": spec.layout,
        "labels": spec.labels,
        "dynamic_batch": state.detector.dynamic_batch(),
        "cascade_enabled": state.cascade.is_some(),
        "cascade_fast": state.cascade.as_ref().map(|c| c.fast().spec().name.clone()),
        "cascade_refine": state.cascade.as_ref().map(|c| c.refine().spec().name.clone()),
        "cascade_threshold": state.cascade.as_ref().map(|c| c.escalate_threshold()),
        "l2_enabled": rt.l2.is_some(),
        "l2_model": rt.l2.as_ref().map(|l| l.model().to_string()),
        "cloud_enabled": rt.cloud.is_some() && !is_offline_mode(),
        "cloud_configured": rt.cloud.is_some(),
        "review_callback_configured": rt.review_callback.is_some(),
        "evidence_backend": rt.evidence.backend_name(),
        "evidence_s3_configured": rt.evidence.s3_endpoint().is_some(),
        "db_backend": state.store.backend_name(),
        "db_clustered": state.store.is_clustered(),
        "redis_enabled": state.cache.is_some(),
        "redis_connected": state.cache.as_ref().map(|c| c.is_connected()).unwrap_or(false),
        "config_sync_mode": state.config_sync_mode(),
        "config_version": state.config_version.load(Ordering::Relaxed),
        "ocr_enabled": rt.ocr_enabled,
        "ocr_ready": state.ocr.is_some(),
        "ocr_dict_len": state.ocr.as_ref().map(|o| o.dict_len()).unwrap_or(0),
        "ocr_providers": state.ocr.as_ref().map(|o| o.providers().to_vec()).unwrap_or_default(),
        "qr_enabled": rt.qr_enabled,
        "asr_enabled": rt.asr_enabled,
        "asr_ready": state.asr.is_some(),
        "asr_backend": state.asr.as_ref().map(|a| a.backend_name()).unwrap_or("disabled"),
        "asr_threads": state.asr.as_ref().map(|a| a.threads()).unwrap_or(0),
        "asr_optimizations": state.asr.as_ref().map(|a| a.optimizations().to_vec()).unwrap_or_default(),
        "guard_enabled": rt.guard_enabled,
        "guard_ready": state.guard.is_some(),
        "guard_model": state.guard.as_ref().map(|g| g.model_name().to_string()),
        "guard_device": state.guard.as_ref().map(|g| g.device().to_string()),
        "guard_providers": state.guard.as_ref().map(|g| g.providers().to_vec()).unwrap_or_default(),
        "injection_enabled": rt.injection_enabled,
        "injection_ready": state.injection.is_some(),
        "injection_model": state.injection.as_ref().map(|i| i.model_name().to_string()),
        "injection_device": state.injection.as_ref().map(|i| i.device().to_string()),
        "injection_providers": state.injection.as_ref().map(|i| i.providers().to_vec()).unwrap_or_default(),
        "active_jobs": state.jobs.active_count(),
        "projects_count": projects_count,
        "users_count": users_count,
        "offline": is_offline_mode(),
        "auth_required": auth_required,
        "profiles_count": state.policies.len(),
        "wordlists_count": state.text_mod.len(),
        "store_stats": stats,
        "device": state.detector.device().to_string(),
    }))
}

fn escalate_decision<'a>(a: &'a str, b: &'a str) -> &'a str {
    let rank = |d: &str| match d {
        "block" => 2,
        "review" => 1,
        _ => 0,
    };
    if rank(b) > rank(a) { b } else { a }
}

async fn classify_audio(
    State(state): State<Arc<AppState>>,
    Extension(auth): Extension<AuthContext>,
    headers: HeaderMap,
    mut multipart: Multipart,
) -> Result<Json<Value>, ApiError> {
    if !auth.can_write_moderation() {
        return Err(api_err(StatusCode::FORBIDDEN, "只读角色无权调用审核接口"));
    }
    let wall_start = Instant::now();
    let rt_snap = state.runtime.read().unwrap_or_else(|e| e.into_inner()).clone();
    if !rt_snap.asr_enabled {
        return Err(api_err(StatusCode::SERVICE_UNAVAILABLE, "音频 ASR 已在系统设置中关闭"));
    }
    let Some(asr_engine) = state.asr.clone() else {
        return Err(api_err(
            StatusCode::SERVICE_UNAVAILABLE,
            "音频 ASR 模型未就绪（请确认 Qwen3-ASR 模型目录已挂载且服务以 asr 特性编译）",
        ));
    };

    let req_pid = headers
        .get("x-project-id")
        .and_then(|v| v.to_str().ok())
        .and_then(|s| s.trim().parse().ok());
    let (project_id, project_slug, project_default_profile, _) =
        platform_api::resolve_project_for_request(&state, &auth, req_pid).await?;
    let source = if headers
        .get("x-source")
        .and_then(|v| v.to_str().ok())
        .is_some_and(|v| v.eq_ignore_ascii_case("ui"))
    {
        "ui"
    } else {
        "api"
    };

    let mut profile_name: Option<String> = None;
    let mut trust_raw: Option<String> = None;
    let mut review_policy_raw: Option<String> = None;
    let mut strictness_raw: Option<String> = None;
    let mut wordlists_raw: Option<String> = None;
    let mut allowlists_raw: Option<String> = None;
    let mut language: Option<String> = None;
    let mut use_l2 = false;
    let mut use_cloud = true;
    let mut use_guard: Option<bool> = None;
    let mut use_injection: Option<bool> = None;
    let mut dry_run = false;
    let mut guard: Option<TempFileGuard> = None;
    let mut display_name = "audio".to_string();

    while let Some(field) = multipart
        .next_field()
        .await
        .map_err(|e| api_err(StatusCode::BAD_REQUEST, format!("multipart error: {}", e)))?
    {
        let fname = field.name().unwrap_or("").to_string();
        match fname.as_str() {
            "file" | "audio" => {
                let raw_name = field.file_name().unwrap_or("audio.wav").to_string();
                display_name = raw_name.clone();
                let ext = std::path::Path::new(&raw_name)
                    .extension()
                    .and_then(|s| s.to_str())
                    .filter(|s| s.len() <= 8 && s.chars().all(|c| c.is_ascii_alphanumeric()))
                    .unwrap_or("wav");
                let tmp = TempFileGuard::new(ext);
                let mut f = tokio::fs::File::create(&tmp.path)
                    .await
                    .map_err(|e| api_err(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;
                let mut total = 0usize;
                let max_audio = state.max_video_bytes.min(100 * 1024 * 1024);
                let mut field = field;
                while let Some(chunk) = field
                    .chunk()
                    .await
                    .map_err(|e| api_err(StatusCode::BAD_REQUEST, e.to_string()))?
                {
                    total += chunk.len();
                    if total > max_audio {
                        return Err(api_err(StatusCode::PAYLOAD_TOO_LARGE, "音频文件超过 100 MB 上限"));
                    }
                    f.write_all(&chunk)
                        .await
                        .map_err(|e| api_err(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;
                }
                f.flush()
                    .await
                    .map_err(|e| api_err(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;
                guard = Some(tmp);
            }
            "profile" => profile_name = Some(read_field_text_limited(field, MAX_FORM_FIELD_BYTES).await?),
            "trust_level" => trust_raw = Some(read_field_text_limited(field, MAX_FORM_FIELD_BYTES).await?),
            "review_policy" => review_policy_raw = Some(read_field_text_limited(field, MAX_FORM_FIELD_BYTES).await?),
            "strictness" => strictness_raw = Some(read_field_text_limited(field, MAX_FORM_FIELD_BYTES).await?),
            "wordlists" => wordlists_raw = Some(read_field_text_limited(field, MAX_FORM_FIELD_BYTES).await?),
            "allowlists" => allowlists_raw = Some(read_field_text_limited(field, MAX_FORM_FIELD_BYTES).await?),
            "language" => language = Some(read_field_text_limited(field, MAX_FORM_FIELD_BYTES).await?),
            "use_l2" => {
                let v = read_field_text_limited(field, MAX_FORM_FIELD_BYTES).await?;
                use_l2 = matches!(v.trim().to_ascii_lowercase().as_str(), "1" | "true" | "yes");
            }
            "use_cloud" => {
                let v = read_field_text_limited(field, MAX_FORM_FIELD_BYTES).await?;
                use_cloud = !matches!(v.trim().to_ascii_lowercase().as_str(), "0" | "false" | "no");
            }
            "use_guard" => {
                let v = read_field_text_limited(field, MAX_FORM_FIELD_BYTES).await?;
                use_guard = Some(parse_bool(&v, true));
            }
            "use_injection" => {
                let v = read_field_text_limited(field, MAX_FORM_FIELD_BYTES).await?;
                use_injection = Some(parse_bool(&v, false));
            }
            "dry_run" => {
                let v = read_field_text_limited(field, MAX_FORM_FIELD_BYTES).await?;
                dry_run = matches!(v.trim().to_ascii_lowercase().as_str(), "1" | "true" | "yes");
            }
            _ => {}
        }
    }

    let Some(tmp_guard) = guard else {
        return Err(api_err(StatusCode::BAD_REQUEST, "请上传音频文件（字段名 file 或 audio）"));
    };
    let guard_arc = Arc::new(tmp_guard);
    let profile_key = profile_name
        .as_deref()
        .filter(|s| !s.trim().is_empty())
        .unwrap_or(&project_default_profile);
    let profile = state.policies.get(Some(profile_key));
    let (override_wordlists, override_allowlists) = if wordlists_raw.is_some() || allowlists_raw.is_some() {
        let avail = state.text_mod.list_packs();
        let wl = match wordlists_raw.as_deref() {
            Some(raw) => parse_pack_list_field(raw, "wordlists", &avail)?,
            None => None,
        };
        let al = match allowlists_raw.as_deref() {
            Some(raw) => parse_pack_list_field(raw, "allowlists", &avail)?,
            None => None,
        };
        (wl, al)
    } else {
        (None, None)
    };
    let (active_wordlists, active_allowlists, _) =
        resolve_active_packs(override_wordlists.clone(), override_allowlists.clone(), &profile);
    let trust = TrustLevel::from_opt_str(trust_raw.as_deref());
    let review_policy_override = ReviewPolicy::from_opt_str(review_policy_raw.as_deref());
    let active_review_policy = review_policy_override.unwrap_or(profile.review_policy);
    let active_strictness = Strictness::from_opt_str(strictness_raw.as_deref()).unwrap_or(profile.strictness);

    let hash_path = guard_arc.path.clone();
    let sha256 = tokio::task::spawn_blocking(move || compute_sha256_file(&hash_path))
        .await
        .map_err(|e| api_err(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?
        .map_err(|e| api_err(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;

    let mut job = state.jobs.start(
        source,
        project_id,
        &project_slug,
        &auth.actor,
        "audio",
        &display_name,
        &profile.name,
        "asr-qwen3",
    );

    // L0 audio file SHA-256 blacklist/whitelist.
    if let Ok(Some(hit)) = state
        .store
        .check_hash_lists(&sha256, None, "audio", &profile.name, 0, project_id)
        .await
    {
        let is_block = hit.entry.kind == "block";
        let decision = if is_block { "block" } else { "pass" };
        let action = if is_block {
            profile.actions.text_block.as_str()
        } else {
            profile.actions.pass.as_str()
        };
        let stage = if is_block { "l0-blacklist" } else { "l0-whitelist" };
        let risk = if is_block { 1.0 } else { 0.0 };
        let audit_id = if dry_run {
            None
        } else {
            let aid = state
                .store
                .insert_audit(NewAuditLog {
                    media_type: "audio",
                    sha256: &sha256,
                    dhash: None,
                    profile: &profile.name,
                    trust_level: trust.as_str(),
                    decision,
                    action,
                    l1_decision: Some(decision),
                    risk_score: risk,
                    stage,
                    model: Some("l0-list"),
                    cloud_request_id: None,
                    summary_json: &json!({"reason": hit.entry.reason}).to_string(),
                    project_id,
                    actor: &auth.actor,
                    evidence_id: None,
                })
                .await
                .ok();
            aid
        };
        job.finish_ok(stage, decision, action, risk);
        return Ok(Json(json!({
            "decision": decision,
            "raw_decision": decision,
            "strictness": active_strictness.as_str(),
            "review_policy": active_review_policy.as_str(),
            "l1_decision": decision,
            "action": action,
            "risk_score": risk,
            "stage": stage,
            "dry_run": dry_run,
            "sha256": sha256,
            "list_match": hit,
            "profile": profile.name,
            "project_id": project_id,
            "project_slug": project_slug,
            "trust_level": trust.as_str(),
            "elapsed_ms": ms_since(wall_start),
            "audit_id": audit_id,
        })));
    }

    let _permit = state
        .permits
        .clone()
        .acquire_owned()
        .await
        .map_err(|e| {
            job.finish_err(&e.to_string());
            api_err(StatusCode::INTERNAL_SERVER_ERROR, e.to_string())
        })?;
    let path_for_asr = guard_arc.path.clone();
    let keep_guard = Arc::clone(&guard_arc);
    let lang_for_asr = language.clone();
    let asr_res = tokio::task::spawn_blocking(move || {
        let _keep = keep_guard;
        asr_engine.transcribe_file(&path_for_asr, lang_for_asr.as_deref(), 600)
    })
    .await
    .map_err(|e| {
        job.finish_err(&e.to_string());
        api_err(StatusCode::INTERNAL_SERVER_ERROR, e.to_string())
    })?
    .map_err(|e| {
        job.finish_err(&e);
        api_err(StatusCode::BAD_REQUEST, e)
    })?;
    drop(_permit);
    drop(guard_arc);

    let Some(ares) = asr_res else {
        job.finish_ok("asr-no-audio", "pass", profile.actions.pass.as_str(), 0.0);
        return Ok(Json(json!({
            "decision": "pass",
            "raw_decision": "pass",
            "strictness": active_strictness.as_str(),
            "review_policy": active_review_policy.as_str(),
            "l1_decision": "pass",
            "action": profile.actions.pass.as_str(),
            "risk_score": 0.0,
            "stage": "asr-no-audio",
            "has_audio": false,
            "transcript": "",
            "guard_result": Value::Null,
            "injection_result": Value::Null,
            "sha256": sha256,
            "profile": profile.name,
            "project_id": project_id,
            "project_slug": project_slug,
            "trust_level": trust.as_str(),
            "dry_run": dry_run,
            "elapsed_ms": ms_since(wall_start),
        })));
    };

    let text_res = state.text_mod.classify_with_allowlists(
        &ares.transcript,
        &active_wordlists,
        &active_allowlists,
        profile.enable_regex_rules,
        profile.block_contact_info,
        0,
        0,
    );
    let mut working_decision = text_res.decision.clone();
    let mut combined_risk = text_res.risk_score;
    let mut stage = "asr+text-rule".to_string();
    let mut l2_review = None;
    let mut cloud_review = None;

    let ge = if text_res.decision == "block" && text_res.deterministic {
        GuardEvalOutcome {
            guard: None,
            injection: None,
            decision: "pass",
            risk_score: 0.0,
            escalated_tags: Vec::new(),
            guard_failed: false,
            injection_failed: false,
            force_block: false,
        }
    } else {
        eval_text_guards(
            &state,
            &rt_snap,
            &profile,
            &text_res.normalized_text,
            use_guard,
            use_injection,
            false,
        )
        .await
    };
    if ge.decision != "pass" {
        working_decision = escalate_decision(&working_decision, ge.decision).to_string();
        combined_risk = combined_risk.max(ge.risk_score);
        for t in &ge.escalated_tags {
            stage = format!("{}+{}", stage, t);
        }
    }
    let l1_combined_decision = working_decision.clone();
    let mut audio_l2_cleared = false;

    if use_l2 && profile.l2_enabled && !ares.transcript.trim().is_empty() {
        if let Some(ref reviewer) = rt_snap.l2 {
            if can_escalate_text_to_l2(&working_decision, text_res.deterministic, &ge, &profile, reviewer) {
                job.set_stage("running", "l2-vlm-audio-text");
                let (review, l2_truncated) = reviewer
                    .review_text_with_rubric_checked(&ares.transcript, Some(&profile.l2_rubric))
                    .await;
                let (l2_dec, eff_risk, cleared) = resolve_l2_text_outcome(
                    &working_decision,
                    combined_risk,
                    &review,
                    l2_truncated,
                    profile.downgrade_llm_block_to_review,
                    active_strictness,
                    text_res.deterministic,
                );
                working_decision = l2_dec;
                combined_risk = eff_risk;
                audio_l2_cleared = cleared;
                stage = "asr+l2-text".to_string();
                l2_review = Some(review);
            }
        }
    }

    let mut cloud_request_id = None;
    if use_cloud {
        if let Some(ref provider) = rt_snap.cloud {
            if WebhookCloudProvider::should_invoke(profile.policy_mode, &working_decision) {
                let scene = profile.cloud_scene.as_deref().unwrap_or(&profile.name);
                let excerpt: String = text_res.normalized_text.chars().take(300).collect();
                let cres = provider
                    .moderate(&CloudCheckPayload {
                        media_type: "audio",
                        scene,
                        sha256: &sha256,
                        profile: &profile.name,
                        policy_mode: profile.policy_mode,
                        risk_score: combined_risk,
                        local_decision: &working_decision,
                        text_excerpt: Some(&excerpt),
                    })
                    .await;
                if matches!(cres.decision.as_str(), "pass" | "review" | "block") {
                    if cres.decision != "pass" {
                        audio_l2_cleared = false;
                    }
                    working_decision = cres.decision.clone();
                    stage = "asr+cloud-webhook".to_string();
                }
                cloud_request_id = cres.request_id.clone();
                cloud_review = Some(cres);
            }
        }
    }

    let audio_action_risk = if audio_l2_cleared { 0.0 } else { combined_risk };
    let (raw_decision, raw_action) = profile.resolve_action_with_strictness(
        &working_decision,
        trust,
        audio_action_risk,
        true,
        text_res.deterministic || ge.force_block,
        active_strictness,
    );
    let (rp_decision, rp_action, rp_enqueue) =
        profile.apply_review_policy(raw_decision, raw_action, review_policy_override);
    let (final_decision, action_enum, should_enqueue) =
        PolicyProfile::apply_strictness_from_raw(
            raw_decision,
            rp_decision,
            rp_action,
            rp_enqueue,
            active_strictness,
        );
    let action = action_enum.as_str();

    let audit_id = if dry_run {
        None
    } else {
        let aid = state
            .store
            .insert_audit(NewAuditLog {
                media_type: "audio",
                sha256: &sha256,
                dhash: None,
                profile: &profile.name,
                trust_level: trust.as_str(),
                decision: final_decision,
                action,
                l1_decision: Some(&l1_combined_decision),
                risk_score: combined_risk,
                stage: &stage,
                model: Some(&ares.backend),
                cloud_request_id: cloud_request_id.as_deref(),
                summary_json: &json!({
                    "job_id": job.id(),
                    "duration_secs": ares.duration_secs,
                    "language": ares.language,
                    "hits_count": text_res.hits.len(),
                    "guard_top": ge.guard.as_ref().map(|g| &g.top_code),
                    "guard_unsafe_prob": ge.guard.as_ref().map(|g| g.unsafe_prob),
                    "asr_rtf": ares.rtf,
                    "raw_decision": raw_decision,
                    "strictness": active_strictness.as_str(),
                    "review_policy": active_review_policy.as_str(),
                })
                .to_string(),
                project_id,
                actor: &auth.actor,
                evidence_id: None,
            })
            .await
            .ok();
        if let Some(id) = aid {
            job.set_audit_id(id);
        }
        aid
    };

    let enqueue = if should_enqueue && !dry_run {
        let mut r_parts: Vec<String> = text_res
            .hits
            .iter()
            .take(4)
            .map(|h| format!("{}:{}", h.rule, h.snippet))
            .collect();
        if let Some(ref gr) = ge.guard {
            if gr.decision != "pass" {
                r_parts.push(format!("护栏:{} ({:.0}%)", gr.top_label_zh, gr.unsafe_prob * 100.0));
            }
        }
        if let Some(ref ir) = ge.injection {
            if ir.decision != "pass" {
                r_parts.push(format!("注入:{:.0}%", ir.injection_prob * 100.0));
            }
        }
        let reason = r_parts.join(", ");
        let out = state
            .store
            .enqueue_review_with_sla(
                audit_id,
                "audio",
                &sha256,
                None,
                &profile.name,
                trust.as_str(),
                combined_risk,
                &format!("音频ASR · {}", reason),
                profile.review_sla_secs,
                profile.review_timeout_action.as_str(),
            )
            .await
            .ok();
        if let Some(ref o) = out {
            state.store.tag_review_project(o.id, project_id).await;
        }
        out
    } else {
        None
    };

    job.finish_ok(&stage, final_decision, action, combined_risk);

    Ok(Json(json!({
        "decision": final_decision,
        "raw_decision": raw_decision,
        "strictness": active_strictness.as_str(),
        "action": action,
        "review_policy": active_review_policy.as_str(),
        "l1_decision": l1_combined_decision,
        "risk_score": combined_risk,
        "stage": stage,
        "dry_run": dry_run,
        "sha256": sha256,
        "has_audio": ares.has_audio,
        "transcript": ares.transcript,
        "normalized_text": text_res.normalized_text,
        "language": ares.language,
        "duration_secs": ares.duration_secs,
        "asr_elapsed_ms": ares.elapsed_ms,
        "asr_encode_ms": ares.encode_ms,
        "asr_decode_ms": ares.decode_ms,
        "asr_rtf": ares.rtf,
        "asr_backend": ares.backend,
        "asr_optimizations": ares.optimizations,
        "hits": text_res.hits,
        "suppressed_hits": text_res.suppressed_hits,
        "guard_result": ge.guard,
        "injection_result": ge.injection,
        "l2_review": l2_review,
        "cloud_review": cloud_review,
        "profile": profile.name,
        "wordlists": active_wordlists,
        "allowlists": active_allowlists,
        "project_id": project_id,
        "project_slug": project_slug,
        "trust_level": trust.as_str(),
        "elapsed_ms": ms_since(wall_start),
        "audit_id": audit_id,
        "review_id": enqueue.as_ref().map(|o| o.id),
        "review_deduped": enqueue.as_ref().map(|o| o.deduped).unwrap_or(false),
        "review_hit_count": enqueue.as_ref().map(|o| o.hit_count),
        "review_expires_at": enqueue.as_ref().and_then(|o| o.expires_at),
    })))
}

fn ms_since(start: Instant) -> f64 {
    (start.elapsed().as_secs_f64() * 1000.0 * 100.0).round() / 100.0
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_pack_list_validates_and_normalizes() {
        let avail = vec![
            nsfwrs::WordlistPackInfo { name: "common".into(), block: vec![], review: vec![], white: vec![] },
            nsfwrs::WordlistPackInfo { name: "fraud".into(), block: vec![], review: vec![], white: vec![] },
            nsfwrs::WordlistPackInfo { name: "gaming".into(), block: vec![], review: vec![], white: vec![] },
        ];
        assert_eq!(parse_pack_list_field("  ", "wordlists", &avail).unwrap(), None);
        assert_eq!(parse_pack_list_field("none", "wordlists", &avail).unwrap(), Some(vec![]));
        assert_eq!(parse_pack_list_field("[]", "wordlists", &avail).unwrap(), Some(vec![]));
        assert_eq!(
            parse_pack_list_field("fraud, common, fraud", "wordlists", &avail).unwrap(),
            Some(vec!["common".into(), "fraud".into()])
        );
        assert_eq!(
            parse_pack_list_field("[\"gaming\",\"common\"]", "wordlists", &avail).unwrap(),
            Some(vec!["common".into(), "gaming".into()])
        );
        assert_eq!(
            parse_pack_list_field("common,*", "wordlists", &avail).unwrap(),
            Some(vec!["*".into()])
        );
        assert!(parse_pack_list_field("../bad", "wordlists", &avail).is_err());
        assert!(parse_pack_list_field("missing_pack", "wordlists", &avail).is_err());
        let too_many: Vec<String> = (0..33).map(|_| "common".to_string()).collect();
        assert!(validate_and_normalize_packs(too_many, "wordlists", &avail).is_err());
        assert_eq!(pack_cache_token(&None), "-");
        assert_eq!(pack_cache_token(&Some(vec![])), "_none");
        assert_eq!(pack_cache_token(&Some(vec!["common".into(), "fraud".into()])), "common,fraud");
    }

    #[test]
    fn resolve_l2_text_decision_guards_fallback_truncation_and_hard_blocks() {
        let mk = |dec: &str, cat: &str| l2::L2ReviewResult {
            decision: dec.into(),
            category: cat.into(),
            confidence: 0.9,
            reason: "r".into(),
            model: None,
            elapsed_ms: None,
        };
        // Fallback never downgrades a block to review.
        assert_eq!(
            resolve_l2_text_decision("block", &mk("review", "l2_fallback"), false, false, Strictness::Standard, false),
            "block"
        );
        // Truncated L2 window cannot overturn an L1 block to pass/review.
        assert_eq!(
            resolve_l2_text_decision("block", &mk("pass", "fictional_cinema"), true, false, Strictness::Standard, false),
            "block"
        );
        // Full-coverage L2 can overturn a non-hard-line block to pass and lowers effective risk.
        assert_eq!(
            resolve_l2_text_outcome("block", 0.9726, &mk("pass", "fictional_cinema"), false, false, Strictness::Standard, false),
            ("pass".into(), 0.1, true)
        );
        assert_eq!(
            resolve_l2_text_outcome("block", 0.9726, &mk("pass", "fictional_cinema"), true, false, Strictness::Standard, false),
            ("block".into(), 0.9726, false)
        );
        assert_eq!(
            resolve_l2_text_outcome("block", 0.9726, &mk("review", "l2_fallback"), false, false, Strictness::Standard, false),
            ("block".into(), 0.9726, false)
        );
        // Hard blocks (deterministic, force_block, injection block) never escalate to L2.
        let reviewer = l2::L2Reviewer::from_params(
            "http://127.0.0.1:11434/api/chat",
            "m",
            "ollama",
            "review",
            5,
            1024,
        )
        .unwrap()
        .unwrap();
        let mut prof = nsfwrs::policy::builtin_profiles()
            .into_iter()
            .find(|p| p.name == "aigc_gen")
            .unwrap();
        prof.l2_trigger = "non_pass".into();
        let empty_ge = GuardEvalOutcome {
            guard: None,
            injection: None,
            decision: "pass",
            risk_score: 0.0,
            escalated_tags: Vec::new(),
            guard_failed: false,
            injection_failed: false,
            force_block: false,
        };
        assert!(can_escalate_text_to_l2("block", false, &empty_ge, &prof, &reviewer));
        assert!(!can_escalate_text_to_l2("block", true, &empty_ge, &prof, &reviewer));
        let fb_ge = GuardEvalOutcome {
            guard: None,
            injection: None,
            decision: "block",
            risk_score: 0.9,
            escalated_tags: Vec::new(),
            guard_failed: false,
            injection_failed: false,
            force_block: true,
        };
        assert!(!can_escalate_text_to_l2("block", false, &fb_ge, &prof, &reviewer));
        let inj_ge = GuardEvalOutcome {
            guard: None,
            injection: Some(nsfwrs::guard::InjectionResult {
                model: "pi".into(),
                label: "injection".into(),
                injection_prob: 0.95,
                safe_prob: 0.05,
                decision: "block".into(),
                truncated: false,
                chunks_checked: 1,
                token_count: 10,
                elapsed_ms: 1.0,
            }),
            decision: "block",
            risk_score: 0.95,
            escalated_tags: Vec::new(),
            guard_failed: false,
            injection_failed: false,
            force_block: false,
        };
        assert!(!can_escalate_text_to_l2("block", false, &inj_ge, &prof, &reviewer));
    }

    #[tokio::test]
    async fn inflight_guard_delivers_ok_and_clears_on_finish_and_drop() {
        let map: Arc<tokio::sync::Mutex<InflightMap>> =
            Arc::new(tokio::sync::Mutex::new(std::collections::HashMap::new()));

        // Happy path: finish broadcasts Ok and removes entry immediately.
        let (tx1, mut rx1) = tokio::sync::watch::channel(None);
        map.lock().await.insert("k1".into(), rx1.clone());
        let g1 = InflightGuard {
            map: Arc::clone(&map),
            key: "k1".into(),
            tx: Some(tx1),
        };
        g1.finish("{\"decision\":\"pass\"}".into()).await;
        assert_eq!(rx1.borrow_and_update().as_ref().unwrap().as_deref(), Ok("{\"decision\":\"pass\"}"));
        assert!(!map.lock().await.contains_key("k1"));

        // Cancel/error path: drop broadcasts Err and removes entry asynchronously.
        let (tx2, mut rx2) = tokio::sync::watch::channel(None);
        map.lock().await.insert("k2".into(), rx2.clone());
        {
            let _g2 = InflightGuard {
                map: Arc::clone(&map),
                key: "k2".into(),
                tx: Some(tx2),
            };
        }
        let val = rx2.wait_for(|v| v.is_some()).await.unwrap();
        assert!(val.as_ref().unwrap().is_err());
        tokio::task::yield_now().await;
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
        assert!(!map.lock().await.contains_key("k2"));
    }
}
