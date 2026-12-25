use std::path::Path;
use std::sync::Arc;
use std::time::Instant;

use image::DynamicImage;

use crate::detector::NsfwDetector;
use crate::error::NsfwError;
use crate::preprocess::round8;
use crate::result::{ClassifyResult, DetailedClassifyResult};

/// Two-stage L1 cascade detector:
/// - Fast stage (e.g. `Marqo` 5.6M ViT-Tiny) screens 100% of images at minimal compute cost.
/// - Refine stage (e.g. `Freepik` 86M EVA-02 448x448) runs only when the fast stage flags
///   `risk_score >= escalate_threshold`, giving 4-tier severity and stronger AI-art accuracy.
pub struct CascadeDetector {
    fast: Arc<NsfwDetector>,
    refine: Arc<NsfwDetector>,
    /// Escalate from `fast` to `refine` when `fast.risk_score >= escalate_threshold`.
    escalate_threshold: f64,
    /// When `fast` alone is below `auto_pass_threshold` (strict), skip refine completely.
    auto_block_threshold: Option<f64>,
}

impl CascadeDetector {
    pub fn new(
        fast: Arc<NsfwDetector>,
        refine: Arc<NsfwDetector>,
        escalate_threshold: f64,
        auto_block_threshold: Option<f64>,
    ) -> Self {
        Self {
            fast,
            refine,
            escalate_threshold: if escalate_threshold.is_finite() {
                escalate_threshold.clamp(0.0, 1.0)
            } else {
                0.15
            },
            auto_block_threshold: auto_block_threshold.filter(|v| v.is_finite()).map(|v| v.clamp(0.0, 1.0)),
        }
    }

    pub fn fast(&self) -> &Arc<NsfwDetector> {
        &self.fast
    }

    pub fn refine(&self) -> &Arc<NsfwDetector> {
        &self.refine
    }

    pub fn escalate_threshold(&self) -> f64 {
        self.escalate_threshold
    }

    /// Warm up both fast and refine sessions so first real requests avoid cold CUDA init spikes.
    pub fn warmup(&self) -> Result<(f64, f64), NsfwError> {
        let fast_ms = self.fast.warmup()?;
        let refine_ms = self.refine.warmup()?;
        Ok((fast_ms, refine_ms))
    }

    pub fn predict_bytes_detailed(
        &self,
        data: &[u8],
        enable_tiling: Option<bool>,
    ) -> Result<CascadeClassifyOutcome, NsfwError> {
        self.predict_bytes_detailed_with_thresholds(data, enable_tiling, None, None)
    }

    pub fn predict_bytes_detailed_with_thresholds(
        &self,
        data: &[u8],
        enable_tiling: Option<bool>,
        escalate_override: Option<f64>,
        auto_block_override: Option<f64>,
    ) -> Result<CascadeClassifyOutcome, NsfwError> {
        // Decode static images once and reuse across fast + refine stages.
        if !data.starts_with(b"GIF87a") && !data.starts_with(b"GIF89a") {
            let img = crate::detector::decode_image_safe(data)?;
            return self.predict_image_data_with_thresholds(&img, enable_tiling, escalate_override, auto_block_override);
        }

        let start = Instant::now();
        let escalate_th = escalate_override
            .filter(|v| v.is_finite())
            .unwrap_or(self.escalate_threshold)
            .clamp(0.0, 1.0);
        let auto_block_th = auto_block_override
            .filter(|v| v.is_finite())
            .or(self.auto_block_threshold);
        let fast_res = self.fast.predict_bytes_detailed(data, Some(false))?;

        let should_refine = match auto_block_th {
            Some(hi) if fast_res.risk_score >= hi => false,
            _ => fast_res.risk_score >= escalate_th,
        };

        if !should_refine {
            let elapsed_ms = (start.elapsed().as_secs_f64() * 1000.0 * 100.0).round() / 100.0;
            let stage = if auto_block_th.is_some_and(|hi| fast_res.risk_score >= hi) {
                "l1-fast-block"
            } else {
                "l1-fast-pass"
            };
            return Ok(CascadeClassifyOutcome {
                result: DetailedClassifyResult {
                    elapsed_ms,
                    ..fast_res.clone()
                },
                fast_result: fast_res,
                refine_result: None,
                stage: stage.to_string(),
            });
        }

        let refine_res = self.refine.predict_bytes_detailed(data, enable_tiling)?;
        let elapsed_ms = (start.elapsed().as_secs_f64() * 1000.0 * 100.0).round() / 100.0;
        Ok(CascadeClassifyOutcome {
            result: DetailedClassifyResult {
                labels: refine_res.labels.clone(),
                risk_score: round8(refine_res.risk_score),
                decision: refine_res.decision.clone(),
                tiles_checked: fast_res.tiles_checked + refine_res.tiles_checked,
                model: format!("{}+{}", self.fast.spec().name, self.refine.spec().name),
                elapsed_ms,
            },
            fast_result: fast_res,
            refine_result: Some(refine_res),
            stage: "l1-refine".to_string(),
        })
    }

    pub fn predict_image_data(
        &self,
        img: &DynamicImage,
        enable_tiling: Option<bool>,
    ) -> Result<CascadeClassifyOutcome, NsfwError> {
        self.predict_image_data_with_thresholds(img, enable_tiling, None, None)
    }

    pub fn predict_image_data_with_thresholds(
        &self,
        img: &DynamicImage,
        enable_tiling: Option<bool>,
        escalate_override: Option<f64>,
        auto_block_override: Option<f64>,
    ) -> Result<CascadeClassifyOutcome, NsfwError> {
        let start = Instant::now();
        let escalate_th = escalate_override
            .filter(|v| v.is_finite())
            .unwrap_or(self.escalate_threshold)
            .clamp(0.0, 1.0);
        let auto_block_th = auto_block_override
            .filter(|v| v.is_finite())
            .or(self.auto_block_threshold);
        let fast_res = self.fast.predict_image_detailed(img, Some(false))?;
        let should_refine = match auto_block_th {
            Some(hi) if fast_res.risk_score >= hi => false,
            _ => fast_res.risk_score >= escalate_th,
        };
        if !should_refine {
            let elapsed_ms = (start.elapsed().as_secs_f64() * 1000.0 * 100.0).round() / 100.0;
            let stage = if auto_block_th.is_some_and(|hi| fast_res.risk_score >= hi) {
                "l1-fast-block"
            } else {
                "l1-fast-pass"
            };
            return Ok(CascadeClassifyOutcome {
                result: DetailedClassifyResult {
                    elapsed_ms,
                    ..fast_res.clone()
                },
                fast_result: fast_res,
                refine_result: None,
                stage: stage.to_string(),
            });
        }
        let refine_res = self.refine.predict_image_detailed(img, enable_tiling)?;
        let elapsed_ms = (start.elapsed().as_secs_f64() * 1000.0 * 100.0).round() / 100.0;
        Ok(CascadeClassifyOutcome {
            result: DetailedClassifyResult {
                labels: refine_res.labels.clone(),
                risk_score: round8(refine_res.risk_score),
                decision: refine_res.decision.clone(),
                tiles_checked: fast_res.tiles_checked + refine_res.tiles_checked,
                model: format!("{}+{}", self.fast.spec().name, self.refine.spec().name),
                elapsed_ms,
            },
            fast_result: fast_res,
            refine_result: Some(refine_res),
            stage: "l1-refine".to_string(),
        })
    }

    pub fn predict_image_path(&self, path: &Path) -> Result<ClassifyResult, NsfwError> {
        let bytes = std::fs::read(path)?;
        Ok(self.predict_bytes_detailed(&bytes, None)?.result.labels)
    }
}

#[derive(Debug, Clone, serde::Serialize)]
pub struct CascadeClassifyOutcome {
    pub result: DetailedClassifyResult,
    pub fast_result: DetailedClassifyResult,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub refine_result: Option<DetailedClassifyResult>,
    pub stage: String,
}
