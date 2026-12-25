use std::collections::HashMap;

use serde::Serialize;

/// Classification result: category -> probability
pub type ClassifyResult = HashMap<String, f64>;

#[derive(Debug, Clone, Serialize)]
pub struct FrameScore {
    pub time: f64,
    pub predictions: ClassifyResult,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub risk_score: Option<f64>,
}

#[derive(Debug, Clone, Serialize)]
pub struct VideoMetadata {
    pub total_frames: u64,
    pub processed_frames: usize,
    pub fps: f64,
    pub duration: f64,
    pub sample_rate: f64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub effective_fps: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub full_coverage: Option<bool>,
}

#[derive(Debug, Clone, Serialize)]
pub struct VideoResult {
    /// Mean probabilities across sampled frames (kept for legacy compatibility).
    pub average: ClassifyResult,
    /// Element-wise max probabilities across sampled frames (recommended for moderation).
    pub max: ClassifyResult,
    /// Highest-risk frames sorted descending by `risk_score`.
    pub top_k: Vec<FrameScore>,
    /// Unified scalar risk score derived from the peak frame (`0.0..=1.0`).
    pub risk_score: f64,
    /// Suggested moderation decision (`pass` / `review` / `block`).
    pub decision: String,
    pub frames: Vec<FrameScore>,
    pub metadata: VideoMetadata,
}

/// Structured v2 classification response for moderation services.
#[derive(Debug, Clone, Serialize)]
pub struct DetailedClassifyResult {
    pub labels: ClassifyResult,
    pub risk_score: f64,
    pub decision: String,
    pub tiles_checked: usize,
    pub model: String,
    pub elapsed_ms: f64,
}
