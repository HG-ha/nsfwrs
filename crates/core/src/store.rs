use std::path::Path;
use std::sync::Mutex;
use std::time::{SystemTime, UNIX_EPOCH};

use rusqlite::{params, Connection, OptionalExtension};
use serde::{Deserialize, Serialize};

use crate::error::NsfwError;
use crate::hash::{dhash_from_hex, hamming_distance};

pub fn now_unix_secs() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct HashListEntry {
    pub id: i64,
    pub kind: String, // "block" | "white"
    pub sha256: Option<String>,
    pub dhash: Option<String>,
    pub media_type: String,
    pub profile: String,
    pub reason: String,
    pub source: String,
    pub created_at: i64,
    pub expires_at: Option<i64>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct HashListMatch {
    pub entry: HashListEntry,
    pub match_mode: String, // "sha256" | "dhash"
    pub distance: u32,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CachedResult {
    pub decision: String,
    pub action: String,
    pub risk_score: f64,
    pub stage: String,
    pub payload_json: String,
    pub created_at: i64,
    pub expires_at: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AuditLogEntry {
    pub id: i64,
    pub ts: i64,
    pub media_type: String,
    pub sha256: String,
    pub dhash: Option<String>,
    pub profile: String,
    pub trust_level: String,
    pub decision: String,
    pub action: String,
    pub l1_decision: Option<String>,
    pub risk_score: f64,
    pub stage: String,
    pub model: Option<String>,
    pub cloud_request_id: Option<String>,
    pub summary_json: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ReviewQueueItem {
    pub id: i64,
    pub audit_id: Option<i64>,
    pub ts: i64,
    pub media_type: String,
    pub sha256: String,
    pub dhash: Option<String>,
    pub profile: String,
    pub trust_level: String,
    pub risk_score: f64,
    pub reason: String,
    pub status: String, // "pending" | "approved" | "blocked" | "expired"
    pub hit_count: u64,
    pub last_seen_at: i64,
    pub expires_at: Option<i64>,
    pub timeout_action: String, // "archive" | "auto_approve" | "auto_block"
    pub resolved_by: Option<String>,
    pub resolved_at: Option<i64>,
    pub resolution_note: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct EnqueueReviewOutcome {
    pub id: i64,
    pub deduped: bool,
    pub hit_count: u64,
    pub expires_at: Option<i64>,
}

#[derive(Debug, Clone, Default)]
pub struct AuditFilter {
    pub profile: Option<String>,
    pub decision: Option<String>,
    pub media_type: Option<String>,
    pub stage: Option<String>,
    pub ts_from: Option<i64>,
    pub has_evidence: Option<bool>,
    pub q: Option<String>,
    pub limit: usize,
    pub offset: usize,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct StoreStats {
    pub audit_total: u64,
    pub pass_count: u64,
    pub review_count: u64,
    pub block_count: u64,
    pub pending_reviews: u64,
    pub blacklist_count: u64,
    pub whitelist_count: u64,
    pub cache_count: u64,
}

pub struct NewAuditLog<'a> {
    pub media_type: &'a str,
    pub sha256: &'a str,
    pub dhash: Option<&'a str>,
    pub profile: &'a str,
    pub trust_level: &'a str,
    pub decision: &'a str,
    pub action: &'a str,
    pub l1_decision: Option<&'a str>,
    pub risk_score: f64,
    pub stage: &'a str,
    pub model: Option<&'a str>,
    pub cloud_request_id: Option<&'a str>,
    pub summary_json: &'a str,
    pub project_id: i64,
    pub actor: &'a str,
    pub evidence_id: Option<i64>,
}

pub struct NewListEntry<'a> {
    pub kind: &'a str,
    pub sha256: Option<&'a str>,
    pub dhash: Option<&'a str>,
    pub media_type: &'a str,
    pub profile: &'a str,
    pub reason: &'a str,
    pub source: &'a str,
    pub expires_at: Option<i64>,
}

pub struct ModerationStore {
    pub(crate) conn: Mutex<Connection>,
}

impl ModerationStore {
    pub fn open(path: &Path) -> Result<Self, NsfwError> {
        if let Some(parent) = path.parent() {
            if !parent.as_os_str().is_empty() {
                std::fs::create_dir_all(parent)?;
            }
        }
        let conn = Connection::open(path).map_err(|e| NsfwError::DbError(e.to_string()))?;
        Self::init_conn(conn)
    }

    pub fn open_in_memory() -> Result<Self, NsfwError> {
        let conn = Connection::open_in_memory().map_err(|e| NsfwError::DbError(e.to_string()))?;
        Self::init_conn(conn)
    }

    fn init_conn(conn: Connection) -> Result<Self, NsfwError> {
        conn.execute_batch(
            r#"
            PRAGMA journal_mode = WAL;
            PRAGMA synchronous = NORMAL;
            PRAGMA busy_timeout = 5000;
            PRAGMA temp_store = MEMORY;
            PRAGMA cache_size = -16000;

            CREATE TABLE IF NOT EXISTS hash_lists (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                kind TEXT NOT NULL CHECK(kind IN ('block', 'white')),
                sha256 TEXT,
                dhash TEXT,
                media_type TEXT NOT NULL DEFAULT 'any',
                profile TEXT NOT NULL DEFAULT '*',
                reason TEXT NOT NULL DEFAULT '',
                source TEXT NOT NULL DEFAULT 'manual',
                created_at INTEGER NOT NULL,
                expires_at INTEGER
            );
            CREATE INDEX IF NOT EXISTS idx_hash_lists_sha ON hash_lists(sha256);
            CREATE INDEX IF NOT EXISTS idx_hash_lists_dhash ON hash_lists(dhash);
            CREATE INDEX IF NOT EXISTS idx_hash_lists_kind ON hash_lists(kind);

            CREATE TABLE IF NOT EXISTS result_cache (
                cache_key TEXT PRIMARY KEY,
                sha256 TEXT NOT NULL,
                profile TEXT NOT NULL,
                decision TEXT NOT NULL,
                action TEXT NOT NULL,
                risk_score REAL NOT NULL,
                stage TEXT NOT NULL,
                payload_json TEXT NOT NULL,
                created_at INTEGER NOT NULL,
                expires_at INTEGER NOT NULL
            );
            CREATE INDEX IF NOT EXISTS idx_cache_sha ON result_cache(sha256);
            CREATE INDEX IF NOT EXISTS idx_cache_exp ON result_cache(expires_at);

            CREATE TABLE IF NOT EXISTS audit_logs (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                ts INTEGER NOT NULL,
                media_type TEXT NOT NULL,
                sha256 TEXT NOT NULL,
                dhash TEXT,
                profile TEXT NOT NULL,
                trust_level TEXT NOT NULL,
                decision TEXT NOT NULL,
                action TEXT NOT NULL,
                l1_decision TEXT,
                risk_score REAL NOT NULL,
                stage TEXT NOT NULL,
                model TEXT,
                cloud_request_id TEXT,
                summary_json TEXT NOT NULL DEFAULT '{}'
            );
            CREATE INDEX IF NOT EXISTS idx_audit_ts ON audit_logs(ts DESC);
            CREATE INDEX IF NOT EXISTS idx_audit_dec ON audit_logs(decision);
            CREATE INDEX IF NOT EXISTS idx_audit_prof ON audit_logs(profile);
            CREATE INDEX IF NOT EXISTS idx_audit_sha ON audit_logs(sha256);

            CREATE TABLE IF NOT EXISTS review_queue (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                audit_id INTEGER,
                ts INTEGER NOT NULL,
                media_type TEXT NOT NULL,
                sha256 TEXT NOT NULL,
                dhash TEXT,
                profile TEXT NOT NULL,
                trust_level TEXT NOT NULL,
                risk_score REAL NOT NULL,
                reason TEXT NOT NULL DEFAULT '',
                status TEXT NOT NULL DEFAULT 'pending' CHECK(status IN ('pending', 'approved', 'blocked', 'expired')),
                hit_count INTEGER NOT NULL DEFAULT 1,
                last_seen_at INTEGER NOT NULL DEFAULT 0,
                expires_at INTEGER,
                timeout_action TEXT NOT NULL DEFAULT 'archive',
                resolved_by TEXT,
                resolved_at INTEGER,
                resolution_note TEXT
            );
            CREATE INDEX IF NOT EXISTS idx_review_status ON review_queue(status, ts DESC);
            "#,
        )
        .map_err(|e| NsfwError::DbError(e.to_string()))?;

        let _ = conn.execute_batch("PRAGMA mmap_size = 67108864;");
        Self::migrate_review_queue(&conn)?;
        crate::platform_store::init_platform_tables(&conn)?;

        Ok(Self {
            conn: Mutex::new(conn),
        })
    }

    fn migrate_review_queue(conn: &Connection) -> Result<(), NsfwError> {
        let ddl: String = conn
            .query_row(
                "SELECT sql FROM sqlite_master WHERE type='table' AND name='review_queue'",
                [],
                |r| r.get(0),
            )
            .unwrap_or_default();

        if !ddl.contains("'expired'") {
            conn.execute_batch(
                r#"
                BEGIN IMMEDIATE;
                CREATE TABLE review_queue_new (
                    id INTEGER PRIMARY KEY AUTOINCREMENT,
                    audit_id INTEGER,
                    ts INTEGER NOT NULL,
                    media_type TEXT NOT NULL,
                    sha256 TEXT NOT NULL,
                    dhash TEXT,
                    profile TEXT NOT NULL,
                    trust_level TEXT NOT NULL,
                    risk_score REAL NOT NULL,
                    reason TEXT NOT NULL DEFAULT '',
                    status TEXT NOT NULL DEFAULT 'pending' CHECK(status IN ('pending', 'approved', 'blocked', 'expired')),
                    hit_count INTEGER NOT NULL DEFAULT 1,
                    last_seen_at INTEGER NOT NULL DEFAULT 0,
                    expires_at INTEGER,
                    timeout_action TEXT NOT NULL DEFAULT 'archive',
                    resolved_by TEXT,
                    resolved_at INTEGER,
                    resolution_note TEXT
                );
                INSERT INTO review_queue_new
                    (id, audit_id, ts, media_type, sha256, dhash, profile, trust_level, risk_score, reason, status, hit_count, last_seen_at, resolved_by, resolved_at, resolution_note)
                SELECT id, audit_id, ts, media_type, sha256, dhash, profile, trust_level, risk_score, reason, status, 1, ts, resolved_by, resolved_at, resolution_note
                FROM review_queue;
                DROP TABLE review_queue;
                ALTER TABLE review_queue_new RENAME TO review_queue;
                CREATE INDEX IF NOT EXISTS idx_review_status ON review_queue(status, ts DESC);
                CREATE INDEX IF NOT EXISTS idx_review_dedup ON review_queue(sha256, media_type, profile, status);
                COMMIT;
                "#,
            )
            .map_err(|e| NsfwError::DbError(e.to_string()))?;
        } else {
            let _ = conn.execute(
                "CREATE INDEX IF NOT EXISTS idx_review_dedup ON review_queue(sha256, media_type, profile, status)",
                [],
            );
        }
        Ok(())
    }

    /// Check exact SHA-256 first (blacklist beats whitelist on tie), then perceptual dHash Hamming distance.
    pub fn check_hash_lists(
        &self,
        sha256: &str,
        dhash: Option<u64>,
        media_type: &str,
        profile: &str,
        max_dhash_distance: u32,
    ) -> Result<Option<HashListMatch>, NsfwError> {
        self.check_hash_lists_for_project(sha256, dhash, media_type, profile, max_dhash_distance, 1)
    }

    /// Project-scoped hash-list lookup (`project_id = target` or global `project_id = 0`).
    pub fn check_hash_lists_for_project(
        &self,
        sha256: &str,
        dhash: Option<u64>,
        media_type: &str,
        profile: &str,
        max_dhash_distance: u32,
        project_id: i64,
    ) -> Result<Option<HashListMatch>, NsfwError> {
        let now = now_unix_secs();
        let conn = self.conn.lock().map_err(|_| NsfwError::DbError("store lock poisoned".into()))?;

        // 1. Exact SHA-256 match (order 'block' before 'white').
        let mut stmt = conn
            .prepare(
                r#"
                SELECT id, kind, sha256, dhash, media_type, profile, reason, source, created_at, expires_at
                FROM hash_lists
                WHERE sha256 = ?1
                  AND (project_id = ?5 OR project_id = 0)
                  AND (expires_at IS NULL OR expires_at > ?2)
                  AND (media_type = 'any' OR media_type = ?3)
                  AND (profile = '*' OR profile = ?4)
                ORDER BY CASE kind WHEN 'block' THEN 0 ELSE 1 END, id DESC
                LIMIT 1
                "#,
            )
            .map_err(|e| NsfwError::DbError(e.to_string()))?;

        if let Some(entry) = stmt
            .query_row(params![sha256, now, media_type, profile, project_id], row_to_list_entry)
            .optional()
            .map_err(|e| NsfwError::DbError(e.to_string()))?
        {
            return Ok(Some(HashListMatch {
                entry,
                match_mode: "sha256".into(),
                distance: 0,
            }));
        }

        // 2. Perceptual dHash match (images only when dhash provided and non-degenerate).
        if let Some(target_h) = dhash {
            let ones = target_h.count_ones();
            if ones <= 2 || ones >= 62 {
                return Ok(None);
            }
            let mut stmt = conn
                .prepare(
                    r#"
                    SELECT id, kind, sha256, dhash, media_type, profile, reason, source, created_at, expires_at
                    FROM hash_lists
                    WHERE dhash IS NOT NULL
                      AND (project_id = ?4 OR project_id = 0)
                      AND (expires_at IS NULL OR expires_at > ?1)
                      AND (media_type = 'any' OR media_type = ?2)
                      AND (profile = '*' OR profile = ?3)
                    "#,
                )
                .map_err(|e| NsfwError::DbError(e.to_string()))?;

            let rows = stmt
                .query_map(params![now, media_type, profile, project_id], row_to_list_entry)
                .map_err(|e| NsfwError::DbError(e.to_string()))?;

            let mut best: Option<HashListMatch> = None;
            for r in rows {
                let entry = r.map_err(|e| NsfwError::DbError(e.to_string()))?;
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
            if best.is_some() {
                return Ok(best);
            }
        }

        Ok(None)
    }

    pub fn add_list_entry(&self, item: NewListEntry<'_>) -> Result<i64, NsfwError> {
        if item.kind != "block" && item.kind != "white" {
            return Err(NsfwError::ConfigError("kind must be 'block' or 'white'".into()));
        }
        if item.sha256.is_none() && item.dhash.is_none() {
            return Err(NsfwError::ConfigError("sha256 or dhash is required".into()));
        }
        let now = now_unix_secs();
        let conn = self.conn.lock().map_err(|_| NsfwError::DbError("store lock poisoned".into()))?;
        conn.execute(
            r#"
            INSERT INTO hash_lists (kind, sha256, dhash, media_type, profile, reason, source, created_at, expires_at)
            VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)
            "#,
            params![
                item.kind,
                item.sha256,
                item.dhash,
                item.media_type,
                item.profile,
                item.reason,
                item.source,
                now,
                item.expires_at,
            ],
        )
        .map_err(|e| NsfwError::DbError(e.to_string()))?;
        let id = conn.last_insert_rowid();
        if let Some(sha) = item.sha256 {
            let _ = conn.execute("DELETE FROM result_cache WHERE sha256 = ?1", params![sha]);
        }
        Ok(id)
    }

    pub fn list_entries(
        &self,
        kind: Option<&str>,
        limit: usize,
        offset: usize,
    ) -> Result<Vec<HashListEntry>, NsfwError> {
        let conn = self.conn.lock().map_err(|_| NsfwError::DbError("store lock poisoned".into()))?;
        let limit = limit.clamp(1, 500) as i64;
        let offset = offset as i64;
        let mut out = Vec::new();
        if let Some(k) = kind.filter(|s| *s == "block" || *s == "white") {
            let mut stmt = conn
                .prepare(
                    "SELECT id, kind, sha256, dhash, media_type, profile, reason, source, created_at, expires_at FROM hash_lists WHERE kind = ?1 ORDER BY id DESC LIMIT ?2 OFFSET ?3",
                )
                .map_err(|e| NsfwError::DbError(e.to_string()))?;
            let rows = stmt
                .query_map(params![k, limit, offset], row_to_list_entry)
                .map_err(|e| NsfwError::DbError(e.to_string()))?;
            for r in rows {
                out.push(r.map_err(|e| NsfwError::DbError(e.to_string()))?);
            }
        } else {
            let mut stmt = conn
                .prepare(
                    "SELECT id, kind, sha256, dhash, media_type, profile, reason, source, created_at, expires_at FROM hash_lists ORDER BY id DESC LIMIT ?1 OFFSET ?2",
                )
                .map_err(|e| NsfwError::DbError(e.to_string()))?;
            let rows = stmt
                .query_map(params![limit, offset], row_to_list_entry)
                .map_err(|e| NsfwError::DbError(e.to_string()))?;
            for r in rows {
                out.push(r.map_err(|e| NsfwError::DbError(e.to_string()))?);
            }
        }
        Ok(out)
    }

    pub fn delete_list_entry(&self, id: i64) -> Result<bool, NsfwError> {
        let conn = self.conn.lock().map_err(|_| NsfwError::DbError("store lock poisoned".into()))?;
        let sha: Option<String> = conn
            .query_row("SELECT sha256 FROM hash_lists WHERE id = ?1", params![id], |r| r.get(0))
            .optional()
            .map_err(|e| NsfwError::DbError(e.to_string()))?
            .flatten();
        let changed = conn
            .execute("DELETE FROM hash_lists WHERE id = ?1", params![id])
            .map_err(|e| NsfwError::DbError(e.to_string()))?;
        if let Some(s) = sha {
            let _ = conn.execute("DELETE FROM result_cache WHERE sha256 = ?1", params![s]);
        }
        Ok(changed > 0)
    }

    pub fn get_cached(&self, cache_key: &str) -> Result<Option<CachedResult>, NsfwError> {
        let now = now_unix_secs();
        let conn = self.conn.lock().map_err(|_| NsfwError::DbError("store lock poisoned".into()))?;
        conn.query_row(
            "SELECT decision, action, risk_score, stage, payload_json, created_at, expires_at FROM result_cache WHERE cache_key = ?1 AND expires_at > ?2",
            params![cache_key, now],
            |r| {
                Ok(CachedResult {
                    decision: r.get(0)?,
                    action: r.get(1)?,
                    risk_score: r.get(2)?,
                    stage: r.get(3)?,
                    payload_json: r.get(4)?,
                    created_at: r.get(5)?,
                    expires_at: r.get(6)?,
                })
            },
        )
        .optional()
        .map_err(|e| NsfwError::DbError(e.to_string()))
    }

    #[allow(clippy::too_many_arguments)]
    pub fn set_cached(
        &self,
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
        let conn = self.conn.lock().map_err(|_| NsfwError::DbError("store lock poisoned".into()))?;
        conn.execute(
            r#"
            INSERT OR REPLACE INTO result_cache
            (cache_key, sha256, profile, decision, action, risk_score, stage, payload_json, created_at, expires_at)
            VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)
            "#,
            params![cache_key, sha256, profile, decision, action, risk_score, stage, payload_json, now, exp],
        )
        .map_err(|e| NsfwError::DbError(e.to_string()))?;
        Ok(())
    }

    pub fn insert_audit(&self, entry: NewAuditLog<'_>) -> Result<i64, NsfwError> {
        let now = now_unix_secs();
        let project_id = if entry.project_id > 0 { entry.project_id } else { 1 };
        let actor = if entry.actor.trim().is_empty() { "anonymous" } else { entry.actor };
        let conn = self.conn.lock().map_err(|_| NsfwError::DbError("store lock poisoned".into()))?;
        conn.execute(
            r#"
            INSERT INTO audit_logs
            (ts, media_type, sha256, dhash, profile, trust_level, decision, action, l1_decision, risk_score, stage, model, cloud_request_id, summary_json, project_id, actor, evidence_id)
            VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, ?17)
            "#,
            params![
                now,
                entry.media_type,
                entry.sha256,
                entry.dhash,
                entry.profile,
                entry.trust_level,
                entry.decision,
                entry.action,
                entry.l1_decision,
                entry.risk_score,
                entry.stage,
                entry.model,
                entry.cloud_request_id,
                entry.summary_json,
                project_id,
                actor,
                entry.evidence_id,
            ],
        )
        .map_err(|e| NsfwError::DbError(e.to_string()))?;
        Ok(conn.last_insert_rowid())
    }

    pub fn count_recent_hash(&self, sha256: &str, window_secs: i64) -> Result<u64, NsfwError> {
        let cutoff = now_unix_secs().saturating_sub(window_secs);
        let conn = self.conn.lock().map_err(|_| NsfwError::DbError("store lock poisoned".into()))?;
        let count: i64 = conn
            .query_row(
                "SELECT COUNT(*) FROM audit_logs WHERE sha256 = ?1 AND ts >= ?2",
                params![sha256, cutoff],
                |r| r.get(0),
            )
            .map_err(|e| NsfwError::DbError(e.to_string()))?;
        Ok(count.max(0) as u64)
    }

    pub fn count_recent_hash_scoped(
        &self,
        sha256: &str,
        project_id: i64,
        window_secs: i64,
    ) -> Result<u64, NsfwError> {
        let cutoff = now_unix_secs().saturating_sub(window_secs);
        let conn = self.conn.lock().map_err(|_| NsfwError::DbError("store lock poisoned".into()))?;
        let count: i64 = conn
            .query_row(
                "SELECT COUNT(*) FROM audit_logs WHERE sha256 = ?1 AND project_id = ?2 AND ts >= ?3",
                params![sha256, project_id, cutoff],
                |r| r.get(0),
            )
            .map_err(|e| NsfwError::DbError(e.to_string()))?;
        Ok(count.max(0) as u64)
    }

    pub fn query_audit(&self, f: &AuditFilter) -> Result<Vec<AuditLogEntry>, NsfwError> {
        let conn = self.conn.lock().map_err(|_| NsfwError::DbError("store lock poisoned".into()))?;
        let limit = f.limit.clamp(1, 500) as i64;
        let offset = f.offset as i64;
        let stage_pat = f.stage.as_deref().map(|s| format!("%{}%", s.to_lowercase()));
        let q_trimmed = f.q.as_deref().map(str::trim).filter(|s| !s.is_empty());
        let (q_id, q_pat): (Option<i64>, Option<String>) = match q_trimmed {
            Some(s) if s.starts_with('#') && s.len() > 1 && s[1..].chars().all(|c| c.is_ascii_digit()) => {
                (s[1..].parse::<i64>().ok(), None)
            }
            Some(s) => (None, Some(format!("%{}%", s.to_lowercase()))),
            None => (None, None),
        };
        let mut stmt = conn
            .prepare(
                r#"
                SELECT id, ts, media_type, sha256, dhash, profile, trust_level, decision, action, l1_decision, risk_score, stage, model, cloud_request_id, summary_json
                FROM audit_logs
                WHERE (?1 IS NULL OR profile = ?1)
                  AND (?2 IS NULL OR decision = ?2)
                  AND (?3 IS NULL OR media_type = ?3)
                  AND (?4 IS NULL OR LOWER(stage) LIKE ?4)
                  AND (?5 IS NULL OR ts >= ?5)
                  AND (?6 IS NULL OR id = ?6)
                  AND (?7 IS NULL OR LOWER(sha256) LIKE ?7 OR LOWER(COALESCE(dhash,'')) LIKE ?7 OR LOWER(COALESCE(model,'')) LIKE ?7 OR LOWER(stage) LIKE ?7 OR LOWER(COALESCE(cloud_request_id,'')) LIKE ?7 OR LOWER(COALESCE(summary_json,'')) LIKE ?7)
                ORDER BY id DESC
                LIMIT ?8 OFFSET ?9
                "#,
            )
            .map_err(|e| NsfwError::DbError(e.to_string()))?;

        let rows = stmt
            .query_map(
                params![
                    f.profile.as_deref(),
                    f.decision.as_deref(),
                    f.media_type.as_deref(),
                    stage_pat.as_deref(),
                    f.ts_from,
                    q_id,
                    q_pat.as_deref(),
                    limit,
                    offset
                ],
                |r| {
                    Ok(AuditLogEntry {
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
                    })
                },
            )
            .map_err(|e| NsfwError::DbError(e.to_string()))?;
        let mut out = Vec::new();
        for r in rows {
            out.push(r.map_err(|e| NsfwError::DbError(e.to_string()))?);
        }
        Ok(out)
    }

    #[allow(clippy::too_many_arguments)]
    pub fn enqueue_review(
        &self,
        audit_id: Option<i64>,
        media_type: &str,
        sha256: &str,
        dhash: Option<&str>,
        profile: &str,
        trust_level: &str,
        risk_score: f64,
        reason: &str,
    ) -> Result<i64, NsfwError> {
        Ok(self
            .enqueue_review_with_sla(
                audit_id,
                media_type,
                sha256,
                dhash,
                profile,
                trust_level,
                risk_score,
                reason,
                86_400,
                "archive",
            )?
            .id)
    }

    /// Deduplicates pending items sharing `(sha256, media_type, profile)` by incrementing `hit_count`.
    #[allow(clippy::too_many_arguments)]
    pub fn enqueue_review_with_sla(
        &self,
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
        let conn = self.conn.lock().map_err(|_| NsfwError::DbError("store lock poisoned".into()))?;
        let tx = conn.unchecked_transaction().map_err(|e| NsfwError::DbError(e.to_string()))?;

        let existing: Option<i64> = tx
            .query_row(
                "SELECT id FROM review_queue WHERE sha256 = ?1 AND media_type = ?2 AND profile = ?3 AND status = 'pending' ORDER BY id DESC LIMIT 1",
                params![sha256, media_type, profile],
                |r| r.get(0),
            )
            .optional()
            .map_err(|e| NsfwError::DbError(e.to_string()))?;

        if let Some(id) = existing {
            tx.execute(
                "UPDATE review_queue SET hit_count = hit_count + 1, last_seen_at = ?1, risk_score = MAX(risk_score, ?2), expires_at = COALESCE(?3, expires_at) WHERE id = ?4",
                params![now, risk_score, expires_at, id],
            )
            .map_err(|e| NsfwError::DbError(e.to_string()))?;
            let new_count: i64 = tx
                .query_row("SELECT hit_count FROM review_queue WHERE id = ?1", params![id], |r| r.get(0))
                .unwrap_or(1);
            tx.commit().map_err(|e| NsfwError::DbError(e.to_string()))?;
            return Ok(EnqueueReviewOutcome {
                id,
                deduped: true,
                hit_count: new_count.max(1) as u64,
                expires_at,
            });
        }

        tx.execute(
            r#"
            INSERT INTO review_queue
            (audit_id, ts, media_type, sha256, dhash, profile, trust_level, risk_score, reason, status, hit_count, last_seen_at, expires_at, timeout_action)
            VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, 'pending', 1, ?2, ?10, ?11)
            "#,
            params![audit_id, now, media_type, sha256, dhash, profile, trust_level, risk_score, reason, expires_at, timeout_action],
        )
        .map_err(|e| NsfwError::DbError(e.to_string()))?;
        let id = tx.last_insert_rowid();
        tx.commit().map_err(|e| NsfwError::DbError(e.to_string()))?;
        Ok(EnqueueReviewOutcome {
            id,
            deduped: false,
            hit_count: 1,
            expires_at,
        })
    }

    pub fn list_reviews(
        &self,
        status: Option<&str>,
        limit: usize,
        offset: usize,
    ) -> Result<Vec<ReviewQueueItem>, NsfwError> {
        let _ = self.expire_overdue_reviews();
        let conn = self.conn.lock().map_err(|_| NsfwError::DbError("store lock poisoned".into()))?;
        let limit = limit.clamp(1, 500) as i64;
        let offset = offset as i64;
        let mut stmt = conn
            .prepare(
                r#"
                SELECT id, audit_id, ts, media_type, sha256, dhash, profile, trust_level, risk_score, reason, status, hit_count, last_seen_at, expires_at, timeout_action, resolved_by, resolved_at, resolution_note
                FROM review_queue
                WHERE (?1 IS NULL OR status = ?1)
                ORDER BY last_seen_at DESC, id DESC
                LIMIT ?2 OFFSET ?3
                "#,
            )
            .map_err(|e| NsfwError::DbError(e.to_string()))?;
        let rows = stmt
            .query_map(params![status, limit, offset], row_to_review)
            .map_err(|e| NsfwError::DbError(e.to_string()))?;
        let mut out = Vec::new();
        for r in rows {
            out.push(r.map_err(|e| NsfwError::DbError(e.to_string()))?);
        }
        Ok(out)
    }

    pub fn resolve_review(
        &self,
        id: i64,
        action: &str, // "approve" | "block"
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
        let conn = self.conn.lock().map_err(|_| NsfwError::DbError("store lock poisoned".into()))?;
        let tx = conn.unchecked_transaction().map_err(|e| NsfwError::DbError(e.to_string()))?;
        let existing: Option<(ReviewQueueItem, i64)> = tx
            .query_row(
                "SELECT id, audit_id, ts, media_type, sha256, dhash, profile, trust_level, risk_score, reason, status, hit_count, last_seen_at, expires_at, timeout_action, resolved_by, resolved_at, resolution_note, project_id FROM review_queue WHERE id = ?1",
                params![id],
                |r| Ok((row_to_review(r)?, r.get(18)?)),
            )
            .optional()
            .map_err(|e| NsfwError::DbError(e.to_string()))?;

        let Some((mut item, project_id)) = existing else {
            return Ok(None);
        };

        tx.execute(
            "UPDATE review_queue SET status = ?1, resolved_by = ?2, resolved_at = ?3, resolution_note = ?4 WHERE id = ?5",
            params![new_status, resolved_by, now, note, id],
        )
        .map_err(|e| NsfwError::DbError(e.to_string()))?;

        if add_to_list {
            tx.execute(
                r#"
                INSERT INTO hash_lists (kind, sha256, dhash, media_type, profile, reason, source, created_at, project_id)
                VALUES (?1, ?2, ?3, ?4, ?5, ?6, 'review_resolve', ?7, ?8)
                "#,
                params![
                    list_kind,
                    item.sha256,
                    item.dhash,
                    item.media_type,
                    item.profile,
                    note.unwrap_or(if list_kind == "white" {
                        "人工复核误杀加白"
                    } else {
                        "人工复核确认加黑"
                    }),
                    now,
                    project_id,
                ],
            )
            .map_err(|e| NsfwError::DbError(e.to_string()))?;
            let _ = tx.execute(
                "DELETE FROM result_cache WHERE sha256 = ?1",
                params![item.sha256],
            );
        }
        tx.commit().map_err(|e| NsfwError::DbError(e.to_string()))?;

        item.status = new_status.into();
        item.resolved_by = Some(resolved_by.into());
        item.resolved_at = Some(now);
        item.resolution_note = note.map(str::to_string);
        Ok(Some(item))
    }

    pub fn expire_overdue_reviews(&self) -> Result<usize, NsfwError> {
        let now = now_unix_secs();
        let conn = self.conn.lock().map_err(|_| NsfwError::DbError("store lock poisoned".into()))?;
        let n = conn
            .execute(
                r#"
                UPDATE review_queue
                SET status = CASE timeout_action
                        WHEN 'auto_approve' THEN 'approved'
                        WHEN 'auto_block' THEN 'blocked'
                        ELSE 'expired'
                    END,
                    resolved_by = 'sla-timeout',
                    resolved_at = ?1,
                    resolution_note = CASE timeout_action
                        WHEN 'auto_approve' THEN 'SLA 超时自动放行'
                        WHEN 'auto_block' THEN 'SLA 超时自动拦截'
                        ELSE 'SLA 超时归档'
                    END
                WHERE status = 'pending' AND expires_at IS NOT NULL AND expires_at <= ?1
                "#,
                params![now],
            )
            .map_err(|e| NsfwError::DbError(e.to_string()))?;
        Ok(n)
    }

    pub fn prune_expired(&self, retention_days: u64) -> Result<(usize, usize, usize), NsfwError> {
        const PRUNE_BATCH: i64 = 1000;
        const MAX_BATCHES: usize = 50;
        let reviews_expired = self.expire_overdue_reviews()?;
        let now = now_unix_secs();
        let audit_cutoff = now.saturating_sub((retention_days as i64) * 86_400);
        let conn = self.conn.lock().map_err(|_| NsfwError::DbError("store lock poisoned".into()))?;
        let mut cache_del = 0usize;
        for _ in 0..MAX_BATCHES {
            let n = conn
                .execute(
                    "DELETE FROM result_cache WHERE cache_key IN (SELECT cache_key FROM result_cache WHERE expires_at <= ?1 LIMIT ?2)",
                    params![now, PRUNE_BATCH],
                )
                .map_err(|e| NsfwError::DbError(e.to_string()))?;
            cache_del += n;
            if (n as i64) < PRUNE_BATCH {
                break;
            }
        }
        let mut audit_del = 0usize;
        for _ in 0..MAX_BATCHES {
            let n = conn
                .execute(
                    "DELETE FROM audit_logs WHERE id IN (SELECT id FROM audit_logs WHERE ts < ?1 LIMIT ?2)",
                    params![audit_cutoff, PRUNE_BATCH],
                )
                .map_err(|e| NsfwError::DbError(e.to_string()))?;
            audit_del += n;
            if (n as i64) < PRUNE_BATCH {
                break;
            }
        }
        for _ in 0..MAX_BATCHES {
            let n = conn
                .execute(
                    "DELETE FROM sessions WHERE token_hash IN (SELECT token_hash FROM sessions WHERE expires_at <= ?1 LIMIT ?2)",
                    params![now, PRUNE_BATCH],
                )
                .unwrap_or(0);
            if (n as i64) < PRUNE_BATCH {
                break;
            }
        }
        for _ in 0..MAX_BATCHES {
            let n = conn
                .execute(
                    "DELETE FROM evidence_access_logs WHERE id IN (SELECT id FROM evidence_access_logs WHERE ts < ?1 LIMIT ?2)",
                    params![audit_cutoff, PRUNE_BATCH],
                )
                .unwrap_or(0);
            if (n as i64) < PRUNE_BATCH {
                break;
            }
        }
        Ok((cache_del, audit_del, reviews_expired))
    }

    pub fn stats(&self) -> Result<StoreStats, NsfwError> {
        let now = now_unix_secs();
        let conn = self.conn.lock().map_err(|_| NsfwError::DbError("store lock poisoned".into()))?;
        let (audit_total, pass_count, review_count, block_count): (i64, i64, i64, i64) = conn
            .query_row(
                "SELECT COUNT(*), COALESCE(SUM(CASE WHEN decision = 'pass' THEN 1 ELSE 0 END), 0), COALESCE(SUM(CASE WHEN decision = 'review' THEN 1 ELSE 0 END), 0), COALESCE(SUM(CASE WHEN decision = 'block' THEN 1 ELSE 0 END), 0) FROM audit_logs",
                [],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
            )
            .unwrap_or((0, 0, 0, 0));
        let (blacklist_count, whitelist_count): (i64, i64) = conn
            .query_row(
                "SELECT COALESCE(SUM(CASE WHEN kind = 'block' THEN 1 ELSE 0 END), 0), COALESCE(SUM(CASE WHEN kind = 'white' THEN 1 ELSE 0 END), 0) FROM hash_lists WHERE expires_at IS NULL OR expires_at > ?1",
                params![now],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .unwrap_or((0, 0));
        let pending_reviews: i64 = conn
            .query_row(
                "SELECT COUNT(*) FROM review_queue WHERE status = 'pending'",
                [],
                |r| r.get(0),
            )
            .unwrap_or(0);
        let cache_count: i64 = conn
            .query_row(
                "SELECT COUNT(*) FROM result_cache WHERE expires_at > ?1",
                params![now],
                |r| r.get(0),
            )
            .unwrap_or(0);
        Ok(StoreStats {
            audit_total: audit_total.max(0) as u64,
            pass_count: pass_count.max(0) as u64,
            review_count: review_count.max(0) as u64,
            block_count: block_count.max(0) as u64,
            pending_reviews: pending_reviews.max(0) as u64,
            blacklist_count: blacklist_count.max(0) as u64,
            whitelist_count: whitelist_count.max(0) as u64,
            cache_count: cache_count.max(0) as u64,
        })
    }
}

fn row_to_list_entry(r: &rusqlite::Row<'_>) -> rusqlite::Result<HashListEntry> {
    Ok(HashListEntry {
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
    })
}

fn row_to_review(r: &rusqlite::Row<'_>) -> rusqlite::Result<ReviewQueueItem> {
    let hit_count: i64 = r.get(11)?;
    Ok(ReviewQueueItem {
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
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lists_cache_review_loop_and_audit_work() {
        let store = ModerationStore::open_in_memory().unwrap();
        // Set cache, then verify blacklist invalidates cache.
        store
            .set_cached("sha1:default:normal", "sha1", "default", "pass", "pass", 0.01, "l1", "{}", 3600)
            .unwrap();
        assert!(store.get_cached("sha1:default:normal").unwrap().is_some());

        let audit_id = store
            .insert_audit(NewAuditLog {
                media_type: "image",
                sha256: "sha1",
                dhash: Some("00000000000000ff"),
                profile: "default",
                trust_level: "normal",
                decision: "review",
                action: "review",
                l1_decision: Some("review"),
                risk_score: 0.42,
                stage: "l1-refine",
                model: Some("i3+freepik"),
                cloud_request_id: None,
                summary_json: "{}",
                project_id: 1,
                actor: "anonymous",
                evidence_id: None,
            })
            .unwrap();

        let rev_id = store
            .enqueue_review(Some(audit_id), "image", "sha1", Some("00000000000000ff"), "default", "normal", 0.42, "borderline")
            .unwrap();

        let resolved = store
            .resolve_review(rev_id, "block", true, "reviewer", Some("confirmed"))
            .unwrap()
            .unwrap();
        assert_eq!(resolved.status, "blocked");
        // Cache should have been invalidated.
        assert!(store.get_cached("sha1:default:normal").unwrap().is_none());

        // Exact SHA-256 blacklist match.
        let hit_exact = store
            .check_hash_lists("sha1", None, "image", "default", 4)
            .unwrap()
            .unwrap();
        assert_eq!(hit_exact.entry.kind, "block");
        assert_eq!(hit_exact.match_mode, "sha256");

        // Near-duplicate dHash match (1-bit diff: 0xff vs 0xfe).
        let hit_dhash = store
            .check_hash_lists("different_sha", Some(0x0000_0000_0000_00fe), "image", "default", 4)
            .unwrap()
            .unwrap();
        assert_eq!(hit_dhash.match_mode, "dhash");
        assert_eq!(hit_dhash.distance, 1);

        let stats = store.stats().unwrap();
        assert_eq!(stats.audit_total, 1);
        assert_eq!(stats.blacklist_count, 1);
        assert_eq!(stats.pending_reviews, 0);

        // Deduplication merges repeated pending items for same (sha256, media_type, profile).
        let o1 = store
            .enqueue_review_with_sla(None, "image", "dup_sha", None, "default", "normal", 0.30, "first", 3600, "auto_block")
            .unwrap();
        let o2 = store
            .enqueue_review_with_sla(None, "image", "dup_sha", None, "default", "normal", 0.55, "second", 3600, "auto_block")
            .unwrap();
        assert_eq!(o1.id, o2.id);
        assert!(!o1.deduped);
        assert!(o2.deduped);
        assert_eq!(o2.hit_count, 2);

        // Overdue SLA review auto-converges.
        {
            let conn = store.conn.lock().unwrap();
            conn.execute("UPDATE review_queue SET expires_at = 1 WHERE id = ?1", params![o1.id]).unwrap();
        }
        let expired = store.expire_overdue_reviews().unwrap();
        assert_eq!(expired, 1);
        let done = store.list_reviews(Some("blocked"), 10, 0).unwrap();
        assert!(done.iter().any(|x| x.id == o1.id && x.resolved_by.as_deref() == Some("sla-timeout")));
    }
}
