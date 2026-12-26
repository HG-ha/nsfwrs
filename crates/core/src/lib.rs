pub mod cascade;
pub mod detector;
pub mod error;
pub mod guard;
pub mod hash;
pub mod media;
pub mod model_config;
pub mod ocr;
pub mod platform_store;
pub mod policy;
pub mod preprocess;
pub mod result;
pub mod store;
pub mod text;

pub use cascade::{CascadeClassifyOutcome, CascadeDetector};
pub use detector::{decode_image_safe, is_offline_mode, open_image_safe, NsfwDetector, VideoOptions};
pub use error::NsfwError;
pub use guard::{
    classify_guard_decision, risk_label_zh, GuardPolicyOverrides, GuardResult, GuardRiskItem,
    InjectionResult, PromptInjectionEngine, YuFengGuardEngine,
};
pub use hash::{
    compute_dhash_64, compute_dhash_from_bytes, compute_sha256_bytes, compute_sha256_file,
    dhash_from_hex, dhash_to_hex, hamming_distance, sha256_text_hex,
};
pub use media::{
    ensure_ffmpeg, ffmpeg_timeout, parse_showinfo_pts, probe_media, read_full_frame,
    run_command_bytes, run_command_stream, FfmpegRunOutcome, MediaProbe, SubtitleStreamInfo,
};
pub use model_config::{Device, ModelSpec, ModelType, NormalizeSpec, ResizeMode, TensorLayout};
pub use ocr::{scan_image, scan_qr_codes, ImageScanResult, OcrEngine, OcrTextBox};
pub use platform_store::{
    DashboardAlert, DashboardBucket, DashboardMetrics, EvidenceAccessLog, EvidenceRecord,
    NamedCount, ProjectRecord, ProjectWithSecret, UserAuthRow, UserRecord,
};
pub use policy::{
    Action, ActionMap, AuditMode, GuardPolicyConfig, PolicyMode, PolicyProfile, PolicyStore,
    PolicyThresholds, ResolvedChannels, ReviewPolicy, ReviewTimeoutAction, Strictness, TrustLevel,
};
pub use result::{ClassifyResult, DetailedClassifyResult, FrameScore, VideoMetadata, VideoResult};
pub use store::{
    now_unix_secs, AuditFilter, AuditLogEntry, CachedResult, EnqueueReviewOutcome, HashListEntry,
    HashListMatch, ModerationStore, NewAuditLog, NewListEntry, ReviewQueueItem, StoreStats,
};
pub use text::{normalize_text, valid_pack_name, TextHit, TextModerationResult, TextModerator, WordlistPackInfo};

/// Legacy NSFW classification categories (same order as Python version)
pub const CATEGORIES: [&str; 5] = ["drawing", "hentai", "neutral", "porn", "sexy"];
