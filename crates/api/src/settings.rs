use std::path::PathBuf;
use std::sync::Arc;
use std::time::Instant;

use axum::extract::{Extension, State};
use axum::http::StatusCode;
use axum::response::Json;
use nsfwrs::{is_offline_mode, now_unix_secs};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use crate::auth::AuthContext;
use crate::cloud::WebhookCloudProvider;
use crate::db::AppStore;
use crate::evidence::{EvidenceStore, S3Params};
use crate::l2::{is_local_or_private_url, L2Reviewer};
use crate::{api_err, ApiError, AppState, ReviewCallbackClient};

pub const SETTINGS_KEY: &str = "system_settings_v1";

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct SystemSettings {
    pub evidence_backend: String, // "local" | "s3"
    pub evidence_local_dir: String,
    #[serde(default = "default_evidence_scope")]
    pub evidence_scope: String, // "all" | "flagged"
    #[serde(default = "default_evidence_pass_retention_days")]
    pub evidence_pass_retention_days: u64,
    pub oss_endpoint: String,
    pub oss_bucket: String,
    pub oss_region: String,
    pub oss_prefix: String,
    pub oss_access_key: String,
    #[serde(default)]
    pub oss_secret_key: String,

    pub audit_retention_days: u64,
    #[serde(default)]
    pub require_auth: bool,

    pub l2_enabled: bool,
    pub l2_url: String,
    pub l2_model: String,
    pub l2_mode: String,    // "ollama" | "openai"
    pub l2_trigger: String, // "review" | "non_pass"

    #[serde(default)]
    pub review_callback_url: String,
    #[serde(default)]
    pub review_callback_token: String,

    #[serde(default)]
    pub cloud_webhook_url: String,
    #[serde(default)]
    pub cloud_webhook_token: String,

    #[serde(default = "default_true")]
    pub ocr_enabled: bool,
    #[serde(default = "default_true")]
    pub qr_enabled: bool,
    #[serde(default = "default_ocr_dir")]
    pub ocr_model_dir: String,

    #[serde(default = "default_true")]
    pub asr_enabled: bool,
    #[serde(default = "default_asr_dir")]
    pub asr_model_dir: String,
    #[serde(default = "default_asr_threads")]
    pub asr_threads: usize,

    #[serde(default = "default_true")]
    pub guard_enabled: bool,
    #[serde(default = "default_guard_dir")]
    pub guard_model_dir: String,
    #[serde(default = "default_guard_review_threshold")]
    pub guard_review_threshold: f64,
    #[serde(default = "default_guard_block_threshold")]
    pub guard_block_threshold: f64,

    #[serde(default = "default_true")]
    pub injection_enabled: bool,
    #[serde(default = "default_injection_dir")]
    pub injection_model_dir: String,
    #[serde(default = "default_injection_review_threshold")]
    pub injection_review_threshold: f64,
    #[serde(default = "default_injection_block_threshold")]
    pub injection_block_threshold: f64,
}

fn default_true() -> bool { true }
fn default_evidence_scope() -> String {
    match env_first(&["NSFWRS_EVIDENCE_SCOPE"])
        .unwrap_or_else(|| "all".into())
        .trim()
        .to_ascii_lowercase()
        .as_str()
    {
        "flagged" | "non_pass" | "risky" => "flagged".into(),
        _ => "all".into(),
    }
}
fn default_evidence_pass_retention_days() -> u64 {
    env_first(&["NSFWRS_EVIDENCE_PASS_RETENTION_DAYS"])
        .and_then(|v| v.parse().ok())
        .filter(|&v| v > 0)
        .unwrap_or(30)
}
fn default_ocr_dir() -> String {
    env_first(&["NSFWRS_OCR_DIR"]).unwrap_or_else(|| "/models/ppocrv5".into())
}
fn default_asr_dir() -> String {
    env_first(&["NSFWRS_ASR_MODEL_DIR"]).unwrap_or_else(|| "/models/qwen3-asr-0.6b".into())
}
fn default_asr_threads() -> usize {
    env_first(&["NSFWRS_ASR_THREADS"]).and_then(|v| v.parse().ok()).unwrap_or(8)
}
fn default_guard_dir() -> String {
    env_first(&["NSFWRS_GUARD_DIR"]).unwrap_or_else(|| "/models/guard/yufeng-xguard-0.6b-onnx".into())
}
fn default_guard_review_threshold() -> f64 {
    env_first(&["NSFWRS_GUARD_REVIEW_THRESHOLD"])
        .and_then(|v| v.parse().ok())
        .map(|v: f64| v.clamp(0.01, 0.99))
        .unwrap_or(0.30)
}
fn default_guard_block_threshold() -> f64 {
    env_first(&["NSFWRS_GUARD_BLOCK_THRESHOLD"])
        .and_then(|v| v.parse().ok())
        .map(|v: f64| v.clamp(0.01, 0.99))
        .unwrap_or(0.75)
}
fn default_injection_dir() -> String {
    env_first(&["NSFWRS_INJECTION_DIR"]).unwrap_or_else(|| "/models/guard/prompt-injection-cjk-small".into())
}
fn default_injection_review_threshold() -> f64 {
    env_first(&["NSFWRS_INJECTION_REVIEW_THRESHOLD"])
        .and_then(|v| v.parse().ok())
        .map(|v: f64| v.clamp(0.01, 0.99))
        .unwrap_or(0.55)
}
fn default_injection_block_threshold() -> f64 {
    env_first(&["NSFWRS_INJECTION_BLOCK_THRESHOLD"])
        .and_then(|v| v.parse().ok())
        .map(|v: f64| v.clamp(0.01, 0.99))
        .unwrap_or(0.90)
}
fn parse_env_bool(keys: &[&str], default: bool) -> bool {
    env_first(keys)
        .map(|v| v != "0" && !v.eq_ignore_ascii_case("false"))
        .unwrap_or(default)
}

impl SystemSettings {
    pub fn from_env() -> Self {
        let local_dir = env_first(&["NSFWRS_EVIDENCE_DIR"])
            .filter(|s| !s.trim().is_empty())
            .unwrap_or_else(|| {
                if std::path::Path::new("/data").is_dir() {
                    "/data/evidence".into()
                } else {
                    "evidence".into()
                }
            });
        let oss_endpoint = env_first(&["NSFWRS_OSS_ENDPOINT"]).unwrap_or_default();
        let oss_bucket = env_first(&["NSFWRS_OSS_BUCKET"]).unwrap_or_default();
        let evidence_backend = if !oss_endpoint.trim().is_empty() && !oss_bucket.trim().is_empty() {
            "s3".into()
        } else {
            "local".into()
        };
        let l2_url = env_first(&["NSFWRS_L2_URL", "NSFWARS_L2_URL"]).unwrap_or_default();
        let l2_mode = env_first(&["NSFWRS_L2_MODE", "NSFWARS_L2_MODE"])
            .unwrap_or_else(|| if l2_url.contains("/api/chat") { "ollama".into() } else { "openai".into() });
        let l2_trigger = env_first(&["NSFWRS_L2_TRIGGER"]).unwrap_or_else(|| "review".into());
        Self {
            evidence_backend,
            evidence_local_dir: local_dir,
            evidence_scope: default_evidence_scope(),
            evidence_pass_retention_days: default_evidence_pass_retention_days(),
            oss_endpoint,
            oss_bucket,
            oss_region: env_first(&["NSFWRS_OSS_REGION"]).filter(|s| !s.trim().is_empty()).unwrap_or_else(|| "us-east-1".into()),
            oss_prefix: env_first(&["NSFWRS_OSS_PREFIX"]).unwrap_or_else(|| "nsfwrs-evidence".into()),
            oss_access_key: env_first(&["NSFWRS_OSS_ACCESS_KEY"]).unwrap_or_default(),
            oss_secret_key: env_first(&["NSFWRS_OSS_SECRET_KEY"]).unwrap_or_default(),
            audit_retention_days: env_first(&["NSFWRS_AUDIT_RETENTION_DAYS"])
                .and_then(|v| v.parse().ok())
                .filter(|&v| v > 0)
                .unwrap_or(180),
            require_auth: env_first(&["NSFWRS_AUTH_MODE"])
                .map(|v| v.trim().eq_ignore_ascii_case("required"))
                .unwrap_or(false),
            l2_enabled: !l2_url.trim().is_empty(),
            l2_url,
            l2_model: env_first(&["NSFWRS_L2_MODEL", "NSFWARS_L2_MODEL"]).unwrap_or_else(|| "qwen4:35b-a3b".into()),
            l2_mode,
            l2_trigger,
            review_callback_url: env_first(&["NSFWRS_REVIEW_CALLBACK_URL"]).unwrap_or_default(),
            review_callback_token: env_first(&["NSFWRS_REVIEW_CALLBACK_TOKEN"]).unwrap_or_default(),
            cloud_webhook_url: env_first(&["NSFWRS_CLOUD_WEBHOOK_URL"]).unwrap_or_default(),
            cloud_webhook_token: env_first(&["NSFWRS_CLOUD_WEBHOOK_TOKEN"]).unwrap_or_default(),
            ocr_enabled: env_first(&["NSFWRS_OCR_ENABLED"]).map(|v| v != "0" && !v.eq_ignore_ascii_case("false")).unwrap_or(true),
            qr_enabled: env_first(&["NSFWRS_QR_ENABLED"]).map(|v| v != "0" && !v.eq_ignore_ascii_case("false")).unwrap_or(true),
            ocr_model_dir: default_ocr_dir(),
            asr_enabled: env_first(&["NSFWRS_ASR_ENABLED"]).map(|v| v != "0" && !v.eq_ignore_ascii_case("false")).unwrap_or(true),
            asr_model_dir: default_asr_dir(),
            asr_threads: default_asr_threads(),
            guard_enabled: parse_env_bool(&["NSFWRS_GUARD_ENABLED"], true),
            guard_model_dir: default_guard_dir(),
            guard_review_threshold: default_guard_review_threshold(),
            guard_block_threshold: default_guard_block_threshold().max(default_guard_review_threshold()),
            injection_enabled: parse_env_bool(&["NSFWRS_INJECTION_ENABLED"], true),
            injection_model_dir: default_injection_dir(),
            injection_review_threshold: default_injection_review_threshold(),
            injection_block_threshold: default_injection_block_threshold().max(default_injection_review_threshold()),
        }
    }

    pub async fn load_merged(store: &AppStore) -> Self {
        if let Ok(Some(raw)) = store.get_setting(SETTINGS_KEY).await {
            if let Ok(parsed) = serde_json::from_str::<SystemSettings>(&raw) {
                return parsed;
            }
        }
        Self::from_env()
    }

    pub fn masked_json(&self) -> Value {
        json!({
            "evidence_backend": self.evidence_backend,
            "evidence_local_dir": self.evidence_local_dir,
            "evidence_scope": self.evidence_scope,
            "evidence_pass_retention_days": self.evidence_pass_retention_days,
            "oss_endpoint": self.oss_endpoint,
            "oss_bucket": self.oss_bucket,
            "oss_region": self.oss_region,
            "oss_prefix": self.oss_prefix,
            "oss_access_key": self.oss_access_key,
            "has_oss_secret": !self.oss_secret_key.is_empty(),
            "audit_retention_days": self.audit_retention_days,
            "require_auth": self.require_auth,
            "l2_enabled": self.l2_enabled,
            "l2_url": self.l2_url,
            "l2_model": self.l2_model,
            "l2_mode": self.l2_mode,
            "l2_trigger": self.l2_trigger,
            "review_callback_url": self.review_callback_url,
            "has_review_callback_token": !self.review_callback_token.is_empty(),
            "cloud_webhook_url": self.cloud_webhook_url,
            "has_cloud_webhook_token": !self.cloud_webhook_token.is_empty(),
            "ocr_enabled": self.ocr_enabled,
            "qr_enabled": self.qr_enabled,
            "ocr_model_dir": self.ocr_model_dir,
            "asr_enabled": self.asr_enabled,
            "asr_model_dir": self.asr_model_dir,
            "asr_threads": self.asr_threads,
            "guard_enabled": self.guard_enabled,
            "guard_model_dir": self.guard_model_dir,
            "guard_review_threshold": self.guard_review_threshold,
            "guard_block_threshold": self.guard_block_threshold,
            "injection_enabled": self.injection_enabled,
            "injection_model_dir": self.injection_model_dir,
            "injection_review_threshold": self.injection_review_threshold,
            "injection_block_threshold": self.injection_block_threshold,
        })
    }
}

#[derive(Clone)]
pub(crate) struct RuntimeConfig {
    pub settings: SystemSettings,
    pub evidence: EvidenceStore,
    pub l2: Option<L2Reviewer>,
    pub cloud: Option<WebhookCloudProvider>,
    pub review_callback: Option<ReviewCallbackClient>,
    pub retention_days: u64,
    pub require_auth: bool,
    pub ocr_enabled: bool,
    pub qr_enabled: bool,
    pub asr_enabled: bool,
    pub guard_enabled: bool,
    pub guard_review_threshold: f64,
    pub guard_block_threshold: f64,
    pub injection_enabled: bool,
    pub injection_review_threshold: f64,
    pub injection_block_threshold: f64,
}

impl RuntimeConfig {
    pub fn build(settings: SystemSettings) -> Result<Self, String> {
        let s3 = if settings.evidence_backend == "s3" {
            Some(S3Params {
                endpoint: settings.oss_endpoint.clone(),
                bucket: settings.oss_bucket.clone(),
                region: settings.oss_region.clone(),
                access_key: settings.oss_access_key.clone(),
                secret_key: settings.oss_secret_key.clone(),
                prefix: settings.oss_prefix.clone(),
            })
        } else {
            None
        };
        let local_dir = if settings.evidence_local_dir.trim().is_empty() {
            PathBuf::from("/data/evidence")
        } else {
            PathBuf::from(settings.evidence_local_dir.trim())
        };
        let evidence = EvidenceStore::from_params(local_dir, s3)?;

        let l2 = if settings.l2_enabled && !settings.l2_url.trim().is_empty() {
            L2Reviewer::from_params(
                &settings.l2_url,
                &settings.l2_model,
                &settings.l2_mode,
                &settings.l2_trigger,
                env_first(&["NSFWRS_L2_TIMEOUT_SECS"]).and_then(|v| v.parse().ok()).unwrap_or(45),
                env_first(&["NSFWRS_L2_MAX_EDGE"]).and_then(|v| v.parse().ok()).unwrap_or(768),
            )?
        } else {
            None
        };

        let cloud = WebhookCloudProvider::from_params(
            &settings.cloud_webhook_url,
            Some(&settings.cloud_webhook_token),
            env_first(&["NSFWRS_CLOUD_TIMEOUT_SECS"]).and_then(|v| v.parse().ok()).unwrap_or(10),
        )?;

        let review_callback = ReviewCallbackClient::from_params(
            &settings.review_callback_url,
            Some(&settings.review_callback_token),
        )?;

        let guard_rev = settings.guard_review_threshold.clamp(0.01, 0.99);
        let guard_blk = settings.guard_block_threshold.clamp(guard_rev, 0.99);
        let inj_rev = settings.injection_review_threshold.clamp(0.01, 0.99);
        let inj_blk = settings.injection_block_threshold.clamp(inj_rev, 0.99);
        Ok(Self {
            retention_days: settings.audit_retention_days.clamp(1, 3650),
            require_auth: settings.require_auth,
            ocr_enabled: settings.ocr_enabled,
            qr_enabled: settings.qr_enabled,
            asr_enabled: settings.asr_enabled,
            guard_enabled: settings.guard_enabled,
            guard_review_threshold: guard_rev,
            guard_block_threshold: guard_blk,
            injection_enabled: settings.injection_enabled,
            injection_review_threshold: inj_rev,
            injection_block_threshold: inj_blk,
            settings,
            evidence,
            l2,
            cloud,
            review_callback,
        })
    }
}

pub(crate) async fn get_settings(
    State(state): State<Arc<AppState>>,
    Extension(auth): Extension<AuthContext>,
) -> Result<Json<Value>, ApiError> {
    if !auth.is_admin() {
        return Err(api_err(StatusCode::FORBIDDEN, "仅管理员可查看系统设置"));
    }
    let settings = state
        .runtime
        .read()
        .map_err(|_| api_err(StatusCode::INTERNAL_SERVER_ERROR, "runtime lock poisoned"))?
        .settings
        .clone();
    let spec = state.detector.spec();
    let users_count = state.store.count_users().await.unwrap_or(0);
    let projects_count = state.store.list_projects(None).await.map(|v| v.len()).unwrap_or(1);
    let redis_enabled = state.cache.is_some();
    let redis_connected = match state.cache {
        Some(ref c) => c.ping().await,
        None => false,
    };
    let config_version = state.config_version.load(std::sync::atomic::Ordering::Relaxed);
    Ok(Json(json!({
        "settings": settings.masked_json(),
        "system": {
            "version": env!("CARGO_PKG_VERSION"),
            "offline": is_offline_mode(),
            "device": state.detector.device().to_string(),
            "providers": state.detector.providers(),
            "model_name": spec.name,
            "cascade_enabled": state.cascade.is_some(),
            "cascade_fast": state.cascade.as_ref().map(|c| c.fast().spec().name.clone()),
            "cascade_refine": state.cascade.as_ref().map(|c| c.refine().spec().name.clone()),
            "cascade_threshold": state.cascade.as_ref().map(|c| c.escalate_threshold()),
            "env_api_key_set": state.api_key.is_some(),
            "users_count": users_count,
            "projects_count": projects_count,
            "db_path": state.db_target,
            "db_backend": state.store.backend_name(),
            "db_clustered": state.store.is_clustered(),
            "redis_enabled": redis_enabled,
            "redis_connected": redis_connected,
            "config_sync_mode": state.config_sync_mode(),
            "config_version": config_version,
            "policy_dir": state.policies.dir().map(|p| p.to_string_lossy().into_owned()),
            "wordlist_dir": state.text_mod.dir().map(|p| p.to_string_lossy().into_owned()),
            "ocr_ready": state.ocr.is_some(),
            "ocr_dict_len": state.ocr.as_ref().map(|o| o.dict_len()).unwrap_or(0),
            "ocr_providers": state.ocr.as_ref().map(|o| o.providers().to_vec()).unwrap_or_default(),
            "asr_ready": state.asr.is_some(),
            "asr_backend": state.asr.as_ref().map(|a| a.backend_name()).unwrap_or("disabled"),
            "asr_threads": state.asr.as_ref().map(|a| a.threads()).unwrap_or(0),
            "asr_optimizations": state.asr.as_ref().map(|a| a.optimizations().to_vec()).unwrap_or_default(),
            "guard_ready": state.guard.is_some(),
            "guard_model": state.guard.as_ref().map(|g| g.model_name().to_string()),
            "guard_device": state.guard.as_ref().map(|g| g.device().to_string()),
            "guard_providers": state.guard.as_ref().map(|g| g.providers().to_vec()).unwrap_or_default(),
            "injection_ready": state.injection.is_some(),
            "injection_model": state.injection.as_ref().map(|i| i.model_name().to_string()),
            "injection_device": state.injection.as_ref().map(|i| i.device().to_string()),
            "injection_providers": state.injection.as_ref().map(|i| i.providers().to_vec()).unwrap_or_default(),
        }
    })))
}

#[derive(Deserialize)]
pub(crate) struct SaveSettingsReq {
    evidence_backend: Option<String>,
    evidence_local_dir: Option<String>,
    evidence_scope: Option<String>,
    evidence_pass_retention_days: Option<u64>,
    oss_endpoint: Option<String>,
    oss_bucket: Option<String>,
    oss_region: Option<String>,
    oss_prefix: Option<String>,
    oss_access_key: Option<String>,
    oss_secret_key: Option<String>,
    #[serde(default)]
    clear_oss_secret: bool,

    audit_retention_days: Option<u64>,
    require_auth: Option<bool>,

    l2_enabled: Option<bool>,
    l2_url: Option<String>,
    l2_model: Option<String>,
    l2_mode: Option<String>,
    l2_trigger: Option<String>,

    review_callback_url: Option<String>,
    review_callback_token: Option<String>,
    #[serde(default)]
    clear_review_callback_token: bool,

    cloud_webhook_url: Option<String>,
    cloud_webhook_token: Option<String>,
    #[serde(default)]
    clear_cloud_webhook_token: bool,

    ocr_enabled: Option<bool>,
    qr_enabled: Option<bool>,
    ocr_model_dir: Option<String>,
    asr_enabled: Option<bool>,
    asr_model_dir: Option<String>,
    asr_threads: Option<usize>,

    guard_enabled: Option<bool>,
    guard_model_dir: Option<String>,
    guard_review_threshold: Option<f64>,
    guard_block_threshold: Option<f64>,
    injection_enabled: Option<bool>,
    injection_model_dir: Option<String>,
    injection_review_threshold: Option<f64>,
    injection_block_threshold: Option<f64>,

    expected_config_version: Option<u64>,
}

fn merge_secret(current: &str, incoming: Option<&str>, clear: bool) -> String {
    if clear {
        return String::new();
    }
    match incoming.map(str::trim) {
        Some(s) if !s.is_empty() && s != "***" => s.to_string(),
        _ => current.to_string(),
    }
}

fn validate_model_dir_confinement(raw: &str, label: &str) -> Result<String, String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Ok(String::new());
    }
    let path = PathBuf::from(trimmed);
    if path.components().any(|c| matches!(c, std::path::Component::ParentDir)) {
        return Err(format!("{} 不能包含 '..' 路径跳转", label));
    }
    let root_raw = env_first(&["NSFWRS_MODELS_DIR"]).unwrap_or_else(|| "/models".into());
    let root = PathBuf::from(root_raw.trim());
    if let Ok(canon_root) = std::fs::canonicalize(&root) {
        if path.exists() {
            let canon_target = std::fs::canonicalize(&path)
                .map_err(|e| format!("{} 路径解析失败: {}", label, e))?;
            if !canon_target.starts_with(&canon_root) {
                return Err(format!("{} 必须位于模型根目录 {:?} 下", label, canon_root));
            }
        } else if !path.starts_with(&root) && !path.starts_with(&canon_root) {
            return Err(format!("{} 必须位于模型根目录 {:?} 下", label, canon_root));
        }
    }
    Ok(trimmed.to_string())
}

pub(crate) async fn save_settings(
    State(state): State<Arc<AppState>>,
    Extension(auth): Extension<AuthContext>,
    Json(req): Json<SaveSettingsReq>,
) -> Result<Json<Value>, ApiError> {
    if !auth.is_admin() {
        return Err(api_err(StatusCode::FORBIDDEN, "仅管理员可修改系统设置"));
    }
    let _settings_guard = state.settings_lock.lock().await;
    if let Some(expected) = req.expected_config_version {
        let current_ver = state
            .store
            .get_config_version()
            .await
            .unwrap_or_else(|_| state.config_version.load(std::sync::atomic::Ordering::Relaxed));
        if current_ver != expected {
            return Err(api_err(
                StatusCode::CONFLICT,
                format!(
                    "系统配置已被其他管理员或节点更新（当前版本 v{}，提交基准 v{}），请刷新后再保存",
                    current_ver, expected
                ),
            ));
        }
    }
    let current = state
        .runtime
        .read()
        .map_err(|_| api_err(StatusCode::INTERNAL_SERVER_ERROR, "runtime lock poisoned"))?
        .settings
        .clone();

    let next_backend = req.evidence_backend.unwrap_or(current.evidence_backend);
    if !matches!(next_backend.as_str(), "local" | "s3") {
        return Err(api_err(StatusCode::BAD_REQUEST, "evidence_backend 只能是 local 或 s3"));
    }
    let next_ev_scope = req.evidence_scope.unwrap_or(current.evidence_scope);
    if !matches!(next_ev_scope.as_str(), "all" | "flagged") {
        return Err(api_err(StatusCode::BAD_REQUEST, "evidence_scope 只能是 all 或 flagged"));
    }
    let next_pass_days = req
        .evidence_pass_retention_days
        .unwrap_or(current.evidence_pass_retention_days)
        .clamp(1, 3650);
    let next_require_auth = req.require_auth.unwrap_or(current.require_auth);
    if next_require_auth && state.store.count_users().await.unwrap_or(0) == 0 && state.api_key.is_none() {
        return Err(api_err(
            StatusCode::BAD_REQUEST,
            "请先在「项目与账号」创建管理员账号（或配置 NSFWRS_API_KEY），再开启强制登录，以免锁死自己",
        ));
    }

    let g_rev = req.guard_review_threshold.unwrap_or(current.guard_review_threshold);
    let g_blk = req.guard_block_threshold.unwrap_or(current.guard_block_threshold);
    let i_rev = req.injection_review_threshold.unwrap_or(current.injection_review_threshold);
    let i_blk = req.injection_block_threshold.unwrap_or(current.injection_block_threshold);
    for (lbl, v) in [
        ("guard_review_threshold", g_rev),
        ("guard_block_threshold", g_blk),
        ("injection_review_threshold", i_rev),
        ("injection_block_threshold", i_blk),
    ] {
        if !v.is_finite() || !(0.01..=0.99).contains(&v) {
            return Err(api_err(
                StatusCode::BAD_REQUEST,
                format!("{} 必须在 0.01–0.99 之间（当前 {}）", lbl, v),
            ));
        }
    }
    if g_rev > g_blk {
        return Err(api_err(
            StatusCode::BAD_REQUEST,
            format!("guard_review_threshold ({}) 不能大于 guard_block_threshold ({})", g_rev, g_blk),
        ));
    }
    if i_rev > i_blk {
        return Err(api_err(
            StatusCode::BAD_REQUEST,
            format!("injection_review_threshold ({}) 不能大于 injection_block_threshold ({})", i_rev, i_blk),
        ));
    }

    let next_guard_dir = match req.guard_model_dir {
        Some(ref v) => validate_model_dir_confinement(v, "guard_model_dir")
            .map_err(|e| api_err(StatusCode::BAD_REQUEST, e))?,
        None => current.guard_model_dir,
    };
    let next_inj_dir = match req.injection_model_dir {
        Some(ref v) => validate_model_dir_confinement(v, "injection_model_dir")
            .map_err(|e| api_err(StatusCode::BAD_REQUEST, e))?,
        None => current.injection_model_dir,
    };

    let next = SystemSettings {
        evidence_backend: next_backend,
        evidence_local_dir: req.evidence_local_dir.unwrap_or(current.evidence_local_dir),
        evidence_scope: next_ev_scope,
        evidence_pass_retention_days: next_pass_days,
        oss_endpoint: req.oss_endpoint.unwrap_or(current.oss_endpoint),
        oss_bucket: req.oss_bucket.unwrap_or(current.oss_bucket),
        oss_region: req.oss_region.unwrap_or(current.oss_region),
        oss_prefix: req.oss_prefix.unwrap_or(current.oss_prefix),
        oss_access_key: req.oss_access_key.unwrap_or(current.oss_access_key),
        oss_secret_key: merge_secret(&current.oss_secret_key, req.oss_secret_key.as_deref(), req.clear_oss_secret),
        audit_retention_days: req.audit_retention_days.unwrap_or(current.audit_retention_days).clamp(1, 3650),
        require_auth: next_require_auth,
        l2_enabled: req.l2_enabled.unwrap_or(current.l2_enabled),
        l2_url: req.l2_url.unwrap_or(current.l2_url),
        l2_model: req.l2_model.unwrap_or(current.l2_model),
        l2_mode: req.l2_mode.unwrap_or(current.l2_mode),
        l2_trigger: req.l2_trigger.unwrap_or(current.l2_trigger),
        review_callback_url: req.review_callback_url.unwrap_or(current.review_callback_url),
        review_callback_token: merge_secret(&current.review_callback_token, req.review_callback_token.as_deref(), req.clear_review_callback_token),
        cloud_webhook_url: req.cloud_webhook_url.unwrap_or(current.cloud_webhook_url),
        cloud_webhook_token: merge_secret(&current.cloud_webhook_token, req.cloud_webhook_token.as_deref(), req.clear_cloud_webhook_token),
        ocr_enabled: req.ocr_enabled.unwrap_or(current.ocr_enabled),
        qr_enabled: req.qr_enabled.unwrap_or(current.qr_enabled),
        ocr_model_dir: req.ocr_model_dir.unwrap_or(current.ocr_model_dir),
        asr_enabled: req.asr_enabled.unwrap_or(current.asr_enabled),
        asr_model_dir: req.asr_model_dir.unwrap_or(current.asr_model_dir),
        asr_threads: req.asr_threads.unwrap_or(current.asr_threads).clamp(1, 32),
        guard_enabled: req.guard_enabled.unwrap_or(current.guard_enabled),
        guard_model_dir: next_guard_dir,
        guard_review_threshold: g_rev,
        guard_block_threshold: g_blk,
        injection_enabled: req.injection_enabled.unwrap_or(current.injection_enabled),
        injection_model_dir: next_inj_dir,
        injection_review_threshold: i_rev,
        injection_block_threshold: i_blk,
    };

    let built = RuntimeConfig::build(next.clone()).map_err(|e| api_err(StatusCode::BAD_REQUEST, e))?;
    let serialized = serde_json::to_string(&next).map_err(|e| api_err(StatusCode::INTERNAL_SERVER_ERROR, e))?;
    state
        .store
        .set_setting(SETTINGS_KEY, &serialized)
        .await
        .map_err(|e| api_err(StatusCode::INTERNAL_SERVER_ERROR, e))?;

    {
        let mut guard = state
            .runtime
            .write()
            .map_err(|_| api_err(StatusCode::INTERNAL_SERVER_ERROR, "runtime lock poisoned"))?;
        *guard = built;
    }
    if state.config_sync_db {
        state.broadcast_config_change().await;
    } else {
        let ver = state
            .store
            .bump_config_version()
            .await
            .map_err(|e| api_err(StatusCode::INTERNAL_SERVER_ERROR, format!("递增 config_version 失败: {}", e)))?;
        state
            .config_version
            .store(ver, std::sync::atomic::Ordering::Relaxed);
    }
    let new_ver = state
        .config_version
        .load(std::sync::atomic::Ordering::Relaxed);

    Ok(Json(json!({
        "status": "ok",
        "config_version": new_ver,
        "settings": next.masked_json(),
    })))
}

#[derive(Deserialize, Default)]
pub(crate) struct TestStorageReq {
    evidence_backend: Option<String>,
    evidence_local_dir: Option<String>,
    oss_endpoint: Option<String>,
    oss_bucket: Option<String>,
    oss_region: Option<String>,
    oss_prefix: Option<String>,
    oss_access_key: Option<String>,
    oss_secret_key: Option<String>,
}

pub(crate) async fn test_storage(
    State(state): State<Arc<AppState>>,
    Extension(auth): Extension<AuthContext>,
    body: Option<Json<TestStorageReq>>,
) -> Result<Json<Value>, ApiError> {
    if !auth.is_admin() {
        return Err(api_err(StatusCode::FORBIDDEN, "仅管理员可测试存储连接"));
    }
    let current = state
        .runtime
        .read()
        .map_err(|_| api_err(StatusCode::INTERNAL_SERVER_ERROR, "runtime lock poisoned"))?
        .settings
        .clone();
    let req = body.map(|Json(v)| v).unwrap_or_default();
    let backend = req.evidence_backend.unwrap_or(current.evidence_backend);
    let local_dir = PathBuf::from(req.evidence_local_dir.unwrap_or(current.evidence_local_dir));
    let s3 = if backend == "s3" {
        Some(S3Params {
            endpoint: req.oss_endpoint.unwrap_or(current.oss_endpoint),
            bucket: req.oss_bucket.unwrap_or(current.oss_bucket),
            region: req.oss_region.unwrap_or(current.oss_region),
            access_key: req.oss_access_key.unwrap_or(current.oss_access_key),
            secret_key: merge_secret(&current.oss_secret_key, req.oss_secret_key.as_deref(), false),
            prefix: req.oss_prefix.unwrap_or(current.oss_prefix),
        })
    } else {
        None
    };

    let store = EvidenceStore::from_params(local_dir, s3).map_err(|e| api_err(StatusCode::BAD_REQUEST, e))?;
    let start = Instant::now();
    let probe_key = format!("__nsfwrs_probe_{}.txt", now_unix_secs());
    let payload = b"nsfwrs-probe".to_vec();

    let used = store
        .put_bytes(&probe_key, payload.clone(), "text/plain")
        .await
        .map_err(|e| api_err(StatusCode::BAD_GATEWAY, format!("写入探针失败: {}", e)))?;
    let got = store
        .get_bytes(&used, &probe_key)
        .await
        .map_err(|e| api_err(StatusCode::BAD_GATEWAY, format!("读取探针失败: {}", e)))?;
    let _ = store.delete_object(&used, &probe_key).await;

    if got != payload {
        return Err(api_err(StatusCode::BAD_GATEWAY, "探针回读内容不一致"));
    }
    let ms = (start.elapsed().as_secs_f64() * 1000.0 * 10.0).round() / 10.0;
    Ok(Json(json!({
        "status": "ok",
        "backend": used,
        "elapsed_ms": ms,
        "message": format!("{} 写入/读取/删除探针全部通过 ({:.1}ms)", used, ms),
    })))
}

#[derive(Deserialize, Default)]
pub(crate) struct TestL2Req {
    l2_url: Option<String>,
    l2_model: Option<String>,
    l2_mode: Option<String>,
}

pub(crate) async fn test_l2(
    State(state): State<Arc<AppState>>,
    Extension(auth): Extension<AuthContext>,
    body: Option<Json<TestL2Req>>,
) -> Result<Json<Value>, ApiError> {
    if !auth.is_admin() {
        return Err(api_err(StatusCode::FORBIDDEN, "仅管理员可测试 L2 连通性"));
    }
    let current = state
        .runtime
        .read()
        .map_err(|_| api_err(StatusCode::INTERNAL_SERVER_ERROR, "runtime lock poisoned"))?
        .settings
        .clone();
    let req = body.map(|Json(v)| v).unwrap_or_default();
    let url = req.l2_url.unwrap_or(current.l2_url);
    let model = req.l2_model.unwrap_or(current.l2_model);
    let mode = req.l2_mode.unwrap_or(current.l2_mode);
    let reviewer = L2Reviewer::from_params(&url, &model, &mode, "review", 20, 768)
        .map_err(|e| api_err(StatusCode::BAD_REQUEST, e))?
        .ok_or_else(|| api_err(StatusCode::BAD_REQUEST, "请先填写 L2 URL"))?;

    let (ms, msg) = reviewer
        .ping()
        .await
        .map_err(|e| api_err(StatusCode::BAD_GATEWAY, e))?;
    Ok(Json(json!({
        "status": "ok",
        "model": reviewer.model(),
        "mode": reviewer.mode_str(),
        "elapsed_ms": ms,
        "message": msg,
    })))
}

#[derive(Deserialize)]
pub(crate) struct TestWebhookReq {
    target: String, // "review_callback" | "cloud_webhook"
    url: Option<String>,
    token: Option<String>,
}

pub(crate) async fn test_webhook(
    State(state): State<Arc<AppState>>,
    Extension(auth): Extension<AuthContext>,
    Json(req): Json<TestWebhookReq>,
) -> Result<Json<Value>, ApiError> {
    if !auth.is_admin() {
        return Err(api_err(StatusCode::FORBIDDEN, "仅管理员可测试 Webhook"));
    }
    let current = state
        .runtime
        .read()
        .map_err(|_| api_err(StatusCode::INTERNAL_SERVER_ERROR, "runtime lock poisoned"))?
        .settings
        .clone();
    let (url, token) = match req.target.as_str() {
        "review_callback" => (
            req.url.unwrap_or(current.review_callback_url),
            merge_secret(&current.review_callback_token, req.token.as_deref(), false),
        ),
        "cloud_webhook" => (
            req.url.unwrap_or(current.cloud_webhook_url),
            merge_secret(&current.cloud_webhook_token, req.token.as_deref(), false),
        ),
        _ => return Err(api_err(StatusCode::BAD_REQUEST, "target 必须是 review_callback 或 cloud_webhook")),
    };
    let url = url.trim().to_string();
    if url.is_empty() {
        return Err(api_err(StatusCode::BAD_REQUEST, "URL 不能为空"));
    }
    if is_offline_mode() && !is_local_or_private_url(&url) {
        return Err(api_err(
            StatusCode::BAD_REQUEST,
            format!("NSFWRS_OFFLINE=1 已物理禁止访问公网地址: {}", url),
        ));
    }

    let client = reqwest::Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .timeout(std::time::Duration::from_secs(8))
        .build()
        .map_err(|e| api_err(StatusCode::INTERNAL_SERVER_ERROR, e))?;
    let start = Instant::now();
    let mut http_req = client.post(&url).json(&json!({
        "event": "ping",
        "target": req.target,
        "ts": now_unix_secs(),
        "source": "nsfwrs",
    }));
    if !token.is_empty() {
        http_req = http_req.bearer_auth(&token);
    }
    let resp = http_req
        .send()
        .await
        .map_err(|e| api_err(StatusCode::BAD_GATEWAY, format!("推送失败: {}", e)))?;
    let status = resp.status();
    let ms = (start.elapsed().as_secs_f64() * 1000.0 * 10.0).round() / 10.0;
    if !status.is_success() {
        return Err(api_err(StatusCode::BAD_GATEWAY, format!("对端返回 HTTP {} ({:.1}ms)", status, ms)));
    }
    Ok(Json(json!({
        "status": "ok",
        "status_code": status.as_u16(),
        "elapsed_ms": ms,
        "message": format!("Webhook 推送成功 HTTP {} ({:.1}ms)", status.as_u16(), ms),
    })))
}

fn env_first(keys: &[&str]) -> Option<String> {
    keys.iter().find_map(|k| std::env::var(k).ok())
}
