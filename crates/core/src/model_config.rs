use std::collections::HashMap;
use std::fmt;
use std::path::Path;

use serde::{Deserialize, Serialize};

use crate::error::NsfwError;

/// Known SHA-256 hashes for built-in Git LFS models (verified from repo pointers).
pub const SHA256_MODEL_D: &str = "b5431fe98db353ca8febf5053559da8131a78e32d37804207b6c8ca5255f142f";
pub const SHA256_MODEL_M2: &str = "f26a12e393783acb47cd8f6645027b989d4f7aa0712f70d55eb4a1681e5d153a";
pub const SHA256_MODEL_I3: &str = "1ad8a148958863a4c340bbfb89f75de68b339a5d84cd05eb6c3e6b2d9ea14772";

/// Tensor channel layout expected by an ONNX image classifier.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum TensorLayout {
    Nhwc,
    Nchw,
}

/// Resize mode before feeding the model.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ResizeMode {
    /// Squash the full image directly to (dim, dim).
    Squash,
    /// Preserve aspect ratio by resizing shortest edge, then center-crop (dim, dim).
    Center,
}

impl Default for ResizeMode {
    fn default() -> Self {
        Self::Squash
    }
}

/// Pixel normalization applied after scaling uint8 [0, 255] to float32 [0.0, 1.0].
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(tag = "mode", rename_all = "snake_case")]
pub enum NormalizeSpec {
    /// Divide uint8 values by 255.0 only (legacy nsfwjs / nsfw_model).
    Scale01,
    /// (x / 255.0 - mean[c]) / std[c].
    MeanStd { mean: [f32; 3], std: [f32; 3] },
}

/// Complete preprocessing and postprocessing metadata for a model.
/// Can be loaded from a sidecar `<model>.json` or passed via `--manifest`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ModelSpec {
    pub name: String,
    pub input_size: u32,
    pub layout: TensorLayout,
    pub normalize: NormalizeSpec,
    #[serde(default)]
    pub resize_mode: ResizeMode,
    pub labels: Vec<String>,
    /// Apply softmax to raw model output logits.
    #[serde(default)]
    pub apply_softmax: bool,
    /// Optional expected SHA-256 hex digest of the `.onnx` file.
    #[serde(default)]
    pub sha256: Option<String>,
    /// Label weights used to compute unified scalar `risk_score` in [0.0, 1.0].
    #[serde(default)]
    pub risk_weights: HashMap<String, f64>,
    /// Default thresholds for `(review, block)` decisions.
    #[serde(default = "default_review_threshold")]
    pub review_threshold: f64,
    #[serde(default = "default_block_threshold")]
    pub block_threshold: f64,
}

fn default_review_threshold() -> f64 {
    0.30
}

fn default_block_threshold() -> f64 {
    0.80
}

impl ModelSpec {
    pub fn from_json_file(path: &Path) -> Result<Self, NsfwError> {
        let text = std::fs::read_to_string(path)?;
        let spec: Self = serde_json::from_str(&text)
            .map_err(|e| NsfwError::ConfigError(format!("Failed to parse manifest {:?}: {}", path, e)))?;
        spec.validate()?;
        Ok(spec)
    }

    pub fn validate(&self) -> Result<(), NsfwError> {
        if self.input_size == 0 || self.input_size > 2048 {
            return Err(NsfwError::ConfigError(format!(
                "Invalid input_size {} in model spec '{}'",
                self.input_size, self.name
            )));
        }
        if self.labels.is_empty() {
            return Err(NsfwError::ConfigError(format!(
                "Model spec '{}' has empty labels",
                self.name
            )));
        }
        if let NormalizeSpec::MeanStd { std, .. } = self.normalize {
            if std.iter().any(|&v| v == 0.0 || !v.is_finite()) {
                return Err(NsfwError::ConfigError(format!(
                    "Model spec '{}' has invalid std values: {:?}",
                    self.name, std
                )));
            }
        }
        if !self.review_threshold.is_finite()
            || !self.block_threshold.is_finite()
            || !(0.0..=1.0).contains(&self.review_threshold)
            || !(0.0..=1.0).contains(&self.block_threshold)
            || self.review_threshold > self.block_threshold
        {
            return Err(NsfwError::ConfigError(format!(
                "Model spec '{}' has invalid thresholds: review={}, block={}",
                self.name, self.review_threshold, self.block_threshold
            )));
        }
        if self
            .risk_weights
            .values()
            .any(|&w| !w.is_finite() || !(0.0..=10.0).contains(&w))
        {
            return Err(NsfwError::ConfigError(format!(
                "Model spec '{}' has invalid risk_weights",
                self.name
            )));
        }
        Ok(())
    }

    /// Compute unified scalar risk score in [0.0, 1.0] from label probabilities.
    pub fn compute_risk_score(&self, probs: &HashMap<String, f64>) -> f64 {
        let mut score = 0.0f64;
        if !self.risk_weights.is_empty() {
            for (label, weight) in &self.risk_weights {
                let p = probs
                    .get(label)
                    .copied()
                    .or_else(|| {
                        let lower = label.to_lowercase();
                        probs
                            .iter()
                            .find(|(k, _)| k.to_lowercase() == lower)
                            .map(|(_, v)| *v)
                    })
                    .unwrap_or(0.0);
                score += p * *weight;
            }
        } else {
            // Sensible fallback for unknown custom manifests.
            for (label, &p) in probs {
                let lower = label.to_lowercase();
                if matches!(lower.as_str(), "porn" | "hentai" | "nsfw" | "high") {
                    score += p;
                } else if matches!(lower.as_str(), "sexy" | "medium") {
                    score += p * 0.5;
                }
            }
        }
        score.clamp(0.0, 1.0)
    }

    /// Map a risk score to a three-band moderation decision (`pass` / `review` / `block`).
    pub fn classify_decision(&self, risk_score: f64) -> &'static str {
        if risk_score >= self.block_threshold {
            "block"
        } else if risk_score >= self.review_threshold {
            "review"
        } else {
            "pass"
        }
    }
}

/// Model type selection
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ModelType {
    /// Legacy default nsfw_model (224x224, NHWC, 5 classes)
    D,
    /// Legacy MobileNetV2 nsfwjs model (224x224, NHWC, 5 classes)
    M2,
    /// Legacy InceptionV3 nsfwjs model (299x299, NHWC, 5 classes)
    I3,
    /// Marqo/nsfw-image-detection-384 (Apache 2.0, ViT-Tiny 384x384, NCHW, 2 classes)
    Marqo,
    /// Freepik/nsfw_image_detector (MIT, EVA-02 Base 448x448, NCHW, 4 severity classes)
    Freepik,
}

impl ModelType {
    pub fn from_str(s: &str) -> Result<Self, String> {
        match s.to_lowercase().as_str() {
            "d" | "default" => Ok(Self::D),
            "m2" | "mobilenet" | "mobilenet_v2" => Ok(Self::M2),
            "i3" | "inception" | "inception_v3" => Ok(Self::I3),
            "marqo" | "marqo-384" => Ok(Self::Marqo),
            "freepik" | "freepik-448" => Ok(Self::Freepik),
            _ => Err(format!(
                "Unsupported model type: {}. Available: d, m2, i3, marqo, freepik",
                s
            )),
        }
    }

    /// Infer model type from a filename when loading a custom path.
    pub fn infer_from_filename(filename: &str) -> Option<Self> {
        let lower = filename.to_lowercase();
        if lower == "i3model.onnx" || lower.contains("inception") {
            Some(Self::I3)
        } else if lower == "m2model.onnx" || lower.contains("mobilenet") {
            Some(Self::M2)
        } else if lower.contains("marqo") {
            Some(Self::Marqo)
        } else if lower.contains("freepik") || lower.contains("eva02") {
            Some(Self::Freepik)
        } else if lower == "model.onnx" {
            Some(Self::D)
        } else {
            None
        }
    }

    pub fn filename(&self) -> &'static str {
        match self {
            Self::D => "model.onnx",
            Self::M2 => "m2model.onnx",
            Self::I3 => "i3model.onnx",
            Self::Marqo => "marqo-nsfw-384.onnx",
            Self::Freepik => "freepik-nsfw-448.onnx",
        }
    }

    pub fn expected_sha256(&self) -> Option<&'static str> {
        match self {
            Self::D => Some(SHA256_MODEL_D),
            Self::M2 => Some(SHA256_MODEL_M2),
            Self::I3 => Some(SHA256_MODEL_I3),
            Self::Marqo | Self::Freepik => None,
        }
    }

    pub fn github_url(&self) -> &'static str {
        self.github_urls().first().copied().unwrap_or("")
    }

    /// Built-in download URLs (empty for models that must be exported locally with `scripts/export_models.py`).
    pub fn github_urls(&self) -> &'static [&'static str] {
        match self {
            Self::D => &[
                "https://github.com/HG-ha/nsfwrs/raw/main/model/model.onnx",
                "https://github.com/HG-ha/nsfwpy/raw/main/model/model.onnx",
            ],
            Self::M2 => &[
                "https://github.com/HG-ha/nsfwrs/raw/main/model/m2model.onnx",
                "https://github.com/HG-ha/nsfwpy/raw/main/model/m2model.onnx",
            ],
            Self::I3 => &[
                "https://github.com/HG-ha/nsfwrs/raw/main/model/i3model.onnx",
                "https://github.com/HG-ha/nsfwpy/raw/main/model/i3model.onnx",
            ],
            Self::Marqo | Self::Freepik => &[],
        }
    }

    pub fn image_dim(&self) -> u32 {
        self.spec().input_size
    }

    pub fn spec(&self) -> ModelSpec {
        match self {
            Self::D | Self::M2 | Self::I3 => {
                let mut risk_weights = HashMap::new();
                risk_weights.insert("porn".into(), 1.0);
                risk_weights.insert("hentai".into(), 1.0);
                risk_weights.insert("sexy".into(), 0.5);
                ModelSpec {
                    name: self.to_string(),
                    input_size: if matches!(self, Self::I3) { 299 } else { 224 },
                    layout: TensorLayout::Nhwc,
                    normalize: NormalizeSpec::Scale01,
                    resize_mode: ResizeMode::Squash,
                    labels: vec![
                        "drawing".into(),
                        "hentai".into(),
                        "neutral".into(),
                        "porn".into(),
                        "sexy".into(),
                    ],
                    // Legacy Keras/TFJS exports already include softmax output.
                    apply_softmax: false,
                    sha256: self.expected_sha256().map(str::to_string),
                    risk_weights,
                    review_threshold: 0.25,
                    block_threshold: 0.80,
                }
            }
            // Verified against Hugging Face Marqo/nsfw-image-detection-384 config.json (Apache-2.0).
            Self::Marqo => {
                let mut risk_weights = HashMap::new();
                risk_weights.insert("NSFW".into(), 1.0);
                ModelSpec {
                    name: "marqo".into(),
                    input_size: 384,
                    layout: TensorLayout::Nchw,
                    normalize: NormalizeSpec::MeanStd {
                        mean: [0.5, 0.5, 0.5],
                        std: [0.5, 0.5, 0.5],
                    },
                    resize_mode: ResizeMode::Center,
                    labels: vec!["NSFW".into(), "SFW".into()],
                    apply_softmax: true,
                    sha256: None,
                    risk_weights,
                    review_threshold: 0.30,
                    block_threshold: 0.85,
                }
            }
            // Verified against Hugging Face Freepik/nsfw_image_detector config.json (MIT).
            Self::Freepik => {
                let mut risk_weights = HashMap::new();
                risk_weights.insert("low".into(), 0.2);
                risk_weights.insert("medium".into(), 0.6);
                risk_weights.insert("high".into(), 1.0);
                ModelSpec {
                    name: "freepik".into(),
                    input_size: 448,
                    layout: TensorLayout::Nchw,
                    normalize: NormalizeSpec::MeanStd {
                        mean: [0.48145466, 0.4578275, 0.40821073],
                        std: [0.26862954, 0.26130258, 0.27577711],
                    },
                    resize_mode: ResizeMode::Squash,
                    labels: vec![
                        "neutral".into(),
                        "low".into(),
                        "medium".into(),
                        "high".into(),
                    ],
                    apply_softmax: true,
                    sha256: None,
                    risk_weights,
                    review_threshold: 0.25,
                    block_threshold: 0.75,
                }
            }
        }
    }
}

impl fmt::Display for ModelType {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::D => write!(f, "d"),
            Self::M2 => write!(f, "m2"),
            Self::I3 => write!(f, "i3"),
            Self::Marqo => write!(f, "marqo"),
            Self::Freepik => write!(f, "freepik"),
        }
    }
}

/// Execution device selection
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Device {
    Auto,
    Cpu,
    Cuda,
    TensorRt,
    DirectMl,
    CoreMl,
    OpenVino,
}

impl Device {
    pub fn from_str(s: &str) -> Self {
        match s.to_lowercase().as_str() {
            "cpu" => Self::Cpu,
            "cuda" => Self::Cuda,
            "tensorrt" | "trt" => Self::TensorRt,
            "dml" | "directml" => Self::DirectMl,
            "coreml" => Self::CoreMl,
            "openvino" => Self::OpenVino,
            _ => Self::Auto,
        }
    }
}

impl fmt::Display for Device {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Auto => write!(f, "auto"),
            Self::Cpu => write!(f, "cpu"),
            Self::Cuda => write!(f, "cuda"),
            Self::TensorRt => write!(f, "tensorrt"),
            Self::DirectMl => write!(f, "dml"),
            Self::CoreMl => write!(f, "coreml"),
            Self::OpenVino => write!(f, "openvino"),
        }
    }
}
