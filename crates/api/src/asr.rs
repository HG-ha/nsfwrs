use std::path::Path;

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AsrResult {
    pub has_audio: bool,
    pub transcript: String,
    pub language: Option<String>,
    pub duration_secs: f64,
    pub elapsed_ms: f64,
    pub encode_ms: f64,
    pub decode_ms: f64,
    pub rtf: f64,
    pub backend: String,
    pub optimizations: Vec<String>,
}

/// Extract 16 kHz mono f32 PCM samples from any audio/video file via `ffmpeg`, streaming
/// directly from `ChildStdout` into `Vec<f32>` (halves peak RAM vs buffering full raw bytes).
/// Returns `Ok(None)` when the input has no audio stream.
#[cfg(feature = "asr")]
pub fn decode_audio_pcm_16k_with_probe(
    path: &Path,
    max_secs: u64,
    probe: Option<&nsfwrs::MediaProbe>,
) -> Result<Option<Vec<f32>>, String> {
    use std::io::Read;

    if probe.is_some_and(|p| p.probed_via_ffprobe && !p.has_audio) {
        return Ok(None);
    }
    nsfwrs::ensure_ffmpeg().map_err(|e| e.to_string())?;

    let max_secs_clamped = max_secs.clamp(1, 3600);
    let max_secs_s = max_secs_clamped.to_string();
    // Allow small rounding slack past `-t` while guarding against runaway containers.
    let max_samples = (max_secs_clamped as usize)
        .saturating_add(2)
        .saturating_mul(16_000);
    let timeout = nsfwrs::ffmpeg_timeout((max_secs_clamped / 4 + 30).clamp(45, 300));

    let mut cmd = std::process::Command::new("ffmpeg");
    cmd.args(["-hide_banner", "-nostdin", "-v", "error", "-i"])
        .arg(path.as_os_str())
        .args([
            "-vn",
            "-ac",
            "1",
            "-ar",
            "16000",
            "-t",
            &max_secs_s,
            "-f",
            "f32le",
            "pipe:1",
        ]);

    let prealloc = probe
        .map(|p| {
            let secs = if p.duration > 0.0 {
                p.duration.min(max_secs_clamped as f64)
            } else {
                0.0
            };
            ((secs * 16_000.0) as usize).min(max_samples)
        })
        .unwrap_or(0);

    let (stream_res, outcome) = nsfwrs::run_command_stream(cmd, timeout, None, |stdout| {
        let mut samples = Vec::<f32>::with_capacity(prealloc);
        let mut buf = [0u8; 16 * 1024];
        let mut carry = [0u8; 4];
        let mut carry_len = 0usize;

        loop {
            match stdout.read(&mut buf) {
                Ok(0) => return (Ok(samples), false),
                Ok(n) => {
                    let mut slice = &buf[..n];
                    if carry_len > 0 {
                        let need = 4 - carry_len;
                        if slice.len() < need {
                            carry[carry_len..carry_len + slice.len()].copy_from_slice(slice);
                            carry_len += slice.len();
                            continue;
                        }
                        carry[carry_len..4].copy_from_slice(&slice[..need]);
                        if samples.len() >= max_samples {
                            return (Ok(samples), true);
                        }
                        samples.push(f32::from_le_bytes(carry));
                        carry_len = 0;
                        slice = &slice[need..];
                    }
                    let chunks = slice.chunks_exact(4);
                    let rem = chunks.remainder();
                    for c in chunks {
                        if samples.len() >= max_samples {
                            return (Ok(samples), true);
                        }
                        samples.push(f32::from_le_bytes([c[0], c[1], c[2], c[3]]));
                    }
                    if !rem.is_empty() {
                        carry[..rem.len()].copy_from_slice(rem);
                        carry_len = rem.len();
                    }
                }
                Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
                Err(e) => {
                    return (Err(format!("ffmpeg 音频管道读取失败: {}", e)), true);
                }
            }
        }
    })
    .map_err(|e| format!("无法调用 ffmpeg 解码音频: {}", e))?;

    if outcome.timed_out {
        return Err(format!(
            "ffmpeg 音频解码超时 ({:.1}s)",
            timeout.as_secs_f64()
        ));
    }
    let samples = stream_res?;

    if !outcome.stopped_early && !outcome.success() {
        let stderr = outcome.stderr_summary();
        if probe.is_none_or(|p| !p.probed_via_ffprobe)
            && (stderr.contains("does not contain any stream")
                || stderr.contains("matches no streams"))
        {
            return Ok(None);
        }
        return Err(format!("ffmpeg 音频解码失败: {}", stderr));
    }
    if samples.is_empty() {
        return Ok(None);
    }
    Ok(Some(samples))
}

#[cfg(feature = "asr")]
mod inner {
    use super::*;
    use std::path::PathBuf;
    use std::sync::{Arc, Mutex};
    use std::time::Instant;
    use qwen_asr::context::{QwenCtx, QwenModel};

    #[derive(Clone)]
    pub struct AsrEngine {
        ctx: Arc<Mutex<QwenCtx>>,
        #[allow(dead_code)]
        model_dir: PathBuf,
        threads: usize,
        opts: Vec<String>,
    }

    impl AsrEngine {
        pub fn load(model_dir: impl AsRef<Path>, threads: usize) -> Result<Self, String> {
            let dir = model_dir.as_ref().to_path_buf();
            if !dir.is_dir() {
                return Err(format!("ASR 模型目录不存在: {:?}", dir));
            }
            if !dir.join("vocab.json").is_file() {
                return Err(format!("ASR 模型目录缺少 vocab.json: {:?}", dir));
            }
            let effective_threads = if threads == 0 {
                qwen_asr::kernels::get_default_threads().max(1)
            } else {
                threads.clamp(1, 32)
            };
            qwen_asr::kernels::set_threads(effective_threads);

            let dir_str = dir.to_string_lossy().into_owned();
            let model = QwenModel::load(&dir_str)
                .ok_or_else(|| format!("Qwen3-ASR 模型加载失败: {}", dir_str))?;
            let mut ctx = model.new_session();
            ctx.segment_sec = 30.0;
            ctx.skip_silence = true;
            let opts: Vec<String> = qwen_asr::optimization_flags()
                .into_iter()
                .map(str::to_string)
                .collect();

            Ok(Self {
                ctx: Arc::new(Mutex::new(ctx)),
                model_dir: dir,
                threads: effective_threads,
                opts,
            })
        }

        #[allow(dead_code)]
        pub fn model_dir(&self) -> &Path {
            &self.model_dir
        }

        pub fn threads(&self) -> usize {
            self.threads
        }

        pub fn optimizations(&self) -> &[String] {
            &self.opts
        }

        pub fn backend_name(&self) -> &'static str {
            "qwen3-asr-cpu"
        }

        pub fn transcribe_samples(
            &self,
            samples: &[f32],
            language: Option<&str>,
        ) -> Result<AsrResult, String> {
            let start = Instant::now();
            let duration_secs = samples.len() as f64 / 16_000.0;
            let mut ctx = self
                .ctx
                .lock()
                .map_err(|_| "ASR context lock poisoned".to_string())?;

            let lang_clean = language
                .map(str::trim)
                .filter(|s| !s.is_empty() && !s.eq_ignore_ascii_case("auto"));
            if let Some(l) = lang_clean {
                ctx.want_language_detection = false;
                let _ = ctx.set_force_language(l);
            } else {
                let _ = ctx.set_force_language("");
                ctx.want_language_detection = true;
            }
            ctx.detected_language = None;

            let raw = qwen_asr::transcribe::transcribe_audio(&mut ctx, samples)
                .ok_or_else(|| "Qwen3-ASR 转写返回错误（请检查音频格式或模型状态）".to_string())?;
            let elapsed_ms = (start.elapsed().as_secs_f64() * 1000.0 * 100.0).round() / 100.0;
            let rtf = if duration_secs > 0.001 {
                ((elapsed_ms / 1000.0) / duration_secs * 10000.0).round() / 10000.0
            } else {
                0.0
            };

            let (transcript, parsed_lang) = strip_asr_prefix(&raw);
            let detected = ctx.detected_language.clone().or(parsed_lang).or_else(|| lang_clean.map(str::to_string));

            Ok(AsrResult {
                has_audio: true,
                transcript,
                language: detected,
                duration_secs: (duration_secs * 100.0).round() / 100.0,
                elapsed_ms,
                encode_ms: (ctx.perf_encode_ms * 100.0).round() / 100.0,
                decode_ms: (ctx.perf_decode_ms * 100.0).round() / 100.0,
                rtf,
                backend: self.backend_name().to_string(),
                optimizations: self.opts.clone(),
            })
        }

        pub fn transcribe_file(
            &self,
            path: &Path,
            language: Option<&str>,
            max_secs: u64,
        ) -> Result<Option<AsrResult>, String> {
            let probe = nsfwrs::probe_media(path);
            self.transcribe_file_with_probe(path, Some(&probe), language, max_secs)
        }

        pub fn transcribe_file_with_probe(
            &self,
            path: &Path,
            probe: Option<&nsfwrs::MediaProbe>,
            language: Option<&str>,
            max_secs: u64,
        ) -> Result<Option<AsrResult>, String> {
            let Some(samples) = decode_audio_pcm_16k_with_probe(path, max_secs, probe)? else {
                return Ok(None);
            };
            if samples.len() < 1600 {
                return Ok(Some(AsrResult {
                    has_audio: true,
                    transcript: String::new(),
                    language: None,
                    duration_secs: (samples.len() as f64 / 16_000.0 * 100.0).round() / 100.0,
                    elapsed_ms: 0.0,
                    encode_ms: 0.0,
                    decode_ms: 0.0,
                    rtf: 0.0,
                    backend: self.backend_name().to_string(),
                    optimizations: self.opts.clone(),
                }));
            }
            self.transcribe_samples(&samples, language).map(Some)
        }
    }

    fn strip_asr_prefix(raw: &str) -> (String, Option<String>) {
        if let Some((head, tail)) = raw.split_once("<asr_text>") {
            let lang = head
                .trim()
                .strip_prefix("language ")
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty());
            (tail.trim().to_string(), lang)
        } else {
            (raw.trim().to_string(), None)
        }
    }
}

#[cfg(not(feature = "asr"))]
mod inner {
    use super::*;

    #[derive(Clone)]
    pub struct AsrEngine;

    impl AsrEngine {
        pub fn load(_model_dir: impl AsRef<Path>, _threads: usize) -> Result<Self, String> {
            Err("当前编译未启用 asr feature（请使用 --features asr 构建）".into())
        }

        #[allow(dead_code)]
        pub fn model_dir(&self) -> &Path {
            Path::new("")
        }

        #[allow(dead_code)]
        pub fn threads(&self) -> usize {
            0
        }

        #[allow(dead_code)]
        pub fn optimizations(&self) -> &[String] {
            &[]
        }

        #[allow(dead_code)]
        pub fn backend_name(&self) -> &'static str {
            "disabled"
        }

        #[allow(dead_code)]
        pub fn transcribe_file(
            &self,
            _path: &Path,
            _language: Option<&str>,
            _max_secs: u64,
        ) -> Result<Option<AsrResult>, String> {
            Err("当前编译未启用 asr feature".into())
        }

        #[allow(dead_code)]
        pub fn transcribe_file_with_probe(
            &self,
            _path: &Path,
            _probe: Option<&nsfwrs::MediaProbe>,
            _language: Option<&str>,
            _max_secs: u64,
        ) -> Result<Option<AsrResult>, String> {
            Err("当前编译未启用 asr feature".into())
        }
    }
}

pub use inner::AsrEngine;
