use std::collections::HashMap;

use serde::Serialize;

/// Classification result: category -> probability
pub type ClassifyResult = HashMap<String, f64>;

#[derive(Debug, Clone, Serialize)]
pub struct FrameScore {
    pub time: f64,
    pub predictions: ClassifyResult,
}

#[derive(Debug, Clone, Serialize)]
pub struct VideoMetadata {
    pub total_frames: u64,
    pub processed_frames: usize,
    pub fps: f64,
    pub duration: f64,
    pub sample_rate: f64,
}

#[derive(Debug, Clone, Serialize)]
pub struct VideoResult {
    pub average: ClassifyResult,
    pub frames: Vec<FrameScore>,
    pub metadata: VideoMetadata,
}
