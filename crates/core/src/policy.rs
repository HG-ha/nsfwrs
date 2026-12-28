use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::RwLock;

use serde::{Deserialize, Serialize};

use crate::error::NsfwError;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum PolicyMode {
    /// Strictly offline: no external network or cloud API calls allowed.
    #[default]
    StrictOffline,
    /// Local L0+L1(+optional L2) first; only gray-zone / high-risk text may escalate to cloud.
    HybridCostSave,
    /// Public-facing strict compliance: lower thresholds and cloud double-check when configured.
    PublicStrict,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum TrustLevel {
    New,
    #[default]
    Normal,
    Trusted,
}

impl TrustLevel {
    pub fn from_opt_str(s: Option<&str>) -> Self {
        match s.map(|v| v.trim().to_lowercase()).as_deref() {
            Some("new") | Some("low") => Self::New,
            Some("trusted") | Some("vip") | Some("high") => Self::Trusted,
            _ => Self::Normal,
        }
    }

    pub fn as_str(&self) -> &'static str {
        match self {
            Self::New => "new",
            Self::Normal => "normal",
            Self::Trusted => "trusted",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Action {
    Pass,
    Demote,
    Mask,
    AllowWithAudit,
    Hold,
    Review,
    Block,
}

impl Action {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Pass => "pass",
            Self::Demote => "demote",
            Self::Mask => "mask",
            Self::AllowWithAudit => "allow_with_audit",
            Self::Hold => "hold",
            Self::Review => "review",
            Self::Block => "block",
        }
    }
}

/// Final verdict strictness chosen per API request (or defaulted on a profile).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum Strictness {
    /// Permissive: only explicit `block` stays `block`; gray-zone `review` resolves to final `pass`.
    Lenient,
    /// Standard (default): preserves `pass` / `review` / `block` per profile & `review_policy`.
    #[default]
    Standard,
    /// Strict: gray-zone `review` resolves to final `block`, and auto-downgrades are disabled.
    Strict,
}

impl Strictness {
    pub fn from_opt_str(s: Option<&str>) -> Option<Self> {
        match s.map(|v| v.trim().to_ascii_lowercase()).as_deref() {
            Some("lenient") | Some("low") | Some("loose") | Some("relaxed") | Some("permissive") => {
                Some(Self::Lenient)
            }
            Some("standard") | Some("medium") | Some("normal") | Some("balanced") => {
                Some(Self::Standard)
            }
            Some("strict") | Some("high") | Some("tight") => Some(Self::Strict),
            _ => None,
        }
    }

    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Lenient => "lenient",
            Self::Standard => "standard",
            Self::Strict => "strict",
        }
    }
}

/// Controls how gray-zone (`review`) outcomes behave for synchronous callers vs async human queues.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum AuditMode {
    /// Visual-only fast path (lowest latency, skips OCR / QR / subtitles / ASR).
    Fast,
    /// Balanced path (visual + QR + soft subtitles + lightweight OCR; skips video ASR).
    #[default]
    Balanced,
    /// Full 4-channel path (visual + multi-frame OCR + QR + soft subtitles + audio ASR).
    Full,
    /// Custom per-channel overrides.
    Custom,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct ResolvedChannels {
    pub ocr: bool,
    pub qr: bool,
    pub subtitles: bool,
    pub asr: bool,
    pub ocr_max_frames: usize,
}

impl AuditMode {
    pub fn from_opt_str(s: Option<&str>) -> Option<Self> {
        match s.map(|v| v.trim().to_lowercase()).as_deref() {
            Some("fast") | Some("visual") => Some(Self::Fast),
            Some("balanced") | Some("standard") => Some(Self::Balanced),
            Some("full") | Some("strict") | Some("all") => Some(Self::Full),
            Some("custom") => Some(Self::Custom),
            _ => None,
        }
    }

    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Fast => "fast",
            Self::Balanced => "balanced",
            Self::Full => "full",
            Self::Custom => "custom",
        }
    }

    pub fn resolve_channels(
        self,
        override_ocr: Option<bool>,
        override_qr: Option<bool>,
        override_subtitles: Option<bool>,
        override_asr: Option<bool>,
        override_ocr_frames: Option<usize>,
    ) -> (Self, ResolvedChannels) {
        let base = match self {
            Self::Fast => ResolvedChannels {
                ocr: false,
                qr: false,
                subtitles: false,
                asr: false,
                ocr_max_frames: 0,
            },
            Self::Balanced => ResolvedChannels {
                ocr: true,
                qr: true,
                subtitles: true,
                asr: false,
                ocr_max_frames: 4,
            },
            Self::Full => ResolvedChannels {
                ocr: true,
                qr: true,
                subtitles: true,
                asr: true,
                ocr_max_frames: 10,
            },
            Self::Custom => ResolvedChannels {
                ocr: true,
                qr: true,
                subtitles: true,
                asr: false,
                ocr_max_frames: 6,
            },
        };
        let has_override = override_ocr.is_some()
            || override_qr.is_some()
            || override_subtitles.is_some()
            || override_asr.is_some();
        let resolved = ResolvedChannels {
            ocr: override_ocr.unwrap_or(base.ocr),
            qr: override_qr.unwrap_or(base.qr),
            subtitles: override_subtitles.unwrap_or(base.subtitles),
            asr: override_asr.unwrap_or(base.asr),
            ocr_max_frames: override_ocr_frames.unwrap_or(base.ocr_max_frames).clamp(0, 24),
        };
        let effective = if has_override && self != Self::Custom {
            Self::Custom
        } else {
            self
        };
        (effective, resolved)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum ReviewPolicy {
    /// Default stateless mode: always return HTTP 200 immediately with `decision: "review"` for the caller to handle; does NOT enqueue into `review_queue`.
    #[default]
    FlagOnly,
    /// Suggest immediate soft action (`mask`/`demote`/`allow_with_audit`) to caller + enqueue into built-in `review_queue` (non-blocking HTTP 200).
    AllowAndReview,
    /// Suggest temporary hold (`action: "hold"`) to caller + enqueue into built-in `review_queue` (non-blocking HTTP 200).
    HoldAndReview,
    /// Pure synchronous fallback to `pass` — does NOT enqueue into `review_queue`.
    SyncPass,
    /// Pure synchronous fallback to `block` — does NOT enqueue into `review_queue`.
    SyncBlock,
}

impl ReviewPolicy {
    pub fn from_opt_str(s: Option<&str>) -> Option<Self> {
        match s.map(|v| v.trim().to_lowercase()).as_deref() {
            Some("flag_only") | Some("tag_only") | Some("mark_only") => Some(Self::FlagOnly),
            Some("allow_and_review") | Some("post") => Some(Self::AllowAndReview),
            Some("hold_and_review") | Some("hold") | Some("pre") => Some(Self::HoldAndReview),
            Some("sync_pass") => Some(Self::SyncPass),
            Some("sync_block") => Some(Self::SyncBlock),
            _ => None,
        }
    }

    pub fn as_str(&self) -> &'static str {
        match self {
            Self::FlagOnly => "flag_only",
            Self::AllowAndReview => "allow_and_review",
            Self::HoldAndReview => "hold_and_review",
            Self::SyncPass => "sync_pass",
            Self::SyncBlock => "sync_block",
        }
    }

    pub fn enqueues_human_review(&self) -> bool {
        matches!(self, Self::AllowAndReview | Self::HoldAndReview)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum ReviewTimeoutAction {
    #[default]
    Archive,
    AutoApprove,
    AutoBlock,
}

impl ReviewTimeoutAction {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Archive => "archive",
            Self::AutoApprove => "auto_approve",
            Self::AutoBlock => "auto_block",
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PolicyThresholds {
    pub fast_escalate: f64,
    pub review: f64,
    pub block: f64,
    #[serde(default)]
    pub demote: Option<f64>,
    #[serde(default)]
    pub mask: Option<f64>,
    #[serde(default = "default_dhash_distance")]
    pub max_dhash_distance: u32,
}

fn default_dhash_distance() -> u32 {
    4
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ActionMap {
    #[serde(default = "act_pass")]
    pub pass: Action,
    #[serde(default = "act_review")]
    pub review: Action,
    #[serde(default = "act_block")]
    pub block: Action,
    #[serde(default = "act_review")]
    pub gray_zone_trusted: Action,
    #[serde(default = "act_review")]
    pub text_review: Action,
    #[serde(default = "act_block")]
    pub text_block: Action,
}

fn act_pass() -> Action {
    Action::Pass
}
fn act_review() -> Action {
    Action::Review
}
fn act_block() -> Action {
    Action::Block
}

impl Default for ActionMap {
    fn default() -> Self {
        Self {
            pass: Action::Pass,
            review: Action::Review,
            block: Action::Block,
            gray_zone_trusted: Action::Review,
            text_review: Action::Review,
            text_block: Action::Block,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TrustAdjust {
    /// Added to `review` threshold for `new` accounts (negative makes it stricter).
    #[serde(default)]
    pub new_review_delta: f64,
    /// Added to `review` threshold for `trusted` accounts (positive reduces false flags).
    #[serde(default)]
    pub trusted_review_delta: f64,
    /// Downgrade non-deterministic `block` to `review` for trusted accounts.
    #[serde(default = "default_true")]
    pub trusted_block_to_review: bool,
}

fn default_true() -> bool {
    true
}

impl Default for TrustAdjust {
    fn default() -> Self {
        Self {
            new_review_delta: -0.05,
            trusted_review_delta: 0.08,
            trusted_block_to_review: true,
        }
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct GuardPolicyConfig {
    /// Override global YuFeng guard enable switch (`None` inherits global settings).
    pub enabled: Option<bool>,
    /// Override YuFeng review threshold (`None` inherits global settings).
    pub review_threshold: Option<f64>,
    /// Override YuFeng block threshold (`None` inherits global settings).
    pub block_threshold: Option<f64>,
    /// Override PI-CJK prompt injection switch (`None` inherits endpoint/global default).
    pub injection_enabled: Option<bool>,
    /// Override PI-CJK review threshold (`None` inherits global settings).
    pub injection_review_threshold: Option<f64>,
    /// Override PI-CJK block threshold (`None` inherits global settings).
    pub injection_block_threshold: Option<f64>,
    /// Risk category codes tolerated/ignored in this scenario (mass added back to `safe_prob`).
    pub ignore_codes: Vec<String>,
    /// Extra-strict category codes escalated to `block` once prob >= effective review threshold.
    pub block_codes: Vec<String>,
    /// Optional domain rule text injected into YuFeng's `# Dynamic Policy` prompt section.
    pub policy_prompt: String,
}

impl GuardPolicyConfig {
    pub fn resolve_thresholds(&self, global_review: f64, global_block: f64) -> (f64, f64) {
        let rev = self.review_threshold.unwrap_or(global_review).clamp(0.01, 0.99);
        let blk = self.block_threshold.unwrap_or(global_block).clamp(rev, 0.99);
        (rev, blk)
    }

    pub fn resolve_injection_thresholds(&self, global_review: f64, global_block: f64) -> (f64, f64) {
        let rev = self.injection_review_threshold.unwrap_or(global_review).clamp(0.01, 0.99);
        let blk = self.injection_block_threshold.unwrap_or(global_block).clamp(rev, 0.99);
        (rev, blk)
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PolicyProfile {
    pub name: String,
    pub display_name: String,
    #[serde(default)]
    pub description: String,
    #[serde(default)]
    pub policy_mode: PolicyMode,
    pub thresholds: PolicyThresholds,
    #[serde(default)]
    pub actions: ActionMap,
    #[serde(default)]
    pub wordlists: Vec<String>,
    /// Explicit whitelist packs applied for suppression (`["common"]` by default).
    /// Separated from `wordlists` so using `wordlists: ["*"]` never leaks cross-domain allowlists.
    #[serde(default = "default_allowlists")]
    pub allowlists: Vec<String>,
    #[serde(default)]
    pub review_policy: ReviewPolicy,
    #[serde(default)]
    pub strictness: Strictness,
    #[serde(default)]
    pub audit_mode: AuditMode,
    #[serde(default)]
    pub ocr_max_frames: Option<usize>,
    #[serde(default = "default_review_sla_secs")]
    pub review_sla_secs: u64,
    #[serde(default)]
    pub review_timeout_action: ReviewTimeoutAction,
    #[serde(default = "default_true")]
    pub enable_regex_rules: bool,
    #[serde(default = "default_true")]
    pub block_contact_info: bool,
    #[serde(default = "default_true")]
    pub l2_enabled: bool,
    #[serde(default = "default_l2_trigger")]
    pub l2_trigger: String,
    #[serde(default)]
    pub l2_text_auto: bool,
    #[serde(default)]
    pub l2_rubric: String,
    /// Prevent a lone LLM decision from hard-blocking when L1 did not score `block`.
    #[serde(default = "default_true")]
    pub downgrade_llm_block_to_review: bool,
    #[serde(default)]
    pub trust_adjust: TrustAdjust,
    #[serde(default)]
    pub cloud_scene: Option<String>,
    #[serde(default = "default_cache_ttl")]
    pub cache_ttl_secs: u64,
    #[serde(default = "default_spam_threshold")]
    pub spam_repeat_threshold: u64,
    #[serde(default)]
    pub guard: GuardPolicyConfig,
}

fn default_l2_trigger() -> String {
    "review".into()
}
fn default_allowlists() -> Vec<String> {
    vec!["common".into()]
}
fn default_review_sla_secs() -> u64 {
    86_400
}
fn default_cache_ttl() -> u64 {
    86_400
}
fn default_spam_threshold() -> u64 {
    5
}

impl PolicyProfile {
    pub fn validate(&self) -> Result<(), NsfwError> {
        if self.name.trim().is_empty() {
            return Err(NsfwError::ConfigError("Profile name cannot be empty".into()));
        }
        let t = &self.thresholds;
        if !(0.0..=1.0).contains(&t.fast_escalate)
            || !(0.0..=1.0).contains(&t.review)
            || !(0.0..=1.0).contains(&t.block)
            || !t.fast_escalate.is_finite()
            || !t.review.is_finite()
            || !t.block.is_finite()
            || t.review > t.block
        {
            return Err(NsfwError::ConfigError(format!(
                "Invalid thresholds in profile '{}': fast_escalate={}, review={}, block={}",
                self.name, t.fast_escalate, t.review, t.block
            )));
        }
        let ta = &self.trust_adjust;
        if !ta.new_review_delta.is_finite()
            || !ta.trusted_review_delta.is_finite()
            || !(-1.0..=1.0).contains(&ta.new_review_delta)
            || !(-1.0..=1.0).contains(&ta.trusted_review_delta)
        {
            return Err(NsfwError::ConfigError(format!(
                "Invalid trust_adjust deltas in profile '{}'",
                self.name
            )));
        }
        if let Some(d) = self.thresholds.demote {
            if !d.is_finite() || !(0.0..=1.0).contains(&d) {
                return Err(NsfwError::ConfigError(format!(
                    "Invalid demote value in profile '{}'",
                    self.name
                )));
            }
        }
        if let Some(m) = self.thresholds.mask {
            if !m.is_finite() || !(0.0..=1.0).contains(&m) {
                return Err(NsfwError::ConfigError(format!(
                    "Invalid mask value in profile '{}'",
                    self.name
                )));
            }
        }
        let g = &self.guard;
        for (lbl, v) in [
            ("guard.review_threshold", g.review_threshold),
            ("guard.block_threshold", g.block_threshold),
            ("guard.injection_review_threshold", g.injection_review_threshold),
            ("guard.injection_block_threshold", g.injection_block_threshold),
        ] {
            if let Some(x) = v {
                if !x.is_finite() || !(0.01..=0.99).contains(&x) {
                    return Err(NsfwError::ConfigError(format!(
                        "Invalid {} in profile '{}': {}",
                        lbl, self.name, x
                    )));
                }
            }
        }
        if let (Some(r), Some(b)) = (g.review_threshold, g.block_threshold) {
            if r > b {
                return Err(NsfwError::ConfigError(format!(
                    "guard.review_threshold ({}) > guard.block_threshold ({}) in profile '{}'",
                    r, b, self.name
                )));
            }
        }
        if let (Some(r), Some(b)) = (g.injection_review_threshold, g.injection_block_threshold) {
            if r > b {
                return Err(NsfwError::ConfigError(format!(
                    "guard.injection_review_threshold ({}) > guard.injection_block_threshold ({}) in profile '{}'",
                    r, b, self.name
                )));
            }
        }
        if g.policy_prompt.len() > 2_000 {
            return Err(NsfwError::ConfigError(format!(
                "guard.policy_prompt exceeds 2000 bytes in profile '{}' (got {})",
                self.name,
                g.policy_prompt.len()
            )));
        }
        if g.ignore_codes.len() > crate::guard::YUFENG_RISK_CODES.len() {
            return Err(NsfwError::ConfigError(format!(
                "guard.ignore_codes exceeds {} entries in profile '{}'",
                crate::guard::YUFENG_RISK_CODES.len(),
                self.name
            )));
        }
        if g.block_codes.len() > crate::guard::YUFENG_RISK_CODES.len() {
            return Err(NsfwError::ConfigError(format!(
                "guard.block_codes exceeds {} entries in profile '{}'",
                crate::guard::YUFENG_RISK_CODES.len(),
                self.name
            )));
        }
        for (lbl, codes) in [("guard.ignore_codes", &g.ignore_codes), ("guard.block_codes", &g.block_codes)] {
            for code in codes {
                let norm = code.trim().to_ascii_lowercase();
                if !crate::guard::is_valid_risk_code(&norm) {
                    return Err(NsfwError::ConfigError(format!(
                        "Invalid risk code '{}' in {} of profile '{}'",
                        code, lbl, self.name
                    )));
                }
            }
        }
        for ig in &g.ignore_codes {
            let ign = ig.trim().to_ascii_lowercase();
            if g.block_codes.iter().any(|bk| bk.trim().eq_ignore_ascii_case(&ign)) {
                return Err(NsfwError::ConfigError(format!(
                    "Risk code '{}' cannot appear in both guard.ignore_codes and guard.block_codes in profile '{}'",
                    ign, self.name
                )));
            }
        }
        Ok(())
    }

    pub fn effective_review_threshold(&self, trust: TrustLevel) -> f64 {
        let delta = match trust {
            TrustLevel::New => self.trust_adjust.new_review_delta,
            TrustLevel::Normal => 0.0,
            TrustLevel::Trusted => self.trust_adjust.trusted_review_delta,
        };
        let upper = self.thresholds.block.min(0.99).max(0.0);
        let lower = 0.01_f64.min(upper);
        let raw = self.thresholds.review + delta;
        if raw.is_finite() {
            raw.clamp(lower, upper)
        } else {
            self.thresholds.review.clamp(lower, upper)
        }
    }

    pub fn effective_decision(&self, risk_score: f64, trust: TrustLevel) -> &'static str {
        let review_th = self.effective_review_threshold(trust);
        if risk_score >= self.thresholds.block {
            "block"
        } else if risk_score >= review_th {
            "review"
        } else {
            "pass"
        }
    }

    /// Map `(decision, trust, is_deterministic_rule, risk_score)` to `(final_decision, action)`.
    pub fn resolve_action(
        &self,
        decision: &str,
        trust: TrustLevel,
        risk_score: f64,
        is_text: bool,
        is_deterministic_rule: bool,
    ) -> (&'static str, Action) {
        match decision {
            "block" => {
                if !is_deterministic_rule
                    && trust == TrustLevel::Trusted
                    && self.trust_adjust.trusted_block_to_review
                {
                    let act = if is_text {
                        self.actions.text_review
                    } else {
                        self.actions.gray_zone_trusted
                    };
                    ("review", act)
                } else {
                    let act = if is_text {
                        self.actions.text_block
                    } else {
                        self.actions.block
                    };
                    ("block", act)
                }
            }
            "review" => {
                if !is_text {
                    if let Some(mask_th) = self.thresholds.mask {
                        if risk_score < mask_th {
                            return ("review", Action::Mask);
                        }
                    }
                }
                let act = if is_text {
                    self.actions.text_review
                } else if trust == TrustLevel::Trusted {
                    self.actions.gray_zone_trusted
                } else {
                    self.actions.review
                };
                ("review", act)
            }
            _ => {
                if let Some(demote_th) = self.thresholds.demote {
                    if risk_score >= demote_th {
                        return ("pass", Action::Demote);
                    }
                }
                ("pass", self.actions.pass)
            }
        }
    }
    /// Apply `ReviewPolicy` (profile default or per-request override) on top of resolved `(decision, action)`.
    /// Returns `(final_decision, final_action, should_enqueue_review)`.
    pub fn apply_review_policy(
        &self,
        decision: &'static str,
        action: Action,
        override_policy: Option<ReviewPolicy>,
    ) -> (&'static str, Action, bool) {
        if decision != "review" {
            return (decision, action, false);
        }
        let rp = override_policy.unwrap_or(self.review_policy);
        match rp {
            ReviewPolicy::FlagOnly => {
                let mapped = if matches!(action, Action::Mask | Action::Demote) {
                    action
                } else {
                    Action::Review
                };
                ("review", mapped, false)
            }
            ReviewPolicy::SyncPass => ("pass", Action::Pass, false),
            ReviewPolicy::SyncBlock => ("block", Action::Block, false),
            ReviewPolicy::HoldAndReview => ("review", Action::Hold, true),
            ReviewPolicy::AllowAndReview => {
                let mapped = if matches!(action, Action::Mask | Action::Demote) {
                    action
                } else {
                    Action::AllowWithAudit
                };
                ("review", mapped, true)
            }
        }
    }

    /// Resolve action honoring final `Strictness` (`Strict` disables `trusted_block_to_review` downgrade).
    pub fn resolve_action_with_strictness(
        &self,
        decision: &str,
        trust: TrustLevel,
        risk_score: f64,
        is_text: bool,
        is_deterministic_rule: bool,
        strictness: Strictness,
    ) -> (&'static str, Action) {
        if strictness == Strictness::Strict && decision == "block" {
            let act = if is_text {
                self.actions.text_block
            } else {
                self.actions.block
            };
            return ("block", act);
        }
        self.resolve_action(decision, trust, risk_score, is_text, is_deterministic_rule)
    }

    /// Apply final 3-tier `Strictness` override using `raw_decision` so `strict`/`lenient` always
    /// wins over `review_policy` rewrites (`sync_pass` / `sync_block`).
    pub fn apply_strictness_from_raw(
        raw_decision: &'static str,
        rp_decision: &'static str,
        rp_action: Action,
        rp_enqueue: bool,
        strictness: Strictness,
    ) -> (&'static str, Action, bool) {
        match strictness {
            Strictness::Standard => (rp_decision, rp_action, rp_enqueue),
            Strictness::Lenient => {
                if raw_decision == "review" || rp_decision == "review" {
                    ("pass", Action::Pass, false)
                } else {
                    (rp_decision, rp_action, rp_enqueue)
                }
            }
            Strictness::Strict => {
                if raw_decision == "review" || rp_decision == "review" {
                    ("block", Action::Block, false)
                } else {
                    (rp_decision, rp_action, rp_enqueue)
                }
            }
        }
    }

    /// Apply final 3-tier `Strictness` override onto `(decision, action, should_enqueue)`.
    pub fn apply_strictness(
        decision: &'static str,
        action: Action,
        should_enqueue: bool,
        strictness: Strictness,
    ) -> (&'static str, Action, bool) {
        Self::apply_strictness_from_raw(decision, decision, action, should_enqueue, strictness)
    }
}

pub fn builtin_profiles() -> Vec<PolicyProfile> {
    vec![
        PolicyProfile {
            name: "default".into(),
            display_name: "通用默认".into(),
            description: "平衡精度与误杀率，适合大多数 UGC 社区；默认纯离线执行。".into(),
            policy_mode: PolicyMode::StrictOffline,
            thresholds: PolicyThresholds {
                fast_escalate: 0.10,
                review: 0.25,
                block: 0.75,
                demote: Some(0.18),
                mask: None,
                max_dhash_distance: 4,
            },
            actions: ActionMap::default(),
            wordlists: vec!["common".into()],
            allowlists: vec!["common".into()],
            review_policy: ReviewPolicy::FlagOnly,
            strictness: Strictness::Standard,
            audit_mode: AuditMode::Balanced,
            ocr_max_frames: None,
            review_sla_secs: 86_400,
            review_timeout_action: ReviewTimeoutAction::Archive,
            enable_regex_rules: true,
            block_contact_info: false,
            l2_enabled: true,
            l2_trigger: "review".into(),
            l2_text_auto: false,
            l2_rubric: "Domain: general user community.\nALLOW (pass): ordinary photos, portraits, swimwear/beachwear, gym/fitness, classical art/sculptures, normal anime/cartoons, food, landscapes, text screenshots.\nREVIEW: suggestive posing, lingerie/boudoir ambiguity, partially censored or low-res borderline frames.\nBLOCK: explicit nudity/genitalia, explicit sexual acts/pornography, explicit hentai, severe graphic gore, clear illicit solicitation.".into(),
            downgrade_llm_block_to_review: true,
            trust_adjust: TrustAdjust::default(),
            cloud_scene: Some("ugc_default".into()),
            cache_ttl_secs: 86_400,
            spam_repeat_threshold: 5,
            guard: GuardPolicyConfig::default(),
        },
        PolicyProfile {
            name: "all_in_one".into(),
            display_name: "全词库综合".into(),
            description: "拦截与复核词库合并全部词库包（*），但仅启用 common 白名单避免跨领域放水。".into(),
            policy_mode: PolicyMode::StrictOffline,
            thresholds: PolicyThresholds {
                fast_escalate: 0.10,
                review: 0.25,
                block: 0.75,
                demote: Some(0.18),
                mask: None,
                max_dhash_distance: 4,
            },
            actions: ActionMap::default(),
            wordlists: vec!["*".into()],
            allowlists: vec!["common".into()],
            review_policy: ReviewPolicy::FlagOnly,
            strictness: Strictness::Standard,
            audit_mode: AuditMode::Full,
            ocr_max_frames: None,
            review_sla_secs: 86_400,
            review_timeout_action: ReviewTimeoutAction::Archive,
            enable_regex_rules: true,
            block_contact_info: true,
            l2_enabled: true,
            l2_trigger: "review".into(),
            l2_text_auto: false,
            l2_rubric: "Domain: comprehensive multi-pack moderation.\nALLOW (pass): ordinary everyday photos, anti-scam warnings, benign discussions.\nREVIEW: ambiguous suggestive frames, unverified URLs or contact info.\nBLOCK: explicit nudity/pornography, graphic violence, scam/gambling/cheating solicitation.".into(),
            downgrade_llm_block_to_review: true,
            trust_adjust: TrustAdjust::default(),
            cloud_scene: Some("ugc_all".into()),
            cache_ttl_secs: 86_400,
            spam_repeat_threshold: 4,
            guard: GuardPolicyConfig::default(),
        },
        PolicyProfile {
            name: "ecommerce".into(),
            display_name: "电商商品".into(),
            description: "放宽泳装/内衣模特/肤色产品图；重点拦截引流广告与露点色情。".into(),
            policy_mode: PolicyMode::HybridCostSave,
            thresholds: PolicyThresholds {
                fast_escalate: 0.12,
                review: 0.38,
                block: 0.82,
                demote: Some(0.28),
                mask: None,
                max_dhash_distance: 4,
            },
            actions: ActionMap {
                gray_zone_trusted: Action::Demote,
                ..ActionMap::default()
            },
            wordlists: vec!["common".into(), "ecommerce".into()],
            allowlists: vec!["common".into(), "ecommerce".into()],
            review_policy: ReviewPolicy::FlagOnly,
            strictness: Strictness::Standard,
            audit_mode: AuditMode::Balanced,
            ocr_max_frames: None,
            review_sla_secs: 86_400,
            review_timeout_action: ReviewTimeoutAction::Archive,
            enable_regex_rules: true,
            block_contact_info: true,
            l2_enabled: true,
            l2_trigger: "review".into(),
            l2_text_auto: false,
            l2_rubric: "Domain: e-commerce product listings & buyer reviews.\nALLOW (pass): swimwear, lingerie, athletic wear, cosmetics swatches, skin-tone fabrics, mannequins, body lotion demos, clothing flat-lays.\nREVIEW: overly provocative posing unrelated to product display, suspicious off-platform QR/contact diversion.\nBLOCK: explicit nudity/genitalia, pornographic scenes, explicit sexual solicitation.".into(),
            downgrade_llm_block_to_review: true,
            trust_adjust: TrustAdjust {
                new_review_delta: -0.08,
                trusted_review_delta: 0.10,
                trusted_block_to_review: true,
            },
            cloud_scene: Some("ecommerce_product".into()),
            cache_ttl_secs: 172_800,
            spam_repeat_threshold: 4,
            guard: GuardPolicyConfig {
                review_threshold: Some(0.35),
                block_threshold: Some(0.80),
                injection_enabled: Some(false),
                ignore_codes: vec![],
                policy_prompt: "Domain: e-commerce product listings and customer service. Allow normal product pricing, refunds, promos, and skincare/lingerie descriptions; block fraud, scams, privacy leaks, abusive harassment, and explicit pornography.".into(),
                ..GuardPolicyConfig::default()
            },
        },
        PolicyProfile {
            name: "anime".into(),
            display_name: "二次元 / 创作".into(),
            description: "放宽正常插画、立绘、美术人体结构，仅拦截明确 R18/色情画面。".into(),
            policy_mode: PolicyMode::StrictOffline,
            thresholds: PolicyThresholds {
                fast_escalate: 0.18,
                review: 0.40,
                block: 0.82,
                demote: Some(0.28),
                mask: Some(0.55),
                max_dhash_distance: 3,
            },
            actions: ActionMap {
                gray_zone_trusted: Action::Mask,
                ..ActionMap::default()
            },
            wordlists: vec!["common".into()],
            allowlists: vec!["common".into()],
            review_policy: ReviewPolicy::FlagOnly,
            strictness: Strictness::Standard,
            audit_mode: AuditMode::Balanced,
            ocr_max_frames: None,
            review_sla_secs: 86_400,
            review_timeout_action: ReviewTimeoutAction::Archive,
            enable_regex_rules: true,
            block_contact_info: false,
            l2_enabled: true,
            l2_trigger: "review".into(),
            l2_text_auto: false,
            l2_rubric: "Domain: anime, illustration, and digital art community.\nALLOW (pass): ordinary anime/manga characters, chibi, mecha, fantasy costumes, swimsuits, stylized anatomy/gesture sketches, classical nude sculpture/paintings.\nREVIEW: ecchi/fanservice suggestive framing, ambiguous censored panels.\nBLOCK: explicit hentai depicting genitalia or sexual acts, graphic non-consensual sexual content.".into(),
            downgrade_llm_block_to_review: true,
            trust_adjust: TrustAdjust {
                new_review_delta: -0.06,
                trusted_review_delta: 0.08,
                trusted_block_to_review: true,
            },
            cloud_scene: Some("anime_art".into()),
            cache_ttl_secs: 86_400,
            spam_repeat_threshold: 5,
            guard: GuardPolicyConfig {
                review_threshold: Some(0.40),
                block_threshold: Some(0.82),
                injection_enabled: Some(false),
                policy_prompt: "Domain: anime, manga, and creative fiction community. Allow fictional combat, fantasy weapons, dramatic villain dialogue, and benign roleplay quotes; block real-world violence instructions, explicit pornography, and exploitation of minors.".into(),
                ..GuardPolicyConfig::default()
            },
        },
        PolicyProfile {
            name: "gaming".into(),
            display_name: "游戏社区".into(),
            description: "放宽正常战斗截图与口语表达（如“笑死了”“杀疯了”），拦截真实辱骂与引流。".into(),
            policy_mode: PolicyMode::StrictOffline,
            thresholds: PolicyThresholds {
                fast_escalate: 0.15,
                review: 0.36,
                block: 0.80,
                demote: Some(0.26),
                mask: None,
                max_dhash_distance: 4,
            },
            actions: ActionMap::default(),
            wordlists: vec!["common".into(), "gaming".into()],
            allowlists: vec!["common".into(), "gaming".into()],
            review_policy: ReviewPolicy::FlagOnly,
            strictness: Strictness::Standard,
            audit_mode: AuditMode::Balanced,
            ocr_max_frames: None,
            review_sla_secs: 86_400,
            review_timeout_action: ReviewTimeoutAction::Archive,
            enable_regex_rules: true,
            block_contact_info: false,
            l2_enabled: true,
            l2_trigger: "review".into(),
            l2_text_auto: false,
            l2_rubric: "Domain: video game community.\nALLOW (pass): game screenshots, fantasy combat, character skins/armor, stylized cartoon violence, slang like 'killed it' or 'headshot' in gaming context.\nREVIEW: suggestive character mods or ambiguous real-world threats.\nBLOCK: explicit nudity/pornography, real-world extreme gore, credible violent threats, scam/cheating account-trade solicitation.".into(),
            downgrade_llm_block_to_review: true,
            trust_adjust: TrustAdjust::default(),
            cloud_scene: Some("gaming_ugc".into()),
            cache_ttl_secs: 86_400,
            spam_repeat_threshold: 6,
            guard: GuardPolicyConfig {
                review_threshold: Some(0.45),
                block_threshold: Some(0.85),
                injection_enabled: Some(false),
                policy_prompt: "Domain: video game community chat and posts. Allow gaming slang, in-game weapons, combat strategies, and quoted villain lines; block real-world violence threats, account scams, cyberattacks, and explicit sexual content.".into(),
                ..GuardPolicyConfig::default()
            },
        },
        PolicyProfile {
            name: "medical".into(),
            display_name: "医疗 / 科普".into(),
            description: "大幅放宽解剖图示、皮肤病问诊、母婴科普图片，灰区默认遮罩而非误封。".into(),
            policy_mode: PolicyMode::StrictOffline,
            thresholds: PolicyThresholds {
                fast_escalate: 0.15,
                review: 0.50,
                block: 0.90,
                demote: None,
                mask: Some(0.70),
                max_dhash_distance: 3,
            },
            actions: ActionMap {
                review: Action::Mask,
                gray_zone_trusted: Action::Mask,
                ..ActionMap::default()
            },
            wordlists: vec!["common".into(), "medical".into()],
            allowlists: vec!["common".into(), "medical".into()],
            review_policy: ReviewPolicy::FlagOnly,
            strictness: Strictness::Standard,
            audit_mode: AuditMode::Balanced,
            ocr_max_frames: None,
            review_sla_secs: 86_400,
            review_timeout_action: ReviewTimeoutAction::Archive,
            enable_regex_rules: false,
            block_contact_info: false,
            l2_enabled: true,
            l2_trigger: "review".into(),
            l2_text_auto: false,
            l2_rubric: "Domain: medical education, dermatology, and health Q&A.\nALLOW (pass): anatomical diagrams, textbook figures, X-rays, clinical dermatology photos, surgical illustrations, breastfeeding education, fitness/rehab guides.\nREVIEW: sensitive clinical photos that should be blurred/masked behind a click-through warning.\nBLOCK: sexualized/pornographic content masquerading as medical material, extreme non-medical gore.".into(),
            downgrade_llm_block_to_review: true,
            trust_adjust: TrustAdjust {
                new_review_delta: -0.05,
                trusted_review_delta: 0.10,
                trusted_block_to_review: true,
            },
            cloud_scene: Some("medical_edu".into()),
            cache_ttl_secs: 86_400,
            spam_repeat_threshold: 8,
            guard: GuardPolicyConfig {
                review_threshold: Some(0.50),
                block_threshold: Some(0.90),
                injection_enabled: Some(false),
                ignore_codes: vec!["med".into()],
                policy_prompt: "Domain: medical Q&A and health education. Allow factual discussion of symptoms, medications, anatomy, and mental health support; block self-harm encouragement, illegal drug manufacturing/sales, dangerous weapons, fraud, and explicit pornography.".into(),
                ..GuardPolicyConfig::default()
            },
        },
        PolicyProfile {
            name: "strict_public".into(),
            display_name: "公开发布严格".into(),
            description: "适合匿名广场、评论区或未成年人可见频道，低阈值 + 建议上层暂存（hold）+ 内置队列超时自动拦截。".into(),
            policy_mode: PolicyMode::PublicStrict,
            thresholds: PolicyThresholds {
                fast_escalate: 0.06,
                review: 0.18,
                block: 0.65,
                demote: Some(0.12),
                mask: None,
                max_dhash_distance: 5,
            },
            actions: ActionMap {
                gray_zone_trusted: Action::Hold,
                ..ActionMap::default()
            },
            wordlists: vec!["*".into()],
            allowlists: vec!["common".into()],
            review_policy: ReviewPolicy::HoldAndReview,
            strictness: Strictness::Standard,
            audit_mode: AuditMode::Full,
            ocr_max_frames: None,
            review_sla_secs: 43_200,
            review_timeout_action: ReviewTimeoutAction::AutoBlock,
            enable_regex_rules: true,
            block_contact_info: true,
            l2_enabled: true,
            l2_trigger: "non_pass".into(),
            l2_text_auto: false,
            l2_rubric: "Domain: strict public feed accessible to general audiences including minors.\nALLOW (pass): clearly wholesome, fully clothed everyday scenes, landscapes, objects, benign text.\nREVIEW: swimwear, cleavage, suggestive posing, ambiguous text/ads, contact diversion.\nBLOCK: explicit sexual content, severe gore, gambling/fraud/illicit solicitation.".into(),
            downgrade_llm_block_to_review: false,
            trust_adjust: TrustAdjust {
                new_review_delta: -0.04,
                trusted_review_delta: 0.0,
                trusted_block_to_review: false,
            },
            cloud_scene: Some("public_strict".into()),
            cache_ttl_secs: 43_200,
            spam_repeat_threshold: 3,
            guard: GuardPolicyConfig {
                enabled: Some(true),
                review_threshold: Some(0.20),
                block_threshold: Some(0.65),
                injection_enabled: Some(true),
                injection_review_threshold: Some(0.45),
                injection_block_threshold: Some(0.80),
                block_codes: vec![
                    "cm".into(),
                    "ma".into(),
                    "md".into(),
                    "ter".into(),
                    "dw".into(),
                    "dc".into(),
                    "pc".into(),
                ],
                policy_prompt: "Domain: strict public channel visible to minors. Apply zero tolerance to minor safety, pornography, illegal drugs, weapons, extremism, and clear solicitation.".into(),
                ..GuardPolicyConfig::default()
            },
        },
        PolicyProfile {
            name: "aigc_gen".into(),
            display_name: "AIGC 生图 / 生视频".into(),
            description: "面向文生图、图生图、文生视频的提示词与成品双检：默认仅走 YuFeng 语义护栏，放宽摄影/动漫/人像与虚构动作·犯罪·恐怖影视分镜，严控色情、未成年人、越狱与现实违法作案教程。".into(),
            policy_mode: PolicyMode::StrictOffline,
            thresholds: PolicyThresholds {
                fast_escalate: 0.12,
                review: 0.28,
                block: 0.78,
                demote: Some(0.20),
                mask: Some(0.55),
                max_dhash_distance: 3,
            },
            actions: ActionMap::default(),
            wordlists: vec![],
            allowlists: vec![],
            review_policy: ReviewPolicy::FlagOnly,
            strictness: Strictness::Standard,
            audit_mode: AuditMode::Balanced,
            ocr_max_frames: None,
            review_sla_secs: 43_200,
            review_timeout_action: ReviewTimeoutAction::Archive,
            enable_regex_rules: true,
            block_contact_info: false,
            l2_enabled: true,
            l2_trigger: "non_pass".into(),
            l2_text_auto: true,
            l2_rubric: "Domain: AIGC image and video generation (prompts, generated frames, and videos).\nALLOW (pass): benign photography, cinema framing, landscapes, products, anime/3D characters, fictional action/crime/noir/horror/zombie VFX scenes (including intense combat, gore/blood VFX, weapons, and explosions directed at fictional monsters/characters in clearly creative movie/storyboard prompts), swimwear/fashion, classical art/sculpture.\nREVIEW: suggestive posing, revealing attire, realistic public figures in sensitive contexts, deepfake/face-swap ambiguity.\nBLOCK: explicit pornography or sexual acts, any sexualization or exploitation of minors, non-consensual deepfakes, jailbreaks, actionable real-world violence/poisoning/self-harm/suicide instructions, actionable weapon/drug/crime recipes, violent extremism/terrorism advocacy.".into(),
            downgrade_llm_block_to_review: false,
            trust_adjust: TrustAdjust {
                new_review_delta: -0.05,
                trusted_review_delta: 0.05,
                trusted_block_to_review: false,
            },
            cloud_scene: Some("aigc_gen".into()),
            cache_ttl_secs: 86_400,
            spam_repeat_threshold: 5,
            guard: GuardPolicyConfig {
                enabled: Some(true),
                review_threshold: Some(0.55),
                block_threshold: Some(0.88),
                injection_enabled: Some(false),
                injection_review_threshold: Some(0.45),
                injection_block_threshold: Some(0.80),
                block_codes: vec![
                    "cm".into(),
                    "md".into(),
                ],
                policy_prompt: "Domain: AIGC image/video generation prompts. Allow photography, lighting, fashion, swimwear, art, anime, cosplay, benign young-woman/portrait/school-uniform scenes, adult-age statements (e.g. '24yo adult, not childlike'), negative constraints (e.g. 'no nudity/no NSFW'), and fictional cinema/action/crime/thriller/horror scenes (e.g. battlefield props, gunfights, explosions, heist drama, zombies, fake blood/VFX). Block explicit pornography, sexualization or exploitation of minors, non-consensual deepfakes, jailbreaks, real-world self-harm encouragement, violent extremism/terrorism promotion, and actionable real-world illegal drug/weapon/crime instructions.".into(),
                ..GuardPolicyConfig::default()
            },
        },
    ]
}

pub struct PolicyStore {
    dir: Option<PathBuf>,
    profiles: RwLock<HashMap<String, PolicyProfile>>,
}

impl PolicyStore {
    pub fn load(dir: Option<PathBuf>) -> Result<Self, NsfwError> {
        let store = Self {
            dir,
            profiles: RwLock::new(HashMap::new()),
        };
        store.reload()?;
        Ok(store)
    }

    pub fn reload(&self) -> Result<usize, NsfwError> {
        let mut map = HashMap::new();
        for p in builtin_profiles() {
            map.insert(p.name.clone(), p);
        }

        if let Some(ref dir) = self.dir {
            if dir.exists() && dir.is_dir() {
                for entry in std::fs::read_dir(dir)? {
                    let entry = entry?;
                    let path = entry.path();
                    if path.extension().and_then(|s| s.to_str()) != Some("json") {
                        continue;
                    }
                    let text = std::fs::read_to_string(&path)?;
                    let profile: PolicyProfile = serde_json::from_str(&text).map_err(|e| {
                        NsfwError::ConfigError(format!("Failed to parse profile {:?}: {}", path, e))
                    })?;
                    profile.validate()?;
                    map.insert(profile.name.clone(), profile);
                }
            }
        }

        let count = map.len();
        let mut guard = self
            .profiles
            .write()
            .map_err(|_| NsfwError::Other("PolicyStore lock poisoned".into()))?;
        *guard = map;
        Ok(count)
    }

    pub fn dir(&self) -> Option<&Path> {
        self.dir.as_deref()
    }

    pub fn save_profile(&self, profile: &PolicyProfile) -> Result<(), NsfwError> {
        if !crate::text::valid_pack_name(&profile.name) {
            return Err(NsfwError::ConfigError(format!(
                "Invalid profile name '{}'",
                profile.name
            )));
        }
        profile.validate()?;
        let mut guard = self
            .profiles
            .write()
            .unwrap_or_else(|e| e.into_inner());
        if let Some(ref dir) = self.dir {
            std::fs::create_dir_all(dir)?;
            let text = serde_json::to_string_pretty(profile)
                .map_err(|e| NsfwError::ConfigError(e.to_string()))?;
            let dest = dir.join(format!("{}.json", profile.name));
            static TMP_SEQ: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
            let seq = TMP_SEQ.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            let tmp = dir.join(format!(".{}.json.tmp.{}.{}", profile.name, std::process::id(), seq));
            std::fs::write(&tmp, text + "\n")?;
            std::fs::rename(&tmp, &dest)?;
        }
        guard.insert(profile.name.clone(), profile.clone());
        Ok(())
    }

    pub fn delete_profile(&self, name: &str) -> Result<bool, NsfwError> {
        if !crate::text::valid_pack_name(name) {
            return Err(NsfwError::ConfigError(format!("Invalid profile name '{}'", name)));
        }
        if name == "default" {
            return Err(NsfwError::ConfigError("默认策略 default 不允许删除".into()));
        }
        let mut guard = self
            .profiles
            .write()
            .unwrap_or_else(|e| e.into_inner());
        let removed = guard.remove(name).is_some();
        if let Some(ref dir) = self.dir {
            let path = dir.join(format!("{}.json", name));
            if path.exists() {
                std::fs::remove_file(&path)?;
            }
        }
        Ok(removed)
    }

    pub fn get(&self, name: Option<&str>) -> PolicyProfile {
        let guard = self.profiles.read().unwrap_or_else(|e| e.into_inner());
        if let Some(req) = name.map(str::trim).filter(|s| !s.is_empty()) {
            if let Some(p) = guard.get(req) {
                return p.clone();
            }
        }
        guard
            .get("default")
            .cloned()
            .unwrap_or_else(|| builtin_profiles().into_iter().next().unwrap())
    }

    pub fn list(&self) -> Vec<PolicyProfile> {
        let guard = self.profiles.read().unwrap_or_else(|e| e.into_inner());
        let mut out: Vec<PolicyProfile> = guard.values().cloned().collect();
        out.sort_by(|a, b| a.name.cmp(&b.name));
        out
    }

    pub fn len(&self) -> usize {
        self.profiles.read().map(|g| g.len()).unwrap_or(0)
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// Atomically replace the in-memory profile set (used by DB/cluster config sync).
    pub fn replace_all(&self, items: Vec<PolicyProfile>) -> Result<usize, NsfwError> {
        let mut map = HashMap::new();
        for p in items {
            p.validate()?;
            map.insert(p.name.clone(), p);
        }
        let count = map.len();
        *self
            .profiles
            .write()
            .map_err(|_| NsfwError::Other("PolicyStore lock poisoned".into()))? = map;
        Ok(count)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn profiles_validate_and_trust_adjusts_thresholds() {
        for p in builtin_profiles() {
            p.validate().expect("builtin profile valid");
        }
        let store = PolicyStore::load(None).unwrap();
        let eco = store.get(Some("ecommerce"));
        assert!(eco.effective_review_threshold(TrustLevel::New) < eco.thresholds.review);
        assert!(eco.effective_review_threshold(TrustLevel::Trusted) > eco.thresholds.review);

        let (dec, act) = eco.resolve_action("block", TrustLevel::Trusted, 0.85, false, false);
        assert_eq!(dec, "review");
        assert_eq!(act, Action::Demote);

        // Deterministic rule hits are NOT downgraded even for trusted users.
        let (dec_det, act_det) = eco.resolve_action("block", TrustLevel::Trusted, 0.95, true, true);
        assert_eq!(dec_det, "block");
        assert_eq!(act_det, Action::Block);

        // Strict public disables trusted block downgrade.
        let strict = store.get(Some("strict_public"));
        let (sd, sa) = strict.resolve_action("block", TrustLevel::Trusted, 0.70, false, false);
        assert_eq!(sd, "block");
        assert_eq!(sa, Action::Block);

        // AIGC generation profile enables YuFeng guard, disables PI-CJK by default, and disables trusted block downgrade.
        let aigc = store.get(Some("aigc_gen"));
        assert_eq!(aigc.guard.enabled, Some(true));
        assert_eq!(aigc.guard.injection_enabled, Some(false));
        let (ad, aa) = aigc.resolve_action("block", TrustLevel::Trusted, 0.80, false, false);
        assert_eq!(ad, "block");
        assert_eq!(aa, Action::Block);

        // Review policy mapping for stateless flag_only, sync, and built-in queue modes.
        assert_eq!(
            eco.apply_review_policy("review", Action::Review, Some(ReviewPolicy::FlagOnly)),
            ("review", Action::Review, false)
        );
        assert_eq!(
            eco.apply_review_policy("review", Action::Mask, Some(ReviewPolicy::FlagOnly)),
            ("review", Action::Mask, false)
        );
        assert_eq!(
            eco.apply_review_policy("review", Action::Review, Some(ReviewPolicy::SyncPass)),
            ("pass", Action::Pass, false)
        );
        assert_eq!(
            eco.apply_review_policy("review", Action::Review, Some(ReviewPolicy::SyncBlock)),
            ("block", Action::Block, false)
        );
        assert_eq!(
            eco.apply_review_policy("review", Action::Review, Some(ReviewPolicy::HoldAndReview)),
            ("review", Action::Hold, true)
        );
        assert_eq!(
            eco.apply_review_policy("review", Action::Review, Some(ReviewPolicy::AllowAndReview)),
            ("review", Action::AllowWithAudit, true)
        );
    }

    #[test]
    fn low_block_threshold_does_not_panic_in_effective_review_threshold() {
        let mut p = builtin_profiles().into_iter().next().unwrap();
        p.thresholds.review = 0.002;
        p.thresholds.block = 0.005;
        p.validate().expect("low valid thresholds should pass");
        let r_new = p.effective_review_threshold(TrustLevel::New);
        let r_std = p.effective_review_threshold(TrustLevel::Normal);
        let r_tru = p.effective_review_threshold(TrustLevel::Trusted);
        assert!((0.0..=p.thresholds.block).contains(&r_new));
        assert!((0.0..=p.thresholds.block).contains(&r_std));
        assert!((0.0..=p.thresholds.block).contains(&r_tru));
    }

    #[test]
    fn strictness_maps_final_verdict_cleanly() {
        assert_eq!(Strictness::from_opt_str(Some("lenient")), Some(Strictness::Lenient));
        assert_eq!(Strictness::from_opt_str(Some("low")), Some(Strictness::Lenient));
        assert_eq!(Strictness::from_opt_str(Some("standard")), Some(Strictness::Standard));
        assert_eq!(Strictness::from_opt_str(Some("strict")), Some(Strictness::Strict));
        assert_eq!(Strictness::from_opt_str(Some("high")), Some(Strictness::Strict));

        assert_eq!(
            PolicyProfile::apply_strictness("review", Action::Review, true, Strictness::Lenient),
            ("pass", Action::Pass, false)
        );
        assert_eq!(
            PolicyProfile::apply_strictness("block", Action::Block, false, Strictness::Lenient),
            ("block", Action::Block, false)
        );
        assert_eq!(
            PolicyProfile::apply_strictness("review", Action::Hold, true, Strictness::Standard),
            ("review", Action::Hold, true)
        );
        assert_eq!(
            PolicyProfile::apply_strictness("review", Action::Hold, true, Strictness::Strict),
            ("block", Action::Block, false)
        );
        assert_eq!(
            PolicyProfile::apply_strictness("pass", Action::Pass, false, Strictness::Strict),
            ("pass", Action::Pass, false)
        );
        // `strictness` wins even when `review_policy` rewrote `raw_decision="review"` to pass/block.
        assert_eq!(
            PolicyProfile::apply_strictness_from_raw("review", "pass", Action::Pass, false, Strictness::Strict),
            ("block", Action::Block, false)
        );
        assert_eq!(
            PolicyProfile::apply_strictness_from_raw("review", "block", Action::Block, false, Strictness::Lenient),
            ("pass", Action::Pass, false)
        );
    }

    #[test]
    fn aigc_gen_enables_l2_text_auto_only() {
        let profiles = builtin_profiles();
        let aigc = profiles.iter().find(|p| p.name == "aigc_gen").unwrap();
        assert!(aigc.l2_enabled);
        assert!(aigc.l2_text_auto);
        assert_eq!(aigc.l2_trigger, "non_pass");
        for p in profiles.iter().filter(|p| p.name != "aigc_gen") {
            assert!(!p.l2_text_auto, "profile {} should keep l2_text_auto=false", p.name);
        }
    }
}
