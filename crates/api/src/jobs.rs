use std::collections::{HashMap, VecDeque};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{SystemTime, UNIX_EPOCH};

use serde::Serialize;

const MAX_RECENT_JOBS: usize = 200;
static JOB_SEQ: AtomicU64 = AtomicU64::new(1);

fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

#[derive(Debug, Clone, Serialize)]
pub struct JobRecord {
    pub id: String,
    pub source: String, // "ui" | "api"
    pub project_id: i64,
    pub project_slug: String,
    pub actor: String,
    pub media_type: String, // "image" | "video" | "text"
    pub label: String,
    pub profile: String,
    pub status: String, // "queued" | "running" | "done" | "failed"
    pub stage: String,
    pub started_at: i64,
    pub started_ms: i64,
    pub finished_ms: Option<i64>,
    pub elapsed_ms: f64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub decision: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub action: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub risk_score: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub audit_id: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

struct Inner {
    active: HashMap<String, JobRecord>,
    recent: VecDeque<JobRecord>,
}

pub struct JobRegistry {
    inner: Mutex<Inner>,
    max_concurrency: usize,
}

#[derive(Debug, Default)]
pub struct JobFilter<'a> {
    pub status: Option<&'a str>,
    pub source: Option<&'a str>,
    pub media_type: Option<&'a str>,
    pub decision: Option<&'a str>,
    pub q: Option<&'a str>,
}

impl JobRegistry {
    pub fn new(max_concurrency: usize) -> Arc<Self> {
        Arc::new(Self {
            inner: Mutex::new(Inner {
                active: HashMap::new(),
                recent: VecDeque::with_capacity(MAX_RECENT_JOBS),
            }),
            max_concurrency,
        })
    }

    #[allow(clippy::too_many_arguments)]
    pub fn start(
        self: &Arc<Self>,
        source: &str,
        project_id: i64,
        project_slug: &str,
        actor: &str,
        media_type: &str,
        label: &str,
        profile: &str,
        stage: &str,
    ) -> JobGuard {
        let seq = JOB_SEQ.fetch_add(1, Ordering::Relaxed);
        let ms = now_ms();
        let id = format!("job-{}-{}", ms / 1000, seq);
        let rec = JobRecord {
            id: id.clone(),
            source: source.to_string(),
            project_id,
            project_slug: project_slug.to_string(),
            actor: actor.to_string(),
            media_type: media_type.to_string(),
            label: label.chars().take(80).collect(),
            profile: profile.to_string(),
            status: "running".to_string(),
            stage: stage.to_string(),
            started_at: ms / 1000,
            started_ms: ms,
            finished_ms: None,
            elapsed_ms: 0.0,
            decision: None,
            action: None,
            risk_score: None,
            audit_id: None,
            error: None,
        };
        if let Ok(mut g) = self.inner.lock() {
            g.active.insert(id.clone(), rec);
        }
        JobGuard {
            registry: Arc::clone(self),
            id,
            finished: false,
        }
    }

    pub fn update(&self, id: &str, status: &str, stage: &str) {
        if let Ok(mut g) = self.inner.lock() {
            if let Some(rec) = g.active.get_mut(id) {
                rec.status = status.to_string();
                rec.stage = stage.to_string();
                rec.elapsed_ms = (now_ms() - rec.started_ms).max(0) as f64;
            }
        }
    }

    pub fn set_audit_id(&self, id: &str, audit_id: i64) {
        if let Ok(mut g) = self.inner.lock() {
            if let Some(rec) = g.active.get_mut(id) {
                rec.audit_id = Some(audit_id);
            }
        }
    }

    fn complete(
        &self,
        id: &str,
        status: &str,
        stage: &str,
        decision: Option<String>,
        action: Option<String>,
        risk_score: Option<f64>,
        error: Option<String>,
    ) {
        let end = now_ms();
        if let Ok(mut g) = self.inner.lock() {
            if let Some(mut rec) = g.active.remove(id) {
                rec.status = status.to_string();
                rec.stage = stage.to_string();
                rec.finished_ms = Some(end);
                rec.elapsed_ms = (end - rec.started_ms).max(0) as f64;
                rec.decision = decision;
                rec.action = action;
                rec.risk_score = risk_score;
                rec.error = error;
                g.recent.push_front(rec);
                while g.recent.len() > MAX_RECENT_JOBS {
                    g.recent.pop_back();
                }
            }
        }
    }

    pub fn active_count(&self) -> usize {
        self.inner.lock().map(|g| g.active.len()).unwrap_or(0)
    }

    pub fn snapshot(
        &self,
        filter: &JobFilter<'_>,
        allowed_projects: Option<&[i64]>,
        limit: usize,
        offset: usize,
    ) -> serde_json::Value {
        let now = now_ms();
        let Ok(g) = self.inner.lock() else {
            return serde_json::json!({
                "active_count": 0, "queued_count": 0, "running_count": 0,
                "max_concurrency": self.max_concurrency, "total": 0, "limit": limit, "offset": offset, "jobs": []
            });
        };

        let visible = |p: i64| -> bool {
            allowed_projects.map(|ids| ids.contains(&p)).unwrap_or(true)
        };

        let mut active: Vec<JobRecord> = g
            .active
            .values()
            .filter(|j| visible(j.project_id))
            .cloned()
            .map(|mut j| {
                j.elapsed_ms = (now - j.started_ms).max(0) as f64;
                j
            })
            .collect();
        active.sort_by(|a, b| b.started_ms.cmp(&a.started_ms));

        let queued_count = active.iter().filter(|j| j.status == "queued").count();
        let running_count = active.iter().filter(|j| j.status == "running").count();

        let mut all: Vec<JobRecord> = active;
        for r in g.recent.iter().filter(|j| visible(j.project_id)) {
            all.push(r.clone());
        }

        if let Some(st) = filter.status.filter(|s| !s.is_empty() && *s != "all") {
            if st == "active" {
                all.retain(|j| j.status == "queued" || j.status == "running");
            } else {
                all.retain(|j| j.status == st);
            }
        }
        if let Some(src) = filter.source.filter(|s| !s.is_empty() && *s != "all") {
            all.retain(|j| j.source.eq_ignore_ascii_case(src));
        }
        if let Some(mt) = filter.media_type.filter(|s| !s.is_empty() && *s != "all") {
            all.retain(|j| j.media_type.eq_ignore_ascii_case(mt));
        }
        if let Some(dec) = filter.decision.filter(|s| !s.is_empty() && *s != "all") {
            all.retain(|j| {
                j.decision
                    .as_deref()
                    .is_some_and(|d| d.eq_ignore_ascii_case(dec))
            });
        }
        if let Some(q_raw) = filter.q.map(str::trim).filter(|s| !s.is_empty()) {
            let needle = q_raw.to_lowercase();
            all.retain(|j| {
                j.id.to_lowercase().contains(&needle)
                    || j.label.to_lowercase().contains(&needle)
                    || j.actor.to_lowercase().contains(&needle)
                    || j.project_slug.to_lowercase().contains(&needle)
                    || j.profile.to_lowercase().contains(&needle)
                    || j.stage.to_lowercase().contains(&needle)
                    || j.error
                        .as_deref()
                        .is_some_and(|e| e.to_lowercase().contains(&needle))
            });
        }
        let total = all.len();
        let limit = limit.clamp(1, 300);
        let jobs: Vec<JobRecord> = all.into_iter().skip(offset).take(limit).collect();

        serde_json::json!({
            "active_count": queued_count + running_count,
            "queued_count": queued_count,
            "running_count": running_count,
            "max_concurrency": self.max_concurrency,
            "total": total,
            "limit": limit,
            "offset": offset,
            "jobs": jobs,
        })
    }
}

pub struct JobGuard {
    registry: Arc<JobRegistry>,
    id: String,
    finished: bool,
}

impl JobGuard {
    pub fn id(&self) -> &str {
        &self.id
    }

    pub fn set_audit_id(&self, audit_id: i64) {
        self.registry.set_audit_id(&self.id, audit_id);
    }

    pub fn set_stage(&self, status: &str, stage: &str) {
        self.registry.update(&self.id, status, stage);
    }

    pub fn finish_ok(&mut self, stage: &str, decision: &str, action: &str, risk_score: f64) {
        self.finished = true;
        self.registry.complete(
            &self.id,
            "done",
            stage,
            Some(decision.to_string()),
            Some(action.to_string()),
            Some(risk_score),
            None,
        );
    }

    pub fn finish_err(&mut self, err: &str) {
        self.finished = true;
        self.registry
            .complete(&self.id, "failed", "error", None, None, None, Some(err.to_string()));
    }
}

impl Drop for JobGuard {
    fn drop(&mut self) {
        if !self.finished {
            self.registry.complete(
                &self.id,
                "failed",
                "aborted",
                None,
                None,
                None,
                Some("request aborted".into()),
            );
        }
    }
}
