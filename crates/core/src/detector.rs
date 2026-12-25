use std::collections::HashMap;
use std::io::{BufReader, Cursor, Read};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Instant;

use image::{DynamicImage, Rgba, RgbaImage};
use once_cell::sync::OnceCell;
#[cfg(any(
    feature = "cuda",
    feature = "tensorrt",
    feature = "directml",
    feature = "coreml",
    feature = "openvino"
))]
use ort::ep::ExecutionProvider;
use ort::ep::ExecutionProviderDispatch;
use ort::session::{builder::GraphOptimizationLevel, Session};
use ort::value::{Tensor, ValueType};
#[cfg(feature = "embed-ort")]
use rust_embed::Embed;
use sha2::{Digest, Sha256};
use tracing::{info, warn};

use crate::error::NsfwError;
use crate::media::{
    ensure_ffmpeg, ffmpeg_timeout, parse_showinfo_pts, probe_media, read_full_frame,
    run_command_stream, MediaProbe,
};
use crate::model_config::{Device, ModelSpec, ModelType, ResizeMode, TensorLayout};
use crate::preprocess::{build_image_tiles, pack_batch_from_resized, resize_rgb8, round8, softmax};
use crate::result::{
    ClassifyResult, DetailedClassifyResult, FrameScore, VideoMetadata, VideoResult,
};

#[cfg(all(feature = "embed-ort", any(feature = "cuda", feature = "tensorrt", feature = "directml", feature = "coreml", feature = "openvino")))]
#[derive(Embed)]
#[folder = "embedded_gpu/"]
struct OrtDlls;

#[cfg(all(feature = "embed-ort", not(any(feature = "cuda", feature = "tensorrt", feature = "directml", feature = "coreml", feature = "openvino"))))]
#[derive(Embed)]
#[folder = "embedded_cpu/"]
struct OrtDlls;

static ORT_INIT: OnceCell<ort::environment::Environment> = OnceCell::new();

const GIT_LFS_HEADER: &[u8] = b"version https://git-lfs.github.com/spec/v1";

/// Options controlling video frame sampling and aggregation.
#[derive(Debug, Clone)]
pub struct VideoOptions {
    /// Legacy ratio of frames to sample (0.0..=1.0). Used when `target_fps` is `None`.
    pub sample_rate: f64,
    /// Explicit frames-per-second sampling rate (preferred over `sample_rate`).
    pub target_fps: Option<f64>,
    /// Maximum frames to evaluate across the entire video duration.
    /// When duration is known, the sampling FPS is scaled down so the whole video is covered.
    pub max_frames: Option<usize>,
    /// Number of frames packed per ONNX batch call (falls back to 1 if model batch dim is static).
    pub batch_size: usize,
    /// Optional scene-change threshold (e.g. `0.35`) to catch abrupt edits / flash frames.
    pub scene_threshold: Option<f64>,
    /// Number of highest-risk frames returned in `VideoResult.top_k`.
    pub top_k: usize,
    /// When `true` (opt-in, or `NSFWRS_VIDEO_SKIP_NOKEY=1`), pass `-skip_frame nokey` before `-i`
    /// for much faster low-FPS scanning at the cost of skipping inter-frames between keyframes.
    pub keyframes_only: bool,
}

impl Default for VideoOptions {
    fn default() -> Self {
        Self {
            sample_rate: 0.1,
            target_fps: None,
            max_frames: Some(100),
            batch_size: env_first(&["NSFWRS_BATCH_SIZE", "NSFWARS_BATCH_SIZE"])
                .and_then(|v| v.parse().ok())
                .filter(|&v| v > 0)
                .unwrap_or(8),
            scene_threshold: env_first(&["NSFWRS_SCENE_THRESHOLD"])
                .and_then(|v| v.parse().ok())
                .filter(|&v: &f64| v > 0.0 && v < 1.0),
            top_k: 5,
            keyframes_only: env_first(&["NSFWRS_VIDEO_SKIP_NOKEY"])
                .map(|v| matches!(v.trim().to_ascii_lowercase().as_str(), "1" | "true" | "yes"))
                .unwrap_or(false),
        }
    }
}

#[cfg(feature = "embed-ort")]
fn ort_lib_name() -> &'static str {
    if cfg!(windows) {
        "onnxruntime.dll"
    } else if cfg!(target_os = "macos") {
        "libonnxruntime.dylib"
    } else {
        "libonnxruntime.so"
    }
}

#[cfg(feature = "embed-ort")]
fn asset_matches_current_os(name: &str) -> bool {
    let lower = name.to_lowercase();
    if cfg!(windows) {
        lower.ends_with(".dll")
    } else if cfg!(target_os = "macos") {
        lower.ends_with(".dylib") || lower.contains(".dylib.")
    } else {
        lower.ends_with(".so") || lower.contains(".so.")
    }
}

pub(crate) fn ensure_ort() -> Result<&'static ort::environment::Environment, NsfwError> {
    ORT_INIT.get_or_try_init(|| {
        // Prefer an explicit ORT_DYLIB_PATH when built with `load-dynamic`.
        #[cfg(feature = "load-dynamic")]
        if let Ok(explicit) = std::env::var("ORT_DYLIB_PATH") {
            let p = PathBuf::from(&explicit);
            if !p.exists() {
                return Err(NsfwError::OrtError(format!(
                    "ORT_DYLIB_PATH does not exist: {}",
                    explicit
                )));
            }
            let env = ort::init_from(&p)
                .map_err(|e| NsfwError::OrtError(e.to_string()))?
                .build()
                .map_err(|e| NsfwError::OrtError(e.to_string()))?;
            info!("ORT initialized from ORT_DYLIB_PATH: {:?}", p);
            return Ok::<ort::environment::Environment, NsfwError>(env);
        }

        #[cfg(feature = "embed-ort")]
        {
            let tmp = std::env::temp_dir().join("nsfwrs-ort");
            std::fs::create_dir_all(&tmp)?;

            let mut extracted_any = false;
            for file in OrtDlls::iter() {
                let fname = file.as_ref();
                if !asset_matches_current_os(fname) {
                    continue;
                }
                let Some(embedded) = OrtDlls::get(fname) else {
                    continue;
                };
                let dest = tmp.join(fname);
                let up_to_date = std::fs::metadata(&dest)
                    .map(|m| m.len() == embedded.data.len() as u64)
                    .unwrap_or(false);
                if !up_to_date {
                    // Atomic write to avoid multi-process truncation races.
                    let part = tmp.join(format!("{}.{}.tmp", fname, std::process::id()));
                    std::fs::write(&part, embedded.data.as_ref())?;
                    if let Err(e) = std::fs::rename(&part, &dest) {
                        let _ = std::fs::remove_file(&part);
                        if !dest.exists() {
                            return Err(e.into());
                        }
                    }
                }
                extracted_any = true;
            }

            let ort_lib = tmp.join(ort_lib_name());
            if extracted_any && ort_lib.exists() {
                let env = ort::init_from(&ort_lib)
                    .map_err(|e| NsfwError::OrtError(e.to_string()))?
                    .build()
                    .map_err(|e| NsfwError::OrtError(e.to_string()))?;
                info!("ORT initialized from embedded cache {:?}", tmp);
                return Ok::<ort::environment::Environment, NsfwError>(env);
            }
        }

        let env = ort::init()
            .build()
            .map_err(|e| NsfwError::OrtError(e.to_string()))?;
        info!("ORT initialized (static or default runtime)");
        Ok::<ort::environment::Environment, NsfwError>(env)
    })
}

#[cfg(any(feature = "cuda", feature = "tensorrt"))]
fn gpu_mem_limit() -> usize {
    env_first(&["NSFWRS_GPU_MEM_LIMIT", "NSFWARS_GPU_MEM_LIMIT", "NSFWPY_GPU_MEM_LIMIT"])
        .and_then(|v| v.parse().ok())
        .unwrap_or(2 * 1024 * 1024 * 1024) // 2 GiB default for modern ViT/EVA-02 + batching
}

#[cfg(feature = "tensorrt")]
fn trt_workspace() -> usize {
    env_first(&[
        "NSFWRS_TRT_MAX_WORKSPACE",
        "NSFWARS_TRT_MAX_WORKSPACE",
        "NSFWPY_TRT_MAX_WORKSPACE",
    ])
    .and_then(|v| v.parse().ok())
    .unwrap_or(2 * 1024 * 1024 * 1024)
}

#[cfg(not(any(
    feature = "cuda",
    feature = "tensorrt",
    feature = "directml",
    feature = "coreml",
    feature = "openvino"
)))]
pub(crate) fn execution_providers_ex(
    _device: &Device,
    _next_pow2_arena: bool,
) -> (Vec<ExecutionProviderDispatch>, Vec<String>) {
    (Vec::new(), vec!["CPUExecutionProvider".into()])
}

pub(crate) fn execution_providers(device: &Device) -> (Vec<ExecutionProviderDispatch>, Vec<String>) {
    execution_providers_ex(device, false)
}

#[cfg(any(
    feature = "cuda",
    feature = "tensorrt",
    feature = "directml",
    feature = "coreml",
    feature = "openvino"
))]
pub(crate) fn execution_providers_ex(
    device: &Device,
    next_pow2_arena: bool,
) -> (Vec<ExecutionProviderDispatch>, Vec<String>) {
    let mut names = Vec::new();
    let mut eps = Vec::new();

    match device {
        Device::Cpu => {}
        Device::Auto => {
            if let Some((ep, name)) = first_available_ep_ex(next_pow2_arena) {
                names.push(name.into());
                eps.push(ep);
            }
        }
        Device::Cuda => {
            #[cfg(feature = "cuda")]
            if let Some(ep) = available_cuda_ex(next_pow2_arena) {
                names.push("CUDAExecutionProvider".into());
                eps.push(ep);
            }
        }
        Device::TensorRt => {
            #[cfg(feature = "tensorrt")]
            {
                if ort::ep::TensorRT::is_available().unwrap_or(false) {
                    let trt = ort::ep::TensorRT::default().with_max_workspace_size(trt_workspace());
                    names.push("TensorrtExecutionProvider".into());
                    eps.push(trt.build());
                }
            }
            #[cfg(feature = "cuda")]
            if let Some(ep) = available_cuda_ex(next_pow2_arena) {
                names.push("CUDAExecutionProvider".into());
                eps.push(ep);
            }
        }
        Device::DirectMl => {
            #[cfg(feature = "directml")]
            {
                if ort::ep::DirectML::is_available().unwrap_or(false) {
                    let dml = ort::ep::DirectML::default();
                    names.push("DmlExecutionProvider".into());
                    eps.push(dml.build());
                }
            }
        }
        Device::CoreMl => {
            #[cfg(feature = "coreml")]
            {
                if ort::ep::CoreML::is_available().unwrap_or(false) {
                    let ep = ort::ep::CoreML::default();
                    names.push("CoreMLExecutionProvider".into());
                    eps.push(ep.build());
                }
            }
        }
        Device::OpenVino => {
            #[cfg(feature = "openvino")]
            {
                if ort::ep::OpenVINO::is_available().unwrap_or(false) {
                    let ep = ort::ep::OpenVINO::default();
                    names.push("OpenVINOExecutionProvider".into());
                    eps.push(ep.build());
                }
            }
        }
    }

    names.push("CPUExecutionProvider".into());
    (eps, names)
}

#[cfg(any(
    feature = "cuda",
    feature = "tensorrt",
    feature = "directml",
    feature = "coreml",
    feature = "openvino"
))]
fn first_available_ep_ex(next_pow2_arena: bool) -> Option<(ExecutionProviderDispatch, &'static str)> {
    // Prefer CUDA over TensorRT in `auto` mode because TensorRT requires separate libnvinfer libs
    // and silently falls back to CPU if engine compilation fails. Use `--device tensorrt` explicitly.
    #[cfg(feature = "cuda")]
    if let Some(ep) = available_cuda_ex(next_pow2_arena) {
        return Some((ep, "CUDAExecutionProvider"));
    }
    #[cfg(not(feature = "cuda"))]
    let _ = next_pow2_arena;
    #[cfg(feature = "tensorrt")]
    {
        if ort::ep::TensorRT::is_available().unwrap_or(false) {
            let trt = ort::ep::TensorRT::default().with_max_workspace_size(trt_workspace());
            return Some((trt.build(), "TensorrtExecutionProvider"));
        }
    }
    #[cfg(feature = "directml")]
    {
        if ort::ep::DirectML::is_available().unwrap_or(false) {
            let dml = ort::ep::DirectML::default();
            return Some((dml.build(), "DmlExecutionProvider"));
        }
    }
    #[cfg(feature = "coreml")]
    {
        if ort::ep::CoreML::is_available().unwrap_or(false) {
            let coreml = ort::ep::CoreML::default();
            return Some((coreml.build(), "CoreMLExecutionProvider"));
        }
    }
    #[cfg(feature = "openvino")]
    {
        if ort::ep::OpenVINO::is_available().unwrap_or(false) {
            let openvino = ort::ep::OpenVINO::default();
            return Some((openvino.build(), "OpenVINOExecutionProvider"));
        }
    }
    None
}

#[cfg(feature = "cuda")]
fn available_cuda_ex(next_pow2_arena: bool) -> Option<ExecutionProviderDispatch> {
    if !ort::ep::CUDA::is_available().ok()? {
        return None;
    }
    let strategy = if next_pow2_arena {
        ort::ep::ArenaExtendStrategy::NextPowerOfTwo
    } else {
        ort::ep::ArenaExtendStrategy::SameAsRequested
    };
    let cuda = ort::ep::CUDA::default()
        .with_memory_limit(gpu_mem_limit())
        .with_arena_extend_strategy(strategy)
        .with_cuda_graph(false)
        .with_conv_algorithm_search(ort::ep::cuda::ConvAlgorithmSearch::Heuristic);
    Some(cuda.build())
}

pub struct NsfwDetector {
    session: Mutex<Session>,
    model_type: ModelType,
    spec: ModelSpec,
    dynamic_batch: bool,
    device: Device,
    providers: Vec<String>,
    inference_count: AtomicU64,
    cleanup_interval: u64,
    default_batch_size: usize,
    enable_tiling: bool,
}

impl NsfwDetector {
    pub fn new(
        model_path: Option<&str>,
        model_type: ModelType,
        device: Device,
    ) -> Result<Self, NsfwError> {
        Self::new_with_manifest(model_path, model_type, device, None)
    }

    pub fn new_with_manifest(
        model_path: Option<&str>,
        model_type: ModelType,
        device: Device,
        manifest_path: Option<&str>,
    ) -> Result<Self, NsfwError> {
        let (path, resolved_type) = Self::resolve_model(model_path, model_type)?;

        // Load explicit manifest, sidecar `<model>.json`, or built-in preset spec.
        let mut spec = if let Some(mp) = manifest_path {
            ModelSpec::from_json_file(Path::new(mp))?
        } else {
            let sidecar = sidecar_manifest_path(&path);
            if sidecar.is_file() {
                info!("Loading sidecar manifest {:?}", sidecar);
                ModelSpec::from_json_file(&sidecar)?
            } else {
                resolved_type.spec()
            }
        };

        validate_model_file(&path, spec.sha256.as_deref())?;

        info!("Loading model: {:?} ({}) from {:?}", resolved_type, spec.name, path);
        let (session, providers) = Self::build_session(&path, &device)?;

        // Inspect ONNX input metadata for dynamic batch support and dimension sanity.
        let dynamic_batch = inspect_and_reconcile_input_spec(&session, &mut spec);
        let using_gpu = providers.iter().any(|p| p != "CPUExecutionProvider");
        let default_batch_size = env_first(&["NSFWRS_BATCH_SIZE", "NSFWARS_BATCH_SIZE"])
            .and_then(|v| v.parse().ok())
            .filter(|&v| v > 0)
            .unwrap_or(if using_gpu { 8 } else { 4 });
        let enable_tiling = env_first(&["NSFWRS_TILING", "NSFWARS_TILING"])
            .map(|v| !matches!(v.to_lowercase().as_str(), "0" | "false" | "no" | "off"))
            .unwrap_or(true);

        info!(
            "Model ready: size={} layout={:?} dynamic_batch={} default_batch_size={} tiling={} providers={:?}",
            spec.input_size, spec.layout, dynamic_batch, default_batch_size, enable_tiling, providers
        );

        Ok(Self {
            session: Mutex::new(session),
            model_type: resolved_type,
            spec,
            dynamic_batch,
            device,
            providers,
            inference_count: AtomicU64::new(0),
            cleanup_interval: env_first(&[
                "NSFWRS_CLEANUP_INTERVAL",
                "NSFWARS_CLEANUP_INTERVAL",
                "NSFWPY_CLEANUP_INTERVAL",
            ])
            .and_then(|v| v.parse().ok())
            .unwrap_or(100),
            default_batch_size,
            enable_tiling,
        })
    }

    fn resolve_model(
        model_path: Option<&str>,
        model_type: ModelType,
    ) -> Result<(PathBuf, ModelType), NsfwError> {
        // Explicit path arg
        if let Some(p) = model_path {
            let pb = PathBuf::from(p);
            if !pb.exists() {
                return Err(NsfwError::ModelNotFound(p.to_string()));
            }
            let inferred = pb
                .file_name()
                .and_then(|f| f.to_str())
                .and_then(ModelType::infer_from_filename)
                .unwrap_or(model_type);
            return Ok((pb, inferred));
        }

        // Environment variable path (also fixes bug where filename was ignored for image_dim)
        for key in [
            "NSFWRS_ONNX_MODEL",
            "NSFWARS_ONNX_MODEL",
            "NSFWPY_ONNX_MODEL",
            "NSFW_ONNX_MODEL",
        ] {
            if let Ok(env_path) = std::env::var(key) {
                let pb = PathBuf::from(&env_path);
                let pb = if pb.is_dir() {
                    pb.join(model_type.filename())
                } else {
                    pb
                };
                if pb.exists() {
                    let inferred = pb
                        .file_name()
                        .and_then(|f| f.to_str())
                        .and_then(ModelType::infer_from_filename)
                        .unwrap_or(model_type);
                    return Ok((pb, inferred));
                }
            }
        }

        if let Some(local) = Self::local_model(model_type.filename()) {
            return Ok((local, model_type));
        }

        let cache_dir = Self::cache_dir()?;
        let cached = cache_dir.join(model_type.filename());
        if cached.exists() {
            return Ok((cached, model_type));
        }

        if let Ok(legacy) = Self::legacy_nsfwpy_cache() {
            let legacy_model = legacy.join(model_type.filename());
            if legacy_model.exists() {
                return Ok((legacy_model, model_type));
            }
        }

        if is_offline_mode() {
            return Err(NsfwError::OfflineBlocked(format!(
                "Model '{}' not found locally and offline mode is enabled",
                model_type.filename()
            )));
        }

        let urls = model_type.github_urls();
        if urls.is_empty() {
            return Err(NsfwError::ModelNotFound(format!(
                "Model '{}' has no built-in download URL. Export it offline with scripts/export_models.py and pass --model.",
                model_type.filename()
            )));
        }

        let expected_sha = model_type.expected_sha256();
        let mut last_err = None;
        for url in urls {
            let url = Self::maybe_mirror_url(url);
            info!("Downloading model from {}", url);
            match Self::download_model(&url, &cached, expected_sha) {
                Ok(()) => return Ok((cached, model_type)),
                Err(e) => last_err = Some(e),
            }
        }
        Err(last_err.unwrap_or_else(|| {
            NsfwError::DownloadError("no model download URL configured".into())
        }))
    }

    fn cache_base() -> PathBuf {
        if cfg!(windows) {
            dirs::data_local_dir()
        } else {
            dirs::cache_dir()
        }
        .or_else(dirs::data_local_dir)
        .unwrap_or_else(|| PathBuf::from("."))
    }

    fn cache_dir() -> Result<PathBuf, NsfwError> {
        let dir = Self::cache_base().join("nsfwrs");
        std::fs::create_dir_all(&dir)?;
        Ok(dir)
    }

    fn legacy_nsfwpy_cache() -> Result<PathBuf, NsfwError> {
        Ok(Self::cache_base().join("nsfwpy"))
    }

    fn local_model(filename: &str) -> Option<PathBuf> {
        let mut candidates = Vec::new();
        if let Ok(exe) = std::env::current_exe() {
            if let Some(dir) = exe.parent() {
                candidates.push(dir.join("model").join(filename));
                candidates.push(dir.join(filename));
            }
        }
        if let Ok(cwd) = std::env::current_dir() {
            candidates.push(cwd.join("model").join(filename));
        }
        candidates.push(PathBuf::from("model").join(filename));
        candidates.into_iter().find(|p| p.is_file())
    }

    fn maybe_mirror_url(original: &str) -> String {
        if !Self::is_china_user() {
            return original.to_string();
        }
        if let Some(custom) = env_first(&[
            "NSFWRS_GITHUB_MIRROR",
            "NSFWARS_GITHUB_MIRROR",
            "NSFWPY_GITHUB_MIRROR",
        ]) {
            return format!("{}/{}", custom.trim_end_matches('/'), original);
        }
        original.replace(
            "https://github.com",
            "https://ghproxy.cn/https://github.com",
        )
    }

    fn is_china_user() -> bool {
        if let Some(force) = env_first(&[
            "NSFWRS_USE_CHINA_MIRROR",
            "NSFWARS_USE_CHINA_MIRROR",
            "NSFWPY_USE_CHINA_MIRROR",
        ]) {
            return matches!(force.to_lowercase().as_str(), "1" | "true" | "yes");
        }
        if timezone_is_utc8() {
            return true;
        }
        // Only HTTPS geo-IP check (plain HTTP ip-api.com removed).
        if let Ok(client) = reqwest::blocking::Client::builder()
            .timeout(std::time::Duration::from_secs(3))
            .user_agent("nsfwrs")
            .build()
        {
            if let Ok(resp) = client.get("https://ipapi.co/json/").send() {
                if let Ok(json) = resp.json::<serde_json::Value>() {
                    let code = json["country_code"]
                        .as_str()
                        .or_else(|| json["country"].as_str());
                    if let Some(c) = code {
                        return c == "CN";
                    }
                }
            }
        }
        false
    }

    fn download_model(url: &str, dest: &Path, expected_sha256: Option<&str>) -> Result<(), NsfwError> {
        const MAX_MODEL_BYTES: u64 = 2 * 1024 * 1024 * 1024; // 2 GiB safety cap
        let client = reqwest::blocking::Client::builder()
            .timeout(std::time::Duration::from_secs(300))
            .build()
            .map_err(|e| NsfwError::DownloadError(e.to_string()))?;
        let mut resp = client
            .get(url)
            .send()
            .map_err(|e| NsfwError::DownloadError(e.to_string()))?;
        if !resp.status().is_success() {
            return Err(NsfwError::DownloadError(format!(
                "HTTP {}: {}",
                resp.status(),
                url
            )));
        }
        if let Some(len) = resp.content_length() {
            if len > MAX_MODEL_BYTES {
                return Err(NsfwError::DownloadError(format!(
                    "Model download exceeds 2 GiB cap ({} bytes): {}",
                    len, url
                )));
            }
        }
        if let Some(parent) = dest.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let tmp = dest.with_extension(format!("onnx.tmp.{}", std::process::id()));
        let mut file = std::fs::File::create(&tmp)?;
        let mut hasher = Sha256::new();
        let mut head = Vec::with_capacity(GIT_LFS_HEADER.len());
        let mut written = 0u64;
        let mut buf = [0u8; 64 * 1024];
        loop {
            let n = resp
                .read(&mut buf)
                .map_err(|e| {
                    let _ = std::fs::remove_file(&tmp);
                    NsfwError::DownloadError(e.to_string())
                })?;
            if n == 0 {
                break;
            }
            written = written.saturating_add(n as u64);
            if written > MAX_MODEL_BYTES {
                let _ = std::fs::remove_file(&tmp);
                return Err(NsfwError::DownloadError(format!(
                    "Model download exceeded 2 GiB cap: {}",
                    url
                )));
            }
            if head.len() < GIT_LFS_HEADER.len() {
                let take = (GIT_LFS_HEADER.len() - head.len()).min(n);
                head.extend_from_slice(&buf[..take]);
            }
            hasher.update(&buf[..n]);
            if let Err(e) = std::io::Write::write_all(&mut file, &buf[..n]) {
                let _ = std::fs::remove_file(&tmp);
                return Err(e.into());
            }
        }
        drop(file);
        if head.starts_with(GIT_LFS_HEADER) {
            let _ = std::fs::remove_file(&tmp);
            return Err(NsfwError::InvalidModel(format!(
                "Downloaded file from {} is a Git LFS pointer, not ONNX weights",
                url
            )));
        }
        if let Some(expected) = expected_sha256 {
            let actual: String = hasher.finalize().iter().map(|b| format!("{:02x}", b)).collect();
            if !actual.eq_ignore_ascii_case(expected) {
                let _ = std::fs::remove_file(&tmp);
                return Err(NsfwError::InvalidModel(format!(
                    "SHA-256 mismatch for {}: expected {}, got {}",
                    url, expected, actual
                )));
            }
        }
        std::fs::rename(&tmp, dest)?;
        info!("Model saved to {:?} ({} bytes)", dest, written);
        Ok(())
    }

    fn build_session(model_path: &Path, device: &Device) -> Result<(Session, Vec<String>), NsfwError> {
        let cpu_count = num_cpus();
        let default_intra = if cpu_count > 1 {
            // Avoid oversubscribing efficiency cores on hybrid ARM/x86 CPUs.
            (cpu_count / 2).clamp(1, 10)
        } else {
            1
        };
        let intra_threads: usize = env_first(&[
            "NSFWRS_INTRA_THREADS",
            "NSFWARS_INTRA_THREADS",
            "NSFWPY_INTRA_THREADS",
        ])
        .and_then(|v| v.parse().ok())
        .unwrap_or(default_intra);
        let inter_threads: usize = env_first(&[
            "NSFWRS_INTER_THREADS",
            "NSFWARS_INTER_THREADS",
            "NSFWPY_INTER_THREADS",
        ])
        .and_then(|v| v.parse().ok())
        .unwrap_or_else(|| if cpu_count > 2 { (cpu_count / 4).clamp(1, 2) } else { 1 });

        let env = ensure_ort()?;
        let (eps, providers) = execution_providers(device);

        let mut builder = Session::builder(env).map_err(|e| NsfwError::OrtError(e.to_string()))?;
        builder = builder
            .with_optimization_level(GraphOptimizationLevel::All)
            .map_err(|e| NsfwError::OrtError(e.to_string()))?
            .with_intra_threads(intra_threads)
            .map_err(|e| NsfwError::OrtError(e.to_string()))?
            .with_inter_threads(inter_threads)
            .map_err(|e| NsfwError::OrtError(e.to_string()))?;

        if !eps.is_empty() {
            builder = builder
                .with_execution_providers(eps)
                .map_err(|e| NsfwError::OrtError(e.to_string()))?;
        }

        let session = builder
            .commit_from_file(model_path)
            .map_err(|e| NsfwError::OrtError(e.to_string()))?;

        info!("Execution providers: {:?}", providers);
        Ok((session, providers))
    }

    /// Run a single dummy forward pass to trigger CUDA/cuDNN kernel setup before real traffic.
    pub fn warmup(&self) -> Result<f64, NsfwError> {
        let start = Instant::now();
        let dim = self.spec.input_size.max(1) as usize;
        let dummy = vec![128u8; dim * dim * 3];
        let input = pack_batch_from_resized(&[dummy.as_slice()], &self.spec);
        let tensor = Tensor::from_array(input).map_err(|e| NsfwError::OrtError(e.to_string()))?;
        let mut session = self
            .session
            .lock()
            .map_err(|e| NsfwError::Other(e.to_string()))?;
        let outputs = session
            .run(ort::inputs![tensor])
            .map_err(|e| NsfwError::OrtError(e.to_string()))?;
        drop(outputs);
        Ok((start.elapsed().as_secs_f64() * 1000.0 * 100.0).round() / 100.0)
    }

    /// Run a batch of already-resized `(dim x dim x 3)` RGB8 frames.
    /// Automatically chunks into single-item calls if the model has static batch=1.
    pub fn run_resized_batch(&self, frames: &[&[u8]]) -> Result<Vec<Vec<f32>>, NsfwError> {
        if frames.is_empty() {
            return Ok(Vec::new());
        }
        let step = if self.dynamic_batch {
            self.default_batch_size.max(1)
        } else {
            1
        };

        let mut all_probs = Vec::with_capacity(frames.len());
        for chunk in frames.chunks(step) {
            let input = pack_batch_from_resized(chunk, &self.spec);
            let tensor = Tensor::from_array(input).map_err(|e| NsfwError::OrtError(e.to_string()))?;
            let batch_len = chunk.len();

            let mut session = self
                .session
                .lock()
                .map_err(|e| NsfwError::Other(e.to_string()))?;
            let outputs = session
                .run(ort::inputs![tensor])
                .map_err(|e| NsfwError::OrtError(e.to_string()))?;
            let (_, data) = outputs[0]
                .try_extract_tensor::<f32>()
                .map_err(|e| NsfwError::OrtError(e.to_string()))?;
            let flat: Vec<f32> = data.to_vec();
            drop(outputs);
            drop(session);

            let num_classes = flat.len() / batch_len.max(1);
            if num_classes == 0 || flat.len() != batch_len * num_classes {
                return Err(NsfwError::OrtError(format!(
                    "Unexpected output length {} for batch {}",
                    flat.len(),
                    batch_len
                )));
            }
            for row in flat.chunks_exact(num_classes) {
                if row.iter().any(|v| !v.is_finite()) {
                    return Err(NsfwError::OrtError(
                        "Model produced non-finite logits (possible FP16/CUDA overflow)".into(),
                    ));
                }
                let probs = if self.spec.apply_softmax {
                    softmax(row)
                } else {
                    row.to_vec()
                };
                all_probs.push(probs);
            }

            let count = self
                .inference_count
                .fetch_add(batch_len as u64, Ordering::Relaxed)
                + batch_len as u64;
            if self.cleanup_interval > 0 && count % self.cleanup_interval == 0 {
                info!("Inference count: {}", count);
            }
        }
        Ok(all_probs)
    }

    pub fn predict_image_data(&self, img: &DynamicImage) -> Result<ClassifyResult, NsfwError> {
        Ok(self.predict_image_detailed_internal(img, self.enable_tiling)?.labels)
    }

    pub fn predict_image_detailed(
        &self,
        img: &DynamicImage,
        enable_tiling: Option<bool>,
    ) -> Result<DetailedClassifyResult, NsfwError> {
        self.predict_image_detailed_internal(img, enable_tiling.unwrap_or(self.enable_tiling))
    }

    fn predict_image_detailed_internal(
        &self,
        img: &DynamicImage,
        enable_tiling: bool,
    ) -> Result<DetailedClassifyResult, NsfwError> {
        let start = Instant::now();
        let tiles = build_image_tiles(img, &self.spec, enable_tiling);
        let refs: Vec<&[u8]> = tiles.iter().map(|t| t.as_slice()).collect();
        let probs_batch = self.run_resized_batch(&refs)?;

        let labels = if probs_batch.len() == 1 {
            self.format_result_f32(&probs_batch[0])
        } else {
            // Take the highest-risk tile probabilities, plus element-wise max for safety.
            self.max_result_f32(&probs_batch)
        };
        let risk_score = round8(self.spec.compute_risk_score(&labels));
        let decision = self.spec.classify_decision(risk_score).to_string();

        Ok(DetailedClassifyResult {
            labels,
            risk_score,
            decision,
            tiles_checked: tiles.len(),
            model: self.spec.name.clone(),
            elapsed_ms: (start.elapsed().as_secs_f64() * 1000.0 * 100.0).round() / 100.0,
        })
    }

    pub fn predict_image(&self, path: &str) -> Result<ClassifyResult, NsfwError> {
        let p = Path::new(path);
        if !p.exists() {
            return Err(NsfwError::Other(format!("File not found: {}", path)));
        }
        if is_gif_path(p) {
            return self.predict_gif(path);
        }
        let img = open_image_safe(p)?;
        self.predict_image_data(&img)
    }

    pub fn predict_bytes(&self, data: &[u8]) -> Result<ClassifyResult, NsfwError> {
        if is_gif_bytes(data) {
            return Ok(self.predict_gif_reader(Cursor::new(data))?.max);
        }
        let img = decode_image_safe(data)?;
        self.predict_image_data(&img)
    }

    pub fn predict_bytes_detailed(
        &self,
        data: &[u8],
        enable_tiling: Option<bool>,
    ) -> Result<DetailedClassifyResult, NsfwError> {
        let start = Instant::now();
        if is_gif_bytes(data) {
            let gif_res = self.predict_gif_reader(Cursor::new(data))?;
            return Ok(DetailedClassifyResult {
                labels: gif_res.max,
                risk_score: gif_res.risk_score,
                decision: gif_res.decision,
                tiles_checked: gif_res.metadata.processed_frames,
                model: self.spec.name.clone(),
                elapsed_ms: (start.elapsed().as_secs_f64() * 1000.0 * 100.0).round() / 100.0,
            });
        }
        let img = decode_image_safe(data)?;
        self.predict_image_detailed(&img, enable_tiling)
    }

    /// True micro-batched prediction for multiple in-memory images.
    /// Static images are batched together; GIFs fall back to animated-frame handling.
    pub fn predict_bytes_batch(&self, items: &[&[u8]]) -> Vec<Result<ClassifyResult, NsfwError>> {
        let mut results: Vec<Option<Result<ClassifyResult, NsfwError>>> =
            (0..items.len()).map(|_| None).collect();
        let mut batched_indices = Vec::new();
        let mut batched_tiles: Vec<Vec<u8>> = Vec::new();

        for (idx, &data) in items.iter().enumerate() {
            if is_gif_bytes(data) {
                results[idx] = Some(
                    self.predict_gif_reader(Cursor::new(data))
                        .map(|v| v.max),
                );
                continue;
            }
            match decode_image_safe(data) {
                Ok(img) => {
                    let tiles = build_image_tiles(&img, &self.spec, self.enable_tiling);
                    let start = batched_tiles.len();
                    let count = tiles.len();
                    batched_tiles.extend(tiles);
                    batched_indices.push((idx, start, count));
                }
                Err(e) => results[idx] = Some(Err(e)),
            }
        }

        if !batched_tiles.is_empty() {
            let refs: Vec<&[u8]> = batched_tiles.iter().map(|t| t.as_slice()).collect();
            match self.run_resized_batch(&refs) {
                Ok(probs) => {
                    for (idx, start, count) in batched_indices {
                        let slice = &probs[start..start + count];
                        let map = if slice.len() == 1 {
                            self.format_result_f32(&slice[0])
                        } else {
                            self.max_result_f32(slice)
                        };
                        results[idx] = Some(Ok(map));
                    }
                }
                Err(e) => {
                    let msg = e.to_string();
                    for (idx, _, _) in batched_indices {
                        results[idx] = Some(Err(NsfwError::OrtError(msg.clone())));
                    }
                }
            }
        }

        results
            .into_iter()
            .map(|r| r.unwrap_or_else(|| Err(NsfwError::Other("missing batch result".into()))))
            .collect()
    }

    pub fn predict_batch(&self, image_paths: &str) -> Result<Vec<ClassifyResult>, NsfwError> {
        let paths: Vec<String> = {
            let p = Path::new(image_paths);
            if p.is_dir() {
                let mut entries: Vec<_> = std::fs::read_dir(p)?
                    .filter_map(|e| e.ok())
                    .map(|e| e.path())
                    .filter(|p| p.is_file())
                    .collect();
                entries.sort();
                entries
                    .into_iter()
                    .filter_map(|p| p.to_str().map(|s| s.to_string()))
                    .collect()
            } else {
                vec![image_paths.to_string()]
            }
        };

        let mut results = Vec::new();
        for chunk in paths.chunks(self.default_batch_size.max(1)) {
            let mut buffers = Vec::with_capacity(chunk.len());
            for path in chunk {
                match std::fs::read(path) {
                    Ok(bytes) => buffers.push(bytes),
                    Err(e) => warn!("predict_batch skipped unreadable file {}: {}", path, e),
                }
            }
            let refs: Vec<&[u8]> = buffers.iter().map(|b| b.as_slice()).collect();
            for res in self.predict_bytes_batch(&refs) {
                match res {
                    Ok(pred) => results.push(pred),
                    Err(e) => warn!("predict_batch skipped failed image: {}", e),
                }
            }
        }
        Ok(results)
    }

    /// Classify an animated GIF and return element-wise max probabilities across frames
    /// (prevents flash NSFW frames from being diluted by averaging).
    pub fn predict_gif(&self, path: &str) -> Result<ClassifyResult, NsfwError> {
        Ok(self.predict_gif_detailed(path)?.max)
    }

    pub fn predict_gif_detailed(&self, path: &str) -> Result<VideoResult, NsfwError> {
        let file = std::fs::File::open(path)?;
        self.predict_gif_reader(BufReader::new(file))
    }

    fn predict_gif_reader<R: Read>(&self, reader: R) -> Result<VideoResult, NsfwError> {
        let mut decoder = gif::DecodeOptions::new();
        decoder.set_color_output(gif::ColorOutput::RGBA);
        let mut decoder = decoder
            .read_info(reader)
            .map_err(|e| NsfwError::Other(format!("GIF decode error: {}", e)))?;

        let max_gif_dim: u32 = env_first(&["NSFWRS_MAX_GIF_DIM"])
            .and_then(|v| v.parse().ok())
            .filter(|&v| v > 0)
            .unwrap_or(4096);
        let max_gif_pixels: u64 = env_first(&["NSFWRS_MAX_GIF_PIXELS"])
            .and_then(|v| v.parse().ok())
            .filter(|&v| v > 0)
            .unwrap_or(16 * 1024 * 1024); // 64 MiB RGBA canvas ceiling
        let max_gif_frames: usize = env_first(&["NSFWRS_MAX_GIF_FRAMES"])
            .and_then(|v| v.parse().ok())
            .filter(|&v| v > 0)
            .unwrap_or(120);

        let screen_w = decoder.width() as u32;
        let screen_h = decoder.height() as u32;
        let pixels = check_gif_dimensions(screen_w, screen_h, max_gif_dim, max_gif_pixels)?;
        let mut canvas = RgbaImage::from_pixel(screen_w, screen_h, Rgba([0, 0, 0, 0]));
        let mut rgb_buf = vec![0u8; pixels as usize * 3];
        let mut backup: Option<RgbaImage> = None;

        let dim = self.spec.input_size;
        let batch_cap = self.default_batch_size.clamp(1, 64);
        let mut pending: Vec<(f64, Vec<u8>)> = Vec::with_capacity(batch_cap);
        let mut all_frames: Vec<FrameScore> = Vec::new();
        let mut elapsed_s = 0.0f64;
        let mut truncated = false;

        let flush = |batch: &mut Vec<(f64, Vec<u8>)>, out: &mut Vec<FrameScore>| -> Result<(), NsfwError> {
            if batch.is_empty() {
                return Ok(());
            }
            let refs: Vec<&[u8]> = batch.iter().map(|(_, f)| f.as_slice()).collect();
            let probs = self.run_resized_batch(&refs)?;
            for ((ts, _), p) in batch.drain(..).zip(probs.into_iter()) {
                let map = self.format_result_f32(&p);
                let risk = round8(self.spec.compute_risk_score(&map));
                out.push(FrameScore {
                    time: round8(ts * 100.0) / 100.0,
                    predictions: map,
                    risk_score: Some(risk),
                });
            }
            Ok(())
        };

        while let Some(frame) = decoder
            .read_next_frame()
            .map_err(|e| NsfwError::Other(format!("GIF frame error: {}", e)))?
        {
            if all_frames.len() + pending.len() >= max_gif_frames {
                truncated = true;
                break;
            }
            if matches!(frame.dispose, gif::DisposalMethod::Previous) {
                backup = Some(canvas.clone());
            }
            blit_gif_frame(&mut canvas, frame);

            // Convert RGBA canvas to RGB directly inside reusable buffer (zero full-canvas clones).
            let raw_rgba = canvas.as_raw();
            for (src, dst) in raw_rgba.chunks_exact(4).zip(rgb_buf.chunks_exact_mut(3)) {
                dst[0] = src[0];
                dst[1] = src[1];
                dst[2] = src[2];
            }
            let resized = resize_rgb8(screen_w, screen_h, &rgb_buf, dim, self.spec.resize_mode);
            pending.push((elapsed_s, resized));
            elapsed_s += (frame.delay as f64) / 100.0;

            if pending.len() >= batch_cap {
                flush(&mut pending, &mut all_frames)?;
            }

            match frame.dispose {
                gif::DisposalMethod::Background => {
                    clear_rect(
                        &mut canvas,
                        frame.left as u32,
                        frame.top as u32,
                        frame.width as u32,
                        frame.height as u32,
                    );
                }
                gif::DisposalMethod::Previous => {
                    if let Some(prev) = backup.take() {
                        canvas = prev;
                    }
                }
                _ => {}
            }
        }
        flush(&mut pending, &mut all_frames)?;
        if truncated {
            warn!("GIF exceeded max_gif_frames={}, truncated remaining frames", max_gif_frames);
        }

        if all_frames.is_empty() {
            return Err(NsfwError::Other("Empty GIF".into()));
        }

        let processed = all_frames.len();
        Ok(self.summarize_frames(
            all_frames,
            VideoMetadata {
                total_frames: processed as u64,
                processed_frames: processed,
                fps: if elapsed_s > 0.0 {
                    round8(processed as f64 / elapsed_s)
                } else {
                    0.0
                },
                duration: round8(elapsed_s),
                sample_rate: 1.0,
                effective_fps: None,
                full_coverage: Some(true),
            },
            5,
        ))
    }

    /// Backwards-compatible video classification entry point (now covers full duration!).
    pub fn predict_video(
        &self,
        path: &str,
        sample_rate: f64,
        max_frames: Option<usize>,
    ) -> Result<VideoResult, NsfwError> {
        let opts = VideoOptions {
            sample_rate,
            max_frames,
            batch_size: self.default_batch_size,
            ..VideoOptions::default()
        };
        self.predict_video_with_options(path, &opts)
    }

    pub fn predict_video_with_options(
        &self,
        path: &str,
        opts: &VideoOptions,
    ) -> Result<VideoResult, NsfwError> {
        let p = Path::new(path);
        if !p.exists() {
            return Err(NsfwError::VideoError(format!("Video not found: {}", path)));
        }
        ensure_ffmpeg()?;
        let probe = probe_media(p);
        self.predict_video_with_probe(p, opts, &probe)
    }

    /// Classify a video file using a pre-fetched `MediaProbe` so callers avoid redundant `ffprobe` spawns.
    pub fn predict_video_with_probe(
        &self,
        p: &Path,
        opts: &VideoOptions,
        info: &MediaProbe,
    ) -> Result<VideoResult, NsfwError> {
        if !p.exists() {
            return Err(NsfwError::VideoError(format!(
                "Video not found: {}",
                p.display()
            )));
        }
        ensure_ffmpeg()?;

        let sample_rate = if opts.sample_rate <= 0.0 || opts.sample_rate > 1.0 {
            1.0
        } else {
            opts.sample_rate
        };
        let fps = if info.fps > 0.0 { info.fps } else { 30.0 };
        let total_frames = if info.total_frames > 0 {
            info.total_frames
        } else if info.duration > 0.0 {
            (info.duration * fps).round() as u64
        } else {
            0
        };
        let duration = if info.duration > 0.0 {
            info.duration
        } else if total_frames > 0 {
            total_frames as f64 / fps
        } else {
            0.0
        };

        let clamped_max_frames = opts.max_frames.map(|m| m.clamp(1, 2000));
        let (eff_fps, full_coverage) = compute_effective_fps(
            fps,
            duration,
            opts.target_fps,
            sample_rate,
            clamped_max_frames,
        );

        let dim = self.spec.input_size;
        let scale_filter = match self.spec.resize_mode {
            ResizeMode::Squash => format!("scale={}:{}:flags=bicubic", dim, dim),
            ResizeMode::Center => format!(
                "scale='if(gt(iw,ih),-2,{d})':'if(gt(iw,ih),{d},-2)':flags=bicubic,crop={d}:{d}",
                d = dim
            ),
        };
        let use_scene = opts.scene_threshold.is_some();
        let use_keyframes = opts.keyframes_only && !use_scene;
        let use_showinfo = use_scene || use_keyframes;
        let vf = if let Some(threshold) = opts.scene_threshold {
            // Catch frame 0, scene cuts, and periodic uniform frames; showinfo reports real PTS.
            let max_gap = (1.0 / eff_fps.max(0.01)).max(0.5);
            format!(
                "select='eq(n\\,0)+gt(scene\\,{t})+gte(t-prev_selected_t\\,{g})',{s},showinfo",
                t = threshold,
                g = max_gap,
                s = scale_filter
            )
        } else if use_keyframes {
            let max_gap = (1.0 / eff_fps.max(0.01)).max(0.2);
            format!(
                "select='eq(n\\,0)+gte(t-prev_selected_t\\,{g})',{s},showinfo",
                g = max_gap,
                s = scale_filter
            )
        } else {
            format!("fps={:.6},{}", eff_fps, scale_filter)
        };

        let mut extract = std::process::Command::new("ffmpeg");
        extract.args([
            "-hide_banner",
            "-nostdin",
            "-loglevel",
            if use_showinfo { "info" } else { "error" },
        ]);
        if use_keyframes {
            extract.args(["-skip_frame", "nokey"]);
        }
        extract
            .arg("-i")
            .arg(p.as_os_str())
            .args(["-vf", &vf])
            .args(["-fps_mode", if use_showinfo { "vfr" } else { "cfr" }])
            .args(["-an", "-f", "rawvideo", "-pix_fmt", "rgb24"]);
        if let Some(max_f) = clamped_max_frames {
            extract.args(["-frames:v", &max_f.to_string()]);
        }
        extract.arg("pipe:1");

        let pts_list = Arc::new(Mutex::new(Vec::<f64>::new()));
        let stderr_cb: Option<Box<dyn FnMut(&str) + Send>> = if use_showinfo {
            let pts_clone = Arc::clone(&pts_list);
            Some(Box::new(move |line: &str| {
                if let Some(ts) = parse_showinfo_pts(line) {
                    if let Ok(mut guard) = pts_clone.lock() {
                        guard.push(ts);
                    }
                }
            }))
        } else {
            None
        };

        let frame_len = dim as usize * dim as usize * 3;
        let batch_cap = opts.batch_size.clamp(1, 64);
        let mut pending: Vec<(usize, Vec<u8>)> = Vec::with_capacity(batch_cap);
        let mut free_bufs: Vec<Vec<u8>> = Vec::with_capacity(batch_cap);
        let mut frames: Vec<FrameScore> = Vec::new();
        let mut read_idx = 0usize;

        let flush = |batch: &mut Vec<(usize, Vec<u8>)>,
                     pool: &mut Vec<Vec<u8>>,
                     out: &mut Vec<FrameScore>|
         -> Result<(), NsfwError> {
            if batch.is_empty() {
                return Ok(());
            }
            let refs: Vec<&[u8]> = batch.iter().map(|(_, f)| f.as_slice()).collect();
            let probs = self.run_resized_batch(&refs)?;
            for ((idx, buf), p) in batch.drain(..).zip(probs.into_iter()) {
                pool.push(buf);
                let map = self.format_result_f32(&p);
                let risk = round8(self.spec.compute_risk_score(&map));
                let est_ts = (idx as f64 / eff_fps.max(1e-6) * 100.0).round() / 100.0;
                out.push(FrameScore {
                    time: est_ts,
                    predictions: map,
                    risk_score: Some(risk),
                });
            }
            Ok(())
        };

        let timeout = ffmpeg_timeout(180);
        let (stream_res, outcome) = run_command_stream(extract, timeout, stderr_cb, |stdout| {
            loop {
                if let Some(max_f) = clamped_max_frames {
                    if read_idx >= max_f {
                        // `-frames:v` already tells ffmpeg to stop cleanly and flush `showinfo`.
                        return (Ok(()), false);
                    }
                }
                let mut buf = free_bufs.pop().unwrap_or_else(|| vec![0u8; frame_len]);
                if buf.len() != frame_len {
                    buf.resize(frame_len, 0);
                }
                match read_full_frame(stdout, &mut buf) {
                    Ok(true) => {
                        pending.push((read_idx, buf));
                        read_idx += 1;
                        if pending.len() >= batch_cap {
                            if let Err(e) = flush(&mut pending, &mut free_bufs, &mut frames) {
                                return (Err(e), true);
                            }
                        }
                    }
                    Ok(false) => return (Ok(()), false),
                    Err(e) => return (Err(e), true),
                }
            }
        })?;

        if outcome.timed_out {
            return Err(NsfwError::VideoError(format!(
                "ffmpeg video extraction timed out after {:.1}s",
                timeout.as_secs_f64()
            )));
        }
        stream_res?;
        flush(&mut pending, &mut free_bufs, &mut frames)?;

        if !outcome.stopped_early && !outcome.success() {
            let err_detail = outcome.stderr_summary();
            if frames.is_empty() {
                return Err(NsfwError::VideoError(if err_detail.is_empty() {
                    "ffmpeg video extraction failed".into()
                } else {
                    format!("ffmpeg video extraction failed: {}", err_detail)
                }));
            }
            if !err_detail.is_empty() {
                warn!(
                    "ffmpeg exited non-zero after {} frames: {}",
                    frames.len(),
                    err_detail
                );
            }
        }

        // Patch real PTS timestamps parsed from ffmpeg `showinfo`.
        if use_showinfo {
            if let Ok(pts) = pts_list.lock() {
                if pts.len() != frames.len() {
                    warn!(
                        "ffmpeg showinfo PTS count ({}) differed from decoded frame count ({})",
                        pts.len(),
                        frames.len()
                    );
                }
                for (frame, &ts) in frames.iter_mut().zip(pts.iter()) {
                    frame.time = (ts * 100.0).round() / 100.0;
                }
            }
        }

        if frames.is_empty() {
            let err_detail = outcome.stderr_summary();
            return Err(NsfwError::VideoError(if err_detail.is_empty() {
                "No frames could be processed".into()
            } else {
                format!("No frames could be processed: {}", err_detail)
            }));
        }

        let processed = frames.len();
        info!(
            "Processed {} video frames (duration={:.2}s, eff_fps={:.3}, full_coverage={}, keyframes_only={})",
            processed, duration, eff_fps, full_coverage, use_keyframes
        );

        Ok(self.summarize_frames(
            frames,
            VideoMetadata {
                total_frames,
                processed_frames: processed,
                fps,
                duration,
                sample_rate,
                effective_fps: Some(round8(eff_fps)),
                full_coverage: Some(full_coverage),
            },
            opts.top_k,
        ))
    }

    fn summarize_frames(
        &self,
        frames: Vec<FrameScore>,
        metadata: VideoMetadata,
        top_k_n: usize,
    ) -> VideoResult {
        let count = frames.len().max(1) as f64;
        let mut avg = HashMap::<String, f64>::new();
        let mut max_map = HashMap::<String, f64>::new();

        for label in &self.spec.labels {
            avg.insert(label.clone(), 0.0);
            max_map.insert(label.clone(), 0.0);
        }

        for frame in &frames {
            for (k, &v) in &frame.predictions {
                *avg.entry(k.clone()).or_insert(0.0) += v;
                let entry = max_map.entry(k.clone()).or_insert(0.0);
                if v > *entry {
                    *entry = v;
                }
            }
        }
        for v in avg.values_mut() {
            *v = round8(*v / count);
        }
        for v in max_map.values_mut() {
            *v = round8(*v);
        }

        let mut ranked = frames.clone();
        ranked.sort_by(|a, b| {
            b.risk_score
                .unwrap_or(0.0)
                .partial_cmp(&a.risk_score.unwrap_or(0.0))
                .unwrap_or(std::cmp::Ordering::Equal)
        });
        let top_k: Vec<FrameScore> = ranked.into_iter().take(top_k_n.clamp(1, 100)).collect();
        let peak_risk = top_k
            .first()
            .and_then(|f| f.risk_score)
            .unwrap_or_else(|| round8(self.spec.compute_risk_score(&max_map)));
        let decision = self.spec.classify_decision(peak_risk).to_string();

        VideoResult {
            average: avg,
            max: max_map,
            top_k,
            risk_score: peak_risk,
            decision,
            frames,
            metadata,
        }
    }

    fn format_result_f32(&self, probs: &[f32]) -> ClassifyResult {
        let mut map = HashMap::with_capacity(self.spec.labels.len());
        for (i, label) in self.spec.labels.iter().enumerate() {
            map.insert(label.clone(), round8(probs.get(i).copied().unwrap_or(0.0) as f64));
        }
        map
    }

    fn max_result_f32(&self, batch: &[Vec<f32>]) -> ClassifyResult {
        // Choose the probabilities of the highest-risk tile so scores stay normalized.
        let mut best_idx = 0usize;
        let mut best_risk = -1.0f64;
        for (i, row) in batch.iter().enumerate() {
            let m = self.format_result_f32(row);
            let r = self.spec.compute_risk_score(&m);
            if r > best_risk {
                best_risk = r;
                best_idx = i;
            }
        }
        self.format_result_f32(&batch[best_idx])
    }

    pub fn inference_count(&self) -> u64 {
        self.inference_count.load(Ordering::Relaxed)
    }

    pub fn cleanup_interval(&self) -> u64 {
        self.cleanup_interval
    }

    pub fn reset_inference_count(&self) {
        self.inference_count.store(0, Ordering::Relaxed);
    }

    pub fn cleanup_session_cache(&self) {
        // ONNX Runtime manages arena reuse internally; this method is kept for API compatibility.
    }

    pub fn model_type(&self) -> ModelType {
        self.model_type
    }

    pub fn spec(&self) -> &ModelSpec {
        &self.spec
    }

    pub fn dynamic_batch(&self) -> bool {
        self.dynamic_batch
    }

    pub fn device(&self) -> Device {
        self.device.clone()
    }

    pub fn providers(&self) -> &[String] {
        &self.providers
    }
}

/// Compute effective uniform sampling FPS that covers the full video duration within `max_frames`.
pub fn compute_effective_fps(
    source_fps: f64,
    duration: f64,
    target_fps: Option<f64>,
    sample_rate: f64,
    max_frames: Option<usize>,
) -> (f64, bool) {
    let base_fps = target_fps
        .filter(|&v| v.is_finite() && v > 0.0)
        .unwrap_or_else(|| (source_fps.max(1.0) * sample_rate.clamp(0.001, 1.0)).max(0.1));

    if let (Some(max_f), true) = (max_frames, duration.is_finite() && duration > 0.0) {
        if max_f > 0 {
            let max_coverage_fps = max_f as f64 / duration;
            if base_fps > max_coverage_fps {
                let eff = max_coverage_fps.max(0.001);
                let covers_all = (max_f as f64 / eff) >= (duration - 1.0).max(0.0);
                return (eff, covers_all);
            }
        }
    }
    (base_fps, duration > 0.0 || max_frames.is_none())
}

fn inspect_and_reconcile_input_spec(session: &Session, spec: &mut ModelSpec) -> bool {
    let Some(first_input) = session.inputs().first() else {
        return false;
    };
    let ValueType::Tensor { shape, .. } = first_input.dtype() else {
        return false;
    };
    let dims: Vec<i64> = shape.iter().copied().collect();
    if dims.len() == 4 {
        let dyn_batch = dims[0] <= 0;
        // Auto-detect layout & spatial size when shape is concrete and valid.
        if dims[1] == 3 && dims[2] > 3 && dims[3] > 3 {
            spec.layout = TensorLayout::Nchw;
            if dims[2] == dims[3] && (1..=2048).contains(&dims[2]) {
                spec.input_size = dims[2] as u32;
            }
        } else if dims[3] == 3 && dims[1] > 3 && dims[2] > 3 {
            spec.layout = TensorLayout::Nhwc;
            if dims[1] == dims[2] && (1..=2048).contains(&dims[1]) {
                spec.input_size = dims[1] as u32;
            }
        }
        return dyn_batch;
    }
    false
}

fn safe_image_limits() -> image::Limits {
    let max_dim: u32 = env_first(&["NSFWRS_MAX_IMAGE_DIM"])
        .and_then(|v| v.parse().ok())
        .filter(|&v| v > 0)
        .unwrap_or(16_384);
    let max_alloc: u64 = env_first(&["NSFWRS_MAX_IMAGE_ALLOC"])
        .and_then(|v| v.parse().ok())
        .filter(|&v| v > 0)
        .unwrap_or(256 * 1024 * 1024); // 256 MiB ceiling per decoded image
    let mut limits = image::Limits::default();
    limits.max_image_width = Some(max_dim);
    limits.max_image_height = Some(max_dim);
    limits.max_alloc = Some(max_alloc);
    limits
}

/// Decode in-memory image bytes enforcing strict dimension and allocation limits against bombs.
pub fn decode_image_safe(data: &[u8]) -> Result<DynamicImage, NsfwError> {
    let mut reader = image::ImageReader::new(Cursor::new(data))
        .with_guessed_format()
        .map_err(|e| NsfwError::Other(format!("image format error: {}", e)))?;
    reader.limits(safe_image_limits());
    reader.decode().map_err(NsfwError::from)
}

/// Open and decode an image file enforcing strict dimension and allocation limits against bombs.
pub fn open_image_safe(path: &Path) -> Result<DynamicImage, NsfwError> {
    let mut reader = image::ImageReader::open(path)
        .map_err(NsfwError::from)?
        .with_guessed_format()
        .map_err(|e| NsfwError::Other(format!("image format error: {}", e)))?;
    reader.limits(safe_image_limits());
    reader.decode().map_err(NsfwError::from)
}

fn sidecar_manifest_path(model_path: &Path) -> PathBuf {
    let mut name = model_path
        .file_name()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_default();
    if let Some(stem) = name.strip_suffix(".onnx") {
        name = format!("{}.json", stem);
    } else {
        name.push_str(".json");
    }
    model_path.with_file_name(name)
}

/// Reject Git LFS pointers and optionally verify expected SHA-256 digest.
pub fn validate_model_file(path: &Path, expected_sha256: Option<&str>) -> Result<(), NsfwError> {
    let meta = std::fs::metadata(path)?;
    if meta.len() < 1024 {
        let mut head = [0u8; 64];
        let mut f = std::fs::File::open(path)?;
        let n = f.read(&mut head)?;
        if head[..n].starts_with(GIT_LFS_HEADER) {
            return Err(NsfwError::InvalidModel(format!(
                "{:?} is a Git LFS pointer ({} bytes), not an actual ONNX model. Run `git lfs pull` or provide the exported .onnx file.",
                path,
                meta.len()
            )));
        }
    }

    let check_hash = expected_sha256.filter(|s| !s.is_empty()).map(str::to_string).or_else(|| {
        env_first(&["NSFWRS_EXPECTED_SHA256", "NSFWARS_EXPECTED_SHA256"])
    });
    let verify_enabled = env_first(&["NSFWRS_VERIFY_SHA256", "NSFWARS_VERIFY_SHA256"])
        .map(|v| !matches!(v.to_lowercase().as_str(), "0" | "false" | "no" | "off"))
        .unwrap_or(true);

    if verify_enabled {
        if let Some(expected) = check_hash {
            let actual = sha256_file_hex(path)?;
            if !actual.eq_ignore_ascii_case(&expected) {
                return Err(NsfwError::InvalidModel(format!(
                    "SHA-256 mismatch for {:?}: expected {}, got {}",
                    path, expected, actual
                )));
            }
            info!("Verified SHA-256 for {:?}: {}", path, actual);
        }
    } else if check_hash.is_some() {
        warn!("SHA-256 verification disabled via NSFWRS_VERIFY_SHA256=0");
    }

    Ok(())
}

pub fn sha256_hex(data: &[u8]) -> String {
    let mut hasher = Sha256::new();
    hasher.update(data);
    bytes_to_hex(&hasher.finalize())
}

pub fn sha256_file_hex(path: &Path) -> Result<String, NsfwError> {
    let mut file = std::fs::File::open(path)?;
    let mut hasher = Sha256::new();
    let mut buf = [0u8; 64 * 1024];
    loop {
        let n = file.read(&mut buf)?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
    }
    Ok(bytes_to_hex(&hasher.finalize()))
}

fn bytes_to_hex(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(bytes.len() * 2);
    for b in bytes {
        use std::fmt::Write;
        let _ = write!(&mut out, "{:02x}", b);
    }
    out
}

pub fn is_offline_mode() -> bool {
    for key in ["NSFWRS_OFFLINE", "NSFWARS_OFFLINE", "HF_HUB_OFFLINE"] {
        if let Ok(v) = std::env::var(key) {
            if matches!(v.to_lowercase().as_str(), "1" | "true" | "yes") {
                return true;
            }
        }
    }
    false
}

fn timezone_is_utc8() -> bool {
    if let Ok(tz) = std::env::var("TZ") {
        return tz.contains("Asia/Shanghai")
            || tz.contains("Asia/Chongqing")
            || tz.contains("CST")
            || tz.contains("+8")
            || tz.contains("+08");
    }
    false
}

fn is_gif_path(p: &Path) -> bool {
    p.extension()
        .and_then(|e| e.to_str())
        .map(|e| e.eq_ignore_ascii_case("gif"))
        .unwrap_or(false)
}

fn is_gif_bytes(data: &[u8]) -> bool {
    data.starts_with(b"GIF87a") || data.starts_with(b"GIF89a")
}

fn check_gif_dimensions(
    screen_w: u32,
    screen_h: u32,
    max_gif_dim: u32,
    max_gif_pixels: u64,
) -> Result<u64, NsfwError> {
    let pixels = (screen_w as u64).saturating_mul(screen_h as u64);
    if screen_w == 0
        || screen_h == 0
        || screen_w > max_gif_dim
        || screen_h > max_gif_dim
        || pixels > max_gif_pixels
    {
        return Err(NsfwError::Other(format!(
            "GIF dimensions {}x{} exceed safety limits (max_dim={}, max_pixels={})",
            screen_w, screen_h, max_gif_dim, max_gif_pixels
        )));
    }
    Ok(pixels)
}

fn blit_gif_frame(canvas: &mut RgbaImage, frame: &gif::Frame<'_>) {
    let buf = &frame.buffer;
    for y in 0..frame.height as u32 {
        for x in 0..frame.width as u32 {
            let i = ((y * frame.width as u32 + x) * 4) as usize;
            if i + 3 >= buf.len() {
                continue;
            }
            let px = Rgba([buf[i], buf[i + 1], buf[i + 2], buf[i + 3]]);
            if px[3] == 0 {
                continue;
            }
            let cx = frame.left as u32 + x;
            let cy = frame.top as u32 + y;
            if cx < canvas.width() && cy < canvas.height() {
                canvas.put_pixel(cx, cy, px);
            }
        }
    }
}

fn clear_rect(canvas: &mut RgbaImage, left: u32, top: u32, width: u32, height: u32) {
    for y in top..top.saturating_add(height).min(canvas.height()) {
        for x in left..left.saturating_add(width).min(canvas.width()) {
            canvas.put_pixel(x, y, Rgba([0, 0, 0, 0]));
        }
    }
}

fn num_cpus() -> usize {
    std::thread::available_parallelism()
        .map(|n| n.get())
        .unwrap_or(1)
}

fn env_first(keys: &[&str]) -> Option<String> {
    keys.iter().find_map(|k| std::env::var(k).ok())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model_config::{NormalizeSpec, ResizeMode};
    use crate::preprocess::{compute_tile_rects, pack_batch_from_resized, softmax};

    #[test]
    fn effective_fps_covers_full_long_video() {
        // 600s video at 30fps, sample_rate=0.1 (3fps) capped at 100 frames => 0.1667 fps
        let (eff, full) = compute_effective_fps(30.0, 600.0, None, 0.1, Some(100));
        assert!(full);
        assert!((eff - (100.0 / 600.0)).abs() < 1e-6);
    }

    #[test]
    fn effective_fps_keeps_requested_rate_when_under_cap() {
        let (eff, full) = compute_effective_fps(30.0, 10.0, Some(1.0), 0.1, Some(100));
        assert!(full);
        assert!((eff - 1.0).abs() < 1e-6);
    }

    #[test]
    fn softmax_sums_to_one_and_handles_large_logits() {
        let out = softmax(&[1000.0, 1001.0, 999.0]);
        let sum: f32 = out.iter().sum();
        assert!((sum - 1.0).abs() < 1e-5);
        assert!(out[1] > out[0] && out[0] > out[2]);
    }

    #[test]
    fn nchw_mean_std_packing_matches_formula() {
        let spec = ModelSpec {
            name: "test".into(),
            input_size: 2,
            layout: TensorLayout::Nchw,
            normalize: NormalizeSpec::MeanStd {
                mean: [0.5, 0.5, 0.5],
                std: [0.5, 0.5, 0.5],
            },
            resize_mode: ResizeMode::Squash,
            labels: vec!["NSFW".into(), "SFW".into()],
            apply_softmax: true,
            sha256: None,
            risk_weights: HashMap::new(),
            review_threshold: 0.3,
            block_threshold: 0.8,
        };
        // 2x2 RGB pixels: (0,127,255) repeated
        let px: Vec<u8> = [0u8, 127, 255].into_iter().cycle().take(12).collect();
        let t = pack_batch_from_resized(&[px.as_slice()], &spec);
        assert_eq!(t.shape(), &[1, 3, 2, 2]);
        assert!((t[[0, 0, 0, 0]] - (-1.0)).abs() < 1e-5);
        assert!((t[[0, 2, 1, 1]] - 1.0).abs() < 1e-5);
    }

    #[test]
    fn tiling_triggers_for_tall_screenshots_and_large_collages() {
        // Normal small image => no extra tiles
        assert!(compute_tile_rects(400, 300, 448).is_empty());
        // Tall screenshot => overlapping sliding windows
        let tall = compute_tile_rects(600, 2400, 448);
        assert!(!tall.is_empty());
        assert_eq!(tall.first().unwrap().1, 0);
        assert_eq!(tall.last().unwrap().1, 2400 - 600);
        // Large collage => 4 quadrants
        assert_eq!(compute_tile_rects(1200, 1200, 448).len(), 4);
    }

    #[test]
    fn lfs_pointer_is_rejected() {
        let p = std::env::temp_dir().join(format!("nsfwrs_lfs_test_{}.onnx", std::process::id()));
        std::fs::write(
            &p,
            b"version https://git-lfs.github.com/spec/v1\noid sha256:abc\nsize 123\n",
        )
        .unwrap();
        let err = validate_model_file(&p, None).unwrap_err();
        let _ = std::fs::remove_file(&p);
        assert!(matches!(err, NsfwError::InvalidModel(_)));
        assert!(err.to_string().contains("Git LFS pointer"));
    }

    #[test]
    fn risk_score_and_decision_work_for_freepik_and_marqo() {
        let marqo = ModelType::Marqo.spec();
        let mut probs = HashMap::new();
        probs.insert("NSFW".into(), 0.9);
        probs.insert("SFW".into(), 0.1);
        let r = marqo.compute_risk_score(&probs);
        assert!((r - 0.9).abs() < 1e-6);
        assert_eq!(marqo.classify_decision(r), "block");

        let freepik = ModelType::Freepik.spec();
        let mut fp = HashMap::new();
        fp.insert("neutral".into(), 0.2);
        fp.insert("low".into(), 0.2);
        fp.insert("medium".into(), 0.5);
        fp.insert("high".into(), 0.1);
        let fr = freepik.compute_risk_score(&fp);
        assert!((fr - 0.44).abs() < 1e-6);
        assert_eq!(freepik.classify_decision(fr), "review");
    }

    #[test]
    fn infer_filename_maps_known_models() {
        assert_eq!(ModelType::infer_from_filename("i3model.onnx"), Some(ModelType::I3));
        assert_eq!(ModelType::infer_from_filename("m2model.onnx"), Some(ModelType::M2));
        assert_eq!(
            ModelType::infer_from_filename("marqo-nsfw-384.onnx"),
            Some(ModelType::Marqo)
        );
        assert_eq!(
            ModelType::infer_from_filename("freepik-nsfw-448.onnx"),
            Some(ModelType::Freepik)
        );
    }

    #[test]
    fn oversized_gif_header_is_rejected_without_oom() {
        let err = check_gif_dimensions(65535, 65535, 4096, 16 * 1024 * 1024).unwrap_err();
        assert!(err.to_string().contains("exceed safety limits"));

        // Minimal GIF89a header declaring 65535x65535 canvas (no pixel payload).
        let mut gif_bomb = Vec::new();
        gif_bomb.extend_from_slice(b"GIF89a");
        gif_bomb.extend_from_slice(&65535u16.to_le_bytes());
        gif_bomb.extend_from_slice(&65535u16.to_le_bytes());
        gif_bomb.extend_from_slice(&[0x00, 0x00, 0x00, 0x3B]);
        assert!(decode_image_safe(&gif_bomb).is_err());
    }
}
