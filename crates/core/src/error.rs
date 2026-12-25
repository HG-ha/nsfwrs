use thiserror::Error;

#[derive(Error, Debug)]
pub enum NsfwError {
    #[error("Model file not found: {0}")]
    ModelNotFound(String),

    #[error("Invalid model file: {0}")]
    InvalidModel(String),

    #[error("Unsupported model type: {0}. Available: d, m2, i3, marqo, freepik")]
    UnsupportedModelType(String),

    #[error("Offline mode blocked network access: {0}")]
    OfflineBlocked(String),

    #[error("ONNX Runtime error: {0}")]
    OrtError(String),

    #[error("Image processing error: {0}")]
    ImageError(#[from] image::ImageError),

    #[error("IO error: {0}")]
    IoError(#[from] std::io::Error),

    #[error("Download error: {0}")]
    DownloadError(String),

    #[error("Video processing error: {0}")]
    VideoError(String),

    #[error("Model config error: {0}")]
    ConfigError(String),

    #[error("Database error: {0}")]
    DbError(String),

    #[error("{0}")]
    Other(String),
}
