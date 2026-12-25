use std::collections::HashMap;
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Instant;

use axum::extract::{Extension, Path as AxumPath, Query, State};
use axum::http::{header, HeaderMap, HeaderValue, StatusCode};
use axum::response::{IntoResponse, Json, Response};
use serde::Deserialize;
use serde_json::{json, Value};

use crate::auth::{
    constant_time_eq, extract_cookie, hash_password_async, random_token, token_sha256_hex,
    verify_password_async, AuthContext,
};
use crate::{api_err, ApiError, AppState};

const SESSION_COOKIE_NAME: &str = "nsfwrs_session";
const SESSION_TTL_SECS: i64 = 7 * 86_400;
const LOGIN_MAX_FAILS: u32 = 10;
const LOGIN_WINDOW_SECS: u64 = 300;

static LOGIN_FAILS: OnceLock<Mutex<HashMap<String, (u32, Instant)>>> = OnceLock::new();
static DUMMY_HASH: OnceLock<String> = OnceLock::new();

fn dummy_password_hash() -> String {
    DUMMY_HASH
        .get_or_init(|| crate::auth::hash_password("nsfwrs-dummy-timing-guard").unwrap_or_default())
        .clone()
}

fn check_login_rate_limit(key: &str) -> Result<(), ApiError> {
    let map = LOGIN_FAILS.get_or_init(|| Mutex::new(HashMap::new()));
    let mut guard = map.lock().unwrap_or_else(|e| e.into_inner());
    let now = Instant::now();
    if guard.len() > 2000 {
        guard.retain(|_, (_, ts)| now.duration_since(*ts).as_secs() < LOGIN_WINDOW_SECS);
    }
    if let Some((cnt, ts)) = guard.get(key) {
        if now.duration_since(*ts).as_secs() < LOGIN_WINDOW_SECS && *cnt >= LOGIN_MAX_FAILS {
            return Err(api_err(
                StatusCode::TOO_MANY_REQUESTS,
                "登录失败次数过多，请 5 分钟后再试",
            ));
        }
    }
    Ok(())
}

fn record_login_result(key: &str, ok: bool) {
    let map = LOGIN_FAILS.get_or_init(|| Mutex::new(HashMap::new()));
    let mut guard = map.lock().unwrap_or_else(|e| e.into_inner());
    if ok {
        guard.remove(key);
        return;
    }
    let now = Instant::now();
    let entry = guard.entry(key.to_string()).or_insert((0, now));
    if now.duration_since(entry.1).as_secs() >= LOGIN_WINDOW_SECS {
        *entry = (1, now);
    } else {
        entry.0 = entry.0.saturating_add(1);
    }
}

fn is_https_req(headers: &HeaderMap) -> bool {
    headers
        .get("x-forwarded-proto")
        .and_then(|v| v.to_str().ok())
        .is_some_and(|v| v.trim().eq_ignore_ascii_case("https"))
}

fn client_rate_key(headers: &HeaderMap, username: &str) -> String {
    let ip = headers
        .get("x-real-ip")
        .or_else(|| headers.get("x-forwarded-for"))
        .and_then(|v| v.to_str().ok())
        .and_then(|s| s.split(',').next())
        .map(str::trim)
        .unwrap_or("local");
    format!("{}|{}", ip, username.trim().to_ascii_lowercase())
}

pub(crate) async fn auth_is_required(state: &AppState) -> bool {
    let rt_req = state.runtime.read().map(|r| r.require_auth).unwrap_or(false);
    rt_req
        || state.auth_required_env
        || state.api_key.is_some()
        || state.store.count_users().await.unwrap_or(0) > 0
}

pub(crate) async fn resolve_project_for_request(
    state: &AppState,
    auth: &AuthContext,
    requested_project_id: Option<i64>,
) -> Result<(i64, String, String, String), ApiError> {
    let pid = if auth.pinned_project {
        auth.default_project_id
    } else if let Some(req_id) = requested_project_id {
        if auth.can_access_project(req_id) {
            req_id
        } else {
            return Err(api_err(StatusCode::FORBIDDEN, "无权访问目标项目"));
        }
    } else {
        auth.default_project_id
    };

    if !auth.can_access_project(pid) || pid <= 0 {
        return Err(api_err(StatusCode::FORBIDDEN, "当前账号尚未分配任何可访问项目"));
    }

    if let Ok(Some(p)) = state.store.get_project(pid).await {
        return Ok((p.id, p.slug, p.default_profile, p.evidence_mode));
    }
    if auth.is_admin() {
        if let Ok(Some(p)) = state.store.get_project(1).await {
            return Ok((p.id, p.slug, p.default_profile, p.evidence_mode));
        }
        return Ok((1, "default".into(), "default".into(), "thumb_blur".into()));
    }
    Err(api_err(StatusCode::FORBIDDEN, "目标项目不存在或无访问权限"))
}

// ===== Auth Endpoints =====
pub(crate) async fn auth_me(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
) -> Json<Value> {
    let user_count = state.store.count_users().await.unwrap_or(0);
    let required = auth_is_required(&state).await;

    let tok = headers
        .get("x-session-token")
        .and_then(|v| v.to_str().ok())
        .map(str::to_string)
        .or_else(|| {
            headers
                .get(header::AUTHORIZATION)
                .and_then(|v| v.to_str().ok())
                .and_then(|s| s.strip_prefix("Bearer ").or_else(|| s.strip_prefix("bearer ")))
                .map(|s| s.trim().to_string())
        })
        .or_else(|| {
            extract_cookie(
                headers.get(header::COOKIE).and_then(|v| v.to_str().ok()),
                SESSION_COOKIE_NAME,
            )
        });

    if let Some(ref t) = tok {
        if t.starts_with("nsfws_") {
            if let Ok(Some(user)) = state.store.get_session_user(&token_sha256_hex(t)).await {
                let allowed = (user.role != "admin").then_some(user.project_ids.as_slice());
                let projects = state.store.list_projects(allowed).await.unwrap_or_default();
                return Json(json!({
                    "auth_required": required,
                    "setup_needed": false,
                    "authenticated": true,
                    "mode": "session",
                    "user": user,
                    "projects": projects,
                }));
            }
        } else if t.starts_with("nsfwp_") {
            if let Ok(Some(p)) = state.store.get_project_by_key_hash(&token_sha256_hex(t)).await {
                return Json(json!({
                    "auth_required": required,
                    "setup_needed": false,
                    "authenticated": true,
                    "mode": "project_key",
                    "project": { "id": p.id, "slug": p.slug, "name": p.name, "default_profile": p.default_profile },
                }));
            }
        } else if let Some(ref key) = state.api_key {
            if crate::auth::constant_time_eq(t.as_bytes(), key.as_bytes()) {
                let projects = state.store.list_projects(None).await.unwrap_or_default();
                return Json(json!({
                    "auth_required": required,
                    "setup_needed": false,
                    "authenticated": true,
                    "mode": "env_key",
                    "user": { "username": "api-admin", "display_name": "环境密钥管理员", "role": "admin", "project_ids": [] },
                    "projects": projects,
                }));
            }
        }
    }

    // Check X-API-Key fallback.
    if let Some(xk) = headers.get("x-api-key").and_then(|v| v.to_str().ok()).map(str::trim) {
        if xk.starts_with("nsfwp_") {
            if let Ok(Some(p)) = state.store.get_project_by_key_hash(&token_sha256_hex(xk)).await {
                return Json(json!({
                    "auth_required": required,
                    "setup_needed": false,
                    "authenticated": true,
                    "mode": "project_key",
                    "project": { "id": p.id, "slug": p.slug, "name": p.name, "default_profile": p.default_profile },
                }));
            }
        } else if let Some(ref key) = state.api_key {
            if crate::auth::constant_time_eq(xk.as_bytes(), key.as_bytes()) {
                let projects = state.store.list_projects(None).await.unwrap_or_default();
                return Json(json!({
                    "auth_required": required,
                    "setup_needed": false,
                    "authenticated": true,
                    "mode": "env_key",
                    "user": { "username": "api-admin", "display_name": "环境密钥管理员", "role": "admin", "project_ids": [] },
                    "projects": projects,
                }));
            }
        }
    }

    let projects = if !required {
        state.store.list_projects(None).await.unwrap_or_default()
    } else {
        vec![]
    };
    Json(json!({
        "auth_required": required,
        "setup_needed": user_count == 0,
        "authenticated": !required,
        "mode": if required { "none" } else { "open" },
        "projects": projects,
    }))
}

#[derive(Deserialize)]
pub(crate) struct SetupReq {
    username: String,
    password: String,
    display_name: Option<String>,
}

pub(crate) async fn auth_setup(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Json(req): Json<SetupReq>,
) -> Result<Response, ApiError> {
    if state.store.count_users().await.unwrap_or(0) > 0 {
        return Err(api_err(
            StatusCode::FORBIDDEN,
            "已存在管理员账号，请使用账号密码登录",
        ));
    }
    if state.api_key.is_some() || state.auth_required_env {
        let provided = headers
            .get("x-api-key")
            .and_then(|v| v.to_str().ok())
            .map(str::trim)
            .or_else(|| {
                headers
                    .get(header::AUTHORIZATION)
                    .and_then(|v| v.to_str().ok())
                    .and_then(|s| s.strip_prefix("Bearer ").or_else(|| s.strip_prefix("bearer ")))
                    .map(str::trim)
            });
        let authorized = match (&state.api_key, provided) {
            (Some(k), Some(p)) => constant_time_eq(k.as_bytes(), p.as_bytes()),
            _ => false,
        };
        if !authorized {
            return Err(api_err(
                StatusCode::FORBIDDEN,
                "已启用密钥或强制鉴权，请先在请求头携带 NSFWRS_API_KEY 或通过环境变量创建初始管理员",
            ));
        }
    }
    let uname = req.username.trim().to_string();
    if uname.is_empty() {
        return Err(api_err(StatusCode::BAD_REQUEST, "管理员用户名不能为空"));
    }
    let pw = req.password.trim().to_string();
    let pw_hash = hash_password_async(pw).await.map_err(|e| api_err(StatusCode::BAD_REQUEST, e))?;
    let user = state
        .store
        .create_initial_admin(
            &uname,
            &pw_hash,
            req.display_name.as_deref().unwrap_or("管理员"),
        )
        .await
        .map_err(|e| api_err(StatusCode::BAD_REQUEST, e))?
        .ok_or_else(|| api_err(StatusCode::FORBIDDEN, "已存在管理员账号，请使用账号密码登录"))?;

    let token = random_token("nsfws_");
    state
        .store
        .create_session(&token_sha256_hex(&token), user.id, SESSION_TTL_SECS)
        .await
        .map_err(|e| api_err(StatusCode::INTERNAL_SERVER_ERROR, e))?;
    let projects = state.store.list_projects(None).await.unwrap_or_default();

    Ok(build_session_response(
        token,
        is_https_req(&headers),
        json!({ "status": "ok", "user": user, "projects": projects }),
    ))
}

#[derive(Deserialize)]
pub(crate) struct LoginReq {
    username: String,
    password: String,
}

pub(crate) async fn auth_login(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Json(req): Json<LoginReq>,
) -> Result<Response, ApiError> {
    let rkey = client_rate_key(&headers, &req.username);
    check_login_rate_limit(&rkey)?;
    let row = state
        .store
        .get_user_for_login(&req.username)
        .await
        .map_err(|e| api_err(StatusCode::INTERNAL_SERVER_ERROR, e))?;
    let Some(row) = row else {
        let _ = verify_password_async(req.password, dummy_password_hash()).await;
        record_login_result(&rkey, false);
        return Err(api_err(StatusCode::UNAUTHORIZED, "用户名或密码错误"));
    };
    let ok = verify_password_async(req.password, row.password_hash.clone()).await;
    if !ok {
        record_login_result(&rkey, false);
        return Err(api_err(StatusCode::UNAUTHORIZED, "用户名或密码错误"));
    }
    if row.user.disabled {
        record_login_result(&rkey, false);
        return Err(api_err(StatusCode::FORBIDDEN, "该账号已被禁用"));
    }
    record_login_result(&rkey, true);
    let token = random_token("nsfws_");
    state
        .store
        .create_session(&token_sha256_hex(&token), row.user.id, SESSION_TTL_SECS)
        .await
        .map_err(|e| api_err(StatusCode::INTERNAL_SERVER_ERROR, e))?;
    let allowed = (row.user.role != "admin").then_some(row.user.project_ids.as_slice());
    let projects = state.store.list_projects(allowed).await.unwrap_or_default();
    Ok(build_session_response(
        token,
        is_https_req(&headers),
        json!({ "status": "ok", "user": row.user, "projects": projects }),
    ))
}

pub(crate) async fn auth_logout(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
) -> Response {
    if let Some(tok) = headers
        .get("x-session-token")
        .and_then(|v| v.to_str().ok())
        .map(str::to_string)
        .or_else(|| {
            headers
                .get(header::AUTHORIZATION)
                .and_then(|v| v.to_str().ok())
                .and_then(|s| s.strip_prefix("Bearer ").or_else(|| s.strip_prefix("bearer ")))
                .map(|s| s.trim().to_string())
                .filter(|s| s.starts_with("nsfws_"))
        })
        .or_else(|| {
            extract_cookie(
                headers.get(header::COOKIE).and_then(|v| v.to_str().ok()),
                SESSION_COOKIE_NAME,
            )
        })
    {
        let _ = state.store.delete_session(&token_sha256_hex(&tok)).await;
    }
    let mut resp = Json(json!({ "status": "ok" })).into_response();
    let secure = if is_https_req(&headers) { "; Secure" } else { "" };
    if let Ok(v) = HeaderValue::from_str(&format!(
        "{}=; Path=/; HttpOnly; SameSite=Lax; Max-Age=0{}",
        SESSION_COOKIE_NAME, secure
    )) {
        resp.headers_mut().append(header::SET_COOKIE, v);
    }
    resp
}

fn build_session_response(token: String, secure: bool, mut body: Value) -> Response {
    if let Some(obj) = body.as_object_mut() {
        obj.insert("token".into(), json!(token));
    }
    let mut resp = Json(body).into_response();
    let sec_attr = if secure { "; Secure" } else { "" };
    if let Ok(v) = HeaderValue::from_str(&format!(
        "{}={}; Path=/; HttpOnly; SameSite=Lax; Max-Age={}{}",
        SESSION_COOKIE_NAME, token, SESSION_TTL_SECS, sec_attr
    )) {
        resp.headers_mut().append(header::SET_COOKIE, v);
    }
    resp
}

// ===== Jobs Center =====
#[derive(Deserialize)]
pub(crate) struct JobsQuery {
    status: Option<String>,
    source: Option<String>,
    media_type: Option<String>,
    decision: Option<String>,
    q: Option<String>,
    project_id: Option<i64>,
    limit: Option<usize>,
    offset: Option<usize>,
}

pub(crate) async fn get_jobs(
    State(state): State<Arc<AppState>>,
    Extension(auth): Extension<AuthContext>,
    Query(q): Query<JobsQuery>,
) -> Json<Value> {
    let filter_projects: Option<Vec<i64>> = if let Some(pid) = q.project_id {
        if auth.can_access_project(pid) {
            Some(vec![pid])
        } else {
            Some(vec![])
        }
    } else {
        auth.allowed_projects.clone()
    };
    let filter = crate::jobs::JobFilter {
        status: q.status.as_deref(),
        source: q.source.as_deref(),
        media_type: q.media_type.as_deref(),
        decision: q.decision.as_deref(),
        q: q.q.as_deref(),
    };
    Json(state.jobs.snapshot(
        &filter,
        filter_projects.as_deref(),
        q.limit.unwrap_or(50),
        q.offset.unwrap_or(0),
    ))
}

// ===== Evidence Endpoints =====
pub(crate) async fn get_evidence(
    State(state): State<Arc<AppState>>,
    Extension(auth): Extension<AuthContext>,
    AxumPath(audit_id): AxumPath<i64>,
) -> Result<Response, ApiError> {
    let rec = state
        .store
        .get_evidence_by_audit(audit_id)
        .await
        .map_err(|e| api_err(StatusCode::INTERNAL_SERVER_ERROR, e))?
        .ok_or_else(|| api_err(StatusCode::NOT_FOUND, "该记录未留存证据图片"))?;
    if !auth.can_access_project(rec.project_id) {
        return Err(api_err(StatusCode::FORBIDDEN, "无权访问该项目的证据"));
    }
    let ev = state.runtime.read().unwrap_or_else(|e| e.into_inner()).evidence.clone();
    let bytes = ev
        .get_bytes(&rec.backend, &rec.object_key)
        .await
        .map_err(|e| api_err(StatusCode::NOT_FOUND, format!("读取证据失败: {}", e)))?;
    let _ = state
        .store
        .log_evidence_access(rec.id, rec.audit_id, rec.project_id, &auth.actor, "view")
        .await;
    let mut resp = bytes.into_response();
    if let Ok(ct) = HeaderValue::from_str(&rec.content_type) {
        resp.headers_mut().insert(header::CONTENT_TYPE, ct);
    }
    resp.headers_mut().insert(
        header::CACHE_CONTROL,
        HeaderValue::from_static("private, no-store"),
    );
    resp.headers_mut().insert(
        header::HeaderName::from_static("x-content-type-options"),
        HeaderValue::from_static("nosniff"),
    );
    Ok(resp)
}

pub(crate) async fn delete_evidence(
    State(state): State<Arc<AppState>>,
    Extension(auth): Extension<AuthContext>,
    AxumPath(audit_id): AxumPath<i64>,
) -> Result<Json<Value>, ApiError> {
    if !auth.can_write_moderation() {
        return Err(api_err(StatusCode::FORBIDDEN, "只读角色无权删除证据"));
    }
    let rec = state
        .store
        .get_evidence_by_audit(audit_id)
        .await
        .map_err(|e| api_err(StatusCode::INTERNAL_SERVER_ERROR, e))?
        .ok_or_else(|| api_err(StatusCode::NOT_FOUND, "证据不存在"))?;
    if !auth.can_access_project(rec.project_id) {
        return Err(api_err(StatusCode::FORBIDDEN, "无权操作该项目的证据"));
    }
    let ev = state.runtime.read().unwrap_or_else(|e| e.into_inner()).evidence.clone();
    let _ = ev.delete_object(&rec.backend, &rec.object_key).await;
    let _ = state
        .store
        .log_evidence_access(rec.id, rec.audit_id, rec.project_id, &auth.actor, "delete")
        .await;
    let _ = state.store.delete_evidence_record(rec.id).await;
    Ok(Json(json!({ "status": "deleted", "audit_id": audit_id })))
}

#[derive(Deserialize)]
pub(crate) struct EvidenceLogsQuery {
    limit: Option<usize>,
    offset: Option<usize>,
}

pub(crate) async fn list_evidence_logs(
    State(state): State<Arc<AppState>>,
    Extension(auth): Extension<AuthContext>,
    Query(q): Query<EvidenceLogsQuery>,
) -> Result<Json<Value>, ApiError> {
    let limit = q.limit.unwrap_or(20).clamp(1, 500);
    let offset = q.offset.unwrap_or(0);
    let allowed = auth.allowed_projects.as_deref();
    let total = state
        .store
        .count_evidence_access_logs(allowed)
        .await
        .map_err(|e| api_err(StatusCode::INTERNAL_SERVER_ERROR, e))?;
    let items = state
        .store
        .list_evidence_access_logs(allowed, limit, offset)
        .await
        .map_err(|e| api_err(StatusCode::INTERNAL_SERVER_ERROR, e))?;
    Ok(Json(json!({
        "items": items,
        "total": total,
        "limit": limit,
        "offset": offset,
    })))
}

// ===== Projects CRUD =====
pub(crate) async fn list_projects(
    State(state): State<Arc<AppState>>,
    Extension(auth): Extension<AuthContext>,
) -> Result<Json<Value>, ApiError> {
    let items = state
        .store
        .list_projects(auth.allowed_projects.as_deref())
        .await
        .map_err(|e| api_err(StatusCode::INTERNAL_SERVER_ERROR, e))?;
    Ok(Json(json!({ "items": items })))
}

#[derive(Deserialize)]
pub(crate) struct CreateProjectReq {
    slug: String,
    name: String,
    #[serde(default = "default_str_default")]
    default_profile: String,
    #[serde(default = "default_evidence_mode")]
    evidence_mode: String,
    #[serde(default = "default_ret_days")]
    retention_days: u64,
    #[serde(default = "default_true")]
    generate_api_key: bool,
}

fn default_str_default() -> String {
    "default".into()
}
fn default_evidence_mode() -> String {
    "thumb_blur".into()
}
fn default_ret_days() -> u64 {
    180
}
fn default_true() -> bool {
    true
}

pub(crate) async fn create_project(
    State(state): State<Arc<AppState>>,
    Extension(auth): Extension<AuthContext>,
    Json(req): Json<CreateProjectReq>,
) -> Result<Json<Value>, ApiError> {
    if !auth.is_admin() {
        return Err(api_err(StatusCode::FORBIDDEN, "仅管理员可创建项目"));
    }
    let plain_key = req.generate_api_key.then(|| random_token("nsfwp_"));
    let key_hash = plain_key.as_deref().map(token_sha256_hex);
    let key_prefix = plain_key
        .as_deref()
        .map(|k| format!("{}…", &k[..k.len().min(12)]));
    let project = state
        .store
        .create_project(
            req.slug.trim(),
            req.name.trim(),
            req.default_profile.trim(),
            req.evidence_mode.trim(),
            req.retention_days.clamp(1, 3650),
            key_hash.as_deref(),
            key_prefix.as_deref(),
        )
        .await
        .map_err(|e| api_err(StatusCode::BAD_REQUEST, e))?;
    Ok(Json(json!({
        "status": "ok",
        "project": project,
        "api_key": plain_key,
    })))
}

#[derive(Deserialize)]
pub(crate) struct UpdateProjectReq {
    name: String,
    default_profile: String,
    evidence_mode: String,
    retention_days: u64,
}

pub(crate) async fn update_project(
    State(state): State<Arc<AppState>>,
    Extension(auth): Extension<AuthContext>,
    AxumPath(id): AxumPath<i64>,
    Json(req): Json<UpdateProjectReq>,
) -> Result<Json<Value>, ApiError> {
    if !auth.is_admin() {
        return Err(api_err(StatusCode::FORBIDDEN, "仅管理员可修改项目"));
    }
    let updated = state
        .store
        .update_project(
            id,
            req.name.trim(),
            req.default_profile.trim(),
            req.evidence_mode.trim(),
            req.retention_days.clamp(1, 3650),
        )
        .await
        .map_err(|e| api_err(StatusCode::BAD_REQUEST, e))?;
    match updated {
        Some(p) => Ok(Json(json!({ "status": "ok", "project": p }))),
        None => Err(api_err(StatusCode::NOT_FOUND, "project not found")),
    }
}

pub(crate) async fn rotate_project_key(
    State(state): State<Arc<AppState>>,
    Extension(auth): Extension<AuthContext>,
    AxumPath(id): AxumPath<i64>,
) -> Result<Json<Value>, ApiError> {
    if !auth.is_admin() {
        return Err(api_err(StatusCode::FORBIDDEN, "仅管理员可重置项目密钥"));
    }
    let plain_key = random_token("nsfwp_");
    let key_hash = token_sha256_hex(&plain_key);
    let key_prefix = format!("{}…", &plain_key[..plain_key.len().min(12)]);
    let ok = state
        .store
        .set_project_api_key(id, &key_hash, &key_prefix)
        .await
        .map_err(|e| api_err(StatusCode::INTERNAL_SERVER_ERROR, e))?;
    if !ok {
        return Err(api_err(StatusCode::NOT_FOUND, "project not found"));
    }
    Ok(Json(json!({
        "status": "ok",
        "project_id": id,
        "api_key": plain_key,
        "api_key_prefix": key_prefix,
    })))
}

pub(crate) async fn delete_project(
    State(state): State<Arc<AppState>>,
    Extension(auth): Extension<AuthContext>,
    AxumPath(id): AxumPath<i64>,
) -> Result<Json<Value>, ApiError> {
    if !auth.is_admin() {
        return Err(api_err(StatusCode::FORBIDDEN, "仅管理员可删除项目"));
    }
    let ok = state
        .store
        .delete_project(id)
        .await
        .map_err(|e| api_err(StatusCode::BAD_REQUEST, e))?;
    if !ok {
        return Err(api_err(StatusCode::NOT_FOUND, "project not found"));
    }
    Ok(Json(json!({ "status": "deleted", "id": id })))
}

// ===== Users CRUD =====
pub(crate) async fn list_users(
    State(state): State<Arc<AppState>>,
    Extension(auth): Extension<AuthContext>,
) -> Result<Json<Value>, ApiError> {
    if !auth.is_admin() {
        return Err(api_err(StatusCode::FORBIDDEN, "仅管理员可查看账号列表"));
    }
    let items = state
        .store
        .list_users()
        .await
        .map_err(|e| api_err(StatusCode::INTERNAL_SERVER_ERROR, e))?;
    Ok(Json(json!({ "items": items })))
}

#[derive(Deserialize)]
pub(crate) struct CreateUserReq {
    username: String,
    password: String,
    #[serde(default)]
    display_name: String,
    #[serde(default = "default_role")]
    role: String,
    #[serde(default)]
    project_ids: Vec<i64>,
}

fn default_role() -> String {
    "reviewer".into()
}

pub(crate) async fn create_user(
    State(state): State<Arc<AppState>>,
    Extension(auth): Extension<AuthContext>,
    Json(req): Json<CreateUserReq>,
) -> Result<Json<Value>, ApiError> {
    if !auth.is_admin() {
        return Err(api_err(StatusCode::FORBIDDEN, "仅管理员可创建账号"));
    }
    let pw = req.password.trim().to_string();
    let pw_hash = hash_password_async(pw).await.map_err(|e| api_err(StatusCode::BAD_REQUEST, e))?;
    let user = state
        .store
        .create_user(
            &req.username,
            &pw_hash,
            if req.display_name.trim().is_empty() {
                req.username.trim()
            } else {
                req.display_name.trim()
            },
            req.role.trim(),
            &req.project_ids,
        )
        .await
        .map_err(|e| api_err(StatusCode::BAD_REQUEST, e))?;
    Ok(Json(json!({ "status": "ok", "user": user })))
}

#[derive(Deserialize)]
pub(crate) struct UpdateUserReq {
    display_name: String,
    role: String,
    #[serde(default)]
    project_ids: Vec<i64>,
    #[serde(default)]
    disabled: bool,
    password: Option<String>,
}

pub(crate) async fn update_user(
    State(state): State<Arc<AppState>>,
    Extension(auth): Extension<AuthContext>,
    AxumPath(id): AxumPath<i64>,
    Json(req): Json<UpdateUserReq>,
) -> Result<Json<Value>, ApiError> {
    if !auth.is_admin() {
        return Err(api_err(StatusCode::FORBIDDEN, "仅管理员可修改账号"));
    }
    if auth.user_id == Some(id) && (req.disabled || req.role.trim() != "admin") {
        return Err(api_err(StatusCode::BAD_REQUEST, "不能禁用或降级当前登录的管理员账号"));
    }
    let pw_hash = match req.password.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
        Some(pw) => Some(hash_password_async(pw.to_string()).await.map_err(|e| api_err(StatusCode::BAD_REQUEST, e))?),
        None => None,
    };
    let updated = state
        .store
        .update_user(
            id,
            req.display_name.trim(),
            req.role.trim(),
            &req.project_ids,
            req.disabled,
            pw_hash.as_deref(),
        )
        .await
        .map_err(|e| api_err(StatusCode::BAD_REQUEST, e))?;
    match updated {
        Some(u) => Ok(Json(json!({ "status": "ok", "user": u }))),
        None => Err(api_err(StatusCode::NOT_FOUND, "user not found")),
    }
}

pub(crate) async fn delete_user(
    State(state): State<Arc<AppState>>,
    Extension(auth): Extension<AuthContext>,
    AxumPath(id): AxumPath<i64>,
) -> Result<Json<Value>, ApiError> {
    if !auth.is_admin() {
        return Err(api_err(StatusCode::FORBIDDEN, "仅管理员可删除账号"));
    }
    if auth.user_id == Some(id) {
        return Err(api_err(StatusCode::BAD_REQUEST, "不能删除当前登录的管理员账号"));
    }
    let ok = state
        .store
        .delete_user(id)
        .await
        .map_err(|e| api_err(StatusCode::INTERNAL_SERVER_ERROR, e))?;
    if !ok {
        return Err(api_err(StatusCode::NOT_FOUND, "user not found"));
    }
    Ok(Json(json!({ "status": "deleted", "id": id })))
}
