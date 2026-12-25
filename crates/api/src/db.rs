//! Unified async database facade supporting SQLite (default single-node),
//! PostgreSQL (`feature = "postgres"`), and MySQL/MariaDB (`feature = "mysql"`).

use std::path::{Path, PathBuf};
use std::sync::Arc;

use nsfwrs::{
    AuditFilter, AuditLogEntry, CachedResult, DashboardMetrics, EnqueueReviewOutcome,
    EvidenceAccessLog, EvidenceRecord, HashListEntry, HashListMatch, ModerationStore, NewAuditLog,
    NewListEntry, NsfwError, ProjectRecord, ProjectWithSecret, ReviewQueueItem, StoreStats,
    UserAuthRow, UserRecord,
};

#[cfg(feature = "postgres")]
use crate::db_pg;
#[cfg(feature = "mysql")]
use crate::db_mysql;

pub enum StoreBackend {
    Sqlite(Arc<ModerationStore>),
    #[cfg(feature = "postgres")]
    Postgres(sqlx::PgPool),
    #[cfg(feature = "mysql")]
    Mysql(sqlx::MySqlPool),
}

pub struct AppStore {
    inner: StoreBackend,
}

async fn run_sqlite<T, F>(s: &Arc<ModerationStore>, f: F) -> Result<T, NsfwError>
where
    T: Send + 'static,
    F: FnOnce(&ModerationStore) -> Result<T, NsfwError> + Send + 'static,
{
    let s = Arc::clone(s);
    tokio::task::spawn_blocking(move || f(&s))
        .await
        .map_err(|e| NsfwError::DbError(e.to_string()))?
}

impl AppStore {
    pub async fn connect(db_url: Option<&str>, fallback_sqlite_path: &Path) -> Result<(Self, String), NsfwError> {
        let raw = db_url.map(str::trim).filter(|s| !s.is_empty());
        match raw {
            None => {
                let s = ModerationStore::open(fallback_sqlite_path)?;
                Ok((
                    Self {
                        inner: StoreBackend::Sqlite(Arc::new(s)),
                    },
                    format!("sqlite:{}", fallback_sqlite_path.display()),
                ))
            }
            Some(url) if url.starts_with("sqlite://") || url == "sqlite::memory:" => {
                let s = if url == "sqlite::memory:" {
                    ModerationStore::open_in_memory()?
                } else {
                    let p = url.trim_start_matches("sqlite://");
                    ModerationStore::open(Path::new(p))?
                };
                Ok((
                    Self {
                        inner: StoreBackend::Sqlite(Arc::new(s)),
                    },
                    url.to_string(),
                ))
            }
            Some(url) if url.starts_with("postgres://") || url.starts_with("postgresql://") => {
                #[cfg(feature = "postgres")]
                {
                    let pool = db_pg::connect_and_init(url).await?;
                    Ok((Self { inner: StoreBackend::Postgres(pool) }, redact_url(url)))
                }
                #[cfg(not(feature = "postgres"))]
                {
                    let _ = url;
                    Err(NsfwError::ConfigError(
                        "NSFWRS_DB_URL uses postgres://, but nsfwrs was compiled without feature 'postgres'".into(),
                    ))
                }
            }
            Some(url) if url.starts_with("mysql://") || url.starts_with("mariadb://") => {
                #[cfg(feature = "mysql")]
                {
                    let normalized = if url.starts_with("mariadb://") {
                        format!("mysql://{}", url.trim_start_matches("mariadb://"))
                    } else {
                        url.to_string()
                    };
                    let pool = db_mysql::connect_and_init(&normalized).await?;
                    Ok((Self { inner: StoreBackend::Mysql(pool) }, redact_url(url)))
                }
                #[cfg(not(feature = "mysql"))]
                {
                    let _ = url;
                    Err(NsfwError::ConfigError(
                        "NSFWRS_DB_URL uses mysql://, but nsfwrs was compiled without feature 'mysql'".into(),
                    ))
                }
            }
            Some(other) => {
                // Treat bare file paths as SQLite for convenience.
                if !other.contains("://") {
                    let pb = PathBuf::from(other);
                    let s = ModerationStore::open(&pb)?;
                    return Ok((
                        Self {
                            inner: StoreBackend::Sqlite(Arc::new(s)),
                        },
                        format!("sqlite:{}", pb.display()),
                    ));
                }
                Err(NsfwError::ConfigError(format!(
                    "Unsupported NSFWRS_DB_URL scheme: {} (supported: sqlite://, postgres://, mysql://, mariadb://)",
                    redact_url(other)
                )))
            }
        }
    }

    pub fn backend_name(&self) -> &'static str {
        match self.inner {
            StoreBackend::Sqlite(_) => "sqlite",
            #[cfg(feature = "postgres")]
            StoreBackend::Postgres(_) => "postgres",
            #[cfg(feature = "mysql")]
            StoreBackend::Mysql(_) => "mysql",
        }
    }

    pub fn is_clustered(&self) -> bool {
        !matches!(self.inner, StoreBackend::Sqlite(_))
    }

    pub async fn check_hash_lists(
        &self,
        sha256: &str,
        dhash: Option<u64>,
        media_type: &str,
        profile: &str,
        max_dhash_distance: u32,
        project_id: i64,
    ) -> Result<Option<HashListMatch>, NsfwError> {
        match &self.inner {
            StoreBackend::Sqlite(s) => {
                let s = Arc::clone(s);
                let sha = sha256.to_string();
                let mt = media_type.to_string();
                let prof = profile.to_string();
                tokio::task::spawn_blocking(move || {
                    s.check_hash_lists_for_project(&sha, dhash, &mt, &prof, max_dhash_distance, project_id)
                })
                .await
                .map_err(|e| NsfwError::DbError(e.to_string()))?
            }
            #[cfg(feature = "postgres")]
            StoreBackend::Postgres(p) => db_pg::check_hash_lists_for_project(p, sha256, dhash, media_type, profile, max_dhash_distance, project_id).await,
            #[cfg(feature = "mysql")]
            StoreBackend::Mysql(p) => db_mysql::check_hash_lists_for_project(p, sha256, dhash, media_type, profile, max_dhash_distance, project_id).await,
        }
    }

    pub async fn add_list_entry(&self, item: NewListEntry<'_>) -> Result<i64, NsfwError> {
        match &self.inner {
            StoreBackend::Sqlite(s) => {
                let kind = item.kind.to_string();
                let sha256 = item.sha256.map(str::to_string);
                let dhash = item.dhash.map(str::to_string);
                let media_type = item.media_type.to_string();
                let profile = item.profile.to_string();
                let reason = item.reason.to_string();
                let source = item.source.to_string();
                let expires_at = item.expires_at;
                run_sqlite(s, move |s| {
                    s.add_list_entry(NewListEntry {
                        kind: &kind,
                        sha256: sha256.as_deref(),
                        dhash: dhash.as_deref(),
                        media_type: &media_type,
                        profile: &profile,
                        reason: &reason,
                        source: &source,
                        expires_at,
                    })
                })
                .await
            }
            #[cfg(feature = "postgres")]
            StoreBackend::Postgres(p) => db_pg::add_list_entry(p, item).await,
            #[cfg(feature = "mysql")]
            StoreBackend::Mysql(p) => db_mysql::add_list_entry(p, item).await,
        }
    }

    pub async fn delete_list_entry(&self, id: i64) -> Result<bool, NsfwError> {
        match &self.inner {
            StoreBackend::Sqlite(s) => run_sqlite(s, move |s| s.delete_list_entry(id)).await,
            #[cfg(feature = "postgres")]
            StoreBackend::Postgres(p) => db_pg::delete_list_entry(p, id).await,
            #[cfg(feature = "mysql")]
            StoreBackend::Mysql(p) => db_mysql::delete_list_entry(p, id).await,
        }
    }

    pub async fn get_cached(&self, cache_key: &str) -> Result<Option<CachedResult>, NsfwError> {
        match &self.inner {
            StoreBackend::Sqlite(s) => {
                let key = cache_key.to_string();
                run_sqlite(s, move |s| s.get_cached(&key)).await
            }
            #[cfg(feature = "postgres")]
            StoreBackend::Postgres(p) => db_pg::get_cached(p, cache_key).await,
            #[cfg(feature = "mysql")]
            StoreBackend::Mysql(p) => db_mysql::get_cached(p, cache_key).await,
        }
    }

    #[allow(clippy::too_many_arguments)]
    pub async fn set_cached(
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
        match &self.inner {
            StoreBackend::Sqlite(s) => {
                let cache_key = cache_key.to_string();
                let sha256 = sha256.to_string();
                let profile = profile.to_string();
                let decision = decision.to_string();
                let action = action.to_string();
                let stage = stage.to_string();
                let payload_json = payload_json.to_string();
                run_sqlite(s, move |s| {
                    s.set_cached(&cache_key, &sha256, &profile, &decision, &action, risk_score, &stage, &payload_json, ttl_secs)
                })
                .await
            }
            #[cfg(feature = "postgres")]
            StoreBackend::Postgres(p) => db_pg::set_cached(p, cache_key, sha256, profile, decision, action, risk_score, stage, payload_json, ttl_secs).await,
            #[cfg(feature = "mysql")]
            StoreBackend::Mysql(p) => db_mysql::set_cached(p, cache_key, sha256, profile, decision, action, risk_score, stage, payload_json, ttl_secs).await,
        }
    }

    pub async fn insert_audit(&self, entry: NewAuditLog<'_>) -> Result<i64, NsfwError> {
        match &self.inner {
            StoreBackend::Sqlite(s) => {
                let media_type = entry.media_type.to_string();
                let sha256 = entry.sha256.to_string();
                let dhash = entry.dhash.map(str::to_string);
                let profile = entry.profile.to_string();
                let trust_level = entry.trust_level.to_string();
                let decision = entry.decision.to_string();
                let action = entry.action.to_string();
                let l1_decision = entry.l1_decision.map(str::to_string);
                let risk_score = entry.risk_score;
                let stage = entry.stage.to_string();
                let model = entry.model.map(str::to_string);
                let cloud_request_id = entry.cloud_request_id.map(str::to_string);
                let summary_json = entry.summary_json.to_string();
                run_sqlite(s, move |s| {
                    s.insert_audit(NewAuditLog {
                        media_type: &media_type,
                        sha256: &sha256,
                        dhash: dhash.as_deref(),
                        profile: &profile,
                        trust_level: &trust_level,
                        decision: &decision,
                        action: &action,
                        l1_decision: l1_decision.as_deref(),
                        risk_score,
                        stage: &stage,
                        model: model.as_deref(),
                        cloud_request_id: cloud_request_id.as_deref(),
                        summary_json: &summary_json,
                    })
                })
                .await
            }
            #[cfg(feature = "postgres")]
            StoreBackend::Postgres(p) => db_pg::insert_audit(p, entry).await,
            #[cfg(feature = "mysql")]
            StoreBackend::Mysql(p) => db_mysql::insert_audit(p, entry).await,
        }
    }

    pub async fn count_recent_hash_scoped(
        &self,
        sha256: &str,
        project_id: i64,
        window_secs: i64,
    ) -> Result<u64, NsfwError> {
        match &self.inner {
            StoreBackend::Sqlite(s) => {
                let sha256 = sha256.to_string();
                run_sqlite(s, move |s| s.count_recent_hash_scoped(&sha256, project_id, window_secs)).await
            }
            #[cfg(feature = "postgres")]
            StoreBackend::Postgres(p) => db_pg::count_recent_hash_scoped(p, sha256, project_id, window_secs).await,
            #[cfg(feature = "mysql")]
            StoreBackend::Mysql(p) => db_mysql::count_recent_hash_scoped(p, sha256, project_id, window_secs).await,
        }
    }

    #[allow(clippy::too_many_arguments)]
    pub async fn enqueue_review_with_sla(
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
        match &self.inner {
            StoreBackend::Sqlite(s) => {
                let media_type = media_type.to_string();
                let sha256 = sha256.to_string();
                let dhash = dhash.map(str::to_string);
                let profile = profile.to_string();
                let trust_level = trust_level.to_string();
                let reason = reason.to_string();
                let timeout_action = timeout_action.to_string();
                run_sqlite(s, move |s| {
                    s.enqueue_review_with_sla(audit_id, &media_type, &sha256, dhash.as_deref(), &profile, &trust_level, risk_score, &reason, sla_secs, &timeout_action)
                })
                .await
            }
            #[cfg(feature = "postgres")]
            StoreBackend::Postgres(p) => db_pg::enqueue_review_with_sla(p, audit_id, media_type, sha256, dhash, profile, trust_level, risk_score, reason, sla_secs, timeout_action).await,
            #[cfg(feature = "mysql")]
            StoreBackend::Mysql(p) => db_mysql::enqueue_review_with_sla(p, audit_id, media_type, sha256, dhash, profile, trust_level, risk_score, reason, sla_secs, timeout_action).await,
        }
    }

    pub async fn resolve_review(
        &self,
        id: i64,
        action: &str,
        add_to_list: bool,
        resolved_by: &str,
        note: Option<&str>,
    ) -> Result<Option<ReviewQueueItem>, NsfwError> {
        match &self.inner {
            StoreBackend::Sqlite(s) => {
                let action = action.to_string();
                let resolved_by = resolved_by.to_string();
                let note = note.map(str::to_string);
                run_sqlite(s, move |s| s.resolve_review(id, &action, add_to_list, &resolved_by, note.as_deref())).await
            }
            #[cfg(feature = "postgres")]
            StoreBackend::Postgres(p) => db_pg::resolve_review(p, id, action, add_to_list, resolved_by, note).await,
            #[cfg(feature = "mysql")]
            StoreBackend::Mysql(p) => db_mysql::resolve_review(p, id, action, add_to_list, resolved_by, note).await,
        }
    }

    pub async fn prune_expired(&self, retention_days: u64) -> Result<(usize, usize, usize), NsfwError> {
        match &self.inner {
            StoreBackend::Sqlite(s) => run_sqlite(s, move |s| s.prune_expired(retention_days)).await,
            #[cfg(feature = "postgres")]
            StoreBackend::Postgres(p) => db_pg::prune_expired(p, retention_days).await,
            #[cfg(feature = "mysql")]
            StoreBackend::Mysql(p) => db_mysql::prune_expired(p, retention_days).await,
        }
    }

    pub async fn stats(&self) -> Result<StoreStats, NsfwError> {
        self.stats_scoped(None).await
    }

    pub async fn stats_scoped(&self, allowed: Option<&[i64]>) -> Result<StoreStats, NsfwError> {
        match &self.inner {
            StoreBackend::Sqlite(s) => {
                let allowed = allowed.map(|a| a.to_vec());
                run_sqlite(s, move |s| s.stats_scoped(allowed.as_deref())).await
            }
            #[cfg(feature = "postgres")]
            StoreBackend::Postgres(p) => db_pg::stats_scoped(p, allowed).await,
            #[cfg(feature = "mysql")]
            StoreBackend::Mysql(p) => db_mysql::stats_scoped(p, allowed).await,
        }
    }

    pub async fn list_projects(&self, allowed: Option<&[i64]>) -> Result<Vec<ProjectRecord>, NsfwError> {
        match &self.inner {
            StoreBackend::Sqlite(s) => {
                let allowed = allowed.map(|a| a.to_vec());
                run_sqlite(s, move |s| s.list_projects(allowed.as_deref())).await
            }
            #[cfg(feature = "postgres")]
            StoreBackend::Postgres(p) => db_pg::list_projects(p, allowed).await,
            #[cfg(feature = "mysql")]
            StoreBackend::Mysql(p) => db_mysql::list_projects(p, allowed).await,
        }
    }

    pub async fn get_project(&self, id: i64) -> Result<Option<ProjectRecord>, NsfwError> {
        match &self.inner {
            StoreBackend::Sqlite(s) => run_sqlite(s, move |s| s.get_project(id)).await,
            #[cfg(feature = "postgres")]
            StoreBackend::Postgres(p) => db_pg::get_project(p, id).await,
            #[cfg(feature = "mysql")]
            StoreBackend::Mysql(p) => db_mysql::get_project(p, id).await,
        }
    }

    pub async fn get_project_by_key_hash(&self, key_hash: &str) -> Result<Option<ProjectWithSecret>, NsfwError> {
        match &self.inner {
            StoreBackend::Sqlite(s) => {
                let key_hash = key_hash.to_string();
                run_sqlite(s, move |s| s.get_project_by_key_hash(&key_hash)).await
            }
            #[cfg(feature = "postgres")]
            StoreBackend::Postgres(p) => db_pg::get_project_by_key_hash(p, key_hash).await,
            #[cfg(feature = "mysql")]
            StoreBackend::Mysql(p) => db_mysql::get_project_by_key_hash(p, key_hash).await,
        }
    }

    #[allow(clippy::too_many_arguments)]
    pub async fn create_project(
        &self,
        slug: &str,
        name: &str,
        default_profile: &str,
        evidence_mode: &str,
        retention_days: u64,
        api_key_hash: Option<&str>,
        api_key_prefix: Option<&str>,
    ) -> Result<ProjectRecord, NsfwError> {
        match &self.inner {
            StoreBackend::Sqlite(s) => {
                let slug = slug.to_string();
                let name = name.to_string();
                let default_profile = default_profile.to_string();
                let evidence_mode = evidence_mode.to_string();
                let api_key_hash = api_key_hash.map(str::to_string);
                let api_key_prefix = api_key_prefix.map(str::to_string);
                run_sqlite(s, move |s| {
                    s.create_project(&slug, &name, &default_profile, &evidence_mode, retention_days, api_key_hash.as_deref(), api_key_prefix.as_deref())
                })
                .await
            }
            #[cfg(feature = "postgres")]
            StoreBackend::Postgres(p) => db_pg::create_project(p, slug, name, default_profile, evidence_mode, retention_days, api_key_hash, api_key_prefix).await,
            #[cfg(feature = "mysql")]
            StoreBackend::Mysql(p) => db_mysql::create_project(p, slug, name, default_profile, evidence_mode, retention_days, api_key_hash, api_key_prefix).await,
        }
    }

    pub async fn update_project(
        &self,
        id: i64,
        name: &str,
        default_profile: &str,
        evidence_mode: &str,
        retention_days: u64,
    ) -> Result<Option<ProjectRecord>, NsfwError> {
        match &self.inner {
            StoreBackend::Sqlite(s) => {
                let name = name.to_string();
                let default_profile = default_profile.to_string();
                let evidence_mode = evidence_mode.to_string();
                run_sqlite(s, move |s| s.update_project(id, &name, &default_profile, &evidence_mode, retention_days)).await
            }
            #[cfg(feature = "postgres")]
            StoreBackend::Postgres(p) => db_pg::update_project(p, id, name, default_profile, evidence_mode, retention_days).await,
            #[cfg(feature = "mysql")]
            StoreBackend::Mysql(p) => db_mysql::update_project(p, id, name, default_profile, evidence_mode, retention_days).await,
        }
    }

    pub async fn set_project_api_key(&self, id: i64, api_key_hash: &str, api_key_prefix: &str) -> Result<bool, NsfwError> {
        match &self.inner {
            StoreBackend::Sqlite(s) => {
                let api_key_hash = api_key_hash.to_string();
                let api_key_prefix = api_key_prefix.to_string();
                run_sqlite(s, move |s| s.set_project_api_key(id, &api_key_hash, &api_key_prefix)).await
            }
            #[cfg(feature = "postgres")]
            StoreBackend::Postgres(p) => db_pg::set_project_api_key(p, id, api_key_hash, api_key_prefix).await,
            #[cfg(feature = "mysql")]
            StoreBackend::Mysql(p) => db_mysql::set_project_api_key(p, id, api_key_hash, api_key_prefix).await,
        }
    }

    pub async fn delete_project(&self, id: i64) -> Result<bool, NsfwError> {
        match &self.inner {
            StoreBackend::Sqlite(s) => run_sqlite(s, move |s| s.delete_project(id)).await,
            #[cfg(feature = "postgres")]
            StoreBackend::Postgres(p) => db_pg::delete_project(p, id).await,
            #[cfg(feature = "mysql")]
            StoreBackend::Mysql(p) => db_mysql::delete_project(p, id).await,
        }
    }

    pub async fn count_users(&self) -> Result<u64, NsfwError> {
        match &self.inner {
            StoreBackend::Sqlite(s) => run_sqlite(s, |s| s.count_users()).await,
            #[cfg(feature = "postgres")]
            StoreBackend::Postgres(p) => db_pg::count_users(p).await,
            #[cfg(feature = "mysql")]
            StoreBackend::Mysql(p) => db_mysql::count_users(p).await,
        }
    }

    pub async fn create_initial_admin(
        &self,
        username: &str,
        password_hash: &str,
        display_name: &str,
    ) -> Result<Option<UserRecord>, NsfwError> {
        match &self.inner {
            StoreBackend::Sqlite(s) => {
                let s = Arc::clone(s);
                let u = username.to_string();
                let pw = password_hash.to_string();
                let dn = display_name.to_string();
                tokio::task::spawn_blocking(move || s.create_initial_admin(&u, &pw, &dn))
                    .await
                    .map_err(|e| NsfwError::DbError(e.to_string()))?
            }
            #[cfg(feature = "postgres")]
            StoreBackend::Postgres(p) => db_pg::create_initial_admin(p, username, password_hash, display_name).await,
            #[cfg(feature = "mysql")]
            StoreBackend::Mysql(p) => db_mysql::create_initial_admin(p, username, password_hash, display_name).await,
        }
    }

    pub async fn create_user(
        &self,
        username: &str,
        password_hash: &str,
        display_name: &str,
        role: &str,
        project_ids: &[i64],
    ) -> Result<UserRecord, NsfwError> {
        match &self.inner {
            StoreBackend::Sqlite(s) => {
                let username = username.to_string();
                let password_hash = password_hash.to_string();
                let display_name = display_name.to_string();
                let role = role.to_string();
                let project_ids = project_ids.to_vec();
                run_sqlite(s, move |s| s.create_user(&username, &password_hash, &display_name, &role, &project_ids)).await
            }
            #[cfg(feature = "postgres")]
            StoreBackend::Postgres(p) => db_pg::create_user(p, username, password_hash, display_name, role, project_ids).await,
            #[cfg(feature = "mysql")]
            StoreBackend::Mysql(p) => db_mysql::create_user(p, username, password_hash, display_name, role, project_ids).await,
        }
    }

    pub async fn get_user_for_login(&self, username: &str) -> Result<Option<UserAuthRow>, NsfwError> {
        match &self.inner {
            StoreBackend::Sqlite(s) => {
                let username = username.to_string();
                run_sqlite(s, move |s| s.get_user_for_login(&username)).await
            }
            #[cfg(feature = "postgres")]
            StoreBackend::Postgres(p) => db_pg::get_user_for_login(p, username).await,
            #[cfg(feature = "mysql")]
            StoreBackend::Mysql(p) => db_mysql::get_user_for_login(p, username).await,
        }
    }

    pub async fn list_users(&self) -> Result<Vec<UserRecord>, NsfwError> {
        match &self.inner {
            StoreBackend::Sqlite(s) => run_sqlite(s, |s| s.list_users()).await,
            #[cfg(feature = "postgres")]
            StoreBackend::Postgres(p) => db_pg::list_users(p).await,
            #[cfg(feature = "mysql")]
            StoreBackend::Mysql(p) => db_mysql::list_users(p).await,
        }
    }

    pub async fn update_user(
        &self,
        id: i64,
        display_name: &str,
        role: &str,
        project_ids: &[i64],
        disabled: bool,
        new_password_hash: Option<&str>,
    ) -> Result<Option<UserRecord>, NsfwError> {
        match &self.inner {
            StoreBackend::Sqlite(s) => {
                let display_name = display_name.to_string();
                let role = role.to_string();
                let project_ids = project_ids.to_vec();
                let new_password_hash = new_password_hash.map(str::to_string);
                run_sqlite(s, move |s| {
                    s.update_user(id, &display_name, &role, &project_ids, disabled, new_password_hash.as_deref())
                })
                .await
            }
            #[cfg(feature = "postgres")]
            StoreBackend::Postgres(p) => db_pg::update_user(p, id, display_name, role, project_ids, disabled, new_password_hash).await,
            #[cfg(feature = "mysql")]
            StoreBackend::Mysql(p) => db_mysql::update_user(p, id, display_name, role, project_ids, disabled, new_password_hash).await,
        }
    }

    pub async fn delete_user(&self, id: i64) -> Result<bool, NsfwError> {
        match &self.inner {
            StoreBackend::Sqlite(s) => run_sqlite(s, move |s| s.delete_user(id)).await,
            #[cfg(feature = "postgres")]
            StoreBackend::Postgres(p) => db_pg::delete_user(p, id).await,
            #[cfg(feature = "mysql")]
            StoreBackend::Mysql(p) => db_mysql::delete_user(p, id).await,
        }
    }

    pub async fn create_session(&self, token_hash: &str, user_id: i64, ttl_secs: i64) -> Result<(), NsfwError> {
        match &self.inner {
            StoreBackend::Sqlite(s) => {
                let token_hash = token_hash.to_string();
                run_sqlite(s, move |s| s.create_session(&token_hash, user_id, ttl_secs)).await
            }
            #[cfg(feature = "postgres")]
            StoreBackend::Postgres(p) => db_pg::create_session(p, token_hash, user_id, ttl_secs).await,
            #[cfg(feature = "mysql")]
            StoreBackend::Mysql(p) => db_mysql::create_session(p, token_hash, user_id, ttl_secs).await,
        }
    }

    pub async fn get_session_user(&self, token_hash: &str) -> Result<Option<UserRecord>, NsfwError> {
        match &self.inner {
            StoreBackend::Sqlite(s) => {
                let token_hash = token_hash.to_string();
                run_sqlite(s, move |s| s.get_session_user(&token_hash)).await
            }
            #[cfg(feature = "postgres")]
            StoreBackend::Postgres(p) => db_pg::get_session_user(p, token_hash).await,
            #[cfg(feature = "mysql")]
            StoreBackend::Mysql(p) => db_mysql::get_session_user(p, token_hash).await,
        }
    }

    pub async fn delete_session(&self, token_hash: &str) -> Result<(), NsfwError> {
        match &self.inner {
            StoreBackend::Sqlite(s) => {
                let token_hash = token_hash.to_string();
                run_sqlite(s, move |s| s.delete_session(&token_hash)).await
            }
            #[cfg(feature = "postgres")]
            StoreBackend::Postgres(p) => db_pg::delete_session(p, token_hash).await,
            #[cfg(feature = "mysql")]
            StoreBackend::Mysql(p) => db_mysql::delete_session(p, token_hash).await,
        }
    }

    #[allow(clippy::too_many_arguments)]
    pub async fn insert_evidence(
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
        match &self.inner {
            StoreBackend::Sqlite(s) => {
                let backend = backend.to_string();
                let object_key = object_key.to_string();
                let content_type = content_type.to_string();
                let mode = mode.to_string();
                run_sqlite(s, move |s| {
                    s.insert_evidence(audit_id, project_id, &backend, &object_key, &content_type, size_bytes, &mode, ttl_secs)
                })
                .await
            }
            #[cfg(feature = "postgres")]
            StoreBackend::Postgres(p) => db_pg::insert_evidence(p, audit_id, project_id, backend, object_key, content_type, size_bytes, mode, ttl_secs).await,
            #[cfg(feature = "mysql")]
            StoreBackend::Mysql(p) => db_mysql::insert_evidence(p, audit_id, project_id, backend, object_key, content_type, size_bytes, mode, ttl_secs).await,
        }
    }

    pub async fn link_audit_evidence(&self, audit_id: i64, evidence_id: i64) -> Result<(), NsfwError> {
        match &self.inner {
            StoreBackend::Sqlite(s) => run_sqlite(s, move |s| s.link_audit_evidence(audit_id, evidence_id)).await,
            #[cfg(feature = "postgres")]
            StoreBackend::Postgres(p) => db_pg::link_audit_evidence(p, audit_id, evidence_id).await,
            #[cfg(feature = "mysql")]
            StoreBackend::Mysql(p) => db_mysql::link_audit_evidence(p, audit_id, evidence_id).await,
        }
    }

    pub async fn get_evidence_by_audit(&self, audit_id: i64) -> Result<Option<EvidenceRecord>, NsfwError> {
        match &self.inner {
            StoreBackend::Sqlite(s) => run_sqlite(s, move |s| s.get_evidence_by_audit(audit_id)).await,
            #[cfg(feature = "postgres")]
            StoreBackend::Postgres(p) => db_pg::get_evidence_by_audit(p, audit_id).await,
            #[cfg(feature = "mysql")]
            StoreBackend::Mysql(p) => db_mysql::get_evidence_by_audit(p, audit_id).await,
        }
    }

    pub async fn delete_evidence_record(&self, id: i64) -> Result<(), NsfwError> {
        match &self.inner {
            StoreBackend::Sqlite(s) => run_sqlite(s, move |s| s.delete_evidence_record(id)).await,
            #[cfg(feature = "postgres")]
            StoreBackend::Postgres(p) => db_pg::delete_evidence_record(p, id).await,
            #[cfg(feature = "mysql")]
            StoreBackend::Mysql(p) => db_mysql::delete_evidence_record(p, id).await,
        }
    }

    pub async fn take_expired_evidence(&self) -> Result<Vec<EvidenceRecord>, NsfwError> {
        match &self.inner {
            StoreBackend::Sqlite(s) => run_sqlite(s, |s| s.take_expired_evidence()).await,
            #[cfg(feature = "postgres")]
            StoreBackend::Postgres(p) => db_pg::take_expired_evidence(p).await,
            #[cfg(feature = "mysql")]
            StoreBackend::Mysql(p) => db_mysql::take_expired_evidence(p).await,
        }
    }

    pub async fn log_evidence_access(&self, evidence_id: i64, audit_id: i64, project_id: i64, actor: &str, action: &str) -> Result<(), NsfwError> {
        match &self.inner {
            StoreBackend::Sqlite(s) => {
                let actor = actor.to_string();
                let action = action.to_string();
                run_sqlite(s, move |s| s.log_evidence_access(evidence_id, audit_id, project_id, &actor, &action)).await
            }
            #[cfg(feature = "postgres")]
            StoreBackend::Postgres(p) => db_pg::log_evidence_access(p, evidence_id, audit_id, project_id, actor, action).await,
            #[cfg(feature = "mysql")]
            StoreBackend::Mysql(p) => db_mysql::log_evidence_access(p, evidence_id, audit_id, project_id, actor, action).await,
        }
    }

    pub async fn list_evidence_access_logs(&self, allowed: Option<&[i64]>, limit: usize, offset: usize) -> Result<Vec<EvidenceAccessLog>, NsfwError> {
        match &self.inner {
            StoreBackend::Sqlite(s) => {
                let allowed = allowed.map(|a| a.to_vec());
                run_sqlite(s, move |s| s.list_evidence_access_logs(allowed.as_deref(), limit, offset)).await
            }
            #[cfg(feature = "postgres")]
            StoreBackend::Postgres(p) => db_pg::list_evidence_access_logs(p, allowed, limit, offset).await,
            #[cfg(feature = "mysql")]
            StoreBackend::Mysql(p) => db_mysql::list_evidence_access_logs(p, allowed, limit, offset).await,
        }
    }

    pub async fn count_evidence_access_logs(&self, allowed: Option<&[i64]>) -> Result<u64, NsfwError> {
        match &self.inner {
            StoreBackend::Sqlite(s) => {
                let allowed = allowed.map(|a| a.to_vec());
                run_sqlite(s, move |s| s.count_evidence_access_logs(allowed.as_deref())).await
            }
            #[cfg(feature = "postgres")]
            StoreBackend::Postgres(p) => db_pg::count_evidence_access_logs(p, allowed).await,
            #[cfg(feature = "mysql")]
            StoreBackend::Mysql(p) => db_mysql::count_evidence_access_logs(p, allowed).await,
        }
    }

    pub async fn tag_audit_project(&self, audit_id: i64, project_id: i64, actor: &str) {
        match &self.inner {
            StoreBackend::Sqlite(s) => {
                let actor = actor.to_string();
                let _ = run_sqlite(s, move |s| {
                    s.tag_audit_project(audit_id, project_id, &actor);
                    Ok(())
                })
                .await;
            }
            #[cfg(feature = "postgres")]
            StoreBackend::Postgres(p) => db_pg::tag_audit_project(p, audit_id, project_id, actor).await,
            #[cfg(feature = "mysql")]
            StoreBackend::Mysql(p) => db_mysql::tag_audit_project(p, audit_id, project_id, actor).await,
        }
    }

    pub async fn tag_review_project(&self, review_id: i64, project_id: i64) {
        match &self.inner {
            StoreBackend::Sqlite(s) => {
                let _ = run_sqlite(s, move |s| {
                    s.tag_review_project(review_id, project_id);
                    Ok(())
                })
                .await;
            }
            #[cfg(feature = "postgres")]
            StoreBackend::Postgres(p) => db_pg::tag_review_project(p, review_id, project_id).await,
            #[cfg(feature = "mysql")]
            StoreBackend::Mysql(p) => db_mysql::tag_review_project(p, review_id, project_id).await,
        }
    }

    pub async fn tag_list_project(&self, list_id: i64, project_id: i64) {
        match &self.inner {
            StoreBackend::Sqlite(s) => {
                let _ = run_sqlite(s, move |s| {
                    s.tag_list_project(list_id, project_id);
                    Ok(())
                })
                .await;
            }
            #[cfg(feature = "postgres")]
            StoreBackend::Postgres(p) => db_pg::tag_list_project(p, list_id, project_id).await,
            #[cfg(feature = "mysql")]
            StoreBackend::Mysql(p) => db_mysql::tag_list_project(p, list_id, project_id).await,
        }
    }

    pub async fn query_audit_scoped(&self, f: &AuditFilter, allowed: Option<&[i64]>) -> Result<Vec<(AuditLogEntry, i64, String, Option<i64>)>, NsfwError> {
        match &self.inner {
            StoreBackend::Sqlite(s) => {
                let f = f.clone();
                let allowed = allowed.map(|a| a.to_vec());
                run_sqlite(s, move |s| s.query_audit_scoped(&f, allowed.as_deref())).await
            }
            #[cfg(feature = "postgres")]
            StoreBackend::Postgres(p) => db_pg::query_audit_scoped(p, f, allowed).await,
            #[cfg(feature = "mysql")]
            StoreBackend::Mysql(p) => db_mysql::query_audit_scoped(p, f, allowed).await,
        }
    }

    pub async fn count_audit_scoped(&self, f: &AuditFilter, allowed: Option<&[i64]>) -> Result<u64, NsfwError> {
        match &self.inner {
            StoreBackend::Sqlite(s) => {
                let f = f.clone();
                let allowed = allowed.map(|a| a.to_vec());
                run_sqlite(s, move |s| s.count_audit_scoped(&f, allowed.as_deref())).await
            }
            #[cfg(feature = "postgres")]
            StoreBackend::Postgres(p) => db_pg::count_audit_scoped(p, f, allowed).await,
            #[cfg(feature = "mysql")]
            StoreBackend::Mysql(p) => db_mysql::count_audit_scoped(p, f, allowed).await,
        }
    }

    pub async fn list_reviews_scoped(&self, status: Option<&str>, allowed: Option<&[i64]>, limit: usize, offset: usize) -> Result<Vec<(ReviewQueueItem, i64, Option<i64>)>, NsfwError> {
        match &self.inner {
            StoreBackend::Sqlite(s) => {
                let status = status.map(str::to_string);
                let allowed = allowed.map(|a| a.to_vec());
                run_sqlite(s, move |s| s.list_reviews_scoped(status.as_deref(), allowed.as_deref(), limit, offset)).await
            }
            #[cfg(feature = "postgres")]
            StoreBackend::Postgres(p) => db_pg::list_reviews_scoped(p, status, allowed, limit, offset).await,
            #[cfg(feature = "mysql")]
            StoreBackend::Mysql(p) => db_mysql::list_reviews_scoped(p, status, allowed, limit, offset).await,
        }
    }

    pub async fn count_reviews_scoped(&self, status: Option<&str>, allowed: Option<&[i64]>) -> Result<u64, NsfwError> {
        match &self.inner {
            StoreBackend::Sqlite(s) => {
                let status = status.map(str::to_string);
                let allowed = allowed.map(|a| a.to_vec());
                run_sqlite(s, move |s| s.count_reviews_scoped(status.as_deref(), allowed.as_deref())).await
            }
            #[cfg(feature = "postgres")]
            StoreBackend::Postgres(p) => db_pg::count_reviews_scoped(p, status, allowed).await,
            #[cfg(feature = "mysql")]
            StoreBackend::Mysql(p) => db_mysql::count_reviews_scoped(p, status, allowed).await,
        }
    }

    pub async fn get_review_project_id(&self, id: i64) -> Result<Option<i64>, NsfwError> {
        match &self.inner {
            StoreBackend::Sqlite(s) => run_sqlite(s, move |s| s.get_review_project_id(id)).await,
            #[cfg(feature = "postgres")]
            StoreBackend::Postgres(p) => db_pg::get_review_project_id(p, id).await,
            #[cfg(feature = "mysql")]
            StoreBackend::Mysql(p) => db_mysql::get_review_project_id(p, id).await,
        }
    }

    pub async fn get_list_project_id(&self, id: i64) -> Result<Option<i64>, NsfwError> {
        match &self.inner {
            StoreBackend::Sqlite(s) => run_sqlite(s, move |s| s.get_list_project_id(id)).await,
            #[cfg(feature = "postgres")]
            StoreBackend::Postgres(p) => db_pg::get_list_project_id(p, id).await,
            #[cfg(feature = "mysql")]
            StoreBackend::Mysql(p) => db_mysql::get_list_project_id(p, id).await,
        }
    }

    pub async fn list_entries_scoped(&self, kind: Option<&str>, allowed: Option<&[i64]>, limit: usize, offset: usize) -> Result<Vec<(HashListEntry, i64)>, NsfwError> {
        match &self.inner {
            StoreBackend::Sqlite(s) => {
                let kind = kind.map(str::to_string);
                let allowed = allowed.map(|a| a.to_vec());
                run_sqlite(s, move |s| s.list_entries_scoped(kind.as_deref(), allowed.as_deref(), limit, offset)).await
            }
            #[cfg(feature = "postgres")]
            StoreBackend::Postgres(p) => db_pg::list_entries_scoped(p, kind, allowed, limit, offset).await,
            #[cfg(feature = "mysql")]
            StoreBackend::Mysql(p) => db_mysql::list_entries_scoped(p, kind, allowed, limit, offset).await,
        }
    }

    pub async fn count_entries_scoped(&self, kind: Option<&str>, allowed: Option<&[i64]>) -> Result<u64, NsfwError> {
        match &self.inner {
            StoreBackend::Sqlite(s) => {
                let kind = kind.map(str::to_string);
                let allowed = allowed.map(|a| a.to_vec());
                run_sqlite(s, move |s| s.count_entries_scoped(kind.as_deref(), allowed.as_deref())).await
            }
            #[cfg(feature = "postgres")]
            StoreBackend::Postgres(p) => db_pg::count_entries_scoped(p, kind, allowed).await,
            #[cfg(feature = "mysql")]
            StoreBackend::Mysql(p) => db_mysql::count_entries_scoped(p, kind, allowed).await,
        }
    }

    pub async fn evidence_count_scoped(&self, allowed: Option<&[i64]>) -> u64 {
        match &self.inner {
            StoreBackend::Sqlite(s) => {
                let allowed = allowed.map(|a| a.to_vec());
                run_sqlite(s, move |s| Ok(s.evidence_count_scoped(allowed.as_deref())))
                    .await
                    .unwrap_or(0)
            }
            #[cfg(feature = "postgres")]
            StoreBackend::Postgres(p) => db_pg::evidence_count_scoped(p, allowed).await,
            #[cfg(feature = "mysql")]
            StoreBackend::Mysql(p) => db_mysql::evidence_count_scoped(p, allowed).await,
        }
    }

    pub async fn dashboard_metrics_scoped(&self, allowed: Option<&[i64]>, days: u32, tz_offset_min: i64) -> Result<DashboardMetrics, NsfwError> {
        match &self.inner {
            StoreBackend::Sqlite(s) => {
                let s = Arc::clone(s);
                let owned = allowed.map(|a| a.to_vec());
                tokio::task::spawn_blocking(move || s.dashboard_metrics_scoped(owned.as_deref(), days, tz_offset_min))
                    .await
                    .map_err(|e| NsfwError::DbError(e.to_string()))?
            }
            #[cfg(feature = "postgres")]
            StoreBackend::Postgres(p) => db_pg::dashboard_metrics_scoped(p, allowed, days, tz_offset_min).await,
            #[cfg(feature = "mysql")]
            StoreBackend::Mysql(p) => db_mysql::dashboard_metrics_scoped(p, allowed, days, tz_offset_min).await,
        }
    }

    pub async fn get_setting(&self, key: &str) -> Result<Option<String>, NsfwError> {
        match &self.inner {
            StoreBackend::Sqlite(s) => {
                let key = key.to_string();
                run_sqlite(s, move |s| s.get_setting(&key)).await
            }
            #[cfg(feature = "postgres")]
            StoreBackend::Postgres(p) => db_pg::get_setting(p, key).await,
            #[cfg(feature = "mysql")]
            StoreBackend::Mysql(p) => db_mysql::get_setting(p, key).await,
        }
    }

    pub async fn set_setting(&self, key: &str, value_json: &str) -> Result<(), NsfwError> {
        match &self.inner {
            StoreBackend::Sqlite(s) => {
                let key = key.to_string();
                let value_json = value_json.to_string();
                run_sqlite(s, move |s| s.set_setting(&key, &value_json)).await
            }
            #[cfg(feature = "postgres")]
            StoreBackend::Postgres(p) => db_pg::set_setting(p, key, value_json).await,
            #[cfg(feature = "mysql")]
            StoreBackend::Mysql(p) => db_mysql::set_setting(p, key, value_json).await,
        }
    }

    pub async fn get_config_version(&self) -> Result<u64, NsfwError> {
        match &self.inner {
            StoreBackend::Sqlite(s) => run_sqlite(s, |s| s.get_config_version()).await,
            #[cfg(feature = "postgres")]
            StoreBackend::Postgres(p) => db_pg::get_config_version(p).await,
            #[cfg(feature = "mysql")]
            StoreBackend::Mysql(p) => db_mysql::get_config_version(p).await,
        }
    }

    pub async fn bump_config_version(&self) -> Result<u64, NsfwError> {
        match &self.inner {
            StoreBackend::Sqlite(s) => run_sqlite(s, |s| s.bump_config_version()).await,
            #[cfg(feature = "postgres")]
            StoreBackend::Postgres(p) => db_pg::bump_config_version(p).await,
            #[cfg(feature = "mysql")]
            StoreBackend::Mysql(p) => db_mysql::bump_config_version(p).await,
        }
    }

    pub async fn list_db_profiles(&self) -> Result<Vec<String>, NsfwError> {
        match &self.inner {
            StoreBackend::Sqlite(s) => run_sqlite(s, |s| s.list_db_profiles()).await,
            #[cfg(feature = "postgres")]
            StoreBackend::Postgres(p) => db_pg::list_db_profiles(p).await,
            #[cfg(feature = "mysql")]
            StoreBackend::Mysql(p) => db_mysql::list_db_profiles(p).await,
        }
    }

    pub async fn upsert_db_profile(&self, name: &str, payload_json: &str) -> Result<(), NsfwError> {
        match &self.inner {
            StoreBackend::Sqlite(s) => {
                let name = name.to_string();
                let payload_json = payload_json.to_string();
                run_sqlite(s, move |s| s.upsert_db_profile(&name, &payload_json)).await
            }
            #[cfg(feature = "postgres")]
            StoreBackend::Postgres(p) => db_pg::upsert_db_profile(p, name, payload_json).await,
            #[cfg(feature = "mysql")]
            StoreBackend::Mysql(p) => db_mysql::upsert_db_profile(p, name, payload_json).await,
        }
    }

    pub async fn delete_db_profile(&self, name: &str) -> Result<bool, NsfwError> {
        match &self.inner {
            StoreBackend::Sqlite(s) => {
                let name = name.to_string();
                run_sqlite(s, move |s| s.delete_db_profile(&name)).await
            }
            #[cfg(feature = "postgres")]
            StoreBackend::Postgres(p) => db_pg::delete_db_profile(p, name).await,
            #[cfg(feature = "mysql")]
            StoreBackend::Mysql(p) => db_mysql::delete_db_profile(p, name).await,
        }
    }

    pub async fn list_db_wordlists(&self) -> Result<Vec<(String, String, String, String)>, NsfwError> {
        match &self.inner {
            StoreBackend::Sqlite(s) => run_sqlite(s, |s| s.list_db_wordlists()).await,
            #[cfg(feature = "postgres")]
            StoreBackend::Postgres(p) => db_pg::list_db_wordlists(p).await,
            #[cfg(feature = "mysql")]
            StoreBackend::Mysql(p) => db_mysql::list_db_wordlists(p).await,
        }
    }

    pub async fn upsert_db_wordlist(&self, name: &str, block_json: &str, review_json: &str, white_json: &str) -> Result<(), NsfwError> {
        match &self.inner {
            StoreBackend::Sqlite(s) => {
                let name = name.to_string();
                let block_json = block_json.to_string();
                let review_json = review_json.to_string();
                let white_json = white_json.to_string();
                run_sqlite(s, move |s| s.upsert_db_wordlist(&name, &block_json, &review_json, &white_json)).await
            }
            #[cfg(feature = "postgres")]
            StoreBackend::Postgres(p) => db_pg::upsert_db_wordlist(p, name, block_json, review_json, white_json).await,
            #[cfg(feature = "mysql")]
            StoreBackend::Mysql(p) => db_mysql::upsert_db_wordlist(p, name, block_json, review_json, white_json).await,
        }
    }

    pub async fn delete_db_wordlist(&self, name: &str) -> Result<bool, NsfwError> {
        match &self.inner {
            StoreBackend::Sqlite(s) => {
                let name = name.to_string();
                run_sqlite(s, move |s| s.delete_db_wordlist(&name)).await
            }
            #[cfg(feature = "postgres")]
            StoreBackend::Postgres(p) => db_pg::delete_db_wordlist(p, name).await,
            #[cfg(feature = "mysql")]
            StoreBackend::Mysql(p) => db_mysql::delete_db_wordlist(p, name).await,
        }
    }
}

pub fn redact_url(url: &str) -> String {
    if let Some(at) = url.rfind('@') {
        if let Some(scheme_end) = url.find("://") {
            return format!("{}://***@{}", &url[..scheme_end], &url[at + 1..]);
        }
    }
    url.to_string()
}
