//! PostgreSQL backend (`sqlx::PgPool`) for multi-replica deployments.

use std::collections::BTreeMap;

use nsfwrs::{
    dhash_from_hex, hamming_distance, now_unix_secs, AuditFilter, AuditLogEntry, CachedResult,
    DashboardAlert, DashboardBucket, DashboardMetrics, EnqueueReviewOutcome, EvidenceAccessLog,
    EvidenceRecord, HashListEntry, HashListMatch, NamedCount, NewAuditLog, NewListEntry, NsfwError,
    ProjectRecord, ProjectWithSecret, ReviewQueueItem, StoreStats, UserAuthRow, UserRecord,
};
use sqlx::postgres::{PgPoolOptions, PgRow};
use sqlx::{PgPool, Row};

fn db_err(e: sqlx::Error) -> NsfwError {
    NsfwError::DbError(e.to_string())
}

fn project_clause(col: &str, allowed: Option<&[i64]>) -> String {
    match allowed {
        None => "1=1".into(),
        Some([]) => "1=0".into(),
        Some(ids) => format!(
            "{} IN ({})",
            col,
            ids.iter().map(|v| v.to_string()).collect::<Vec<_>>().join(",")
        ),
    }
}

pub(crate) async fn connect_and_init(url: &str) -> Result<PgPool, NsfwError> {
    let max_conns: u32 = std::env::var("NSFWRS_DB_MAX_CONNS")
        .ok()
        .and_then(|v| v.parse().ok())
        .filter(|&v| v > 0)
        .unwrap_or(16);
    let pool = PgPoolOptions::new()
        .max_connections(max_conns)
        .connect(url)
        .await
        .map_err(db_err)?;

    let stmts = [
        r#"CREATE TABLE IF NOT EXISTS hash_lists (
            id BIGSERIAL PRIMARY KEY,
            kind TEXT NOT NULL CHECK (kind IN ('block', 'white')),
            sha256 TEXT,
            dhash TEXT,
            media_type TEXT NOT NULL DEFAULT 'any',
            profile TEXT NOT NULL DEFAULT '*',
            reason TEXT NOT NULL DEFAULT '',
            source TEXT NOT NULL DEFAULT 'manual',
            created_at BIGINT NOT NULL,
            expires_at BIGINT,
            project_id BIGINT NOT NULL DEFAULT 1
        )"#,
        "CREATE INDEX IF NOT EXISTS idx_hash_lists_sha ON hash_lists(sha256)",
        "CREATE INDEX IF NOT EXISTS idx_hash_lists_kind ON hash_lists(kind)",
        "CREATE INDEX IF NOT EXISTS idx_hash_lists_proj ON hash_lists(project_id)",
        "CREATE INDEX IF NOT EXISTS idx_hash_lists_proj_dhash ON hash_lists(project_id, dhash)",
        r#"CREATE TABLE IF NOT EXISTS result_cache (
            cache_key TEXT PRIMARY KEY,
            sha256 TEXT NOT NULL,
            profile TEXT NOT NULL,
            decision TEXT NOT NULL,
            action TEXT NOT NULL,
            risk_score DOUBLE PRECISION NOT NULL,
            stage TEXT NOT NULL,
            payload_json TEXT NOT NULL,
            created_at BIGINT NOT NULL,
            expires_at BIGINT NOT NULL
        )"#,
        "CREATE INDEX IF NOT EXISTS idx_cache_sha ON result_cache(sha256)",
        "CREATE INDEX IF NOT EXISTS idx_cache_exp ON result_cache(expires_at)",
        r#"CREATE TABLE IF NOT EXISTS audit_logs (
            id BIGSERIAL PRIMARY KEY,
            ts BIGINT NOT NULL,
            media_type TEXT NOT NULL,
            sha256 TEXT NOT NULL,
            dhash TEXT,
            profile TEXT NOT NULL,
            trust_level TEXT NOT NULL,
            decision TEXT NOT NULL,
            action TEXT NOT NULL,
            l1_decision TEXT,
            risk_score DOUBLE PRECISION NOT NULL,
            stage TEXT NOT NULL,
            model TEXT,
            cloud_request_id TEXT,
            summary_json TEXT NOT NULL DEFAULT '{}',
            project_id BIGINT NOT NULL DEFAULT 1,
            actor TEXT NOT NULL DEFAULT 'anonymous',
            evidence_id BIGINT
        )"#,
        "CREATE INDEX IF NOT EXISTS idx_audit_ts ON audit_logs(ts DESC)",
        "CREATE INDEX IF NOT EXISTS idx_audit_dec ON audit_logs(decision)",
        "CREATE INDEX IF NOT EXISTS idx_audit_prof ON audit_logs(profile)",
        "CREATE INDEX IF NOT EXISTS idx_audit_sha ON audit_logs(sha256)",
        "CREATE INDEX IF NOT EXISTS idx_audit_proj_id ON audit_logs(project_id, id DESC)",
        "CREATE INDEX IF NOT EXISTS idx_audit_proj_ts ON audit_logs(project_id, ts DESC)",
        "CREATE INDEX IF NOT EXISTS idx_audit_evidence_id ON audit_logs(evidence_id)",
        r#"CREATE TABLE IF NOT EXISTS review_queue (
            id BIGSERIAL PRIMARY KEY,
            audit_id BIGINT,
            ts BIGINT NOT NULL,
            media_type TEXT NOT NULL,
            sha256 TEXT NOT NULL,
            dhash TEXT,
            profile TEXT NOT NULL,
            trust_level TEXT NOT NULL,
            risk_score DOUBLE PRECISION NOT NULL,
            reason TEXT NOT NULL DEFAULT '',
            status TEXT NOT NULL DEFAULT 'pending' CHECK(status IN ('pending', 'approved', 'blocked', 'expired')),
            hit_count BIGINT NOT NULL DEFAULT 1,
            last_seen_at BIGINT NOT NULL DEFAULT 0,
            expires_at BIGINT,
            timeout_action TEXT NOT NULL DEFAULT 'archive',
            resolved_by TEXT,
            resolved_at BIGINT,
            resolution_note TEXT,
            project_id BIGINT NOT NULL DEFAULT 1
        )"#,
        "CREATE INDEX IF NOT EXISTS idx_review_status ON review_queue(status, ts DESC)",
        "CREATE INDEX IF NOT EXISTS idx_review_proj_id ON review_queue(project_id, status)",
        "CREATE INDEX IF NOT EXISTS idx_review_dedup ON review_queue(sha256, media_type, profile, status)",
        r#"CREATE TABLE IF NOT EXISTS projects (
            id BIGSERIAL PRIMARY KEY,
            slug TEXT NOT NULL UNIQUE,
            name TEXT NOT NULL,
            default_profile TEXT NOT NULL DEFAULT 'default',
            evidence_mode TEXT NOT NULL DEFAULT 'thumb_blur',
            api_key_hash TEXT UNIQUE,
            api_key_prefix TEXT,
            retention_days BIGINT NOT NULL DEFAULT 180,
            created_at BIGINT NOT NULL,
            updated_at BIGINT NOT NULL
        )"#,
        r#"CREATE TABLE IF NOT EXISTS users (
            id BIGSERIAL PRIMARY KEY,
            username TEXT NOT NULL UNIQUE,
            password_hash TEXT NOT NULL,
            display_name TEXT NOT NULL DEFAULT '',
            role TEXT NOT NULL DEFAULT 'reviewer' CHECK (role IN ('admin', 'reviewer', 'viewer')),
            project_ids_json TEXT NOT NULL DEFAULT '[]',
            disabled INTEGER NOT NULL DEFAULT 0,
            created_at BIGINT NOT NULL,
            last_login_at BIGINT
        )"#,
        r#"CREATE TABLE IF NOT EXISTS sessions (
            token_hash TEXT PRIMARY KEY,
            user_id BIGINT NOT NULL,
            expires_at BIGINT NOT NULL,
            created_at BIGINT NOT NULL
        )"#,
        "CREATE INDEX IF NOT EXISTS idx_sessions_exp ON sessions(expires_at)",
        r#"CREATE TABLE IF NOT EXISTS evidence_records (
            id BIGSERIAL PRIMARY KEY,
            audit_id BIGINT NOT NULL,
            project_id BIGINT NOT NULL DEFAULT 1,
            backend TEXT NOT NULL,
            object_key TEXT NOT NULL,
            content_type TEXT NOT NULL DEFAULT 'image/jpeg',
            size_bytes BIGINT NOT NULL DEFAULT 0,
            mode TEXT NOT NULL DEFAULT 'thumb_blur',
            created_at BIGINT NOT NULL,
            expires_at BIGINT NOT NULL
        )"#,
        "CREATE INDEX IF NOT EXISTS idx_ev_audit ON evidence_records(audit_id)",
        "CREATE INDEX IF NOT EXISTS idx_ev_exp ON evidence_records(expires_at)",
        r#"CREATE TABLE IF NOT EXISTS evidence_access_logs (
            id BIGSERIAL PRIMARY KEY,
            evidence_id BIGINT NOT NULL,
            audit_id BIGINT NOT NULL,
            project_id BIGINT NOT NULL DEFAULT 1,
            actor TEXT NOT NULL,
            action TEXT NOT NULL,
            ts BIGINT NOT NULL
        )"#,
        "CREATE INDEX IF NOT EXISTS idx_ev_log_ts ON evidence_access_logs(ts DESC)",
        r#"CREATE TABLE IF NOT EXISTS system_settings (
            key TEXT PRIMARY KEY,
            value_json TEXT NOT NULL,
            updated_at BIGINT NOT NULL
        )"#,
        r#"CREATE TABLE IF NOT EXISTS policy_profiles (
            name TEXT PRIMARY KEY,
            payload_json TEXT NOT NULL,
            updated_at BIGINT NOT NULL
        )"#,
        r#"CREATE TABLE IF NOT EXISTS wordlist_packs (
            name TEXT PRIMARY KEY,
            block_json TEXT NOT NULL,
            review_json TEXT NOT NULL,
            white_json TEXT NOT NULL,
            updated_at BIGINT NOT NULL
        )"#,
        r#"CREATE TABLE IF NOT EXISTS config_meta (
            id INTEGER PRIMARY KEY CHECK (id = 1),
            version BIGINT NOT NULL DEFAULT 1,
            updated_at BIGINT NOT NULL
        )"#,
    ];

    for s in stmts {
        sqlx::query(s).execute(&pool).await.map_err(db_err)?;
    }

    let now = now_unix_secs();
    sqlx::query(
        "INSERT INTO projects (id, slug, name, default_profile, evidence_mode, retention_days, created_at, updated_at) \
         VALUES (1, 'default', '默认项目', 'default', 'thumb_blur', 180, $1, $1) ON CONFLICT (id) DO NOTHING",
    )
    .bind(now)
    .execute(&pool)
    .await
    .map_err(db_err)?;
    let _ = sqlx::query(
        "SELECT setval(pg_get_serial_sequence('projects', 'id'), GREATEST((SELECT COALESCE(MAX(id), 1) FROM projects), 1))",
    )
    .execute(&pool)
    .await;

    sqlx::query(
        "INSERT INTO config_meta (id, version, updated_at) VALUES (1, 1, $1) ON CONFLICT (id) DO NOTHING",
    )
    .bind(now)
    .execute(&pool)
    .await
    .map_err(db_err)?;

    Ok(pool)
}

fn row_list_entry(r: &PgRow) -> HashListEntry {
    HashListEntry {
        id: r.get("id"),
        kind: r.get("kind"),
        sha256: r.get("sha256"),
        dhash: r.get("dhash"),
        media_type: r.get("media_type"),
        profile: r.get("profile"),
        reason: r.get("reason"),
        source: r.get("source"),
        created_at: r.get("created_at"),
        expires_at: r.get("expires_at"),
    }
}

fn row_audit(r: &PgRow) -> AuditLogEntry {
    AuditLogEntry {
        id: r.get("id"),
        ts: r.get("ts"),
        media_type: r.get("media_type"),
        sha256: r.get("sha256"),
        dhash: r.get("dhash"),
        profile: r.get("profile"),
        trust_level: r.get("trust_level"),
        decision: r.get("decision"),
        action: r.get("action"),
        l1_decision: r.get("l1_decision"),
        risk_score: r.get("risk_score"),
        stage: r.get("stage"),
        model: r.get("model"),
        cloud_request_id: r.get("cloud_request_id"),
        summary_json: r.get("summary_json"),
    }
}

fn row_review(r: &PgRow) -> ReviewQueueItem {
    let hc: i64 = r.get("hit_count");
    ReviewQueueItem {
        id: r.get("id"),
        audit_id: r.get("audit_id"),
        ts: r.get("ts"),
        media_type: r.get("media_type"),
        sha256: r.get("sha256"),
        dhash: r.get("dhash"),
        profile: r.get("profile"),
        trust_level: r.get("trust_level"),
        risk_score: r.get("risk_score"),
        reason: r.get("reason"),
        status: r.get("status"),
        hit_count: hc.max(1) as u64,
        last_seen_at: r.get("last_seen_at"),
        expires_at: r.get("expires_at"),
        timeout_action: r.get("timeout_action"),
        resolved_by: r.get("resolved_by"),
        resolved_at: r.get("resolved_at"),
        resolution_note: r.get("resolution_note"),
    }
}

fn row_project(r: &PgRow) -> ProjectRecord {
    let ret: i64 = r.get("retention_days");
    ProjectRecord {
        id: r.get("id"),
        slug: r.get("slug"),
        name: r.get("name"),
        default_profile: r.get("default_profile"),
        evidence_mode: r.get("evidence_mode"),
        api_key_prefix: r.get("api_key_prefix"),
        retention_days: ret.max(1) as u64,
        created_at: r.get("created_at"),
        updated_at: r.get("updated_at"),
    }
}

fn row_user(r: &PgRow) -> UserRecord {
    let pids_json: String = r.get("project_ids_json");
    let pids: Vec<i64> = serde_json::from_str(&pids_json).unwrap_or_default();
    let disabled: i32 = r.get("disabled");
    UserRecord {
        id: r.get("id"),
        username: r.get("username"),
        display_name: r.get("display_name"),
        role: r.get("role"),
        project_ids: pids,
        disabled: disabled != 0,
        created_at: r.get("created_at"),
        last_login_at: r.get("last_login_at"),
    }
}

fn row_evidence(r: &PgRow) -> EvidenceRecord {
    let sz: i64 = r.get("size_bytes");
    EvidenceRecord {
        id: r.get("id"),
        audit_id: r.get("audit_id"),
        project_id: r.get("project_id"),
        backend: r.get("backend"),
        object_key: r.get("object_key"),
        content_type: r.get("content_type"),
        size_bytes: sz.max(0) as u64,
        mode: r.get("mode"),
        created_at: r.get("created_at"),
        expires_at: r.get("expires_at"),
    }
}

pub(crate) async fn check_hash_lists_for_project(
    pool: &PgPool,
    sha256: &str,
    dhash: Option<u64>,
    media_type: &str,
    profile: &str,
    max_dhash_distance: u32,
    project_id: i64,
) -> Result<Option<HashListMatch>, NsfwError> {
    let now = now_unix_secs();
    if let Some(row) = sqlx::query(
        r#"SELECT id, kind, sha256, dhash, media_type, profile, reason, source, created_at, expires_at
           FROM hash_lists
           WHERE sha256 = $1
             AND (project_id = $5 OR project_id = 0)
             AND (expires_at IS NULL OR expires_at > $2)
             AND (media_type = 'any' OR media_type = $3)
             AND (profile = '*' OR profile = $4)
           ORDER BY CASE kind WHEN 'block' THEN 0 ELSE 1 END, id DESC
           LIMIT 1"#,
    )
    .bind(sha256)
    .bind(now)
    .bind(media_type)
    .bind(profile)
    .bind(project_id)
    .fetch_optional(pool)
    .await
    .map_err(db_err)?
    {
        return Ok(Some(HashListMatch {
            entry: row_list_entry(&row),
            match_mode: "sha256".into(),
            distance: 0,
        }));
    }

    if let Some(target_h) = dhash {
        let ones = target_h.count_ones();
        if ones <= 2 || ones >= 62 {
            return Ok(None);
        }
        let rows = sqlx::query(
            r#"SELECT id, kind, sha256, dhash, media_type, profile, reason, source, created_at, expires_at
               FROM hash_lists
               WHERE dhash IS NOT NULL
                 AND (project_id = $4 OR project_id = 0)
                 AND (expires_at IS NULL OR expires_at > $1)
                 AND (media_type = 'any' OR media_type = $2)
                 AND (profile = '*' OR profile = $3)"#,
        )
        .bind(now)
        .bind(media_type)
        .bind(profile)
        .bind(project_id)
        .fetch_all(pool)
        .await
        .map_err(db_err)?;

        let mut best: Option<HashListMatch> = None;
        for row in &rows {
            let entry = row_list_entry(row);
            let Some(ref hex) = entry.dhash else { continue };
            let Some(candidate) = dhash_from_hex(hex) else { continue };
            let c_ones = candidate.count_ones();
            if c_ones <= 2 || c_ones >= 62 {
                continue;
            }
            let dist = hamming_distance(target_h, candidate);
            if dist <= max_dhash_distance {
                let replace = match &best {
                    None => true,
                    Some(b) => {
                        if entry.kind == "block" && b.entry.kind != "block" {
                            true
                        } else if entry.kind != "block" && b.entry.kind == "block" {
                            false
                        } else {
                            dist < b.distance
                        }
                    }
                };
                if replace {
                    best = Some(HashListMatch {
                        entry,
                        match_mode: "dhash".into(),
                        distance: dist,
                    });
                }
            }
        }
        return Ok(best);
    }
    Ok(None)
}

pub(crate) async fn add_list_entry(pool: &PgPool, item: NewListEntry<'_>) -> Result<i64, NsfwError> {
    if item.kind != "block" && item.kind != "white" {
        return Err(NsfwError::ConfigError("kind must be 'block' or 'white'".into()));
    }
    if item.sha256.is_none() && item.dhash.is_none() {
        return Err(NsfwError::ConfigError("sha256 or dhash is required".into()));
    }
    let now = now_unix_secs();
    let row = sqlx::query(
        "INSERT INTO hash_lists (kind, sha256, dhash, media_type, profile, reason, source, created_at, expires_at) \
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9) RETURNING id",
    )
    .bind(item.kind)
    .bind(item.sha256)
    .bind(item.dhash)
    .bind(item.media_type)
    .bind(item.profile)
    .bind(item.reason)
    .bind(item.source)
    .bind(now)
    .bind(item.expires_at)
    .fetch_one(pool)
    .await
    .map_err(db_err)?;
    if let Some(sha) = item.sha256 {
        let _ = sqlx::query("DELETE FROM result_cache WHERE sha256 = $1")
            .bind(sha)
            .execute(pool)
            .await;
    }
    Ok(row.get("id"))
}

pub(crate) async fn delete_list_entry(pool: &PgPool, id: i64) -> Result<bool, NsfwError> {
    let sha: Option<String> = sqlx::query_scalar("SELECT sha256 FROM hash_lists WHERE id = $1")
        .bind(id)
        .fetch_optional(pool)
        .await
        .map_err(db_err)?
        .flatten();
    let n = sqlx::query("DELETE FROM hash_lists WHERE id = $1")
        .bind(id)
        .execute(pool)
        .await
        .map_err(db_err)?
        .rows_affected();
    if let Some(s) = sha {
        let _ = sqlx::query("DELETE FROM result_cache WHERE sha256 = $1")
            .bind(s)
            .execute(pool)
            .await;
    }
    Ok(n > 0)
}

pub(crate) async fn get_cached(pool: &PgPool, cache_key: &str) -> Result<Option<CachedResult>, NsfwError> {
    let now = now_unix_secs();
    let row = sqlx::query(
        "SELECT decision, action, risk_score, stage, payload_json, created_at, expires_at \
         FROM result_cache WHERE cache_key = $1 AND expires_at > $2",
    )
    .bind(cache_key)
    .bind(now)
    .fetch_optional(pool)
    .await
    .map_err(db_err)?;
    Ok(row.map(|r| CachedResult {
        decision: r.get("decision"),
        action: r.get("action"),
        risk_score: r.get("risk_score"),
        stage: r.get("stage"),
        payload_json: r.get("payload_json"),
        created_at: r.get("created_at"),
        expires_at: r.get("expires_at"),
    }))
}

#[allow(clippy::too_many_arguments)]
pub(crate) async fn set_cached(
    pool: &PgPool,
    cache_key: &str,
    sha256: &str,
    profile: &str,
    decision: &str,
    action: &str,
    risk_score: f64,
    stage: &str,
    payload_json: &str,
    ttl_secs: u64,
) -> Result<(), NsfwError> {
    if ttl_secs == 0 {
        return Ok(());
    }
    let now = now_unix_secs();
    let exp = now.saturating_add(ttl_secs as i64);
    sqlx::query(
        "INSERT INTO result_cache (cache_key, sha256, profile, decision, action, risk_score, stage, payload_json, created_at, expires_at) \
         VALUES ($1,$2,$3,$4,$5,$6,$7,$8,$9,$10) \
         ON CONFLICT (cache_key) DO UPDATE SET \
           decision=EXCLUDED.decision, action=EXCLUDED.action, risk_score=EXCLUDED.risk_score, \
           stage=EXCLUDED.stage, payload_json=EXCLUDED.payload_json, created_at=EXCLUDED.created_at, expires_at=EXCLUDED.expires_at",
    )
    .bind(cache_key)
    .bind(sha256)
    .bind(profile)
    .bind(decision)
    .bind(action)
    .bind(risk_score)
    .bind(stage)
    .bind(payload_json)
    .bind(now)
    .bind(exp)
    .execute(pool)
    .await
    .map_err(db_err)?;
    Ok(())
}

pub(crate) async fn insert_audit(pool: &PgPool, entry: NewAuditLog<'_>) -> Result<i64, NsfwError> {
    let now = now_unix_secs();
    let project_id = if entry.project_id > 0 { entry.project_id } else { 1 };
    let actor = if entry.actor.trim().is_empty() { "anonymous" } else { entry.actor };
    let row = sqlx::query(
        "INSERT INTO audit_logs (ts, media_type, sha256, dhash, profile, trust_level, decision, action, l1_decision, risk_score, stage, model, cloud_request_id, summary_json, project_id, actor, evidence_id) \
         VALUES ($1,$2,$3,$4,$5,$6,$7,$8,$9,$10,$11,$12,$13,$14,$15,$16,$17) RETURNING id",
    )
    .bind(now)
    .bind(entry.media_type)
    .bind(entry.sha256)
    .bind(entry.dhash)
    .bind(entry.profile)
    .bind(entry.trust_level)
    .bind(entry.decision)
    .bind(entry.action)
    .bind(entry.l1_decision)
    .bind(entry.risk_score)
    .bind(entry.stage)
    .bind(entry.model)
    .bind(entry.cloud_request_id)
    .bind(entry.summary_json)
    .bind(project_id)
    .bind(actor)
    .bind(entry.evidence_id)
    .fetch_one(pool)
    .await
    .map_err(db_err)?;
    Ok(row.get("id"))
}

pub(crate) async fn count_recent_hash_scoped(
    pool: &PgPool,
    sha256: &str,
    project_id: i64,
    window_secs: i64,
) -> Result<u64, NsfwError> {
    let since = now_unix_secs().saturating_sub(window_secs.max(1));
    let c: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM audit_logs WHERE sha256 = $1 AND project_id = $2 AND ts >= $3",
    )
    .bind(sha256)
    .bind(project_id)
    .bind(since)
    .fetch_one(pool)
    .await
    .map_err(db_err)?;
    Ok(c.max(0) as u64)
}

#[allow(clippy::too_many_arguments)]
pub(crate) async fn enqueue_review_with_sla(
    pool: &PgPool,
    audit_id: Option<i64>,
    media_type: &str,
    sha256: &str,
    dhash: Option<&str>,
    profile: &str,
    trust_level: &str,
    risk_score: f64,
    reason: &str,
    sla_secs: u64,
    timeout_action: &str,
) -> Result<EnqueueReviewOutcome, NsfwError> {
    let now = now_unix_secs();
    let expires_at = (sla_secs > 0).then(|| now.saturating_add(sla_secs as i64));
    let mut tx = pool.begin().await.map_err(db_err)?;
    // Serialize dedup per sha256/media_type/profile within transaction on PostgreSQL.
    if let Some(row) = sqlx::query(
        "SELECT id FROM review_queue WHERE sha256 = $1 AND media_type = $2 AND profile = $3 AND status = 'pending' ORDER BY id DESC LIMIT 1 FOR UPDATE",
    )
    .bind(sha256)
    .bind(media_type)
    .bind(profile)
    .fetch_optional(&mut *tx)
    .await
    .map_err(db_err)?
    {
        let id: i64 = row.get("id");
        let new_count: i64 = sqlx::query_scalar(
            "UPDATE review_queue SET hit_count = hit_count + 1, last_seen_at = $1, risk_score = GREATEST(risk_score, $2), expires_at = COALESCE($3, expires_at) WHERE id = $4 RETURNING hit_count",
        )
        .bind(now)
        .bind(risk_score)
        .bind(expires_at)
        .bind(id)
        .fetch_one(&mut *tx)
        .await
        .map_err(db_err)?;
        tx.commit().await.map_err(db_err)?;
        return Ok(EnqueueReviewOutcome {
            id,
            deduped: true,
            hit_count: new_count.max(1) as u64,
            expires_at,
        });
    }

    let row = sqlx::query(
        "INSERT INTO review_queue (audit_id, ts, media_type, sha256, dhash, profile, trust_level, risk_score, reason, status, hit_count, last_seen_at, expires_at, timeout_action) \
         VALUES ($1,$2,$3,$4,$5,$6,$7,$8,$9,'pending',1,$2,$10,$11) RETURNING id",
    )
    .bind(audit_id)
    .bind(now)
    .bind(media_type)
    .bind(sha256)
    .bind(dhash)
    .bind(profile)
    .bind(trust_level)
    .bind(risk_score)
    .bind(reason)
    .bind(expires_at)
    .bind(timeout_action)
    .fetch_one(&mut *tx)
    .await
    .map_err(db_err)?;
    tx.commit().await.map_err(db_err)?;
    Ok(EnqueueReviewOutcome {
        id: row.get("id"),
        deduped: false,
        hit_count: 1,
        expires_at,
    })
}

pub(crate) async fn resolve_review(
    pool: &PgPool,
    id: i64,
    action: &str,
    add_to_list: bool,
    resolved_by: &str,
    note: Option<&str>,
) -> Result<Option<ReviewQueueItem>, NsfwError> {
    let (new_status, list_kind) = match action {
        "approve" | "pass" => ("approved", "white"),
        "block" | "reject" => ("blocked", "block"),
        _ => return Err(NsfwError::ConfigError("action must be 'approve' or 'block'".into())),
    };
    let now = now_unix_secs();
    let mut tx = pool.begin().await.map_err(db_err)?;
    let row = sqlx::query(
        "SELECT id, audit_id, ts, media_type, sha256, dhash, profile, trust_level, risk_score, reason, status, hit_count, last_seen_at, expires_at, timeout_action, resolved_by, resolved_at, resolution_note, project_id \
         FROM review_queue WHERE id = $1 FOR UPDATE",
    )
    .bind(id)
    .fetch_optional(&mut *tx)
    .await
    .map_err(db_err)?;
    let Some(r) = row else { return Ok(None) };
    let mut item = row_review(&r);
    let project_id: i64 = r.get("project_id");

    sqlx::query(
        "UPDATE review_queue SET status = $1, resolved_by = $2, resolved_at = $3, resolution_note = $4 WHERE id = $5",
    )
    .bind(new_status)
    .bind(resolved_by)
    .bind(now)
    .bind(note)
    .bind(id)
    .execute(&mut *tx)
    .await
    .map_err(db_err)?;

    if add_to_list {
        let reason = note.unwrap_or(if list_kind == "white" {
            "人工复核误杀加白"
        } else {
            "人工复核确认加黑"
        });
        sqlx::query(
            "INSERT INTO hash_lists (kind, sha256, dhash, media_type, profile, reason, source, created_at, project_id) \
             VALUES ($1,$2,$3,$4,$5,$6,'review_resolve',$7,$8)",
        )
        .bind(list_kind)
        .bind(&item.sha256)
        .bind(&item.dhash)
        .bind(&item.media_type)
        .bind(&item.profile)
        .bind(reason)
        .bind(now)
        .bind(project_id)
        .execute(&mut *tx)
        .await
        .map_err(db_err)?;
        let _ = sqlx::query("DELETE FROM result_cache WHERE sha256 = $1")
            .bind(&item.sha256)
            .execute(&mut *tx)
            .await;
    }
    tx.commit().await.map_err(db_err)?;

    item.status = new_status.into();
    item.resolved_by = Some(resolved_by.into());
    item.resolved_at = Some(now);
    item.resolution_note = note.map(str::to_string);
    Ok(Some(item))
}

pub(crate) async fn expire_overdue_reviews(pool: &PgPool) -> Result<usize, NsfwError> {
    let now = now_unix_secs();
    let n = sqlx::query(
        r#"UPDATE review_queue
           SET status = CASE timeout_action
                   WHEN 'auto_approve' THEN 'approved'
                   WHEN 'auto_block' THEN 'blocked'
                   ELSE 'expired'
               END,
               resolved_by = 'sla-timeout',
               resolved_at = $1,
               resolution_note = CASE timeout_action
                   WHEN 'auto_approve' THEN 'SLA 超时自动放行'
                   WHEN 'auto_block' THEN 'SLA 超时自动拦截'
                   ELSE 'SLA 超时归档'
               END
           WHERE status = 'pending' AND expires_at IS NOT NULL AND expires_at <= $1"#,
    )
    .bind(now)
    .execute(pool)
    .await
    .map_err(db_err)?
    .rows_affected();
    Ok(n as usize)
}

pub(crate) async fn prune_expired(pool: &PgPool, retention_days: u64) -> Result<(usize, usize, usize), NsfwError> {
    const PRUNE_BATCH: i64 = 1000;
    const MAX_BATCHES: usize = 50;
    let now = now_unix_secs();
    let mut c_del = 0usize;
    for _ in 0..MAX_BATCHES {
        let n = sqlx::query(
            "DELETE FROM result_cache WHERE cache_key IN (SELECT cache_key FROM result_cache WHERE expires_at <= $1 LIMIT $2)",
        )
        .bind(now)
        .bind(PRUNE_BATCH)
        .execute(pool)
        .await
        .map_err(db_err)?
        .rows_affected() as usize;
        c_del += n;
        if (n as i64) < PRUNE_BATCH {
            break;
        }
    }
    let cutoff = now.saturating_sub((retention_days.max(1) as i64).saturating_mul(86400));
    let mut a_del = 0usize;
    for _ in 0..MAX_BATCHES {
        let n = sqlx::query(
            "DELETE FROM audit_logs WHERE id IN (SELECT id FROM audit_logs WHERE ts < $1 LIMIT $2)",
        )
        .bind(cutoff)
        .bind(PRUNE_BATCH)
        .execute(pool)
        .await
        .map_err(db_err)?
        .rows_affected() as usize;
        a_del += n;
        if (n as i64) < PRUNE_BATCH {
            break;
        }
    }
    let exp = expire_overdue_reviews(pool).await.unwrap_or(0);
    for _ in 0..MAX_BATCHES {
        let n = sqlx::query(
            "DELETE FROM sessions WHERE token_hash IN (SELECT token_hash FROM sessions WHERE expires_at <= $1 LIMIT $2)",
        )
        .bind(now)
        .bind(PRUNE_BATCH)
        .execute(pool)
        .await
        .map(|r| r.rows_affected() as usize)
        .unwrap_or(0);
        if (n as i64) < PRUNE_BATCH {
            break;
        }
    }
    for _ in 0..MAX_BATCHES {
        let n = sqlx::query(
            "DELETE FROM evidence_access_logs WHERE id IN (SELECT id FROM evidence_access_logs WHERE ts < $1 LIMIT $2)",
        )
        .bind(cutoff)
        .bind(PRUNE_BATCH)
        .execute(pool)
        .await
        .map(|r| r.rows_affected() as usize)
        .unwrap_or(0);
        if (n as i64) < PRUNE_BATCH {
            break;
        }
    }
    Ok((c_del, a_del, exp))
}

pub(crate) async fn stats_scoped(pool: &PgPool, allowed: Option<&[i64]>) -> Result<StoreStats, NsfwError> {
    let now = now_unix_secs();
    let cl = project_clause("project_id", allowed);
    let audit_row = sqlx::query(&format!(
        "SELECT COUNT(*)::BIGINT AS total, \
                COALESCE(SUM(CASE WHEN decision='pass' THEN 1 ELSE 0 END), 0)::BIGINT AS pass_c, \
                COALESCE(SUM(CASE WHEN decision='review' THEN 1 ELSE 0 END), 0)::BIGINT AS review_c, \
                COALESCE(SUM(CASE WHEN decision='block' THEN 1 ELSE 0 END), 0)::BIGINT AS block_c \
         FROM audit_logs WHERE {}",
        cl
    ))
    .fetch_one(pool)
    .await;
    let (audit_total, pass_count, review_count, block_count) = match audit_row {
        Ok(r) => (
            r.get::<i64, _>("total").max(0) as u64,
            r.get::<i64, _>("pass_c").max(0) as u64,
            r.get::<i64, _>("review_c").max(0) as u64,
            r.get::<i64, _>("block_c").max(0) as u64,
        ),
        Err(_) => (0, 0, 0, 0),
    };
    let list_row = sqlx::query(&format!(
        "SELECT COALESCE(SUM(CASE WHEN kind='block' THEN 1 ELSE 0 END), 0)::BIGINT AS blk, \
                COALESCE(SUM(CASE WHEN kind='white' THEN 1 ELSE 0 END), 0)::BIGINT AS wht \
         FROM hash_lists WHERE {} AND (expires_at IS NULL OR expires_at > $1)",
        cl
    ))
    .bind(now)
    .fetch_one(pool)
    .await;
    let (blk, wht) = match list_row {
        Ok(r) => (
            r.get::<i64, _>("blk").max(0) as u64,
            r.get::<i64, _>("wht").max(0) as u64,
        ),
        Err(_) => (0, 0),
    };
    let pending_reviews: i64 = sqlx::query_scalar(&format!(
        "SELECT COUNT(*) FROM review_queue WHERE {} AND status='pending'",
        cl
    ))
    .fetch_one(pool)
    .await
    .unwrap_or(0);
    let cache_count: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM result_cache WHERE expires_at > $1")
        .bind(now)
        .fetch_one(pool)
        .await
        .unwrap_or(0);
    Ok(StoreStats {
        audit_total,
        pass_count,
        review_count,
        block_count,
        pending_reviews: pending_reviews.max(0) as u64,
        blacklist_count: blk,
        whitelist_count: wht,
        cache_count: cache_count.max(0) as u64,
    })
}

// ===== Projects & Users & Sessions =====
pub(crate) async fn list_projects(pool: &PgPool, allowed: Option<&[i64]>) -> Result<Vec<ProjectRecord>, NsfwError> {
    let cl = project_clause("id", allowed);
    let rows = sqlx::query(&format!(
        "SELECT id, slug, name, default_profile, evidence_mode, api_key_prefix, retention_days, created_at, updated_at \
         FROM projects WHERE {} ORDER BY id ASC",
        cl
    ))
    .fetch_all(pool)
    .await
    .map_err(db_err)?;
    Ok(rows.iter().map(row_project).collect())
}

pub(crate) async fn get_project(pool: &PgPool, id: i64) -> Result<Option<ProjectRecord>, NsfwError> {
    let row = sqlx::query(
        "SELECT id, slug, name, default_profile, evidence_mode, api_key_prefix, retention_days, created_at, updated_at \
         FROM projects WHERE id = $1",
    )
    .bind(id)
    .fetch_optional(pool)
    .await
    .map_err(db_err)?;
    Ok(row.as_ref().map(row_project))
}

pub(crate) async fn get_project_by_key_hash(pool: &PgPool, key_hash: &str) -> Result<Option<ProjectWithSecret>, NsfwError> {
    let row = sqlx::query(
        "SELECT id, slug, name, default_profile, evidence_mode FROM projects WHERE api_key_hash = $1",
    )
    .bind(key_hash)
    .fetch_optional(pool)
    .await
    .map_err(db_err)?;
    Ok(row.map(|r| ProjectWithSecret {
        id: r.get("id"),
        slug: r.get("slug"),
        name: r.get("name"),
        default_profile: r.get("default_profile"),
        evidence_mode: r.get("evidence_mode"),
    }))
}

#[allow(clippy::too_many_arguments)]
pub(crate) async fn create_project(
    pool: &PgPool,
    slug: &str,
    name: &str,
    default_profile: &str,
    evidence_mode: &str,
    retention_days: u64,
    api_key_hash: Option<&str>,
    api_key_prefix: Option<&str>,
) -> Result<ProjectRecord, NsfwError> {
    if !nsfwrs::valid_pack_name(slug) {
        return Err(NsfwError::ConfigError("slug must match [a-z0-9_-]{1,32}".into()));
    }
    if !matches!(evidence_mode, "none" | "thumb_blur" | "compressed") {
        return Err(NsfwError::ConfigError("evidence_mode must be none, thumb_blur, or compressed".into()));
    }
    let now = now_unix_secs();
    let id: i64 = sqlx::query_scalar(
        "INSERT INTO projects (slug, name, default_profile, evidence_mode, api_key_hash, api_key_prefix, retention_days, created_at, updated_at) \
         VALUES ($1,$2,$3,$4,$5,$6,$7,$8,$8) RETURNING id",
    )
    .bind(slug)
    .bind(name)
    .bind(default_profile)
    .bind(evidence_mode)
    .bind(api_key_hash)
    .bind(api_key_prefix)
    .bind(retention_days.max(1) as i64)
    .bind(now)
    .fetch_one(pool)
    .await
    .map_err(db_err)?;
    Ok(ProjectRecord {
        id,
        slug: slug.into(),
        name: name.into(),
        default_profile: default_profile.into(),
        evidence_mode: evidence_mode.into(),
        api_key_prefix: api_key_prefix.map(str::to_string),
        retention_days: retention_days.max(1),
        created_at: now,
        updated_at: now,
    })
}

pub(crate) async fn update_project(
    pool: &PgPool,
    id: i64,
    name: &str,
    default_profile: &str,
    evidence_mode: &str,
    retention_days: u64,
) -> Result<Option<ProjectRecord>, NsfwError> {
    if !matches!(evidence_mode, "none" | "thumb_blur" | "compressed") {
        return Err(NsfwError::ConfigError("evidence_mode must be none, thumb_blur, or compressed".into()));
    }
    let now = now_unix_secs();
    let n = sqlx::query(
        "UPDATE projects SET name=$1, default_profile=$2, evidence_mode=$3, retention_days=$4, updated_at=$5 WHERE id=$6",
    )
    .bind(name)
    .bind(default_profile)
    .bind(evidence_mode)
    .bind(retention_days.max(1) as i64)
    .bind(now)
    .bind(id)
    .execute(pool)
    .await
    .map_err(db_err)?
    .rows_affected();
    if n == 0 {
        return Ok(None);
    }
    get_project(pool, id).await
}

pub(crate) async fn set_project_api_key(
    pool: &PgPool,
    id: i64,
    api_key_hash: &str,
    api_key_prefix: &str,
) -> Result<bool, NsfwError> {
    let now = now_unix_secs();
    let n = sqlx::query("UPDATE projects SET api_key_hash=$1, api_key_prefix=$2, updated_at=$3 WHERE id=$4")
        .bind(api_key_hash)
        .bind(api_key_prefix)
        .bind(now)
        .bind(id)
        .execute(pool)
        .await
        .map_err(db_err)?
        .rows_affected();
    Ok(n > 0)
}

pub(crate) async fn delete_project(pool: &PgPool, id: i64) -> Result<bool, NsfwError> {
    if id == 1 {
        return Err(NsfwError::ConfigError("不能删除默认项目".into()));
    }
    let n = sqlx::query("DELETE FROM projects WHERE id = $1")
        .bind(id)
        .execute(pool)
        .await
        .map_err(db_err)?
        .rows_affected();
    Ok(n > 0)
}

pub(crate) async fn count_users(pool: &PgPool) -> Result<u64, NsfwError> {
    let c: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM users")
        .fetch_one(pool)
        .await
        .map_err(db_err)?;
    Ok(c.max(0) as u64)
}

pub(crate) async fn create_initial_admin(
    pool: &PgPool,
    username: &str,
    password_hash: &str,
    display_name: &str,
) -> Result<Option<UserRecord>, NsfwError> {
    let uname = username.trim().to_lowercase();
    if uname.len() < 2 || uname.len() > 48 || !uname.chars().all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-' || c == '.') {
        return Err(NsfwError::ConfigError("username must be 2..48 chars [a-z0-9_.-]".into()));
    }
    let now = now_unix_secs();
    let mut tx = pool.begin().await.map_err(db_err)?;
    let _ = sqlx::query("LOCK TABLE users IN EXCLUSIVE MODE").execute(&mut *tx).await;
    let count: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM users")
        .fetch_one(&mut *tx)
        .await
        .map_err(db_err)?;
    if count > 0 {
        return Ok(None);
    }
    let id: i64 = sqlx::query_scalar(
        "INSERT INTO users (username, password_hash, display_name, role, project_ids_json, disabled, created_at) \
         VALUES ($1,$2,$3,'admin','[]',0,$4) RETURNING id",
    )
    .bind(&uname)
    .bind(password_hash)
    .bind(display_name)
    .bind(now)
    .fetch_one(&mut *tx)
    .await
    .map_err(db_err)?;
    tx.commit().await.map_err(db_err)?;
    Ok(Some(UserRecord {
        id,
        username: uname,
        display_name: display_name.into(),
        role: "admin".into(),
        project_ids: Vec::new(),
        disabled: false,
        created_at: now,
        last_login_at: None,
    }))
}

pub(crate) async fn create_user(
    pool: &PgPool,
    username: &str,
    password_hash: &str,
    display_name: &str,
    role: &str,
    project_ids: &[i64],
) -> Result<UserRecord, NsfwError> {
    if !matches!(role, "admin" | "reviewer" | "viewer") {
        return Err(NsfwError::ConfigError("role must be admin, reviewer, or viewer".into()));
    }
    let uname = username.trim().to_lowercase();
    if uname.len() < 2 || uname.len() > 48 || !uname.chars().all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-' || c == '.') {
        return Err(NsfwError::ConfigError("username must be 2..48 chars [a-z0-9_.-]".into()));
    }
    let now = now_unix_secs();
    let pids_json = serde_json::to_string(project_ids).unwrap_or_else(|_| "[]".into());
    let id: i64 = sqlx::query_scalar(
        "INSERT INTO users (username, password_hash, display_name, role, project_ids_json, disabled, created_at) \
         VALUES ($1,$2,$3,$4,$5,0,$6) RETURNING id",
    )
    .bind(&uname)
    .bind(password_hash)
    .bind(display_name)
    .bind(role)
    .bind(&pids_json)
    .bind(now)
    .fetch_one(pool)
    .await
    .map_err(db_err)?;
    Ok(UserRecord {
        id,
        username: uname,
        display_name: display_name.into(),
        role: role.into(),
        project_ids: project_ids.to_vec(),
        disabled: false,
        created_at: now,
        last_login_at: None,
    })
}

pub(crate) async fn get_user_for_login(pool: &PgPool, username: &str) -> Result<Option<UserAuthRow>, NsfwError> {
    let uname = username.trim().to_lowercase();
    let row = sqlx::query(
        "SELECT id, username, password_hash, display_name, role, project_ids_json, disabled, created_at, last_login_at \
         FROM users WHERE username = $1",
    )
    .bind(uname)
    .fetch_optional(pool)
    .await
    .map_err(db_err)?;
    Ok(row.map(|r| UserAuthRow {
        password_hash: r.get("password_hash"),
        user: row_user(&r),
    }))
}

pub(crate) async fn list_users(pool: &PgPool) -> Result<Vec<UserRecord>, NsfwError> {
    let rows = sqlx::query(
        "SELECT id, username, display_name, role, project_ids_json, disabled, created_at, last_login_at \
         FROM users ORDER BY id ASC",
    )
    .fetch_all(pool)
    .await
    .map_err(db_err)?;
    Ok(rows.iter().map(row_user).collect())
}

pub(crate) async fn update_user(
    pool: &PgPool,
    id: i64,
    display_name: &str,
    role: &str,
    project_ids: &[i64],
    disabled: bool,
    new_password_hash: Option<&str>,
) -> Result<Option<UserRecord>, NsfwError> {
    let pids_json = serde_json::to_string(project_ids).unwrap_or_else(|_| "[]".into());
    let n = if let Some(pw) = new_password_hash {
        sqlx::query(
            "UPDATE users SET display_name=$1, role=$2, project_ids_json=$3, disabled=$4, password_hash=$5 WHERE id=$6",
        )
        .bind(display_name)
        .bind(role)
        .bind(&pids_json)
        .bind(if disabled { 1i32 } else { 0i32 })
        .bind(pw)
        .bind(id)
        .execute(pool)
        .await
        .map_err(db_err)?
        .rows_affected()
    } else {
        sqlx::query(
            "UPDATE users SET display_name=$1, role=$2, project_ids_json=$3, disabled=$4 WHERE id=$5",
        )
        .bind(display_name)
        .bind(role)
        .bind(&pids_json)
        .bind(if disabled { 1i32 } else { 0i32 })
        .bind(id)
        .execute(pool)
        .await
        .map_err(db_err)?
        .rows_affected()
    };
    if n == 0 {
        return Ok(None);
    }
    if disabled {
        let _ = sqlx::query("DELETE FROM sessions WHERE user_id = $1")
            .bind(id)
            .execute(pool)
            .await;
    }
    let row = sqlx::query(
        "SELECT id, username, display_name, role, project_ids_json, disabled, created_at, last_login_at FROM users WHERE id=$1",
    )
    .bind(id)
    .fetch_optional(pool)
    .await
    .map_err(db_err)?;
    Ok(row.as_ref().map(row_user))
}

pub(crate) async fn delete_user(pool: &PgPool, id: i64) -> Result<bool, NsfwError> {
    let _ = sqlx::query("DELETE FROM sessions WHERE user_id = $1")
        .bind(id)
        .execute(pool)
        .await;
    let n = sqlx::query("DELETE FROM users WHERE id = $1")
        .bind(id)
        .execute(pool)
        .await
        .map_err(db_err)?
        .rows_affected();
    Ok(n > 0)
}

pub(crate) async fn create_session(pool: &PgPool, token_hash: &str, user_id: i64, ttl_secs: i64) -> Result<(), NsfwError> {
    let now = now_unix_secs();
    let exp = now.saturating_add(ttl_secs.max(60));
    sqlx::query(
        "INSERT INTO sessions (token_hash, user_id, expires_at, created_at) VALUES ($1,$2,$3,$4) \
         ON CONFLICT (token_hash) DO UPDATE SET user_id=EXCLUDED.user_id, expires_at=EXCLUDED.expires_at",
    )
    .bind(token_hash)
    .bind(user_id)
    .bind(exp)
    .bind(now)
    .execute(pool)
    .await
    .map_err(db_err)?;
    let _ = sqlx::query("UPDATE users SET last_login_at=$1 WHERE id=$2")
        .bind(now)
        .bind(user_id)
        .execute(pool)
        .await;
    Ok(())
}

pub(crate) async fn get_session_user(pool: &PgPool, token_hash: &str) -> Result<Option<UserRecord>, NsfwError> {
    let now = now_unix_secs();
    let row = sqlx::query(
        "SELECT u.id, u.username, u.display_name, u.role, u.project_ids_json, u.disabled, u.created_at, u.last_login_at \
         FROM sessions s JOIN users u ON s.user_id = u.id \
         WHERE s.token_hash = $1 AND s.expires_at > $2 AND u.disabled = 0",
    )
    .bind(token_hash)
    .bind(now)
    .fetch_optional(pool)
    .await
    .map_err(db_err)?;
    Ok(row.as_ref().map(row_user))
}

pub(crate) async fn delete_session(pool: &PgPool, token_hash: &str) -> Result<(), NsfwError> {
    let _ = sqlx::query("DELETE FROM sessions WHERE token_hash = $1")
        .bind(token_hash)
        .execute(pool)
        .await;
    Ok(())
}

// ===== Evidence =====
#[allow(clippy::too_many_arguments)]
pub(crate) async fn insert_evidence(
    pool: &PgPool,
    audit_id: i64,
    project_id: i64,
    backend: &str,
    object_key: &str,
    content_type: &str,
    size_bytes: u64,
    mode: &str,
    ttl_secs: u64,
) -> Result<i64, NsfwError> {
    let now = now_unix_secs();
    let exp = now.saturating_add(ttl_secs.max(60) as i64);
    let id: i64 = sqlx::query_scalar(
        "INSERT INTO evidence_records (audit_id, project_id, backend, object_key, content_type, size_bytes, mode, created_at, expires_at) \
         VALUES ($1,$2,$3,$4,$5,$6,$7,$8,$9) RETURNING id",
    )
    .bind(audit_id)
    .bind(project_id)
    .bind(backend)
    .bind(object_key)
    .bind(content_type)
    .bind(size_bytes as i64)
    .bind(mode)
    .bind(now)
    .bind(exp)
    .fetch_one(pool)
    .await
    .map_err(db_err)?;
    let _ = sqlx::query("UPDATE audit_logs SET evidence_id = $1 WHERE id = $2")
        .bind(id)
        .bind(audit_id)
        .execute(pool)
        .await;
    Ok(id)
}

pub(crate) async fn get_evidence_by_audit(pool: &PgPool, audit_id: i64) -> Result<Option<EvidenceRecord>, NsfwError> {
    let row = sqlx::query(
        "SELECT e.id, e.audit_id, e.project_id, e.backend, e.object_key, e.content_type, e.size_bytes, e.mode, e.created_at, e.expires_at \
         FROM evidence_records e \
         WHERE e.audit_id = $1 OR e.id = (SELECT a.evidence_id FROM audit_logs a WHERE a.id = $1) \
         ORDER BY e.id DESC LIMIT 1",
    )
    .bind(audit_id)
    .fetch_optional(pool)
    .await
    .map_err(db_err)?;
    Ok(row.as_ref().map(row_evidence))
}

pub(crate) async fn delete_evidence_record(pool: &PgPool, id: i64) -> Result<(), NsfwError> {
    let _ = sqlx::query("UPDATE audit_logs SET evidence_id = NULL WHERE evidence_id = $1")
        .bind(id)
        .execute(pool)
        .await;
    let _ = sqlx::query("DELETE FROM evidence_records WHERE id = $1")
        .bind(id)
        .execute(pool)
        .await;
    Ok(())
}

pub(crate) async fn take_expired_evidence(pool: &PgPool) -> Result<Vec<EvidenceRecord>, NsfwError> {
    let now = now_unix_secs();
    let rows = sqlx::query(
        "SELECT id, audit_id, project_id, backend, object_key, content_type, size_bytes, mode, created_at, expires_at \
         FROM evidence_records WHERE expires_at <= $1 LIMIT 200",
    )
    .bind(now)
    .fetch_all(pool)
    .await
    .map_err(db_err)?;
    Ok(rows.iter().map(row_evidence).collect())
}

pub(crate) async fn log_evidence_access(
    pool: &PgPool,
    evidence_id: i64,
    audit_id: i64,
    project_id: i64,
    actor: &str,
    action: &str,
) -> Result<(), NsfwError> {
    let now = now_unix_secs();
    sqlx::query(
        "INSERT INTO evidence_access_logs (evidence_id, audit_id, project_id, actor, action, ts) VALUES ($1,$2,$3,$4,$5,$6)",
    )
    .bind(evidence_id)
    .bind(audit_id)
    .bind(project_id)
    .bind(actor)
    .bind(action)
    .bind(now)
    .execute(pool)
    .await
    .map_err(db_err)?;
    Ok(())
}

pub(crate) async fn list_evidence_access_logs(
    pool: &PgPool,
    allowed: Option<&[i64]>,
    limit: usize,
    offset: usize,
) -> Result<Vec<EvidenceAccessLog>, NsfwError> {
    let cl = project_clause("project_id", allowed);
    let rows = sqlx::query(&format!(
        "SELECT id, evidence_id, audit_id, project_id, actor, action, ts FROM evidence_access_logs WHERE {} ORDER BY id DESC LIMIT $1 OFFSET $2",
        cl
    ))
    .bind(limit.clamp(1, 500) as i64)
    .bind(offset as i64)
    .fetch_all(pool)
    .await
    .map_err(db_err)?;
    Ok(rows
        .iter()
        .map(|r| EvidenceAccessLog {
            id: r.get("id"),
            evidence_id: r.get("evidence_id"),
            audit_id: r.get("audit_id"),
            project_id: r.get("project_id"),
            actor: r.get("actor"),
            action: r.get("action"),
            ts: r.get("ts"),
        })
        .collect())
}

pub(crate) async fn count_evidence_access_logs(pool: &PgPool, allowed: Option<&[i64]>) -> Result<u64, NsfwError> {
    let cl = project_clause("project_id", allowed);
    let c: i64 = sqlx::query_scalar(&format!("SELECT COUNT(*) FROM evidence_access_logs WHERE {}", cl))
        .fetch_one(pool)
        .await
        .map_err(db_err)?;
    Ok(c.max(0) as u64)
}

// ===== Tagging & Scoped Queries =====
pub(crate) async fn tag_review_project(pool: &PgPool, review_id: i64, project_id: i64) {
    let _ = sqlx::query("UPDATE review_queue SET project_id=$1 WHERE id=$2")
        .bind(project_id)
        .bind(review_id)
        .execute(pool)
        .await;
}

pub(crate) async fn tag_list_project(pool: &PgPool, list_id: i64, project_id: i64) {
    let _ = sqlx::query("UPDATE hash_lists SET project_id=$1 WHERE id=$2")
        .bind(project_id)
        .bind(list_id)
        .execute(pool)
        .await;
}

pub(crate) async fn query_audit_scoped(
    pool: &PgPool,
    f: &AuditFilter,
    allowed: Option<&[i64]>,
) -> Result<Vec<(AuditLogEntry, i64, String, Option<i64>)>, NsfwError> {
    let cl = project_clause("project_id", allowed);
    let stage_pat = f.stage.as_deref().map(|s| format!("%{}%", s.to_lowercase()));
    let has_ev = f.has_evidence.map(|b| if b { 1i32 } else { 0i32 });
    let q_trimmed = f.q.as_deref().map(str::trim).filter(|s| !s.is_empty());
    let (q_id, q_sha, q_pat): (Option<i64>, Option<String>, Option<String>) = match q_trimmed {
        Some(s) if s.starts_with('#') && s.len() > 1 && s[1..].chars().all(|c| c.is_ascii_digit()) => {
            (s[1..].parse::<i64>().ok(), None, None)
        }
        Some(s) if s.len() == 64 && s.bytes().all(|b| b.is_ascii_hexdigit()) => {
            (None, Some(s.to_ascii_lowercase()), None)
        }
        Some(s) => (None, None, Some(format!("%{}%", s.to_lowercase()))),
        None => (None, None, None),
    };
    let rows = sqlx::query(&format!(
        "SELECT id, ts, media_type, sha256, dhash, profile, trust_level, decision, action, l1_decision, risk_score, stage, model, cloud_request_id, summary_json, project_id, actor, evidence_id \
         FROM audit_logs \
         WHERE {} \
           AND ($1::TEXT IS NULL OR profile = $1) \
           AND ($2::TEXT IS NULL OR decision = $2) \
           AND ($3::TEXT IS NULL OR media_type = $3) \
           AND ($4::TEXT IS NULL OR LOWER(stage) LIKE $4) \
           AND ($5::BIGINT IS NULL OR ts >= $5) \
           AND ($6::INT IS NULL OR ($6 = 1 AND evidence_id IS NOT NULL) OR ($6 = 0 AND evidence_id IS NULL)) \
           AND ($7::BIGINT IS NULL OR id = $7) \
           AND ($8::TEXT IS NULL OR sha256 = $8) \
           AND ($9::TEXT IS NULL OR LOWER(sha256) LIKE $9 OR LOWER(COALESCE(dhash,'')) LIKE $9 OR LOWER(COALESCE(actor,'')) LIKE $9 OR LOWER(COALESCE(model,'')) LIKE $9 OR LOWER(stage) LIKE $9 OR LOWER(COALESCE(cloud_request_id,'')) LIKE $9 OR LOWER(COALESCE(summary_json,'')) LIKE $9) \
         ORDER BY id DESC LIMIT $10 OFFSET $11",
        cl
    ))
    .bind(f.profile.as_deref())
    .bind(f.decision.as_deref())
    .bind(f.media_type.as_deref())
    .bind(stage_pat.as_deref())
    .bind(f.ts_from)
    .bind(has_ev)
    .bind(q_id)
    .bind(q_sha.as_deref())
    .bind(q_pat.as_deref())
    .bind(f.limit.clamp(1, 500) as i64)
    .bind(f.offset as i64)
    .fetch_all(pool)
    .await
    .map_err(db_err)?;
    Ok(rows
        .iter()
        .map(|r| (row_audit(r), r.get("project_id"), r.get("actor"), r.get("evidence_id")))
        .collect())
}

pub(crate) async fn count_audit_scoped(pool: &PgPool, f: &AuditFilter, allowed: Option<&[i64]>) -> Result<u64, NsfwError> {
    let cl = project_clause("project_id", allowed);
    let stage_pat = f.stage.as_deref().map(|s| format!("%{}%", s.to_lowercase()));
    let has_ev = f.has_evidence.map(|b| if b { 1i32 } else { 0i32 });
    let q_trimmed = f.q.as_deref().map(str::trim).filter(|s| !s.is_empty());
    let (q_id, q_sha, q_pat): (Option<i64>, Option<String>, Option<String>) = match q_trimmed {
        Some(s) if s.starts_with('#') && s.len() > 1 && s[1..].chars().all(|c| c.is_ascii_digit()) => {
            (s[1..].parse::<i64>().ok(), None, None)
        }
        Some(s) if s.len() == 64 && s.bytes().all(|b| b.is_ascii_hexdigit()) => {
            (None, Some(s.to_ascii_lowercase()), None)
        }
        Some(s) => (None, None, Some(format!("%{}%", s.to_lowercase()))),
        None => (None, None, None),
    };
    let c: i64 = sqlx::query_scalar(&format!(
        "SELECT COUNT(*) FROM audit_logs \
         WHERE {} \
           AND ($1::TEXT IS NULL OR profile = $1) \
           AND ($2::TEXT IS NULL OR decision = $2) \
           AND ($3::TEXT IS NULL OR media_type = $3) \
           AND ($4::TEXT IS NULL OR LOWER(stage) LIKE $4) \
           AND ($5::BIGINT IS NULL OR ts >= $5) \
           AND ($6::INT IS NULL OR ($6 = 1 AND evidence_id IS NOT NULL) OR ($6 = 0 AND evidence_id IS NULL)) \
           AND ($7::BIGINT IS NULL OR id = $7) \
           AND ($8::TEXT IS NULL OR sha256 = $8) \
           AND ($9::TEXT IS NULL OR LOWER(sha256) LIKE $9 OR LOWER(COALESCE(dhash,'')) LIKE $9 OR LOWER(COALESCE(actor,'')) LIKE $9 OR LOWER(COALESCE(model,'')) LIKE $9 OR LOWER(stage) LIKE $9 OR LOWER(COALESCE(cloud_request_id,'')) LIKE $9 OR LOWER(COALESCE(summary_json,'')) LIKE $9)",
        cl
    ))
    .bind(f.profile.as_deref())
    .bind(f.decision.as_deref())
    .bind(f.media_type.as_deref())
    .bind(stage_pat.as_deref())
    .bind(f.ts_from)
    .bind(has_ev)
    .bind(q_id)
    .bind(q_sha.as_deref())
    .bind(q_pat.as_deref())
    .fetch_one(pool)
    .await
    .map_err(db_err)?;
    Ok(c.max(0) as u64)
}

pub(crate) async fn list_reviews_scoped(
    pool: &PgPool,
    status: Option<&str>,
    allowed: Option<&[i64]>,
    limit: usize,
    offset: usize,
) -> Result<Vec<(ReviewQueueItem, i64, Option<i64>)>, NsfwError> {
    let _ = expire_overdue_reviews(pool).await;
    let cl = project_clause("r.project_id", allowed);
    let rows = sqlx::query(&format!(
        "SELECT r.id, r.audit_id, r.ts, r.media_type, r.sha256, r.dhash, r.profile, r.trust_level, r.risk_score, r.reason, r.status, r.hit_count, r.last_seen_at, r.expires_at, r.timeout_action, r.resolved_by, r.resolved_at, r.resolution_note, r.project_id, \
                a.evidence_id AS evidence_id \
         FROM review_queue r \
         LEFT JOIN audit_logs a ON a.id = r.audit_id \
         WHERE {} AND ($1::TEXT IS NULL OR r.status = $1) \
         ORDER BY r.last_seen_at DESC, r.id DESC LIMIT $2 OFFSET $3",
        cl
    ))
    .bind(status)
    .bind(limit.clamp(1, 500) as i64)
    .bind(offset as i64)
    .fetch_all(pool)
    .await
    .map_err(db_err)?;
    Ok(rows
        .iter()
        .map(|r| (row_review(r), r.get("project_id"), r.get("evidence_id")))
        .collect())
}

pub(crate) async fn count_reviews_scoped(pool: &PgPool, status: Option<&str>, allowed: Option<&[i64]>) -> Result<u64, NsfwError> {
    let cl = project_clause("project_id", allowed);
    let c: i64 = sqlx::query_scalar(&format!(
        "SELECT COUNT(*) FROM review_queue WHERE {} AND ($1::TEXT IS NULL OR status = $1)",
        cl
    ))
    .bind(status)
    .fetch_one(pool)
    .await
    .map_err(db_err)?;
    Ok(c.max(0) as u64)
}

pub(crate) async fn get_review_project_id(pool: &PgPool, id: i64) -> Result<Option<i64>, NsfwError> {
    sqlx::query_scalar("SELECT project_id FROM review_queue WHERE id = $1")
        .bind(id)
        .fetch_optional(pool)
        .await
        .map_err(db_err)
}

pub(crate) async fn get_list_project_id(pool: &PgPool, id: i64) -> Result<Option<i64>, NsfwError> {
    sqlx::query_scalar("SELECT project_id FROM hash_lists WHERE id = $1")
        .bind(id)
        .fetch_optional(pool)
        .await
        .map_err(db_err)
}

pub(crate) async fn list_entries_scoped(
    pool: &PgPool,
    kind: Option<&str>,
    allowed: Option<&[i64]>,
    limit: usize,
    offset: usize,
) -> Result<Vec<(HashListEntry, i64)>, NsfwError> {
    let cl = project_clause("project_id", allowed);
    let rows = sqlx::query(&format!(
        "SELECT id, kind, sha256, dhash, media_type, profile, reason, source, created_at, expires_at, project_id \
         FROM hash_lists WHERE {} AND ($1::TEXT IS NULL OR kind = $1) ORDER BY id DESC LIMIT $2 OFFSET $3",
        cl
    ))
    .bind(kind)
    .bind(limit.clamp(1, 500) as i64)
    .bind(offset as i64)
    .fetch_all(pool)
    .await
    .map_err(db_err)?;
    Ok(rows
        .iter()
        .map(|r| (row_list_entry(r), r.get("project_id")))
        .collect())
}

pub(crate) async fn count_entries_scoped(pool: &PgPool, kind: Option<&str>, allowed: Option<&[i64]>) -> Result<u64, NsfwError> {
    let cl = project_clause("project_id", allowed);
    let c: i64 = sqlx::query_scalar(&format!(
        "SELECT COUNT(*) FROM hash_lists WHERE {} AND ($1::TEXT IS NULL OR kind = $1)",
        cl
    ))
    .bind(kind)
    .fetch_one(pool)
    .await
    .map_err(db_err)?;
    Ok(c.max(0) as u64)
}

pub(crate) async fn evidence_count_scoped(pool: &PgPool, allowed: Option<&[i64]>) -> u64 {
    let cl = project_clause("project_id", allowed);
    sqlx::query_scalar::<_, i64>(&format!("SELECT COUNT(*) FROM evidence_records WHERE {}", cl))
        .fetch_one(pool)
        .await
        .unwrap_or(0)
        .max(0) as u64
}

pub(crate) async fn dashboard_metrics_scoped(
    pool: &PgPool,
    allowed: Option<&[i64]>,
    days: u32,
    tz_offset_min: i64,
) -> Result<DashboardMetrics, NsfwError> {
    let days = days.clamp(1, 90);
    let tz_secs = tz_offset_min.clamp(-840, 840) * 60;
    let now_ts = now_unix_secs();
    let (bucket_secs, bucket_count): (i64, usize) = if days == 1 { (3600, 24) } else { (86400, days as usize) };
    let end_bucket = ((now_ts + tz_secs).div_euclid(bucket_secs)) * bucket_secs - tz_secs;
    let since_ts = end_bucket - ((bucket_count as i64 - 1) * bucket_secs);
    let cl = project_clause("project_id", allowed);

    let mut series_map: BTreeMap<i64, DashboardBucket> = BTreeMap::new();
    for i in 0..bucket_count {
        let ts = since_ts + (i as i64) * bucket_secs;
        series_map.insert(ts, DashboardBucket { ts, pass: 0, review: 0, block: 0, total: 0 });
    }

    let tot_row = sqlx::query(&format!(
        "SELECT COUNT(*)::BIGINT, COALESCE(SUM(CASE WHEN decision='pass' THEN 1 ELSE 0 END), 0)::BIGINT, COALESCE(SUM(CASE WHEN decision='review' THEN 1 ELSE 0 END), 0)::BIGINT, COALESCE(SUM(CASE WHEN decision='block' THEN 1 ELSE 0 END), 0)::BIGINT, COALESCE(SUM(LEAST(GREATEST(risk_score, 0.0), 1.0)), 0.0) \
         FROM audit_logs WHERE {} AND ts >= $1",
        cl
    ))
    .bind(since_ts)
    .fetch_one(pool)
    .await
    .map_err(db_err)?;
    let window_total = tot_row.get::<i64, _>(0).max(0) as u64;
    let window_pass = tot_row.get::<i64, _>(1).max(0) as u64;
    let window_review = tot_row.get::<i64, _>(2).max(0) as u64;
    let window_block = tot_row.get::<i64, _>(3).max(0) as u64;
    let risk_sum: f64 = tot_row.get(4);

    let bucket_rows = sqlx::query(&format!(
        "SELECT ((((ts + $2) / $3) * $3) - $2)::BIGINT AS bts, decision, COUNT(*)::BIGINT AS cnt \
         FROM audit_logs WHERE {} AND ts >= $1 GROUP BY bts, decision",
        cl
    ))
    .bind(since_ts)
    .bind(tz_secs)
    .bind(bucket_secs)
    .fetch_all(pool)
    .await
    .map_err(db_err)?;
    for r in &bucket_rows {
        let bts: i64 = r.get("bts");
        let dec: String = r.get("decision");
        let cnt = r.get::<i64, _>("cnt").max(0) as u64;
        if let Some(b) = series_map.get_mut(&bts) {
            b.total += cnt;
            match dec.as_str() {
                "pass" => b.pass += cnt,
                "review" => b.review += cnt,
                "block" => b.block += cnt,
                _ => {}
            }
        }
    }

    let mod_rows = sqlx::query(&format!(
        "SELECT media_type, COUNT(*)::BIGINT AS cnt FROM audit_logs WHERE {} AND ts >= $1 GROUP BY media_type ORDER BY cnt DESC, media_type ASC",
        cl
    ))
    .bind(since_ts)
    .fetch_all(pool)
    .await
    .map_err(db_err)?;
    let by_modality: Vec<NamedCount> = mod_rows
        .iter()
        .map(|r| NamedCount { key: r.get("media_type"), count: r.get::<i64, _>("cnt").max(0) as u64 })
        .collect();

    let stage_rows = sqlx::query(&format!(
        "SELECT stage, COUNT(*)::BIGINT AS cnt FROM audit_logs WHERE {} AND ts >= $1 GROUP BY stage ORDER BY cnt DESC, stage ASC LIMIT 8",
        cl
    ))
    .bind(since_ts)
    .fetch_all(pool)
    .await
    .map_err(db_err)?;
    let by_stage: Vec<NamedCount> = stage_rows
        .iter()
        .map(|r| NamedCount { key: r.get("stage"), count: r.get::<i64, _>("cnt").max(0) as u64 })
        .collect();

    let expired_reviews: u64 = sqlx::query_scalar::<_, i64>(&format!(
        "SELECT COUNT(*) FROM review_queue WHERE {} AND status='expired'",
        cl
    ))
    .fetch_one(pool)
    .await
    .unwrap_or(0)
    .max(0) as u64;

    let alert_rows = sqlx::query(&format!(
        "SELECT id, ts, media_type, profile, decision, risk_score, stage, project_id, evidence_id \
         FROM audit_logs WHERE {} AND decision IN ('block', 'review') ORDER BY id DESC LIMIT 6",
        cl
    ))
    .fetch_all(pool)
    .await
    .map_err(db_err)?;
    let recent_alerts = alert_rows
        .iter()
        .map(|r| DashboardAlert {
            id: r.get("id"),
            ts: r.get("ts"),
            media_type: r.get("media_type"),
            profile: r.get("profile"),
            decision: r.get("decision"),
            risk_score: r.get("risk_score"),
            stage: r.get("stage"),
            project_id: r.get("project_id"),
            evidence_id: r.get("evidence_id"),
        })
        .collect();

    Ok(DashboardMetrics {
        days,
        bucket_secs,
        since_ts,
        now_ts,
        window_total,
        window_pass,
        window_review,
        window_block,
        avg_risk: if window_total > 0 { risk_sum / window_total as f64 } else { 0.0 },
        expired_reviews,
        series: series_map.into_values().collect(),
        by_modality,
        by_stage,
        recent_alerts,
    })
}

// ===== Settings & DB-backed Configs =====
pub(crate) async fn get_setting(pool: &PgPool, key: &str) -> Result<Option<String>, NsfwError> {
    sqlx::query_scalar("SELECT value_json FROM system_settings WHERE key = $1")
        .bind(key)
        .fetch_optional(pool)
        .await
        .map_err(db_err)
}

pub(crate) async fn set_setting(pool: &PgPool, key: &str, value_json: &str) -> Result<(), NsfwError> {
    let now = now_unix_secs();
    sqlx::query(
        "INSERT INTO system_settings (key, value_json, updated_at) VALUES ($1,$2,$3) \
         ON CONFLICT (key) DO UPDATE SET value_json=EXCLUDED.value_json, updated_at=EXCLUDED.updated_at",
    )
    .bind(key)
    .bind(value_json)
    .bind(now)
    .execute(pool)
    .await
    .map_err(db_err)?;
    Ok(())
}

pub(crate) async fn get_config_version(pool: &PgPool) -> Result<u64, NsfwError> {
    let v: i64 = sqlx::query_scalar("SELECT version FROM config_meta WHERE id = 1")
        .fetch_one(pool)
        .await
        .unwrap_or(1);
    Ok(v.max(1) as u64)
}

pub(crate) async fn bump_config_version(pool: &PgPool) -> Result<u64, NsfwError> {
    let now = now_unix_secs();
    let v: i64 = sqlx::query_scalar(
        "UPDATE config_meta SET version = version + 1, updated_at = $1 WHERE id = 1 RETURNING version",
    )
    .bind(now)
    .fetch_one(pool)
    .await
    .map_err(db_err)?;
    Ok(v.max(1) as u64)
}

pub(crate) async fn list_db_profiles(pool: &PgPool) -> Result<Vec<String>, NsfwError> {
    sqlx::query_scalar("SELECT payload_json FROM policy_profiles ORDER BY name ASC")
        .fetch_all(pool)
        .await
        .map_err(db_err)
}

pub(crate) async fn upsert_db_profile(pool: &PgPool, name: &str, payload_json: &str) -> Result<(), NsfwError> {
    let now = now_unix_secs();
    sqlx::query(
        "INSERT INTO policy_profiles (name, payload_json, updated_at) VALUES ($1,$2,$3) \
         ON CONFLICT (name) DO UPDATE SET payload_json=EXCLUDED.payload_json, updated_at=EXCLUDED.updated_at",
    )
    .bind(name)
    .bind(payload_json)
    .bind(now)
    .execute(pool)
    .await
    .map_err(db_err)?;
    Ok(())
}

pub(crate) async fn delete_db_profile(pool: &PgPool, name: &str) -> Result<bool, NsfwError> {
    let n = sqlx::query("DELETE FROM policy_profiles WHERE name = $1")
        .bind(name)
        .execute(pool)
        .await
        .map_err(db_err)?
        .rows_affected();
    Ok(n > 0)
}

pub(crate) async fn list_db_wordlists(pool: &PgPool) -> Result<Vec<(String, String, String, String)>, NsfwError> {
    let rows = sqlx::query("SELECT name, block_json, review_json, white_json FROM wordlist_packs ORDER BY name ASC")
        .fetch_all(pool)
        .await
        .map_err(db_err)?;
    Ok(rows
        .iter()
        .map(|r| (r.get("name"), r.get("block_json"), r.get("review_json"), r.get("white_json")))
        .collect())
}

pub(crate) async fn upsert_db_wordlist(
    pool: &PgPool,
    name: &str,
    block_json: &str,
    review_json: &str,
    white_json: &str,
) -> Result<(), NsfwError> {
    let now = now_unix_secs();
    sqlx::query(
        "INSERT INTO wordlist_packs (name, block_json, review_json, white_json, updated_at) VALUES ($1,$2,$3,$4,$5) \
         ON CONFLICT (name) DO UPDATE SET block_json=EXCLUDED.block_json, review_json=EXCLUDED.review_json, white_json=EXCLUDED.white_json, updated_at=EXCLUDED.updated_at",
    )
    .bind(name)
    .bind(block_json)
    .bind(review_json)
    .bind(white_json)
    .bind(now)
    .execute(pool)
    .await
    .map_err(db_err)?;
    Ok(())
}

pub(crate) async fn delete_db_wordlist(pool: &PgPool, name: &str) -> Result<bool, NsfwError> {
    let n = sqlx::query("DELETE FROM wordlist_packs WHERE name = $1")
        .bind(name)
        .execute(pool)
        .await
        .map_err(db_err)?
        .rows_affected();
    Ok(n > 0)
}
