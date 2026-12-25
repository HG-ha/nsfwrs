use rusqlite::{params, Connection, OptionalExtension};
use serde::{Deserialize, Serialize};

use crate::error::NsfwError;
use crate::store::{now_unix_secs, AuditFilter, AuditLogEntry, HashListEntry, ModerationStore, ReviewQueueItem, StoreStats};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DashboardBucket {
    pub ts: i64,
    pub pass: u64,
    pub review: u64,
    pub block: u64,
    pub total: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct NamedCount {
    pub key: String,
    pub count: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DashboardAlert {
    pub id: i64,
    pub ts: i64,
    pub media_type: String,
    pub profile: String,
    pub decision: String,
    pub risk_score: f64,
    pub stage: String,
    pub project_id: i64,
    pub evidence_id: Option<i64>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DashboardMetrics {
    pub days: u32,
    pub bucket_secs: i64,
    pub since_ts: i64,
    pub now_ts: i64,
    pub window_total: u64,
    pub window_pass: u64,
    pub window_review: u64,
    pub window_block: u64,
    pub avg_risk: f64,
    pub expired_reviews: u64,
    pub series: Vec<DashboardBucket>,
    pub by_modality: Vec<NamedCount>,
    pub by_stage: Vec<NamedCount>,
    pub recent_alerts: Vec<DashboardAlert>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ProjectRecord {
    pub id: i64,
    pub slug: String,
    pub name: String,
    pub default_profile: String,
    pub evidence_mode: String, // "none" | "thumb_blur" | "compressed"
    pub api_key_prefix: Option<String>,
    pub retention_days: u64,
    pub created_at: i64,
    pub updated_at: i64,
}

#[derive(Debug, Clone)]
pub struct ProjectWithSecret {
    pub id: i64,
    pub slug: String,
    pub name: String,
    pub default_profile: String,
    pub evidence_mode: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct UserRecord {
    pub id: i64,
    pub username: String,
    pub display_name: String,
    pub role: String, // "admin" | "reviewer" | "viewer"
    pub project_ids: Vec<i64>,
    pub disabled: bool,
    pub created_at: i64,
    pub last_login_at: Option<i64>,
}

#[derive(Debug, Clone)]
pub struct UserAuthRow {
    pub user: UserRecord,
    pub password_hash: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct EvidenceRecord {
    pub id: i64,
    pub audit_id: i64,
    pub project_id: i64,
    pub backend: String, // "local" | "s3"
    pub object_key: String,
    pub content_type: String,
    pub size_bytes: u64,
    pub mode: String, // "thumb_blur" | "compressed"
    pub created_at: i64,
    pub expires_at: Option<i64>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct EvidenceAccessLog {
    pub id: i64,
    pub ts: i64,
    pub evidence_id: i64,
    pub audit_id: i64,
    pub project_id: i64,
    pub actor: String,
    pub action: String, // "view" | "delete"
}

pub(crate) fn init_platform_tables(conn: &Connection) -> Result<(), NsfwError> {
    conn.execute_batch(
        r#"
        CREATE TABLE IF NOT EXISTS projects (
            id INTEGER PRIMARY KEY AUTOINCREMENT,
            slug TEXT NOT NULL UNIQUE,
            name TEXT NOT NULL,
            default_profile TEXT NOT NULL DEFAULT 'default',
            evidence_mode TEXT NOT NULL DEFAULT 'thumb_blur' CHECK(evidence_mode IN ('none', 'thumb_blur', 'compressed')),
            api_key_hash TEXT,
            api_key_prefix TEXT,
            retention_days INTEGER NOT NULL DEFAULT 180,
            created_at INTEGER NOT NULL,
            updated_at INTEGER NOT NULL
        );

        CREATE TABLE IF NOT EXISTS users (
            id INTEGER PRIMARY KEY AUTOINCREMENT,
            username TEXT NOT NULL UNIQUE,
            password_hash TEXT NOT NULL,
            display_name TEXT NOT NULL DEFAULT '',
            role TEXT NOT NULL DEFAULT 'viewer' CHECK(role IN ('admin', 'reviewer', 'viewer')),
            project_ids_json TEXT NOT NULL DEFAULT '[]',
            disabled INTEGER NOT NULL DEFAULT 0,
            created_at INTEGER NOT NULL,
            last_login_at INTEGER
        );

        CREATE TABLE IF NOT EXISTS sessions (
            token_hash TEXT PRIMARY KEY,
            user_id INTEGER NOT NULL,
            expires_at INTEGER NOT NULL,
            created_at INTEGER NOT NULL
        );
        CREATE INDEX IF NOT EXISTS idx_sessions_user ON sessions(user_id);

        CREATE TABLE IF NOT EXISTS evidence_records (
            id INTEGER PRIMARY KEY AUTOINCREMENT,
            audit_id INTEGER NOT NULL,
            project_id INTEGER NOT NULL DEFAULT 1,
            backend TEXT NOT NULL CHECK(backend IN ('local', 's3')),
            object_key TEXT NOT NULL,
            content_type TEXT NOT NULL DEFAULT 'image/jpeg',
            size_bytes INTEGER NOT NULL DEFAULT 0,
            mode TEXT NOT NULL DEFAULT 'thumb_blur',
            created_at INTEGER NOT NULL,
            expires_at INTEGER
        );
        CREATE INDEX IF NOT EXISTS idx_evidence_audit ON evidence_records(audit_id);
        CREATE INDEX IF NOT EXISTS idx_evidence_exp ON evidence_records(expires_at);

        CREATE TABLE IF NOT EXISTS evidence_access_logs (
            id INTEGER PRIMARY KEY AUTOINCREMENT,
            ts INTEGER NOT NULL,
            evidence_id INTEGER NOT NULL,
            audit_id INTEGER NOT NULL,
            project_id INTEGER NOT NULL,
            actor TEXT NOT NULL,
            action TEXT NOT NULL
        );
        CREATE INDEX IF NOT EXISTS idx_ev_access_ts ON evidence_access_logs(ts DESC);

        CREATE TABLE IF NOT EXISTS system_settings (
            key TEXT PRIMARY KEY,
            value_json TEXT NOT NULL,
            updated_at INTEGER NOT NULL
        );

        CREATE TABLE IF NOT EXISTS policy_profiles (
            name TEXT PRIMARY KEY,
            payload_json TEXT NOT NULL,
            updated_at INTEGER NOT NULL
        );

        CREATE TABLE IF NOT EXISTS wordlist_packs (
            name TEXT PRIMARY KEY,
            block_json TEXT NOT NULL,
            review_json TEXT NOT NULL,
            white_json TEXT NOT NULL,
            updated_at INTEGER NOT NULL
        );

        CREATE TABLE IF NOT EXISTS config_meta (
            id INTEGER PRIMARY KEY CHECK (id = 1),
            version INTEGER NOT NULL DEFAULT 1,
            updated_at INTEGER NOT NULL
        );
        "#,
    )
    .map_err(|e| NsfwError::DbError(e.to_string()))?;

    // Seed built-in default project (id=1).
    let now = now_unix_secs();
    conn.execute(
        r#"
        INSERT OR IGNORE INTO projects (id, slug, name, default_profile, evidence_mode, retention_days, created_at, updated_at)
        VALUES (1, 'default', '默认项目', 'default', 'thumb_blur', 180, ?1, ?1)
        "#,
        params![now],
    )
    .map_err(|e| NsfwError::DbError(e.to_string()))?;

    conn.execute(
        "INSERT OR IGNORE INTO config_meta (id, version, updated_at) VALUES (1, 1, ?1)",
        params![now],
    )
    .map_err(|e| NsfwError::DbError(e.to_string()))?;

    // Safely migrate multi-tenant & evidence columns on existing tables.
    ensure_column(conn, "audit_logs", "project_id", "INTEGER NOT NULL DEFAULT 1")?;
    ensure_column(conn, "audit_logs", "actor", "TEXT NOT NULL DEFAULT 'anonymous'")?;
    ensure_column(conn, "audit_logs", "evidence_id", "INTEGER")?;
    ensure_column(conn, "review_queue", "project_id", "INTEGER NOT NULL DEFAULT 1")?;
    ensure_column(conn, "hash_lists", "project_id", "INTEGER NOT NULL DEFAULT 1")?;

    let _ = conn.execute("CREATE INDEX IF NOT EXISTS idx_audit_proj_id ON audit_logs(project_id, id DESC)", []);
    let _ = conn.execute("CREATE INDEX IF NOT EXISTS idx_audit_proj_ts ON audit_logs(project_id, ts DESC)", []);
    let _ = conn.execute("CREATE INDEX IF NOT EXISTS idx_audit_evidence_id ON audit_logs(evidence_id)", []);
    let _ = conn.execute("CREATE INDEX IF NOT EXISTS idx_review_proj_id ON review_queue(project_id, status)", []);
    let _ = conn.execute("CREATE INDEX IF NOT EXISTS idx_sessions_exp ON sessions(expires_at)", []);
    let _ = conn.execute("CREATE INDEX IF NOT EXISTS idx_hash_lists_proj_dhash ON hash_lists(project_id, dhash)", []);
    Ok(())
}

fn ensure_column(conn: &Connection, table: &str, col: &str, ddl: &str) -> Result<(), NsfwError> {
    let mut stmt = conn
        .prepare(&format!("PRAGMA table_info({})", table))
        .map_err(|e| NsfwError::DbError(e.to_string()))?;
    let exists = stmt
        .query_map([], |r| r.get::<_, String>(1))
        .map_err(|e| NsfwError::DbError(e.to_string()))?
        .filter_map(Result::ok)
        .any(|name| name == col);
    if !exists {
        conn.execute(
            &format!("ALTER TABLE {} ADD COLUMN {} {}", table, col, ddl),
            [],
        )
        .map_err(|e| NsfwError::DbError(e.to_string()))?;
    }
    Ok(())
}

fn project_filter_clause(col: &str, allowed: Option<&[i64]>) -> String {
    match allowed {
        None => "1=1".into(),
        Some([]) => "1=0".into(),
        Some(ids) => {
            let list = ids
                .iter()
                .map(|id| id.to_string())
                .collect::<Vec<_>>()
                .join(",");
            format!("{} IN ({})", col, list)
        }
    }
}

impl ModerationStore {
    // ===== Projects =====
    pub fn list_projects(&self, allowed: Option<&[i64]>) -> Result<Vec<ProjectRecord>, NsfwError> {
        let conn = self.conn.lock().map_err(|_| NsfwError::DbError("store lock poisoned".into()))?;
        let clause = project_filter_clause("id", allowed);
        let sql = format!(
            "SELECT id, slug, name, default_profile, evidence_mode, api_key_prefix, retention_days, created_at, updated_at FROM projects WHERE {} ORDER BY id ASC",
            clause
        );
        let mut stmt = conn.prepare(&sql).map_err(|e| NsfwError::DbError(e.to_string()))?;
        let rows = stmt
            .query_map([], row_to_project)
            .map_err(|e| NsfwError::DbError(e.to_string()))?;
        let mut out = Vec::new();
        for r in rows {
            out.push(r.map_err(|e| NsfwError::DbError(e.to_string()))?);
        }
        Ok(out)
    }

    pub fn get_project(&self, id: i64) -> Result<Option<ProjectRecord>, NsfwError> {
        let conn = self.conn.lock().map_err(|_| NsfwError::DbError("store lock poisoned".into()))?;
        conn.query_row(
            "SELECT id, slug, name, default_profile, evidence_mode, api_key_prefix, retention_days, created_at, updated_at FROM projects WHERE id = ?1",
            params![id],
            row_to_project,
        )
        .optional()
        .map_err(|e| NsfwError::DbError(e.to_string()))
    }

    pub fn get_project_by_key_hash(&self, key_hash: &str) -> Result<Option<ProjectWithSecret>, NsfwError> {
        let conn = self.conn.lock().map_err(|_| NsfwError::DbError("store lock poisoned".into()))?;
        conn.query_row(
            "SELECT id, slug, name, default_profile, evidence_mode FROM projects WHERE api_key_hash = ?1",
            params![key_hash],
            |r| {
                Ok(ProjectWithSecret {
                    id: r.get(0)?,
                    slug: r.get(1)?,
                    name: r.get(2)?,
                    default_profile: r.get(3)?,
                    evidence_mode: r.get(4)?,
                })
            },
        )
        .optional()
        .map_err(|e| NsfwError::DbError(e.to_string()))
    }

    #[allow(clippy::too_many_arguments)]
    pub fn create_project(
        &self,
        slug: &str,
        name: &str,
        default_profile: &str,
        evidence_mode: &str,
        retention_days: u64,
        api_key_hash: Option<&str>,
        api_key_prefix: Option<&str>,
    ) -> Result<ProjectRecord, NsfwError> {
        if !crate::text::valid_pack_name(slug) {
            return Err(NsfwError::ConfigError("slug must match [a-z0-9_-]{1,32}".into()));
        }
        validate_evidence_mode(evidence_mode)?;
        let now = now_unix_secs();
        let conn = self.conn.lock().map_err(|_| NsfwError::DbError("store lock poisoned".into()))?;
        conn.execute(
            r#"
            INSERT INTO projects (slug, name, default_profile, evidence_mode, api_key_hash, api_key_prefix, retention_days, created_at, updated_at)
            VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?8)
            "#,
            params![slug, name, default_profile, evidence_mode, api_key_hash, api_key_prefix, retention_days as i64, now],
        )
        .map_err(|e| NsfwError::DbError(e.to_string()))?;
        let id = conn.last_insert_rowid();
        Ok(ProjectRecord {
            id,
            slug: slug.into(),
            name: name.into(),
            default_profile: default_profile.into(),
            evidence_mode: evidence_mode.into(),
            api_key_prefix: api_key_prefix.map(str::to_string),
            retention_days,
            created_at: now,
            updated_at: now,
        })
    }

    pub fn update_project(
        &self,
        id: i64,
        name: &str,
        default_profile: &str,
        evidence_mode: &str,
        retention_days: u64,
    ) -> Result<Option<ProjectRecord>, NsfwError> {
        validate_evidence_mode(evidence_mode)?;
        let now = now_unix_secs();
        let conn = self.conn.lock().map_err(|_| NsfwError::DbError("store lock poisoned".into()))?;
        let changed = conn
            .execute(
                "UPDATE projects SET name = ?1, default_profile = ?2, evidence_mode = ?3, retention_days = ?4, updated_at = ?5 WHERE id = ?6",
                params![name, default_profile, evidence_mode, retention_days as i64, now, id],
            )
            .map_err(|e| NsfwError::DbError(e.to_string()))?;
        if changed == 0 {
            return Ok(None);
        }
        conn.query_row(
            "SELECT id, slug, name, default_profile, evidence_mode, api_key_prefix, retention_days, created_at, updated_at FROM projects WHERE id = ?1",
            params![id],
            row_to_project,
        )
        .optional()
        .map_err(|e| NsfwError::DbError(e.to_string()))
    }

    pub fn set_project_api_key(
        &self,
        id: i64,
        api_key_hash: &str,
        api_key_prefix: &str,
    ) -> Result<bool, NsfwError> {
        let now = now_unix_secs();
        let conn = self.conn.lock().map_err(|_| NsfwError::DbError("store lock poisoned".into()))?;
        let changed = conn
            .execute(
                "UPDATE projects SET api_key_hash = ?1, api_key_prefix = ?2, updated_at = ?3 WHERE id = ?4",
                params![api_key_hash, api_key_prefix, now, id],
            )
            .map_err(|e| NsfwError::DbError(e.to_string()))?;
        Ok(changed > 0)
    }

    pub fn delete_project(&self, id: i64) -> Result<bool, NsfwError> {
        if id == 1 {
            return Err(NsfwError::ConfigError("default project (id=1) cannot be deleted".into()));
        }
        let conn = self.conn.lock().map_err(|_| NsfwError::DbError("store lock poisoned".into()))?;
        let changed = conn
            .execute("DELETE FROM projects WHERE id = ?1", params![id])
            .map_err(|e| NsfwError::DbError(e.to_string()))?;
        Ok(changed > 0)
    }

    // ===== Users & Sessions =====
    pub fn count_users(&self) -> Result<u64, NsfwError> {
        let conn = self.conn.lock().map_err(|_| NsfwError::DbError("store lock poisoned".into()))?;
        let c: i64 = conn
            .query_row("SELECT COUNT(*) FROM users", [], |r| r.get(0))
            .unwrap_or(0);
        Ok(c.max(0) as u64)
    }

    pub fn create_user(
        &self,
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
        let conn = self.conn.lock().map_err(|_| NsfwError::DbError("store lock poisoned".into()))?;
        conn.execute(
            r#"
            INSERT INTO users (username, password_hash, display_name, role, project_ids_json, disabled, created_at)
            VALUES (?1, ?2, ?3, ?4, ?5, 0, ?6)
            "#,
            params![uname, password_hash, display_name, role, pids_json, now],
        )
        .map_err(|e| NsfwError::DbError(e.to_string()))?;
        Ok(UserRecord {
            id: conn.last_insert_rowid(),
            username: uname,
            display_name: display_name.into(),
            role: role.into(),
            project_ids: project_ids.to_vec(),
            disabled: false,
            created_at: now,
            last_login_at: None,
        })
    }

    pub fn get_user_for_login(&self, username: &str) -> Result<Option<UserAuthRow>, NsfwError> {
        let uname = username.trim().to_lowercase();
        let conn = self.conn.lock().map_err(|_| NsfwError::DbError("store lock poisoned".into()))?;
        conn.query_row(
            "SELECT id, username, password_hash, display_name, role, project_ids_json, disabled, created_at, last_login_at FROM users WHERE username = ?1",
            params![uname],
            |r| {
                let pjson: String = r.get(5)?;
                let disabled: i64 = r.get(6)?;
                Ok(UserAuthRow {
                    password_hash: r.get(2)?,
                    user: UserRecord {
                        id: r.get(0)?,
                        username: r.get(1)?,
                        display_name: r.get(3)?,
                        role: r.get(4)?,
                        project_ids: serde_json::from_str(&pjson).unwrap_or_default(),
                        disabled: disabled != 0,
                        created_at: r.get(7)?,
                        last_login_at: r.get(8)?,
                    },
                })
            },
        )
        .optional()
        .map_err(|e| NsfwError::DbError(e.to_string()))
    }

    pub fn list_users(&self) -> Result<Vec<UserRecord>, NsfwError> {
        let conn = self.conn.lock().map_err(|_| NsfwError::DbError("store lock poisoned".into()))?;
        let mut stmt = conn
            .prepare("SELECT id, username, display_name, role, project_ids_json, disabled, created_at, last_login_at FROM users ORDER BY id ASC")
            .map_err(|e| NsfwError::DbError(e.to_string()))?;
        let rows = stmt
            .query_map([], row_to_user)
            .map_err(|e| NsfwError::DbError(e.to_string()))?;
        let mut out = Vec::new();
        for r in rows {
            out.push(r.map_err(|e| NsfwError::DbError(e.to_string()))?);
        }
        Ok(out)
    }

    pub fn update_user(
        &self,
        id: i64,
        display_name: &str,
        role: &str,
        project_ids: &[i64],
        disabled: bool,
        new_password_hash: Option<&str>,
    ) -> Result<Option<UserRecord>, NsfwError> {
        if !matches!(role, "admin" | "reviewer" | "viewer") {
            return Err(NsfwError::ConfigError("role must be admin, reviewer, or viewer".into()));
        }
        let pids_json = serde_json::to_string(project_ids).unwrap_or_else(|_| "[]".into());
        let conn = self.conn.lock().map_err(|_| NsfwError::DbError("store lock poisoned".into()))?;
        let changed = if let Some(pw) = new_password_hash {
            conn.execute(
                "UPDATE users SET display_name = ?1, role = ?2, project_ids_json = ?3, disabled = ?4, password_hash = ?5 WHERE id = ?6",
                params![display_name, role, pids_json, i64::from(disabled), pw, id],
            )
        } else {
            conn.execute(
                "UPDATE users SET display_name = ?1, role = ?2, project_ids_json = ?3, disabled = ?4 WHERE id = ?5",
                params![display_name, role, pids_json, i64::from(disabled), id],
            )
        }
        .map_err(|e| NsfwError::DbError(e.to_string()))?;
        if changed == 0 {
            return Ok(None);
        }
        if disabled {
            let _ = conn.execute("DELETE FROM sessions WHERE user_id = ?1", params![id]);
        }
        conn.query_row(
            "SELECT id, username, display_name, role, project_ids_json, disabled, created_at, last_login_at FROM users WHERE id = ?1",
            params![id],
            row_to_user,
        )
        .optional()
        .map_err(|e| NsfwError::DbError(e.to_string()))
    }

    pub fn delete_user(&self, id: i64) -> Result<bool, NsfwError> {
        let conn = self.conn.lock().map_err(|_| NsfwError::DbError("store lock poisoned".into()))?;
        let _ = conn.execute("DELETE FROM sessions WHERE user_id = ?1", params![id]);
        let changed = conn
            .execute("DELETE FROM users WHERE id = ?1", params![id])
            .map_err(|e| NsfwError::DbError(e.to_string()))?;
        Ok(changed > 0)
    }

    pub fn create_session(&self, token_hash: &str, user_id: i64, ttl_secs: i64) -> Result<(), NsfwError> {
        let now = now_unix_secs();
        let exp = now.saturating_add(ttl_secs);
        let conn = self.conn.lock().map_err(|_| NsfwError::DbError("store lock poisoned".into()))?;
        let _ = conn.execute("UPDATE users SET last_login_at = ?1 WHERE id = ?2", params![now, user_id]);
        conn.execute(
            "INSERT OR REPLACE INTO sessions (token_hash, user_id, expires_at, created_at) VALUES (?1, ?2, ?3, ?4)",
            params![token_hash, user_id, exp, now],
        )
        .map_err(|e| NsfwError::DbError(e.to_string()))?;
        Ok(())
    }

    pub fn get_session_user(&self, token_hash: &str) -> Result<Option<UserRecord>, NsfwError> {
        let now = now_unix_secs();
        let conn = self.conn.lock().map_err(|_| NsfwError::DbError("store lock poisoned".into()))?;
        conn.query_row(
            r#"
            SELECT u.id, u.username, u.display_name, u.role, u.project_ids_json, u.disabled, u.created_at, u.last_login_at
            FROM sessions s
            JOIN users u ON u.id = s.user_id
            WHERE s.token_hash = ?1 AND s.expires_at > ?2 AND u.disabled = 0
            "#,
            params![token_hash, now],
            row_to_user,
        )
        .optional()
        .map_err(|e| NsfwError::DbError(e.to_string()))
    }

    pub fn delete_session(&self, token_hash: &str) -> Result<(), NsfwError> {
        let conn = self.conn.lock().map_err(|_| NsfwError::DbError("store lock poisoned".into()))?;
        let _ = conn.execute("DELETE FROM sessions WHERE token_hash = ?1", params![token_hash]);
        Ok(())
    }

    // ===== Evidence Metadata & Access Logs =====
    #[allow(clippy::too_many_arguments)]
    pub fn insert_evidence(
        &self,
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
        let expires_at = (ttl_secs > 0).then(|| now.saturating_add(ttl_secs as i64));
        let conn = self.conn.lock().map_err(|_| NsfwError::DbError("store lock poisoned".into()))?;
        conn.execute(
            r#"
            INSERT INTO evidence_records (audit_id, project_id, backend, object_key, content_type, size_bytes, mode, created_at, expires_at)
            VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)
            "#,
            params![audit_id, project_id, backend, object_key, content_type, size_bytes as i64, mode, now, expires_at],
        )
        .map_err(|e| NsfwError::DbError(e.to_string()))?;
        let id = conn.last_insert_rowid();
        let _ = conn.execute(
            "UPDATE audit_logs SET evidence_id = ?1 WHERE id = ?2",
            params![id, audit_id],
        );
        Ok(id)
    }

    pub fn link_audit_evidence(&self, audit_id: i64, evidence_id: i64) -> Result<(), NsfwError> {
        let conn = self.conn.lock().map_err(|_| NsfwError::DbError("store lock poisoned".into()))?;
        conn.execute(
            "UPDATE audit_logs SET evidence_id = ?1 WHERE id = ?2",
            params![evidence_id, audit_id],
        )
        .map_err(|e| NsfwError::DbError(e.to_string()))?;
        Ok(())
    }

    pub fn get_evidence_by_audit(&self, audit_id: i64) -> Result<Option<EvidenceRecord>, NsfwError> {
        let conn = self.conn.lock().map_err(|_| NsfwError::DbError("store lock poisoned".into()))?;
        conn.query_row(
            "SELECT e.id, e.audit_id, e.project_id, e.backend, e.object_key, e.content_type, e.size_bytes, e.mode, e.created_at, e.expires_at \
             FROM evidence_records e \
             WHERE e.audit_id = ?1 OR e.id = (SELECT a.evidence_id FROM audit_logs a WHERE a.id = ?1) \
             ORDER BY e.id DESC LIMIT 1",
            params![audit_id],
            row_to_evidence,
        )
        .optional()
        .map_err(|e| NsfwError::DbError(e.to_string()))
    }

    pub fn delete_evidence_record(&self, id: i64) -> Result<(), NsfwError> {
        let conn = self.conn.lock().map_err(|_| NsfwError::DbError("store lock poisoned".into()))?;
        let _ = conn.execute("UPDATE audit_logs SET evidence_id = NULL WHERE evidence_id = ?1", params![id]);
        let _ = conn.execute("DELETE FROM evidence_records WHERE id = ?1", params![id]);
        Ok(())
    }

    pub fn create_initial_admin(
        &self,
        username: &str,
        password_hash: &str,
        display_name: &str,
    ) -> Result<Option<UserRecord>, NsfwError> {
        let uname = username.trim().to_lowercase();
        if uname.len() < 2 || uname.len() > 48 || !uname.chars().all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-' || c == '.') {
            return Err(NsfwError::ConfigError("username must be 2..48 chars [a-z0-9_.-]".into()));
        }
        let now = now_unix_secs();
        let conn = self.conn.lock().map_err(|_| NsfwError::DbError("store lock poisoned".into()))?;
        let tx = conn.unchecked_transaction().map_err(|e| NsfwError::DbError(e.to_string()))?;
        let count: i64 = tx
            .query_row("SELECT COUNT(*) FROM users", [], |r| r.get(0))
            .unwrap_or(0);
        if count > 0 {
            return Ok(None);
        }
        tx.execute(
            r#"
            INSERT INTO users (username, password_hash, display_name, role, project_ids_json, disabled, created_at)
            VALUES (?1, ?2, ?3, 'admin', '[]', 0, ?4)
            "#,
            params![uname, password_hash, display_name, now],
        )
        .map_err(|e| NsfwError::DbError(e.to_string()))?;
        let id = tx.last_insert_rowid();
        tx.commit().map_err(|e| NsfwError::DbError(e.to_string()))?;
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

    pub fn take_expired_evidence(&self) -> Result<Vec<EvidenceRecord>, NsfwError> {
        let now = now_unix_secs();
        let conn = self.conn.lock().map_err(|_| NsfwError::DbError("store lock poisoned".into()))?;
        let mut stmt = conn
            .prepare("SELECT id, audit_id, project_id, backend, object_key, content_type, size_bytes, mode, created_at, expires_at FROM evidence_records WHERE expires_at IS NOT NULL AND expires_at <= ?1 LIMIT 200")
            .map_err(|e| NsfwError::DbError(e.to_string()))?;
        let rows = stmt
            .query_map(params![now], row_to_evidence)
            .map_err(|e| NsfwError::DbError(e.to_string()))?;
        let mut out = Vec::new();
        for r in rows {
            out.push(r.map_err(|e| NsfwError::DbError(e.to_string()))?);
        }
        Ok(out)
    }

    pub fn log_evidence_access(
        &self,
        evidence_id: i64,
        audit_id: i64,
        project_id: i64,
        actor: &str,
        action: &str,
    ) -> Result<(), NsfwError> {
        let now = now_unix_secs();
        let conn = self.conn.lock().map_err(|_| NsfwError::DbError("store lock poisoned".into()))?;
        conn.execute(
            "INSERT INTO evidence_access_logs (ts, evidence_id, audit_id, project_id, actor, action) VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
            params![now, evidence_id, audit_id, project_id, actor, action],
        )
        .map_err(|e| NsfwError::DbError(e.to_string()))?;
        Ok(())
    }

    pub fn list_evidence_access_logs(
        &self,
        allowed: Option<&[i64]>,
        limit: usize,
        offset: usize,
    ) -> Result<Vec<EvidenceAccessLog>, NsfwError> {
        let conn = self.conn.lock().map_err(|_| NsfwError::DbError("store lock poisoned".into()))?;
        let clause = project_filter_clause("project_id", allowed);
        let sql = format!(
            "SELECT id, ts, evidence_id, audit_id, project_id, actor, action FROM evidence_access_logs WHERE {} ORDER BY id DESC LIMIT ?1 OFFSET ?2",
            clause
        );
        let mut stmt = conn.prepare(&sql).map_err(|e| NsfwError::DbError(e.to_string()))?;
        let rows = stmt
            .query_map(params![limit.clamp(1, 500) as i64, offset as i64], |r| {
                Ok(EvidenceAccessLog {
                    id: r.get(0)?,
                    ts: r.get(1)?,
                    evidence_id: r.get(2)?,
                    audit_id: r.get(3)?,
                    project_id: r.get(4)?,
                    actor: r.get(5)?,
                    action: r.get(6)?,
                })
            })
            .map_err(|e| NsfwError::DbError(e.to_string()))?;
        let mut out = Vec::new();
        for r in rows {
            out.push(r.map_err(|e| NsfwError::DbError(e.to_string()))?);
        }
        Ok(out)
    }

    pub fn count_evidence_access_logs(&self, allowed: Option<&[i64]>) -> Result<u64, NsfwError> {
        let conn = self.conn.lock().map_err(|_| NsfwError::DbError("store lock poisoned".into()))?;
        let clause = project_filter_clause("project_id", allowed);
        let sql = format!(
            "SELECT COUNT(*) FROM evidence_access_logs WHERE {}",
            clause
        );
        let total: i64 = conn
            .query_row(&sql, [], |r| r.get(0))
            .map_err(|e| NsfwError::DbError(e.to_string()))?;
        Ok(total.max(0) as u64)
    }

    // ===== Project-scoped tags & queries =====
    pub fn tag_audit_project(&self, audit_id: i64, project_id: i64, actor: &str) {
        if let Ok(conn) = self.conn.lock() {
            let _ = conn.execute(
                "UPDATE audit_logs SET project_id = ?1, actor = ?2 WHERE id = ?3",
                params![project_id, actor, audit_id],
            );
        }
    }

    pub fn tag_review_project(&self, review_id: i64, project_id: i64) {
        if let Ok(conn) = self.conn.lock() {
            let _ = conn.execute(
                "UPDATE review_queue SET project_id = ?1 WHERE id = ?2",
                params![project_id, review_id],
            );
        }
    }

    pub fn tag_list_project(&self, list_id: i64, project_id: i64) {
        if let Ok(conn) = self.conn.lock() {
            let _ = conn.execute(
                "UPDATE hash_lists SET project_id = ?1 WHERE id = ?2",
                params![project_id, list_id],
            );
        }
    }

    pub fn query_audit_scoped(
        &self,
        f: &AuditFilter,
        allowed: Option<&[i64]>,
    ) -> Result<Vec<(AuditLogEntry, i64, String, Option<i64>)>, NsfwError> {
        let conn = self.conn.lock().map_err(|_| NsfwError::DbError("store lock poisoned".into()))?;
        let clause = project_filter_clause("project_id", allowed);
        let stage_pat = f.stage.as_deref().map(|s| format!("%{}%", s.to_lowercase()));
        let has_ev = f.has_evidence.map(|b| if b { 1i64 } else { 0i64 });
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
        let sql = format!(
            r#"
            SELECT id, ts, media_type, sha256, dhash, profile, trust_level, decision, action, l1_decision, risk_score, stage, model, cloud_request_id, summary_json, project_id, actor, evidence_id
            FROM audit_logs
            WHERE {}
              AND (?1 IS NULL OR profile = ?1)
              AND (?2 IS NULL OR decision = ?2)
              AND (?3 IS NULL OR media_type = ?3)
              AND (?4 IS NULL OR LOWER(stage) LIKE ?4)
              AND (?5 IS NULL OR ts >= ?5)
              AND (?6 IS NULL OR (?6 = 1 AND evidence_id IS NOT NULL) OR (?6 = 0 AND evidence_id IS NULL))
              AND (?7 IS NULL OR id = ?7)
              AND (?8 IS NULL OR sha256 = ?8)
              AND (?9 IS NULL OR LOWER(sha256) LIKE ?9 OR LOWER(COALESCE(dhash,'')) LIKE ?9 OR LOWER(COALESCE(actor,'')) LIKE ?9 OR LOWER(COALESCE(model,'')) LIKE ?9 OR LOWER(stage) LIKE ?9 OR LOWER(COALESCE(cloud_request_id,'')) LIKE ?9 OR LOWER(COALESCE(summary_json,'')) LIKE ?9)
            ORDER BY id DESC
            LIMIT ?10 OFFSET ?11
            "#,
            clause
        );
        let mut stmt = conn.prepare(&sql).map_err(|e| NsfwError::DbError(e.to_string()))?;
        let rows = stmt
            .query_map(
                params![
                    f.profile.as_deref(),
                    f.decision.as_deref(),
                    f.media_type.as_deref(),
                    stage_pat.as_deref(),
                    f.ts_from,
                    has_ev,
                    q_id,
                    q_sha.as_deref(),
                    q_pat.as_deref(),
                    f.limit.clamp(1, 500) as i64,
                    f.offset as i64
                ],
                |r| {
                    Ok((
                        AuditLogEntry {
                            id: r.get(0)?,
                            ts: r.get(1)?,
                            media_type: r.get(2)?,
                            sha256: r.get(3)?,
                            dhash: r.get(4)?,
                            profile: r.get(5)?,
                            trust_level: r.get(6)?,
                            decision: r.get(7)?,
                            action: r.get(8)?,
                            l1_decision: r.get(9)?,
                            risk_score: r.get(10)?,
                            stage: r.get(11)?,
                            model: r.get(12)?,
                            cloud_request_id: r.get(13)?,
                            summary_json: r.get(14)?,
                        },
                        r.get::<_, i64>(15)?,
                        r.get::<_, String>(16)?,
                        r.get::<_, Option<i64>>(17)?,
                    ))
                },
            )
            .map_err(|e| NsfwError::DbError(e.to_string()))?;
        let mut out = Vec::new();
        for r in rows {
            out.push(r.map_err(|e| NsfwError::DbError(e.to_string()))?);
        }
        Ok(out)
    }

    pub fn count_audit_scoped(
        &self,
        f: &AuditFilter,
        allowed: Option<&[i64]>,
    ) -> Result<u64, NsfwError> {
        let conn = self.conn.lock().map_err(|_| NsfwError::DbError("store lock poisoned".into()))?;
        let clause = project_filter_clause("project_id", allowed);
        let stage_pat = f.stage.as_deref().map(|s| format!("%{}%", s.to_lowercase()));
        let has_ev = f.has_evidence.map(|b| if b { 1i64 } else { 0i64 });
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
        let sql = format!(
            r#"
            SELECT COUNT(*)
            FROM audit_logs
            WHERE {}
              AND (?1 IS NULL OR profile = ?1)
              AND (?2 IS NULL OR decision = ?2)
              AND (?3 IS NULL OR media_type = ?3)
              AND (?4 IS NULL OR LOWER(stage) LIKE ?4)
              AND (?5 IS NULL OR ts >= ?5)
              AND (?6 IS NULL OR (?6 = 1 AND evidence_id IS NOT NULL) OR (?6 = 0 AND evidence_id IS NULL))
              AND (?7 IS NULL OR id = ?7)
              AND (?8 IS NULL OR sha256 = ?8)
              AND (?9 IS NULL OR LOWER(sha256) LIKE ?9 OR LOWER(COALESCE(dhash,'')) LIKE ?9 OR LOWER(COALESCE(actor,'')) LIKE ?9 OR LOWER(COALESCE(model,'')) LIKE ?9 OR LOWER(stage) LIKE ?9 OR LOWER(COALESCE(cloud_request_id,'')) LIKE ?9 OR LOWER(COALESCE(summary_json,'')) LIKE ?9)
            "#,
            clause
        );
        let total: i64 = conn
            .query_row(
                &sql,
                params![
                    f.profile.as_deref(),
                    f.decision.as_deref(),
                    f.media_type.as_deref(),
                    stage_pat.as_deref(),
                    f.ts_from,
                    has_ev,
                    q_id,
                    q_sha.as_deref(),
                    q_pat.as_deref()
                ],
                |r| r.get(0),
            )
            .map_err(|e| NsfwError::DbError(e.to_string()))?;
        Ok(total.max(0) as u64)
    }

    pub fn list_reviews_scoped(
        &self,
        status: Option<&str>,
        allowed: Option<&[i64]>,
        limit: usize,
        offset: usize,
    ) -> Result<Vec<(ReviewQueueItem, i64, Option<i64>)>, NsfwError> {
        let _ = self.expire_overdue_reviews();
        let conn = self.conn.lock().map_err(|_| NsfwError::DbError("store lock poisoned".into()))?;
        let clause = project_filter_clause("r.project_id", allowed);
        let sql = format!(
            r#"
            SELECT r.id, r.audit_id, r.ts, r.media_type, r.sha256, r.dhash, r.profile, r.trust_level, r.risk_score, r.reason, r.status, r.hit_count, r.last_seen_at, r.expires_at, r.timeout_action, r.resolved_by, r.resolved_at, r.resolution_note, r.project_id, a.evidence_id
            FROM review_queue r
            LEFT JOIN audit_logs a ON a.id = r.audit_id
            WHERE {}
              AND (?1 IS NULL OR r.status = ?1)
            ORDER BY r.last_seen_at DESC, r.id DESC
            LIMIT ?2 OFFSET ?3
            "#,
            clause
        );
        let mut stmt = conn.prepare(&sql).map_err(|e| NsfwError::DbError(e.to_string()))?;
        let rows = stmt
            .query_map(params![status, limit.clamp(1, 500) as i64, offset as i64], |r| {
                let hit_count: i64 = r.get(11)?;
                Ok((
                    ReviewQueueItem {
                        id: r.get(0)?,
                        audit_id: r.get(1)?,
                        ts: r.get(2)?,
                        media_type: r.get(3)?,
                        sha256: r.get(4)?,
                        dhash: r.get(5)?,
                        profile: r.get(6)?,
                        trust_level: r.get(7)?,
                        risk_score: r.get(8)?,
                        reason: r.get(9)?,
                        status: r.get(10)?,
                        hit_count: hit_count.max(1) as u64,
                        last_seen_at: r.get(12)?,
                        expires_at: r.get(13)?,
                        timeout_action: r.get(14)?,
                        resolved_by: r.get(15)?,
                        resolved_at: r.get(16)?,
                        resolution_note: r.get(17)?,
                    },
                    r.get::<_, i64>(18)?,
                    r.get::<_, Option<i64>>(19)?,
                ))
            })
            .map_err(|e| NsfwError::DbError(e.to_string()))?;
        let mut out = Vec::new();
        for r in rows {
            out.push(r.map_err(|e| NsfwError::DbError(e.to_string()))?);
        }
        Ok(out)
    }

    pub fn count_reviews_scoped(
        &self,
        status: Option<&str>,
        allowed: Option<&[i64]>,
    ) -> Result<u64, NsfwError> {
        let conn = self.conn.lock().map_err(|_| NsfwError::DbError("store lock poisoned".into()))?;
        let clause = project_filter_clause("project_id", allowed);
        let sql = format!(
            "SELECT COUNT(*) FROM review_queue WHERE {} AND (?1 IS NULL OR status = ?1)",
            clause
        );
        let total: i64 = conn
            .query_row(&sql, params![status], |r| r.get(0))
            .map_err(|e| NsfwError::DbError(e.to_string()))?;
        Ok(total.max(0) as u64)
    }

    pub fn get_review_project_id(&self, id: i64) -> Result<Option<i64>, NsfwError> {
        let conn = self.conn.lock().map_err(|_| NsfwError::DbError("store lock poisoned".into()))?;
        conn.query_row("SELECT project_id FROM review_queue WHERE id = ?1", params![id], |r| r.get(0))
            .optional()
            .map_err(|e| NsfwError::DbError(e.to_string()))
    }

    pub fn get_list_project_id(&self, id: i64) -> Result<Option<i64>, NsfwError> {
        let conn = self.conn.lock().map_err(|_| NsfwError::DbError("store lock poisoned".into()))?;
        conn.query_row("SELECT project_id FROM hash_lists WHERE id = ?1", params![id], |r| r.get(0))
            .optional()
            .map_err(|e| NsfwError::DbError(e.to_string()))
    }

    pub fn list_entries_scoped(
        &self,
        kind: Option<&str>,
        allowed: Option<&[i64]>,
        limit: usize,
        offset: usize,
    ) -> Result<Vec<(HashListEntry, i64)>, NsfwError> {
        let conn = self.conn.lock().map_err(|_| NsfwError::DbError("store lock poisoned".into()))?;
        let clause = project_filter_clause("project_id", allowed);
        let k = kind.filter(|s| *s == "block" || *s == "white");
        let sql = format!(
            "SELECT id, kind, sha256, dhash, media_type, profile, reason, source, created_at, expires_at, project_id FROM hash_lists WHERE {} AND (?1 IS NULL OR kind = ?1) ORDER BY id DESC LIMIT ?2 OFFSET ?3",
            clause
        );
        let mut stmt = conn.prepare(&sql).map_err(|e| NsfwError::DbError(e.to_string()))?;
        let rows = stmt
            .query_map(params![k, limit.clamp(1, 500) as i64, offset as i64], |r| {
                Ok((
                    HashListEntry {
                        id: r.get(0)?,
                        kind: r.get(1)?,
                        sha256: r.get(2)?,
                        dhash: r.get(3)?,
                        media_type: r.get(4)?,
                        profile: r.get(5)?,
                        reason: r.get(6)?,
                        source: r.get(7)?,
                        created_at: r.get(8)?,
                        expires_at: r.get(9)?,
                    },
                    r.get::<_, i64>(10)?,
                ))
            })
            .map_err(|e| NsfwError::DbError(e.to_string()))?;
        let mut out = Vec::new();
        for r in rows {
            out.push(r.map_err(|e| NsfwError::DbError(e.to_string()))?);
        }
        Ok(out)
    }

    pub fn count_entries_scoped(
        &self,
        kind: Option<&str>,
        allowed: Option<&[i64]>,
    ) -> Result<u64, NsfwError> {
        let conn = self.conn.lock().map_err(|_| NsfwError::DbError("store lock poisoned".into()))?;
        let clause = project_filter_clause("project_id", allowed);
        let k = kind.filter(|s| *s == "block" || *s == "white");
        let sql = format!(
            "SELECT COUNT(*) FROM hash_lists WHERE {} AND (?1 IS NULL OR kind = ?1)",
            clause
        );
        let total: i64 = conn
            .query_row(&sql, params![k], |r| r.get(0))
            .map_err(|e| NsfwError::DbError(e.to_string()))?;
        Ok(total.max(0) as u64)
    }

    pub fn stats_scoped(&self, allowed: Option<&[i64]>) -> Result<StoreStats, NsfwError> {
        let now = now_unix_secs();
        let conn = self.conn.lock().map_err(|_| NsfwError::DbError("store lock poisoned".into()))?;
        let clause = project_filter_clause("project_id", allowed);
        let (audit_total, pass_count, review_count, block_count): (i64, i64, i64, i64) = conn
            .query_row(
                &format!(
                    "SELECT COUNT(*), COALESCE(SUM(CASE WHEN decision='pass' THEN 1 ELSE 0 END), 0), COALESCE(SUM(CASE WHEN decision='review' THEN 1 ELSE 0 END), 0), COALESCE(SUM(CASE WHEN decision='block' THEN 1 ELSE 0 END), 0) FROM audit_logs WHERE {}",
                    clause
                ),
                [],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
            )
            .unwrap_or((0, 0, 0, 0));
        let (blk, wht): (i64, i64) = conn
            .query_row(
                &format!(
                    "SELECT COALESCE(SUM(CASE WHEN kind='block' THEN 1 ELSE 0 END), 0), COALESCE(SUM(CASE WHEN kind='white' THEN 1 ELSE 0 END), 0) FROM hash_lists WHERE {} AND (expires_at IS NULL OR expires_at > ?1)",
                    clause
                ),
                params![now],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .unwrap_or((0, 0));
        let pending_reviews: i64 = conn
            .query_row(
                &format!("SELECT COUNT(*) FROM review_queue WHERE {} AND status='pending'", clause),
                [],
                |r| r.get(0),
            )
            .unwrap_or(0);
        let cache_count: i64 = conn
            .query_row("SELECT COUNT(*) FROM result_cache WHERE expires_at > ?1", params![now], |r| r.get(0))
            .unwrap_or(0);
        Ok(StoreStats {
            audit_total: audit_total.max(0) as u64,
            pass_count: pass_count.max(0) as u64,
            review_count: review_count.max(0) as u64,
            block_count: block_count.max(0) as u64,
            pending_reviews: pending_reviews.max(0) as u64,
            blacklist_count: blk.max(0) as u64,
            whitelist_count: wht.max(0) as u64,
            cache_count: cache_count.max(0) as u64,
        })
    }

    pub fn evidence_count_scoped(&self, allowed: Option<&[i64]>) -> u64 {
        let Ok(conn) = self.conn.lock() else { return 0 };
        let clause = project_filter_clause("project_id", allowed);
        let c: i64 = conn
            .query_row(&format!("SELECT COUNT(*) FROM evidence_records WHERE {}", clause), [], |r| r.get(0))
            .unwrap_or(0);
        c.max(0) as u64
    }

    pub fn dashboard_metrics_scoped(
        &self,
        allowed: Option<&[i64]>,
        days: u32,
        tz_offset_min: i64,
    ) -> Result<DashboardMetrics, NsfwError> {
        use std::collections::BTreeMap;

        let days = days.clamp(1, 90);
        let tz_secs = tz_offset_min.clamp(-840, 840) * 60;
        let now_ts = now_unix_secs();
        let (bucket_secs, bucket_count): (i64, usize) = if days == 1 {
            (3600, 24)
        } else {
            (86400, days as usize)
        };
        let end_bucket = ((now_ts + tz_secs).div_euclid(bucket_secs)) * bucket_secs - tz_secs;
        let since_ts = end_bucket - ((bucket_count as i64 - 1) * bucket_secs);

        let conn = self
            .conn
            .lock()
            .map_err(|_| NsfwError::DbError("store lock poisoned".into()))?;
        let clause = project_filter_clause("project_id", allowed);

        let mut series_map: BTreeMap<i64, DashboardBucket> = BTreeMap::new();
        for i in 0..bucket_count {
            let ts = since_ts + (i as i64) * bucket_secs;
            series_map.insert(
                ts,
                DashboardBucket {
                    ts,
                    pass: 0,
                    review: 0,
                    block: 0,
                    total: 0,
                },
            );
        }

        let (window_total, window_pass, window_review, window_block, risk_sum): (u64, u64, u64, u64, f64) = conn
            .query_row(
                &format!(
                    "SELECT COUNT(*), COALESCE(SUM(CASE WHEN decision='pass' THEN 1 ELSE 0 END), 0), COALESCE(SUM(CASE WHEN decision='review' THEN 1 ELSE 0 END), 0), COALESCE(SUM(CASE WHEN decision='block' THEN 1 ELSE 0 END), 0), COALESCE(SUM(MIN(MAX(risk_score, 0.0), 1.0)), 0.0) FROM audit_logs WHERE {} AND ts >= ?1",
                    clause
                ),
                params![since_ts],
                |r| Ok((r.get::<_, i64>(0)?.max(0) as u64, r.get::<_, i64>(1)?.max(0) as u64, r.get::<_, i64>(2)?.max(0) as u64, r.get::<_, i64>(3)?.max(0) as u64, r.get::<_, f64>(4)?)),
            )
            .map_err(|e| NsfwError::DbError(e.to_string()))?;

        {
            let sql = format!(
                "SELECT (((ts + ?2) / ?3) * ?3 - ?2) AS bts, decision, COUNT(*) FROM audit_logs WHERE {} AND ts >= ?1 GROUP BY bts, decision",
                clause
            );
            let mut stmt = conn.prepare(&sql).map_err(|e| NsfwError::DbError(e.to_string()))?;
            let rows = stmt
                .query_map(params![since_ts, tz_secs, bucket_secs], |r| {
                    Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?, r.get::<_, i64>(2)?.max(0) as u64))
                })
                .map_err(|e| NsfwError::DbError(e.to_string()))?;
            for row in rows {
                let (bts, dec, cnt) = row.map_err(|e| NsfwError::DbError(e.to_string()))?;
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
        }

        let mut by_modality: Vec<NamedCount> = Vec::new();
        {
            let sql = format!(
                "SELECT media_type, COUNT(*) FROM audit_logs WHERE {} AND ts >= ?1 GROUP BY media_type ORDER BY 2 DESC, 1 ASC",
                clause
            );
            let mut stmt = conn.prepare(&sql).map_err(|e| NsfwError::DbError(e.to_string()))?;
            let rows = stmt
                .query_map(params![since_ts], |r| {
                    Ok(NamedCount { key: r.get(0)?, count: r.get::<_, i64>(1)?.max(0) as u64 })
                })
                .map_err(|e| NsfwError::DbError(e.to_string()))?;
            for row in rows {
                by_modality.push(row.map_err(|e| NsfwError::DbError(e.to_string()))?);
            }
        }

        let mut by_stage: Vec<NamedCount> = Vec::new();
        {
            let sql = format!(
                "SELECT stage, COUNT(*) FROM audit_logs WHERE {} AND ts >= ?1 GROUP BY stage ORDER BY 2 DESC, 1 ASC LIMIT 8",
                clause
            );
            let mut stmt = conn.prepare(&sql).map_err(|e| NsfwError::DbError(e.to_string()))?;
            let rows = stmt
                .query_map(params![since_ts], |r| {
                    Ok(NamedCount { key: r.get(0)?, count: r.get::<_, i64>(1)?.max(0) as u64 })
                })
                .map_err(|e| NsfwError::DbError(e.to_string()))?;
            for row in rows {
                by_stage.push(row.map_err(|e| NsfwError::DbError(e.to_string()))?);
            }
        }

        let expired_reviews: u64 = conn
            .query_row(
                &format!(
                    "SELECT COUNT(*) FROM review_queue WHERE {} AND status='expired'",
                    clause
                ),
                [],
                |r| r.get::<_, i64>(0),
            )
            .unwrap_or(0)
            .max(0) as u64;

        let mut recent_alerts = Vec::new();
        {
            let sql = format!(
                "SELECT id, ts, media_type, profile, decision, risk_score, stage, project_id, evidence_id \
                 FROM audit_logs WHERE {} AND decision IN ('block', 'review') ORDER BY id DESC LIMIT 6",
                clause
            );
            let mut stmt = conn
                .prepare(&sql)
                .map_err(|e| NsfwError::DbError(e.to_string()))?;
            let rows = stmt
                .query_map([], |r| {
                    Ok(DashboardAlert {
                        id: r.get(0)?,
                        ts: r.get(1)?,
                        media_type: r.get(2)?,
                        profile: r.get(3)?,
                        decision: r.get(4)?,
                        risk_score: r.get(5)?,
                        stage: r.get(6)?,
                        project_id: r.get(7)?,
                        evidence_id: r.get(8)?,
                    })
                })
                .map_err(|e| NsfwError::DbError(e.to_string()))?;
            for row in rows {
                recent_alerts.push(row.map_err(|e| NsfwError::DbError(e.to_string()))?);
            }
        }

        let avg_risk = if window_total > 0 {
            risk_sum / window_total as f64
        } else {
            0.0
        };

        Ok(DashboardMetrics {
            days,
            bucket_secs,
            since_ts,
            now_ts,
            window_total,
            window_pass,
            window_review,
            window_block,
            avg_risk,
            expired_reviews,
            series: series_map.into_values().collect(),
            by_modality,
            by_stage,
            recent_alerts,
        })
    }

    // ===== System Settings =====
    pub fn get_setting(&self, key: &str) -> Result<Option<String>, NsfwError> {
        let conn = self.conn.lock().map_err(|_| NsfwError::DbError("store lock poisoned".into()))?;
        conn.query_row(
            "SELECT value_json FROM system_settings WHERE key = ?1",
            params![key],
            |r| r.get(0),
        )
        .optional()
        .map_err(|e| NsfwError::DbError(e.to_string()))
    }

    pub fn set_setting(&self, key: &str, value_json: &str) -> Result<(), NsfwError> {
        let now = now_unix_secs();
        let conn = self.conn.lock().map_err(|_| NsfwError::DbError("store lock poisoned".into()))?;
        conn.execute(
            "INSERT OR REPLACE INTO system_settings (key, value_json, updated_at) VALUES (?1, ?2, ?3)",
            params![key, value_json, now],
        )
        .map_err(|e| NsfwError::DbError(e.to_string()))?;
        Ok(())
    }

    // ===== DB-backed Profiles & Wordlists (cluster config sync) =====
    pub fn get_config_version(&self) -> Result<u64, NsfwError> {
        let conn = self.conn.lock().map_err(|_| NsfwError::DbError("store lock poisoned".into()))?;
        let v: i64 = conn
            .query_row("SELECT version FROM config_meta WHERE id = 1", [], |r| r.get(0))
            .unwrap_or(1);
        Ok(v.max(1) as u64)
    }

    pub fn bump_config_version(&self) -> Result<u64, NsfwError> {
        let now = now_unix_secs();
        let conn = self.conn.lock().map_err(|_| NsfwError::DbError("store lock poisoned".into()))?;
        conn.execute(
            "UPDATE config_meta SET version = version + 1, updated_at = ?1 WHERE id = 1",
            params![now],
        )
        .map_err(|e| NsfwError::DbError(e.to_string()))?;
        let v: i64 = conn
            .query_row("SELECT version FROM config_meta WHERE id = 1", [], |r| r.get(0))
            .unwrap_or(1);
        Ok(v.max(1) as u64)
    }

    pub fn list_db_profiles(&self) -> Result<Vec<String>, NsfwError> {
        let conn = self.conn.lock().map_err(|_| NsfwError::DbError("store lock poisoned".into()))?;
        let mut stmt = conn
            .prepare("SELECT payload_json FROM policy_profiles ORDER BY name ASC")
            .map_err(|e| NsfwError::DbError(e.to_string()))?;
        let rows = stmt
            .query_map([], |r| r.get::<_, String>(0))
            .map_err(|e| NsfwError::DbError(e.to_string()))?;
        let mut out = Vec::new();
        for r in rows {
            out.push(r.map_err(|e| NsfwError::DbError(e.to_string()))?);
        }
        Ok(out)
    }

    pub fn upsert_db_profile(&self, name: &str, payload_json: &str) -> Result<(), NsfwError> {
        let now = now_unix_secs();
        let conn = self.conn.lock().map_err(|_| NsfwError::DbError("store lock poisoned".into()))?;
        conn.execute(
            "INSERT OR REPLACE INTO policy_profiles (name, payload_json, updated_at) VALUES (?1, ?2, ?3)",
            params![name, payload_json, now],
        )
        .map_err(|e| NsfwError::DbError(e.to_string()))?;
        Ok(())
    }

    pub fn delete_db_profile(&self, name: &str) -> Result<bool, NsfwError> {
        let conn = self.conn.lock().map_err(|_| NsfwError::DbError("store lock poisoned".into()))?;
        let n = conn
            .execute("DELETE FROM policy_profiles WHERE name = ?1", params![name])
            .map_err(|e| NsfwError::DbError(e.to_string()))?;
        Ok(n > 0)
    }

    pub fn list_db_wordlists(&self) -> Result<Vec<(String, String, String, String)>, NsfwError> {
        let conn = self.conn.lock().map_err(|_| NsfwError::DbError("store lock poisoned".into()))?;
        let mut stmt = conn
            .prepare("SELECT name, block_json, review_json, white_json FROM wordlist_packs ORDER BY name ASC")
            .map_err(|e| NsfwError::DbError(e.to_string()))?;
        let rows = stmt
            .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)))
            .map_err(|e| NsfwError::DbError(e.to_string()))?;
        let mut out = Vec::new();
        for r in rows {
            out.push(r.map_err(|e| NsfwError::DbError(e.to_string()))?);
        }
        Ok(out)
    }

    pub fn upsert_db_wordlist(
        &self,
        name: &str,
        block_json: &str,
        review_json: &str,
        white_json: &str,
    ) -> Result<(), NsfwError> {
        let now = now_unix_secs();
        let conn = self.conn.lock().map_err(|_| NsfwError::DbError("store lock poisoned".into()))?;
        conn.execute(
            "INSERT OR REPLACE INTO wordlist_packs (name, block_json, review_json, white_json, updated_at) VALUES (?1, ?2, ?3, ?4, ?5)",
            params![name, block_json, review_json, white_json, now],
        )
        .map_err(|e| NsfwError::DbError(e.to_string()))?;
        Ok(())
    }

    pub fn delete_db_wordlist(&self, name: &str) -> Result<bool, NsfwError> {
        let conn = self.conn.lock().map_err(|_| NsfwError::DbError("store lock poisoned".into()))?;
        let n = conn
            .execute("DELETE FROM wordlist_packs WHERE name = ?1", params![name])
            .map_err(|e| NsfwError::DbError(e.to_string()))?;
        Ok(n > 0)
    }
}

fn validate_evidence_mode(m: &str) -> Result<(), NsfwError> {
    if !matches!(m, "none" | "thumb_blur" | "compressed") {
        return Err(NsfwError::ConfigError("evidence_mode must be none, thumb_blur, or compressed".into()));
    }
    Ok(())
}

fn row_to_project(r: &rusqlite::Row<'_>) -> rusqlite::Result<ProjectRecord> {
    let ret: i64 = r.get(6)?;
    Ok(ProjectRecord {
        id: r.get(0)?,
        slug: r.get(1)?,
        name: r.get(2)?,
        default_profile: r.get(3)?,
        evidence_mode: r.get(4)?,
        api_key_prefix: r.get(5)?,
        retention_days: ret.max(1) as u64,
        created_at: r.get(7)?,
        updated_at: r.get(8)?,
    })
}

fn row_to_user(r: &rusqlite::Row<'_>) -> rusqlite::Result<UserRecord> {
    let pjson: String = r.get(4)?;
    let disabled: i64 = r.get(5)?;
    Ok(UserRecord {
        id: r.get(0)?,
        username: r.get(1)?,
        display_name: r.get(2)?,
        role: r.get(3)?,
        project_ids: serde_json::from_str(&pjson).unwrap_or_default(),
        disabled: disabled != 0,
        created_at: r.get(6)?,
        last_login_at: r.get(7)?,
    })
}

fn row_to_evidence(r: &rusqlite::Row<'_>) -> rusqlite::Result<EvidenceRecord> {
    let sz: i64 = r.get(6)?;
    Ok(EvidenceRecord {
        id: r.get(0)?,
        audit_id: r.get(1)?,
        project_id: r.get(2)?,
        backend: r.get(3)?,
        object_key: r.get(4)?,
        content_type: r.get(5)?,
        size_bytes: sz.max(0) as u64,
        mode: r.get(7)?,
        created_at: r.get(8)?,
        expires_at: r.get(9)?,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn projects_users_sessions_and_evidence_isolation_work() {
        let store = ModerationStore::open_in_memory().unwrap();
        let p2 = store
            .create_project("shop", "商城项目", "ecommerce", "thumb_blur", 90, Some("hash_abc"), Some("nsfwp_ab…"))
            .unwrap();
        assert_eq!(p2.slug, "shop");
        assert!(store.get_project_by_key_hash("hash_abc").unwrap().is_some());

        let u = store
            .create_user("alice", "$argon2id$dummy", "Alice", "reviewer", &[p2.id])
            .unwrap();
        store.create_session("tokhash1", u.id, 3600).unwrap();
        let loaded = store.get_session_user("tokhash1").unwrap().unwrap();
        assert_eq!(loaded.username, "alice");
        assert_eq!(loaded.project_ids, vec![p2.id]);

        let a1 = store
            .insert_audit(crate::store::NewAuditLog {
                media_type: "image", sha256: "s1", dhash: None, profile: "default",
                trust_level: "normal", decision: "review", action: "hold",
                l1_decision: Some("review"), risk_score: 0.4, stage: "l1", model: None,
                cloud_request_id: None, summary_json: "{}",
                project_id: 1, actor: "bob", evidence_id: None,
            })
            .unwrap();
        let a2 = store
            .insert_audit(crate::store::NewAuditLog {
                media_type: "image", sha256: "s2", dhash: None, profile: "ecommerce",
                trust_level: "normal", decision: "block", action: "block",
                l1_decision: Some("block"), risk_score: 0.9, stage: "l1", model: None,
                cloud_request_id: None, summary_json: "{}",
                project_id: p2.id, actor: "alice", evidence_id: None,
            })
            .unwrap();
        let ev = store.insert_evidence(a2, p2.id, "local", "20261224/shop/s2.jpg", "image/jpeg", 1234, "thumb_blur", 3600).unwrap();
        assert!(ev > 0);

        // Alice only sees project 2 audit & evidence.
        let scoped = store.query_audit_scoped(&AuditFilter { limit: 10, ..Default::default() }, Some(&[p2.id])).unwrap();
        assert_eq!(scoped.len(), 1);
        assert_eq!(scoped[0].0.sha256, "s2");
        assert_eq!(scoped[0].3, Some(ev));
        // Admin sees both.
        let all = store.query_audit_scoped(&AuditFilter { limit: 10, ..Default::default() }, None).unwrap();
        assert_eq!(all.len(), 2);

        // Extended AuditFilter: has_evidence, q (by #id / sha / actor), stage substring, ts_from.
        let with_ev = store.query_audit_scoped(&AuditFilter { has_evidence: Some(true), limit: 10, ..Default::default() }, None).unwrap();
        assert_eq!(with_ev.len(), 1);
        assert_eq!(with_ev[0].0.id, a2);
        let no_ev = store.query_audit_scoped(&AuditFilter { has_evidence: Some(false), limit: 10, ..Default::default() }, None).unwrap();
        assert_eq!(no_ev.len(), 1);
        let by_id = store.query_audit_scoped(&AuditFilter { q: Some(format!("#{}", a2)), limit: 10, ..Default::default() }, None).unwrap();
        assert_eq!(by_id.len(), 1);
        assert_eq!(by_id[0].0.id, a2);
        let by_missing_id = store.query_audit_scoped(&AuditFilter { q: Some("#999".into()), limit: 10, ..Default::default() }, None).unwrap();
        assert_eq!(by_missing_id.len(), 0);
        let by_actor = store.query_audit_scoped(&AuditFilter { q: Some("ALICE".into()), limit: 10, ..Default::default() }, None).unwrap();
        assert_eq!(by_actor.len(), 1);
        let by_stage = store.query_audit_scoped(&AuditFilter { stage: Some("l1".into()), limit: 10, ..Default::default() }, None).unwrap();
        assert_eq!(by_stage.len(), 2);
        let future = store.query_audit_scoped(&AuditFilter { ts_from: Some(now_unix_secs() + 3600), limit: 10, ..Default::default() }, None).unwrap();
        assert_eq!(future.len(), 0);

        // Dashboard metrics respect scoping and aggregate cleanly.
        let d_all = store.dashboard_metrics_scoped(None, 7, 480).unwrap();
        assert_eq!(d_all.series.len(), 7);
        assert_eq!(d_all.window_total, 2);
        assert_eq!(d_all.window_block, 1);
        assert_eq!(d_all.window_review, 1);
        assert_eq!(d_all.recent_alerts.len(), 2);
        assert_eq!(d_all.by_modality[0].key, "image");
        assert_eq!(d_all.by_modality[0].count, 2);

        let d_shop = store.dashboard_metrics_scoped(Some(&[p2.id]), 1, 0).unwrap();
        assert_eq!(d_shop.series.len(), 24);
        assert_eq!(d_shop.window_total, 1);
        assert_eq!(d_shop.window_block, 1);
        assert_eq!(d_shop.recent_alerts.len(), 1);
        assert_eq!(d_shop.recent_alerts[0].project_id, p2.id);

        // Single-pass stats, idx_audit_evidence_id index, and exact 64-hex SHA-256 fast path.
        let idx_exists: i64 = store
            .conn
            .lock()
            .unwrap()
            .query_row(
                "SELECT COUNT(*) FROM sqlite_master WHERE type='index' AND name='idx_audit_evidence_id'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(idx_exists, 1);
        let st_all = store.stats_scoped(None).unwrap();
        assert_eq!(st_all.audit_total, 2);
        assert_eq!(st_all.review_count, 1);
        assert_eq!(st_all.block_count, 1);
        let st_global = store.stats().unwrap();
        assert_eq!(st_global.audit_total, 2);
        assert_eq!(st_global.review_count, 1);
        assert_eq!(st_global.block_count, 1);
        let by_a1 = store.query_audit_scoped(&AuditFilter { q: Some(format!("#{}", a1)), limit: 10, ..Default::default() }, None).unwrap();
        assert_eq!(by_a1.len(), 1);
        assert_eq!(by_a1[0].0.sha256, "s1");

        let exact_sha = "a".repeat(64);
        let a3 = store
            .insert_audit(crate::store::NewAuditLog {
                media_type: "image", sha256: &exact_sha, dhash: None, profile: "default",
                trust_level: "normal", decision: "pass", action: "pass",
                l1_decision: Some("pass"), risk_score: 0.01, stage: "l0-cache", model: None,
                cloud_request_id: None, summary_json: "{}",
                project_id: 1, actor: "bob", evidence_id: Some(ev),
            })
            .unwrap();
        let sha_hit = store.query_audit_scoped(&AuditFilter { q: Some(exact_sha.to_uppercase()), limit: 10, ..Default::default() }, None).unwrap();
        assert_eq!(sha_hit.len(), 1);
        assert_eq!(sha_hit[0].0.id, a3);
        assert_eq!(sha_hit[0].3, Some(ev));
        let sha_miss = store.query_audit_scoped(&AuditFilter { q: Some("b".repeat(64)), limit: 10, ..Default::default() }, None).unwrap();
        assert_eq!(sha_miss.len(), 0);
        let sha_cnt = store.count_audit_scoped(&AuditFilter { q: Some(exact_sha), limit: 10, ..Default::default() }, None).unwrap();
        assert_eq!(sha_cnt, 1);

        // Expired cache & retention cleanup still work with batched DELETE.
        store.set_cached("exp-k", "sha-exp", "default", "pass", "pass", 0.0, "l1", "{}", 1).unwrap();
        let (c_del, a_del, _) = store.prune_expired(180).unwrap();
        assert_eq!(c_del, 0); // expires_at is >= now+60 (min clamp)
        assert_eq!(a_del, 0);
    }
}
