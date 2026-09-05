use std::fmt;

/// Model type selection
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ModelType {
    /// Default MobileNetV2 (224x224)
    D,
    /// Lightweight model (224x224)
    M2,
    /// InceptionV3 (299x299)
    I3,
}

impl ModelType {
    pub fn from_str(s: &str) -> Result<Self, String> {
        match s.to_lowercase().as_str() {
            "d" => Ok(Self::D),
            "m2" => Ok(Self::M2),
            "i3" => Ok(Self::I3),
            _ => Err(format!("Unsupported model type: {}. Available: d, m2, i3", s)),
        }
    }

    pub fn filename(&self) -> &'static str {
        match self {
            Self::D => "model.onnx",
            Self::M2 => "m2model.onnx",
            Self::I3 => "i3model.onnx",
        }
    }

    pub fn github_url(&self) -> &'static str {
        self.github_urls()[0]
    }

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
        }
    }

    pub fn image_dim(&self) -> u32 {
        match self {
            Self::I3 => 299,
            _ => 224,
        }
    }
}

impl fmt::Display for ModelType {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::D => write!(f, "d"),
            Self::M2 => write!(f, "m2"),
            Self::I3 => write!(f, "i3"),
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
            "tensorrt" => Self::TensorRt,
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
