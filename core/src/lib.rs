pub mod detector;
pub mod error;
pub mod model_config;
pub mod preprocess;
pub mod result;

pub use detector::NsfwDetector;
pub use error::NsfwError;
pub use model_config::{Device, ModelType};
pub use result::{ClassifyResult, FrameScore, VideoMetadata, VideoResult};

/// NSFW classification categories (same order as Python version)
pub const CATEGORIES: [&str; 5] = ["drawing", "hentai", "neutral", "porn", "sexy"];
