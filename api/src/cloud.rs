use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

use nsfwrs::{is_offline_mode, now_unix_secs, PolicyMode};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

static CLOUD_REQ_SEQ: AtomicU64 = AtomicU64::new(1);

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CloudReviewResult {
    pub decision: String, // "pass" | "review" | "block" | "skipped" | "error"
    #[serde(skip_serializing_if = "Option::is_none")]
    pub risk_score: Option<f64>,
    #[serde(default, skip_serializing_if = "HashMap::is_empty")]
    pub labels: HashMap<String, f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub request_id: Option<String>,
    pub provider: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub skipped_reason: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    pub elapsed_ms: f64,
}

pub struct CloudCheckPayload<'a> {
    pub media_type: &'a str,
    pub scene: &'a str,
    pub sha256: &'a str,
    pub profile: &'a str,
    pub policy_mode: PolicyMode,
    pub risk_score: f64,
    pub local_decision: &'a str,
    pub text_excerpt: Option<&'a str>,
}

#[allow(async_fn_in_trait, dead_code)]
pub trait CloudModerationProvider: Send + Sync {
    fn provider_name(&self) -> &str;
    async fn moderate(&self, payload: &CloudCheckPayload<'_>) -> CloudReviewResult;
}

/// Generic HTTP webhook adapter so zero vendor-specific SDKs are bundled into `nsfwrs`.
/// Physically refuses outbound calls when `NSFWRS_OFFLINE=1` or `policy_mode == StrictOffline`.
#[derive(Clone)]
pub struct WebhookCloudProvider {
    client: reqwest::Client,
    url: String,
    token: Option<String>,
}

impl WebhookCloudProvider {
    #[cfg(test)]
    pub fn new_for_test(url: String) -> Self {
        Self {
            client: reqwest::Client::builder()
                .timeout(Duration::from_secs(2))
                .build()
                .unwrap(),
            url,
            token: None,
        }
    }

    pub fn from_params(url: &str, token: Option<&str>, timeout_secs: u64) -> Result<Option<Self>, String> {
        let url = url.trim().to_string();
        if url.is_empty() {
            return Ok(None);
        }
        if is_offline_mode() {
            return Err("NSFWRS_OFFLINE=1 forbids configuring outbound cloud moderation webhook".into());
        }
        let tok = token
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty());
        let client = reqwest::Client::builder()
            .redirect(reqwest::redirect::Policy::none())
            .timeout(Duration::from_secs(timeout_secs.clamp(2, 60)))
            .build()
            .map_err(|e| format!("Failed to create cloud webhook client: {}", e))?;
        Ok(Some(Self {
            client,
            url,
            token: tok,
        }))
    }

    pub fn url(&self) -> &str {
        &self.url
    }

    pub fn should_invoke(policy_mode: PolicyMode, local_decision: &str) -> bool {
        if is_offline_mode() {
            return false;
        }
        match policy_mode {
            PolicyMode::StrictOffline => false,
            PolicyMode::HybridCostSave => local_decision == "review",
            PolicyMode::PublicStrict => local_decision != "pass",
        }
    }
}

impl CloudModerationProvider for WebhookCloudProvider {
    fn provider_name(&self) -> &str {
        "webhook"
    }

    async fn moderate(&self, payload: &CloudCheckPayload<'_>) -> CloudReviewResult {
        let start = Instant::now();
        if is_offline_mode() {
            return skipped("nsfwrs_offline_enabled", start);
        }
        if payload.policy_mode == PolicyMode::StrictOffline {
            return skipped("policy_strict_offline", start);
        }

        let seq = CLOUD_REQ_SEQ.fetch_add(1, Ordering::Relaxed);
        let fallback_req_id = format!("nsfwrs-{}-{}", now_unix_secs(), seq);

        let body = json!({
            "request_id": fallback_req_id,
            "media_type": payload.media_type,
            "scene": payload.scene,
            "sha256": payload.sha256,
            "profile": payload.profile,
            "risk_score": payload.risk_score,
            "local_decision": payload.local_decision,
            "text_excerpt": payload.text_excerpt,
        });

        let mut req = self.client.post(&self.url).json(&body);
        if let Some(ref tok) = self.token {
            req = req.bearer_auth(tok);
        }

        let resp = match req.send().await {
            Ok(r) => r,
            Err(e) => return failed(fallback_req_id, format!("cloud request error: {}", e), start),
        };
        if !resp.status().is_success() {
            return failed(fallback_req_id, format!("cloud HTTP {}", resp.status()), start);
        }
        let val: Value = match crate::l2::read_response_limited(resp, 2 * 1024 * 1024).await {
            Ok(bytes) => match serde_json::from_slice(&bytes) {
                Ok(v) => v,
                Err(e) => return failed(fallback_req_id, format!("cloud invalid JSON: {}", e), start),
            },
            Err(e) => return failed(fallback_req_id, format!("cloud body read error: {}", e), start),
        };

        let decision = val["decision"]
            .as_str()
            .map(|s| s.to_lowercase())
            .filter(|s| matches!(s.as_str(), "pass" | "review" | "block"))
            .unwrap_or_else(|| "review".into());
        let request_id = val["request_id"]
            .as_str()
            .map(str::to_string)
            .unwrap_or(fallback_req_id);
        let risk_score = val["risk_score"].as_f64().map(|v| v.clamp(0.0, 1.0));
        let labels = val["labels"]
            .as_object()
            .map(|obj| {
                obj.iter()
                    .filter_map(|(k, v)| v.as_f64().map(|n| (k.clone(), n)))
                    .collect()
            })
            .unwrap_or_default();

        CloudReviewResult {
            decision,
            risk_score,
            labels,
            request_id: Some(request_id),
            provider: "webhook".into(),
            skipped_reason: None,
            error: None,
            elapsed_ms: elapsed_ms(start),
        }
    }
}

fn skipped(reason: &str, start: Instant) -> CloudReviewResult {
    CloudReviewResult {
        decision: "skipped".into(),
        risk_score: None,
        labels: HashMap::new(),
        request_id: None,
        provider: "webhook".into(),
        skipped_reason: Some(reason.into()),
        error: None,
        elapsed_ms: elapsed_ms(start),
    }
}

fn failed(req_id: String, err: String, start: Instant) -> CloudReviewResult {
    CloudReviewResult {
        decision: "error".into(),
        risk_score: None,
        labels: HashMap::new(),
        request_id: Some(req_id),
        provider: "webhook".into(),
        skipped_reason: None,
        error: Some(err),
        elapsed_ms: elapsed_ms(start),
    }
}

fn elapsed_ms(start: Instant) -> f64 {
    (start.elapsed().as_secs_f64() * 1000.0 * 100.0).round() / 100.0
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn strict_offline_policy_blocks_webhook_call() {
        let provider = WebhookCloudProvider::new_for_test("http://127.0.0.1:9/unreachable".into());
        let res = provider
            .moderate(&CloudCheckPayload {
                media_type: "text",
                scene: "ugc_default",
                sha256: "abc",
                profile: "default",
                policy_mode: PolicyMode::StrictOffline,
                risk_score: 0.5,
                local_decision: "review",
                text_excerpt: Some("test"),
            })
            .await;
        assert_eq!(res.decision, "skipped");
        assert!(res.skipped_reason.is_some());
        assert!(!WebhookCloudProvider::should_invoke(PolicyMode::StrictOffline, "review"));
    }
}
