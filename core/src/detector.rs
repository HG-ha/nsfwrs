use std::collections::HashMap;
use std::io::{Cursor, Read};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use image::{DynamicImage, Rgba, RgbaImage};
use ndarray::Array4;
use once_cell::sync::OnceCell;
#[cfg(feature = "gpu")]
use ort::ep::ExecutionProvider;
use ort::ep::ExecutionProviderDispatch;
use ort::session::{Session, builder::GraphOptimizationLevel};
use ort::value::Tensor;
use rust_embed::Embed;
use tracing::info;

use crate::error::NsfwError;
use crate::model_config::{Device, ModelType};
use crate::preprocess::{preprocess_image, preprocess_rgb8, round8};
use crate::result::{ClassifyResult, FrameScore, VideoMetadata, VideoResult};
use crate::CATEGORIES;

#[cfg(feature = "gpu")]
#[derive(Embed)]
#[folder = "embedded_gpu/"]
struct OrtDlls;

#[cfg(not(feature = "gpu"))]
#[derive(Embed)]
#[folder = "embedded_cpu/"]
struct OrtDlls;

static ORT_INIT: OnceCell<PathBuf> = OnceCell::new();

fn ort_lib_name() -> &'static str {
    if cfg!(windows) {
        "onnxruntime.dll"
    } else if cfg!(target_os = "macos") {
        "libonnxruntime.dylib"
    } else {
        "libonnxruntime.so"
    }
}

fn ensure_ort() -> Result<(), NsfwError> {
    ORT_INIT.get_or_try_init(|| {
        let tmp = std::env::temp_dir().join("nsfwrs-ort");
        std::fs::create_dir_all(&tmp)?;

        for file in OrtDlls::iter() {
            let dest = tmp.join(file.as_ref());
            if let Ok(existing) = std::fs::metadata(&dest) {
                if let Some(embedded) = OrtDlls::get(&file) {
                    if existing.len() == embedded.data.len() as u64 {
                        continue;
                    }
                }
            }
            if let Some(asset) = OrtDlls::get(&file) {
                std::fs::write(&dest, asset.data.as_ref())?;
            }
        }

        let ort_lib = tmp.join(ort_lib_name());
        if ort_lib.exists() {
            ort::init_from(&ort_lib)
                .map_err(|e| NsfwError::OrtError(e.to_string()))?
                .commit();
        } else {
            ort::init().commit();
        }

        info!("ORT initialized from {:?}", tmp);
        Ok::<PathBuf, NsfwError>(tmp)
    })?;
    Ok(())
}

#[cfg(feature = "gpu")]
fn gpu_mem_limit() -> usize {
    env_first(&["NSFWARS_GPU_MEM_LIMIT", "NSFWPY_GPU_MEM_LIMIT"])
        .and_then(|v| v.parse().ok())
        .unwrap_or(500 * 1024 * 1024)
}

#[cfg(feature = "gpu")]
fn trt_workspace() -> usize {
    env_first(&["NSFWARS_TRT_MAX_WORKSPACE", "NSFWPY_TRT_MAX_WORKSPACE"])
        .and_then(|v| v.parse().ok())
        .unwrap_or(1024 * 1024 * 1024)
}

#[cfg(not(feature = "gpu"))]
fn execution_providers(_device: &Device) -> (Vec<ExecutionProviderDispatch>, Vec<String>) {
    (Vec::new(), vec!["CPUExecutionProvider".into()])
}

#[cfg(feature = "gpu")]
fn execution_providers(device: &Device) -> (Vec<ExecutionProviderDispatch>, Vec<String>) {
    let mut names = Vec::new();
    let mut eps = Vec::new();

    match device {
        Device::Cpu => {}
        Device::Auto => {
            if let Some((ep, name)) = first_available_ep() {
                names.push(name.into());
                eps.push(ep);
            }
        }
        Device::Cuda => {
            if let Some(ep) = available_cuda() {
                names.push("CUDAExecutionProvider".into());
                eps.push(ep);
            }
        }
        Device::TensorRt => {
            let trt = ort::ep::TensorRT::default().with_max_workspace_size(trt_workspace());
            if trt.is_available().unwrap_or(false) {
                names.push("TensorrtExecutionProvider".into());
                eps.push(trt.build());
            }
            if let Some(ep) = available_cuda() {
                names.push("CUDAExecutionProvider".into());
                eps.push(ep);
            }
        }
        Device::DirectMl => {
            let dml = ort::ep::DirectML::default();
            if dml.is_available().unwrap_or(false) {
                names.push("DmlExecutionProvider".into());
                eps.push(dml.build());
            }
        }
        Device::CoreMl => {
            let ep = ort::ep::CoreML::default();
            if ep.is_available().unwrap_or(false) {
                names.push("CoreMLExecutionProvider".into());
                eps.push(ep.build());
            }
        }
        Device::OpenVino => {
            let ep = ort::ep::OpenVINO::default();
            if ep.is_available().unwrap_or(false) {
                names.push("OpenVINOExecutionProvider".into());
                eps.push(ep.build());
            }
        }
    }

    names.push("CPUExecutionProvider".into());
    (eps, names)
}

#[cfg(feature = "gpu")]
fn first_available_ep() -> Option<(ExecutionProviderDispatch, &'static str)> {
    let trt = ort::ep::TensorRT::default().with_max_workspace_size(trt_workspace());
    if trt.is_available().unwrap_or(false) {
        return Some((trt.build(), "TensorrtExecutionProvider"));
    }
    if let Some(ep) = available_cuda() {
        return Some((ep, "CUDAExecutionProvider"));
    }
    let dml = ort::ep::DirectML::default();
    if dml.is_available().unwrap_or(false) {
        return Some((dml.build(), "DmlExecutionProvider"));
    }
    let coreml = ort::ep::CoreML::default();
    if coreml.is_available().unwrap_or(false) {
        return Some((coreml.build(), "CoreMLExecutionProvider"));
    }
    let openvino = ort::ep::OpenVINO::default();
    if openvino.is_available().unwrap_or(false) {
        return Some((openvino.build(), "OpenVINOExecutionProvider"));
    }
    None
}

#[cfg(feature = "gpu")]
fn available_cuda() -> Option<ExecutionProviderDispatch> {
    let cuda = ort::ep::CUDA::default()
        .with_memory_limit(gpu_mem_limit())
        .with_arena_extend_strategy(ort::ep::ArenaExtendStrategy::SameAsRequested)
        .with_cuda_graph(false)
        .with_conv_algorithm_search(ort::ep::cuda::ConvAlgorithmSearch::Heuristic);
    cuda.is_available()
        .ok()
        .filter(|ok| *ok)
        .map(|_| cuda.build())
}

pub struct NsfwDetector {
    session: std::sync::Mutex<Session>,
    model_type: ModelType,
    image_dim: u32,
    device: Device,
    providers: Vec<String>,
    inference_count: AtomicU64,
    cleanup_interval: u64,
}

impl NsfwDetector {
    pub fn new(
        model_path: Option<&str>,
        model_type: ModelType,
        device: Device,
    ) -> Result<Self, NsfwError> {
        let (path, resolved_type) = Self::resolve_model(model_path, model_type)?;
        let image_dim = resolved_type.image_dim();

        info!("Loading model: {:?} from {:?}", resolved_type, path);

        let (session, providers) = Self::build_session(&path, &device)?;

        Ok(Self {
            session: std::sync::Mutex::new(session),
            model_type: resolved_type,
            image_dim,
            device,
            providers,
            inference_count: AtomicU64::new(0),
            cleanup_interval: env_first(&["NSFWARS_CLEANUP_INTERVAL", "NSFWPY_CLEANUP_INTERVAL"])
                .and_then(|v| v.parse().ok())
                .unwrap_or(100),
        })
    }

    fn resolve_model(
        model_path: Option<&str>,
        model_type: ModelType,
    ) -> Result<(PathBuf, ModelType), NsfwError> {
        if let Some(p) = model_path {
            let pb = PathBuf::from(p);
            if !pb.exists() {
                return Err(NsfwError::ModelNotFound(p.to_string()));
            }
            let fname = pb.file_name().and_then(|f| f.to_str()).unwrap_or("");
            let mt = if fname == "i3model.onnx" {
                ModelType::I3
            } else if fname == "m2model.onnx" {
                ModelType::M2
            } else {
                ModelType::D
            };
            return Ok((pb, mt));
        }

        for key in ["NSFWARS_ONNX_MODEL", "NSFWPY_ONNX_MODEL", "NSFW_ONNX_MODEL"] {
            if let Ok(env_path) = std::env::var(key) {
                let pb = PathBuf::from(&env_path);
                let pb = if pb.is_dir() {
                    pb.join(model_type.filename())
                } else {
                    pb
                };
                if pb.exists() {
                    return Ok((pb, model_type));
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

        let mut last_err = None;
        for url in model_type.github_urls() {
            let url = Self::maybe_mirror_url(url);
            info!("Downloading model from {}", url);
            match Self::download_model(&url, &cached) {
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
        if let Some(custom) = env_first(&["NSFWARS_GITHUB_MIRROR", "NSFWPY_GITHUB_MIRROR"]) {
            return format!("{}/{}", custom.trim_end_matches('/'), original);
        }
        original.replace(
            "https://github.com",
            "https://ghproxy.cn/https://github.com",
        )
    }

    fn is_china_user() -> bool {
        if let Some(force) = env_first(&["NSFWARS_USE_CHINA_MIRROR", "NSFWPY_USE_CHINA_MIRROR"]) {
            return matches!(force.to_lowercase().as_str(), "1" | "true" | "yes");
        }
        if let Ok(tz) = std::env::var("TZ") {
            if tz.contains("Asia/Shanghai") || tz.contains("CST") {
                return true;
            }
        }
        let client = match reqwest::blocking::Client::builder()
            .timeout(std::time::Duration::from_secs(3))
            .user_agent("Mozilla/5.0")
            .build()
        {
            Ok(c) => c,
            Err(_) => return timezone_is_utc8(),
        };
        for url in ["https://ipapi.co/json/", "http://ip-api.com/json/?fields=country_code"] {
            if let Ok(resp) = client.get(url).send() {
                if let Ok(json) = resp.json::<serde_json::Value>() {
                    let code = json["country_code"]
                        .as_str()
                        .or_else(|| json["country"].as_str());
                    if code == Some("CN") {
                        return true;
                    }
                    if json.get("country_code").is_some() || json.get("country").is_some() {
                        return false;
                    }
                }
            }
        }
        timezone_is_utc8()
    }

    fn download_model(url: &str, dest: &Path) -> Result<(), NsfwError> {
        let resp = reqwest::blocking::get(url)
            .map_err(|e| NsfwError::DownloadError(e.to_string()))?;
        if !resp.status().is_success() {
            return Err(NsfwError::DownloadError(format!("HTTP {}: {}", resp.status(), url)));
        }
        let bytes = resp.bytes().map_err(|e| NsfwError::DownloadError(e.to_string()))?;
        std::fs::write(dest, &bytes)?;
        info!("Model saved to {:?} ({} bytes)", dest, bytes.len());
        Ok(())
    }

    fn build_session(model_path: &Path, device: &Device) -> Result<(Session, Vec<String>), NsfwError> {
        let cpu_count = num_cpus();
        let intra_threads: usize = env_first(&["NSFWARS_INTRA_THREADS", "NSFWPY_INTRA_THREADS"])
            .and_then(|v| v.parse().ok())
            .unwrap_or_else(|| if cpu_count > 1 { (cpu_count / 2).min(4).max(1) } else { 1 });
        let inter_threads: usize = env_first(&["NSFWARS_INTER_THREADS", "NSFWPY_INTER_THREADS"])
            .and_then(|v| v.parse().ok())
            .unwrap_or_else(|| if cpu_count > 2 { (cpu_count / 4).min(2).max(1) } else { 1 });

        ensure_ort()?;
        let (eps, providers) = execution_providers(device);

        let mut builder = Session::builder()
            .map_err(|e| NsfwError::OrtError(e.to_string()))?;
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

    fn run_inference(&self, input: Array4<f32>) -> Result<Vec<f32>, NsfwError> {
        let tensor = Tensor::from_array(input)
            .map_err(|e| NsfwError::OrtError(e.to_string()))?;
        let mut session = self.session.lock().map_err(|e| NsfwError::Other(e.to_string()))?;
        let outputs = session
            .run(ort::inputs![tensor])
            .map_err(|e| NsfwError::OrtError(e.to_string()))?;

        let (_, data) = outputs[0]
            .try_extract_tensor::<f32>()
            .map_err(|e| NsfwError::OrtError(e.to_string()))?;
        let probs: Vec<f32> = data.to_vec();

        let count = self.inference_count.fetch_add(1, Ordering::Relaxed) + 1;
        if self.cleanup_interval > 0 && count % self.cleanup_interval == 0 {
            info!("Inference count: {}", count);
        }

        Ok(probs)
    }

    pub fn predict_image_data(&self, img: &DynamicImage) -> Result<ClassifyResult, NsfwError> {
        let tensor = preprocess_image(img, self.image_dim);
        let probs = self.run_inference(tensor)?;
        Ok(Self::format_result_f32(&probs))
    }

    pub fn predict_image(&self, path: &str) -> Result<ClassifyResult, NsfwError> {
        let p = Path::new(path);
        if !p.exists() {
            return Err(NsfwError::Other(format!("File not found: {}", path)));
        }
        if is_gif_path(p) {
            return self.predict_gif(path);
        }
        let img = image::open(p)?;
        self.predict_image_data(&img)
    }

    pub fn predict_bytes(&self, data: &[u8]) -> Result<ClassifyResult, NsfwError> {
        if is_gif_bytes(data) {
            return self.predict_gif_reader(Cursor::new(data.to_vec()));
        }
        let img = image::load_from_memory(data)?;
        self.predict_image_data(&img)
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
        for path in paths {
            if let Ok(pred) = self.predict_image(&path) {
                results.push(pred);
            }
        }
        Ok(results)
    }

    pub fn predict_gif(&self, path: &str) -> Result<ClassifyResult, NsfwError> {
        let file = std::fs::File::open(path)?;
        self.predict_gif_reader(std::io::BufReader::new(file))
    }

    fn predict_gif_reader<R: Read>(&self, reader: R) -> Result<ClassifyResult, NsfwError> {
        let mut decoder = gif::DecodeOptions::new();
        decoder.set_color_output(gif::ColorOutput::RGBA);
        let mut decoder = decoder
            .read_info(reader)
            .map_err(|e| NsfwError::Other(format!("GIF decode error: {}", e)))?;

        let screen_w = decoder.width() as u32;
        let screen_h = decoder.height() as u32;
        let mut canvas = RgbaImage::from_pixel(screen_w, screen_h, Rgba([0, 0, 0, 0]));
        let mut backup: Option<RgbaImage> = None;

        let mut avg_probs = vec![0.0f64; CATEGORIES.len()];
        let mut count = 0usize;

        while let Some(frame) = decoder
            .read_next_frame()
            .map_err(|e| NsfwError::Other(format!("GIF frame error: {}", e)))?
        {
            if matches!(frame.dispose, gif::DisposalMethod::Previous) {
                backup = Some(canvas.clone());
            }

            blit_gif_frame(&mut canvas, frame);

            let img = DynamicImage::ImageRgba8(canvas.clone());
            let result = self.predict_image_data(&img)?;
            for (i, cat) in CATEGORIES.iter().enumerate() {
                avg_probs[i] += result.get(*cat).copied().unwrap_or(0.0);
            }
            count += 1;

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

        if count == 0 {
            return Err(NsfwError::Other("Empty GIF".into()));
        }
        for p in avg_probs.iter_mut() {
            *p = round8(*p / count as f64);
        }
        Ok(Self::format_result(&avg_probs))
    }

    pub fn predict_video(
        &self,
        path: &str,
        sample_rate: f64,
        max_frames: Option<usize>,
    ) -> Result<VideoResult, NsfwError> {
        let p = Path::new(path);
        if !p.exists() {
            return Err(NsfwError::VideoError(format!("Video not found: {}", path)));
        }
        ensure_ffmpeg()?;

        let sample_rate = if sample_rate <= 0.0 || sample_rate > 1.0 {
            1.0
        } else {
            sample_rate
        };
        let interval = ((1.0 / sample_rate) as u32).max(1);
        let info = probe_video(path);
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

        // Bound memory: ffmpeg scales to model size, we reuse one RGB buffer,
        // and never collect raw frames. 224^2*3 ≈ 150KB; 299^2*3 ≈ 260KB.
        let dim = self.image_dim;
        let frame_len = dim as usize * dim as usize * 3;
        let vf = format!(
            "select=not(mod(n\\,{})),scale={}:{}:flags=bicubic",
            interval, dim, dim
        );
        let mut extract = std::process::Command::new("ffmpeg");
        extract
            .args(["-hide_banner", "-loglevel", "error", "-i", path])
            .args(["-vf", &vf])
            .args(["-vsync", "vfr", "-an", "-f", "rawvideo", "-pix_fmt", "rgb24"]);
        if let Some(max_f) = max_frames {
            extract.args(["-frames:v", &max_f.to_string()]);
        }
        let mut child = extract
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::null())
            .stdin(std::process::Stdio::null())
            .spawn()
            .map_err(map_ffmpeg_spawn_error)?;
        let mut stdout = child.stdout.take().ok_or_else(|| {
            NsfwError::VideoError("failed to open ffmpeg stdout pipe".into())
        })?;

        let mut buf = vec![0u8; frame_len];
        let mut avg_probs = vec![0.0f64; CATEGORIES.len()];
        let mut frames = Vec::new();

        loop {
            if let Some(max_f) = max_frames {
                if frames.len() >= max_f {
                    break;
                }
            }
            match read_full_frame(&mut stdout, &mut buf) {
                Ok(true) => {
                    let tensor = preprocess_rgb8(dim, dim, &buf, dim);
                    match self.run_inference(tensor) {
                        Ok(probs) => {
                            let result = Self::format_result_f32(&probs);
                            for (ci, cat) in CATEGORIES.iter().enumerate() {
                                avg_probs[ci] += result.get(*cat).copied().unwrap_or(0.0);
                            }
                            let frame_idx = frames.len() as f64 * interval as f64;
                            frames.push(FrameScore {
                                time: round8(frame_idx / fps * 100.0) / 100.0,
                                predictions: result,
                            });
                        }
                        Err(_) => continue,
                    }
                }
                Ok(false) => break,
                Err(e) => {
                    let _ = child.kill();
                    let _ = child.wait();
                    return Err(e);
                }
            }
        }
        drop(stdout);
        if let Some(max_f) = max_frames {
            if frames.len() >= max_f {
                let _ = child.kill();
            }
        }
        let _ = child.wait();

        if frames.is_empty() {
            return Err(NsfwError::VideoError("No frames could be processed".into()));
        }

        let processed = frames.len();
        for p in avg_probs.iter_mut() {
            *p = round8(*p / processed as f64);
        }

        info!("Processed {} video frames", processed);
        Ok(VideoResult {
            average: Self::format_result(&avg_probs),
            frames,
            metadata: VideoMetadata {
                total_frames,
                processed_frames: processed,
                fps,
                duration,
                sample_rate,
            },
        })
    }

    fn format_result_f32(probs: &[f32]) -> ClassifyResult {
        let rounded: Vec<f64> = probs.iter().map(|v| round8(*v as f64)).collect();
        Self::format_result(&rounded)
    }

    fn format_result(probs: &[f64]) -> ClassifyResult {
        let mut map = HashMap::new();
        for (i, cat) in CATEGORIES.iter().enumerate() {
            map.insert(cat.to_string(), probs.get(i).copied().unwrap_or(0.0));
        }
        map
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
        if let Ok(guard) = self.session.lock() {
            drop(guard);
        }
    }

    pub fn model_type(&self) -> ModelType {
        self.model_type
    }

    pub fn device(&self) -> Device {
        self.device.clone()
    }

    pub fn providers(&self) -> &[String] {
        &self.providers
    }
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

const FFMPEG_DOWNLOAD: &str = "https://ffmpeg.org/download.html";

fn ffmpeg_required_error() -> NsfwError {
    NsfwError::VideoError(format!(
        "Video classification requires ffmpeg on PATH. Download it from {} , install it, then retry.",
        FFMPEG_DOWNLOAD
    ))
}

fn map_ffmpeg_spawn_error(err: std::io::Error) -> NsfwError {
    if err.kind() == std::io::ErrorKind::NotFound {
        ffmpeg_required_error()
    } else {
        NsfwError::VideoError(format!(
            "Failed to run ffmpeg: {}. If it is not installed, download it from {}.",
            err, FFMPEG_DOWNLOAD
        ))
    }
}

fn read_full_frame(reader: &mut impl Read, buf: &mut [u8]) -> Result<bool, NsfwError> {
    let mut filled = 0;
    while filled < buf.len() {
        match reader.read(&mut buf[filled..]) {
            Ok(0) if filled == 0 => return Ok(false),
            Ok(0) => {
                return Err(NsfwError::VideoError(
                    "ffmpeg pipe ended in the middle of a frame".into(),
                ));
            }
            Ok(n) => filled += n,
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(e) => {
                return Err(NsfwError::VideoError(format!("ffmpeg pipe read failed: {}", e)));
            }
        }
    }
    Ok(true)
}

fn ensure_ffmpeg() -> Result<(), NsfwError> {
    match std::process::Command::new("ffmpeg")
        .arg("-version")
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .status()
    {
        Ok(status) if status.success() => Ok(()),
        Ok(_) => Err(ffmpeg_required_error()),
        Err(err) => Err(map_ffmpeg_spawn_error(err)),
    }
}

struct VideoInfo {
    fps: f64,
    duration: f64,
    total_frames: u64,
}

fn probe_video(path: &str) -> VideoInfo {
    if let Some(info) = probe_ffprobe(path) {
        return info;
    }
    probe_ffmpeg_stderr(path).unwrap_or(VideoInfo {
        fps: 0.0,
        duration: 0.0,
        total_frames: 0,
    })
}

fn probe_ffprobe(path: &str) -> Option<VideoInfo> {
    let output = std::process::Command::new("ffprobe")
        .args([
            "-v",
            "error",
            "-select_streams",
            "v:0",
            "-show_entries",
            "stream=nb_frames,avg_frame_rate,r_frame_rate,duration",
            "-show_entries",
            "format=duration",
            "-of",
            "json",
            path,
        ])
        .output()
        .ok()?;
    if !output.status.success() {
        return None;
    }
    let json: serde_json::Value = serde_json::from_slice(&output.stdout).ok()?;
    let stream = json.get("streams")?.as_array()?.first()?;
    let fps = parse_rate(stream.get("avg_frame_rate").and_then(|v| v.as_str()))
        .or_else(|| parse_rate(stream.get("r_frame_rate").and_then(|v| v.as_str())))
        .unwrap_or(0.0);
    let duration = stream
        .get("duration")
        .and_then(|v| v.as_str())
        .and_then(|s| s.parse().ok())
        .or_else(|| {
            json.get("format")
                .and_then(|f| f.get("duration"))
                .and_then(|v| v.as_str())
                .and_then(|s| s.parse().ok())
        })
        .unwrap_or(0.0);
    let total_frames = stream
        .get("nb_frames")
        .and_then(|v| v.as_str())
        .and_then(|s| s.parse().ok())
        .unwrap_or(0);
    Some(VideoInfo {
        fps,
        duration,
        total_frames,
    })
}

fn probe_ffmpeg_stderr(path: &str) -> Option<VideoInfo> {
    let output = std::process::Command::new("ffmpeg")
        .args(["-i", path])
        .output()
        .ok()?;
    let text = String::from_utf8_lossy(&output.stderr);
    let mut duration = 0.0;
    let mut fps = 0.0;
    if let Some(idx) = text.find("Duration: ") {
        let rest = &text[idx + 10..];
        if let Some(end) = rest.find(',') {
            duration = parse_ffmpeg_duration(&rest[..end]).unwrap_or(0.0);
        }
    }
    for token in [" fps,", " fps ", " tbr,"] {
        if let Some(idx) = text.find(token) {
            let before = &text[..idx];
            if let Some(space) = before.rfind(' ') {
                if let Ok(v) = before[space + 1..].trim().parse::<f64>() {
                    fps = v;
                    break;
                }
            }
        }
    }
    Some(VideoInfo {
        fps,
        duration,
        total_frames: 0,
    })
}

fn parse_ffmpeg_duration(s: &str) -> Option<f64> {
    // HH:MM:SS.xx
    let parts: Vec<&str> = s.trim().split(':').collect();
    if parts.len() != 3 {
        return None;
    }
    let h: f64 = parts[0].parse().ok()?;
    let m: f64 = parts[1].parse().ok()?;
    let sec: f64 = parts[2].parse().ok()?;
    Some(h * 3600.0 + m * 60.0 + sec)
}

fn parse_rate(s: Option<&str>) -> Option<f64> {
    let s = s?;
    if s == "0/0" || s == "N/A" {
        return None;
    }
    if let Some((n, d)) = s.split_once('/') {
        let n: f64 = n.parse().ok()?;
        let d: f64 = d.parse().ok()?;
        if d == 0.0 {
            return None;
        }
        return Some(n / d);
    }
    s.parse().ok()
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
