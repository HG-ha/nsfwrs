use std::collections::HashSet;
use std::path::Path;
use std::process::Command;
use std::sync::{Arc, LazyLock, Mutex};
use std::time::Instant;

use image::{DynamicImage, RgbImage};
use nsfwrs::{
    compute_dhash_64, ensure_ffmpeg, ffmpeg_timeout, hamming_distance, parse_showinfo_pts,
    probe_media, read_full_frame, run_command_bytes, run_command_stream, scan_image, MediaProbe,
    OcrEngine,
};
use regex::Regex;
use serde::{Deserialize, Serialize};

use crate::evidence::extract_video_frame_jpeg;

static RE_BLANK_LINE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\n[ \t]*\n+").unwrap());
static RE_TAG: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(\{[^}]*\}|<[^>]*>)").unwrap());
static RE_TIME: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(\d{1,2}):(\d{2}):(\d{2})[,.](\d{1,3})").unwrap());

const MAX_OCR_EDGE: u32 = 1024;
const MAX_SUBTITLE_TRACKS: usize = 4;
const MAX_SUBTITLE_STDOUT_BYTES: usize = 4 * 1024 * 1024;
const SINGLE_PASS_MAX_DURATION: f64 = 180.0;
const SINGLE_PASS_MAX_TIMESTAMP: f64 = 120.0;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SubtitleCue {
    pub start_secs: f64,
    pub end_secs: f64,
    pub text: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SubtitleResult {
    pub has_subtitles: bool,
    pub cue_count: usize,
    pub full_text: String,
    pub cues: Vec<SubtitleCue>,
    pub extract_ms: f64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct VideoOcrFrame {
    pub frame_time: f64,
    pub ocr_full_text: String,
    pub qr_contents: Vec<String>,
    pub scan_ms: f64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct VideoOcrMultiResult {
    pub frame_time: f64, // earliest/trigger frame timestamp for UI compatibility
    pub frames_requested: usize,
    pub frames_scanned: usize,
    pub frames_skipped_dup: usize,
    pub early_stopped: bool,
    pub ocr_full_text: String,
    pub qr_contents: Vec<String>,
    pub combined_text: String,
    pub frame_results: Vec<VideoOcrFrame>,
    pub scan_ms: f64,
}

/// Extract embedded soft subtitle tracks via ffmpeg (prefers Chinese/English, scans up to 4 text tracks).
/// Returns `Ok(None)` cleanly when no text subtitle stream exists.
#[allow(dead_code)]
pub fn extract_soft_subtitles(path: &Path) -> Result<Option<SubtitleResult>, String> {
    let probe = probe_media(path);
    extract_soft_subtitles_with_probe(path, &probe)
}

pub fn extract_soft_subtitles_with_probe(
    path: &Path,
    probe: &MediaProbe,
) -> Result<Option<SubtitleResult>, String> {
    let start = Instant::now();
    let track_indices: Vec<usize> = if probe.probed_via_ffprobe {
        let text_subs = probe.text_subtitle_streams();
        if text_subs.is_empty() {
            return Ok(None);
        }
        text_subs
            .into_iter()
            .take(MAX_SUBTITLE_TRACKS)
            .map(|s| s.sub_index)
            .collect()
    } else if !probe.subtitle_streams.is_empty() {
        let text_subs = probe.text_subtitle_streams();
        if text_subs.is_empty() {
            return Ok(None);
        }
        text_subs
            .into_iter()
            .take(MAX_SUBTITLE_TRACKS)
            .map(|s| s.sub_index)
            .collect()
    } else {
        // Fallback probe could miss subtitle metadata on unusual containers; try 0:s:0 once.
        vec![0]
    };

    ensure_ffmpeg().map_err(|e| e.to_string())?;
    let timeout = ffmpeg_timeout(30);
    let mut merged_cues: Vec<SubtitleCue> = Vec::new();
    let mut seen_texts: HashSet<String> = HashSet::new();
    let mut tracks_extracted = 0usize;

    for sub_idx in track_indices {
        let map_spec = format!("0:s:{}", sub_idx);
        let mut cmd = Command::new("ffmpeg");
        cmd.args(["-hide_banner", "-nostdin", "-v", "error", "-i"])
            .arg(path.as_os_str())
            .args(["-map", &map_spec, "-f", "srt", "pipe:1"]);

        let (stdout, outcome) = match run_command_bytes(cmd, timeout, MAX_SUBTITLE_STDOUT_BYTES) {
            Ok(res) => res,
            Err(e) => {
                if tracks_extracted > 0 || probe.subtitle_streams.len() > 1 {
                    tracing::warn!("ffmpeg subtitle track {} skipped: {}", map_spec, e);
                    continue;
                }
                return Err(format!("无法调用 ffmpeg 提取字幕: {}", e));
            }
        };

        if !outcome.success() {
            let stderr = outcome.stderr_summary();
            if !probe.probed_via_ffprobe
                && (stderr.contains("matches no streams")
                    || stderr.contains("does not contain any stream")
                    || stderr.contains("Stream map")
                    || stderr.contains("Subtitle encoding currently only possible from text to text"))
            {
                continue;
            }
            // Skip a single broken secondary track if another track already succeeded.
            if tracks_extracted > 0 || probe.subtitle_streams.len() > 1 {
                tracing::warn!("ffmpeg subtitle track {} failed: {}", map_spec, stderr);
                continue;
            }
            return Err(format!("ffmpeg 字幕提取失败: {}", stderr));
        }

        let raw = String::from_utf8_lossy(&stdout);
        if raw.trim().is_empty() {
            continue;
        }
        let cues = parse_srt_cues(&raw);
        if cues.is_empty() {
            continue;
        }
        tracks_extracted += 1;
        for cue in cues {
            if seen_texts.insert(cue.text.clone()) {
                merged_cues.push(cue);
            }
        }
    }

    if merged_cues.is_empty() {
        return Ok(None);
    }
    if tracks_extracted > 1 {
        merged_cues.sort_by(|a, b| a.start_secs.total_cmp(&b.start_secs));
    }

    let mut full_text = String::new();
    for cue in &merged_cues {
        if full_text.len() >= 120_000 {
            break;
        }
        if !full_text.is_empty() {
            full_text.push('\n');
        }
        full_text.push_str(&cue.text);
    }

    let ms = (start.elapsed().as_secs_f64() * 1000.0 * 100.0).round() / 100.0;
    let cue_count = merged_cues.len();
    Ok(Some(SubtitleResult {
        has_subtitles: true,
        cue_count,
        full_text,
        cues: merged_cues.into_iter().take(1000).collect(),
        extract_ms: ms,
    }))
}

fn parse_srt_ts(s: &str) -> Option<f64> {
    let caps = RE_TIME.captures(s)?;
    let h: f64 = caps[1].parse().ok()?;
    let m: f64 = caps[2].parse().ok()?;
    let sec: f64 = caps[3].parse().ok()?;
    let frac_s = &caps[4];
    let ms: f64 = frac_s.parse().ok()?;
    let scale = match frac_s.len() {
        1 => 10.0,
        2 => 100.0,
        _ => 1000.0,
    };
    Some(((h * 3600.0 + m * 60.0 + sec + ms / scale) * 100.0).round() / 100.0)
}

pub fn parse_srt_cues(raw: &str) -> Vec<SubtitleCue> {
    let mut cues = Vec::new();
    let mut last_text = String::new();
    let normalized = raw.replace("\r\n", "\n").replace('\r', "\n");
    for block in RE_BLANK_LINE.split(&normalized) {
        let lines: Vec<&str> = block.lines().map(str::trim).filter(|l| !l.is_empty()).collect();
        if lines.is_empty() {
            continue;
        }
        let Some(arrow_idx) = lines.iter().position(|l| l.contains("-->")) else {
            continue;
        };
        let ts_line = lines[arrow_idx];
        let mut parts = ts_line.split("-->");
        let start_secs = parts.next().and_then(parse_srt_ts).unwrap_or(0.0);
        let end_secs = parts.next().and_then(parse_srt_ts).unwrap_or(start_secs);
        let text_lines: Vec<String> = lines[arrow_idx + 1..]
            .iter()
            .map(|l| RE_TAG.replace_all(l, "").trim().to_string())
            .filter(|l| !l.is_empty())
            .collect();
        if text_lines.is_empty() {
            continue;
        }
        let text = text_lines.join(" ");
        if text == last_text {
            continue;
        }
        last_text = text.clone();
        cues.push(SubtitleCue {
            start_secs: (start_secs * 100.0).round() / 100.0,
            end_secs: (end_secs * 100.0).round() / 100.0,
            text,
        });
    }
    cues
}

/// Build deduplicated chronological timestamps combining visual peaks and uniform coverage.
pub fn sample_ocr_timestamps(duration: f64, top_k_times: &[f64], max_samples: usize) -> Vec<f64> {
    let cap = max_samples.clamp(1, 24);
    let dur = duration.max(0.0);
    let mut picked: Vec<f64> = Vec::new();
    let push_unique = |list: &mut Vec<f64>, t: f64| {
        let clamped = t.max(0.0).min((dur - 0.05).max(0.0));
        if !list.iter().any(|&x| (x - clamped).abs() < 0.4) {
            list.push((clamped * 100.0).round() / 100.0);
        }
    };

    // Prioritize top visual risk frames first.
    for &t in top_k_times.iter().take(cap) {
        push_unique(&mut picked, t);
    }
    if dur <= 0.5 {
        if picked.is_empty() {
            picked.push(0.0);
        }
        return picked;
    }

    // Fill remaining budget uniformly across the full video timeline.
    let target_uniform = cap.min(if dur < 10.0 { 4 } else { cap });
    for i in 0..target_uniform {
        if picked.len() >= cap {
            break;
        }
        let frac = if target_uniform == 1 {
            0.5
        } else {
            (i as f64 + 0.5) / target_uniform as f64
        };
        push_unique(&mut picked, frac * dur);
    }
    picked.sort_by(|a, b| a.total_cmp(b));
    picked
}

/// Compute even target `(width, height)` fitting within `max_edge` without upscaling.
fn compute_scaled_dims(src_w: u32, src_h: u32, max_edge: u32) -> Option<(u32, u32)> {
    if src_w == 0 || src_h == 0 {
        return None;
    }
    let long_edge = src_w.max(src_h);
    let (w, h) = if long_edge <= max_edge {
        (src_w, src_h)
    } else {
        let scale = max_edge as f64 / long_edge as f64;
        (
            (src_w as f64 * scale).round() as u32,
            (src_h as f64 * scale).round() as u32,
        )
    };
    let even = |v: u32| (v & !1).max(2);
    Some((even(w), even(h)))
}

/// Build an FFmpeg `select` expression selecting the first frame at or after each sorted timestamp.
fn build_select_timestamps_expr(timestamps: &[f64]) -> String {
    timestamps
        .iter()
        .map(|&t| {
            let ts = format!("{:.3}", t.max(0.0));
            format!("gte(t\\,{ts})*(isnan(prev_t)+lt(prev_t\\,{ts}))")
        })
        .collect::<Vec<_>>()
        .join("+")
}

/// Extract a single video frame as raw `rgb24` bytes of exact `(out_w, out_h)` dimensions.
fn extract_video_frame_rgb24(
    video_path: &Path,
    time_secs: f64,
    out_w: u32,
    out_h: u32,
) -> Result<Vec<u8>, String> {
    let ts = format!("{:.3}", time_secs.max(0.0));
    let scale = format!("scale={}:{}:flags=area", out_w, out_h);
    let expected = out_w as usize * out_h as usize * 3;
    let mut cmd = Command::new("ffmpeg");
    cmd.args([
        "-hide_banner",
        "-nostdin",
        "-loglevel",
        "error",
        "-ss",
        &ts,
        "-i",
    ])
    .arg(video_path.as_os_str())
    .args([
        "-frames:v",
        "1",
        "-vf",
        &scale,
        "-an",
        "-f",
        "rawvideo",
        "-pix_fmt",
        "rgb24",
        "pipe:1",
    ]);
    let (bytes, outcome) = run_command_bytes(cmd, ffmpeg_timeout(30), expected)
        .map_err(|e| format!("ffmpeg error: {}", e))?;
    if !outcome.success() || bytes.len() != expected {
        return Err(format!(
            "failed to extract raw frame ({}/{} bytes): {}",
            bytes.len(),
            expected,
            outcome.stderr_summary()
        ));
    }
    Ok(bytes)
}

struct OcrScanState {
    seen_hashes: Vec<u64>,
    seen_lines: HashSet<String>,
    seen_qrs: HashSet<String>,
    merged_lines: Vec<String>,
    merged_qrs: Vec<String>,
    frame_results: Vec<(usize, VideoOcrFrame)>,
    frames_scanned: usize,
    frames_skipped_dup: usize,
    early_stopped: bool,
    primary_seq: usize,
    primary_time: f64,
}

impl OcrScanState {
    fn new(default_time: f64) -> Self {
        Self {
            seen_hashes: Vec::new(),
            seen_lines: HashSet::new(),
            seen_qrs: HashSet::new(),
            merged_lines: Vec::new(),
            merged_qrs: Vec::new(),
            frame_results: Vec::new(),
            frames_scanned: 0,
            frames_skipped_dup: 0,
            early_stopped: false,
            primary_seq: 0,
            primary_time: default_time,
        }
    }

    /// Returns `true` when block early-stop fired.
    fn process_image<F>(
        &mut self,
        seq_idx: usize,
        frame_time: f64,
        img: &DynamicImage,
        ocr_engine: Option<&OcrEngine>,
        do_ocr: bool,
        do_qr: bool,
        is_block_text: &mut F,
    ) -> bool
    where
        F: FnMut(&str) -> bool,
    {
        // Compute dHash directly from the already-decoded image (zero extra JPEG decode).
        let dh = compute_dhash_64(img);
        let degenerate = dh.count_ones() <= 2 || dh.count_ones() >= 62;
        if !degenerate && self.seen_hashes.iter().any(|&prev| hamming_distance(prev, dh) <= 3) {
            self.frames_skipped_dup += 1;
            return false;
        }
        if !degenerate {
            self.seen_hashes.push(dh);
        }

        let scan = scan_image(img, ocr_engine, do_ocr, do_qr);
        self.frames_scanned += 1;

        let mut added_any = false;
        let mut frame_lines = Vec::new();
        for line in scan.ocr_full_text.lines().map(str::trim).filter(|s| !s.is_empty()) {
            frame_lines.push(line.to_string());
            if self.seen_lines.insert(line.to_string()) {
                self.merged_lines.push(line.to_string());
                added_any = true;
            }
        }
        let mut frame_qrs = Vec::new();
        for qr in scan.qr_contents {
            let q = qr.trim().to_string();
            if q.is_empty() {
                continue;
            }
            frame_qrs.push(q.clone());
            if self.seen_qrs.insert(q.clone()) {
                self.merged_qrs.push(q);
                added_any = true;
            }
        }

        if added_any || self.frames_scanned == 1 {
            self.frame_results.push((
                seq_idx,
                VideoOcrFrame {
                    frame_time,
                    ocr_full_text: frame_lines.join("\n"),
                    qr_contents: frame_qrs,
                    scan_ms: scan.scan_ms,
                },
            ));
        }

        if !scan.combined_text.is_empty() && is_block_text(&scan.combined_text) {
            self.primary_seq = seq_idx;
            self.primary_time = frame_time;
            self.early_stopped = true;
            return true;
        }
        false
    }

    fn into_result(mut self, frames_requested: usize, pts: Option<&[f64]>, total_start: Instant) -> VideoOcrMultiResult {
        if let Some(pts_slice) = pts {
            for (seq, fr) in &mut self.frame_results {
                if let Some(&real_t) = pts_slice.get(*seq) {
                    fr.frame_time = (real_t * 100.0).round() / 100.0;
                }
            }
            if let Some(&real_t) = pts_slice.get(self.primary_seq) {
                self.primary_time = (real_t * 100.0).round() / 100.0;
            }
        }
        let ocr_full_text = self.merged_lines.join("\n");
        let mut combined_parts = Vec::new();
        if !ocr_full_text.is_empty() {
            combined_parts.push(ocr_full_text.clone());
        }
        for qr in &self.merged_qrs {
            combined_parts.push(qr.clone());
        }
        VideoOcrMultiResult {
            frame_time: self.primary_time,
            frames_requested,
            frames_scanned: self.frames_scanned,
            frames_skipped_dup: self.frames_skipped_dup,
            early_stopped: self.early_stopped,
            ocr_full_text,
            qr_contents: self.merged_qrs,
            combined_text: combined_parts.join("\n"),
            frame_results: self.frame_results.into_iter().map(|(_, f)| f).collect(),
            scan_ms: (total_start.elapsed().as_secs_f64() * 1000.0 * 100.0).round() / 100.0,
        }
    }
}

/// Scan multiple sampled video frames with dHash deduplication and optional block early-stop.
#[allow(dead_code)]
pub fn scan_video_multiframe_ocr<F>(
    path: &Path,
    timestamps: &[f64],
    ocr_engine: Option<&OcrEngine>,
    do_ocr: bool,
    do_qr: bool,
    is_block_text: F,
) -> VideoOcrMultiResult
where
    F: FnMut(&str) -> bool,
{
    let probe = probe_media(path);
    scan_video_multiframe_ocr_with_probe(path, &probe, timestamps, ocr_engine, do_ocr, do_qr, is_block_text)
}

/// Multi-frame OCR/QR extraction:
/// - Short/medium videos use a **single `ffmpeg` pass** emitting raw `rgb24` frames (1 spawn, 0 JPEG codecs).
/// - Long videos fall back to fast keyframe `-ss` seeking, still emitting raw `rgb24` when dimensions are known.
/// - Every frame decodes at most once and reuses a single buffer for dHash + OCR + QR.
pub fn scan_video_multiframe_ocr_with_probe<F>(
    path: &Path,
    probe: &MediaProbe,
    timestamps: &[f64],
    ocr_engine: Option<&OcrEngine>,
    do_ocr: bool,
    do_qr: bool,
    mut is_block_text: F,
) -> VideoOcrMultiResult
where
    F: FnMut(&str) -> bool,
{
    let total_start = Instant::now();
    if timestamps.is_empty() || ensure_ffmpeg().is_err() {
        return OcrScanState::new(0.0).into_result(timestamps.len(), None, total_start);
    }

    let mut sorted = timestamps.to_vec();
    sorted.sort_by(|a, b| a.total_cmp(b));
    let dims = compute_scaled_dims(probe.width, probe.height, MAX_OCR_EDGE);
    let max_t = sorted.last().copied().unwrap_or(0.0);
    let use_single_pass = dims.is_some()
        && ((probe.duration > 0.0 && probe.duration <= SINGLE_PASS_MAX_DURATION)
            || max_t <= SINGLE_PASS_MAX_TIMESTAMP);

    if use_single_pass {
        let (out_w, out_h) = dims.unwrap();
        let frame_len = out_w as usize * out_h as usize * 3;
        let select_expr = build_select_timestamps_expr(&sorted);
        let vf = format!(
            "select='{}',scale={}:{}:flags=area,showinfo",
            select_expr, out_w, out_h
        );
        let mut cmd = Command::new("ffmpeg");
        cmd.args(["-hide_banner", "-nostdin", "-loglevel", "info", "-i"])
            .arg(path.as_os_str())
            .args([
                "-vf",
                &vf,
                "-fps_mode",
                "vfr",
                "-an",
                "-f",
                "rawvideo",
                "-pix_fmt",
                "rgb24",
                "-frames:v",
                &sorted.len().to_string(),
                "pipe:1",
            ]);

        let pts_list = Arc::new(Mutex::new(Vec::<f64>::new()));
        let pts_cb_list = Arc::clone(&pts_list);
        let stderr_cb: Option<Box<dyn FnMut(&str) + Send>> = Some(Box::new(move |line: &str| {
            if let Some(ts) = parse_showinfo_pts(line) {
                if let Ok(mut guard) = pts_cb_list.lock() {
                    guard.push(ts);
                }
            }
        }));

        let mut state = OcrScanState::new(sorted[0]);
        let mut reusable_buf = vec![0u8; frame_len];
        let mut read_frames = 0usize;

        if let Ok((_, outcome)) = run_command_stream(cmd, ffmpeg_timeout(90), stderr_cb, |stdout| {
            while read_frames < sorted.len() {
                match read_full_frame(stdout, &mut reusable_buf) {
                    Ok(true) => {
                        let seq = read_frames;
                        read_frames += 1;
                        let est_t = sorted.get(seq).copied().unwrap_or(max_t);
                        let raw = std::mem::take(&mut reusable_buf);
                        let Some(rgb) = RgbImage::from_raw(out_w, out_h, raw) else {
                            return ((), true);
                        };
                        let img = DynamicImage::ImageRgb8(rgb);
                        let stop = state.process_image(
                            seq,
                            est_t,
                            &img,
                            ocr_engine,
                            do_ocr,
                            do_qr,
                            &mut is_block_text,
                        );
                        reusable_buf = img.into_rgb8().into_raw();
                        if stop {
                            return ((), true);
                        }
                    }
                    Ok(false) => return ((), false),
                    Err(_) => return ((), true),
                }
            }
            ((), false)
        }) {
            if outcome.timed_out {
                tracing::warn!(
                    "single-pass OCR extraction timed out after {} frames",
                    read_frames
                );
                let pts = pts_list.lock().ok();
                return state.into_result(sorted.len(), pts.as_deref().map(Vec::as_slice), total_start);
            }
            if read_frames > 0 {
                let pts = pts_list.lock().ok();
                return state.into_result(sorted.len(), pts.as_deref().map(Vec::as_slice), total_start);
            }
            tracing::warn!(
                "single-pass OCR extraction returned 0 frames, falling back to seek mode: {}",
                outcome.stderr_summary()
            );
        }
    }

    // Long-video fast-seek path (or fallback when single-pass returned 0 frames).
    let mut state = OcrScanState::new(sorted[0]);
    for (seq, &t) in sorted.iter().enumerate() {
        let img = if let Some((out_w, out_h)) = dims {
            let Ok(raw) = extract_video_frame_rgb24(path, t, out_w, out_h) else {
                continue;
            };
            let Some(rgb) = RgbImage::from_raw(out_w, out_h, raw) else {
                continue;
            };
            DynamicImage::ImageRgb8(rgb)
        } else {
            let Ok(jpeg) = extract_video_frame_jpeg(path, t, "compressed") else {
                continue;
            };
            let Ok(decoded) = image::load_from_memory(&jpeg) else {
                continue;
            };
            decoded
        };

        if state.process_image(seq, t, &img, ocr_engine, do_ocr, do_qr, &mut is_block_text) {
            break;
        }
    }

    state.into_result(sorted.len(), None, total_start)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_srt_strips_tags_and_deduplicates() {
        let srt = "1\n00:00:01,500 --> 00:00:03,000\n{\\an8}<i>加微信</i>领福利\n\n2\n00:00:03,000 --> 00:00:04,500\n加微信领福利\n\n3\n00:00:05,000 --> 00:00:06,256\n安全结尾";
        let cues = parse_srt_cues(srt);
        assert_eq!(cues.len(), 2);
        assert_eq!(cues[0].text, "加微信领福利");
        assert!((cues[0].start_secs - 1.5).abs() < 0.01);
        assert_eq!(cues[1].text, "安全结尾");
        assert!((cues[1].end_secs - 6.26).abs() < 1e-6);
    }

    #[test]
    fn sample_ocr_timestamps_merges_peaks_and_uniform_grid() {
        let ts = sample_ocr_timestamps(30.0, &[12.0, 12.1, 25.5], 6);
        assert!(ts.len() <= 6 && ts.len() >= 4);
        assert!(ts.windows(2).all(|w| w[0] < w[1]));
        assert!(ts.iter().any(|&t| (t - 12.0).abs() < 0.01));
        assert!(ts.iter().any(|&t| (t - 25.5).abs() < 0.01));
    }

    #[test]
    fn compute_scaled_dims_caps_and_keeps_even() {
        assert_eq!(compute_scaled_dims(1920, 1080, 1024), Some((1024, 576)));
        assert_eq!(compute_scaled_dims(1080, 1920, 1024), Some((576, 1024)));
        assert_eq!(compute_scaled_dims(641, 361, 1024), Some((640, 360)));
        assert_eq!(compute_scaled_dims(0, 1080, 1024), None);
    }

    #[test]
    fn select_expr_handles_multiple_timestamps() {
        let expr = build_select_timestamps_expr(&[0.0, 3.5, 12.25]);
        assert!(expr.contains("gte(t\\,0.000)*(isnan(prev_t)+lt(prev_t\\,0.000))"));
        assert!(expr.contains("gte(t\\,3.500)*(isnan(prev_t)+lt(prev_t\\,3.500))"));
        assert!(expr.contains("gte(t\\,12.250)*(isnan(prev_t)+lt(prev_t\\,12.250))"));
        assert_eq!(expr.matches('+').count(), 5);
    }

    #[test]
    fn real_ffmpeg_single_pass_and_multi_subtitles_roundtrip() {
        if ensure_ffmpeg().is_err() {
            return;
        }
        let dir = std::env::temp_dir().join(format!("nsfwrs_ffmpeg_test_{}", std::process::id()));
        let _ = std::fs::create_dir_all(&dir);
        let sub_en = dir.join("en.srt");
        let sub_zh = dir.join("zh.srt");
        let mkv = dir.join("sample.mkv");
        std::fs::write(&sub_en, "1\n00:00:00,200 --> 00:00:02,000\nhello world\n").unwrap();
        std::fs::write(&sub_zh, "1\n00:00:01,000 --> 00:00:03,000\n测试中文字幕\n").unwrap();

        let status = Command::new("ffmpeg")
            .args([
                "-y",
                "-v",
                "error",
                "-f",
                "lavfi",
                "-i",
                "testsrc=size=320x240:rate=10:duration=4",
                "-f",
                "lavfi",
                "-i",
                "sine=frequency=440:duration=4",
                "-i",
                sub_en.to_str().unwrap(),
                "-i",
                sub_zh.to_str().unwrap(),
                "-map",
                "0:v:0",
                "-map",
                "1:a:0",
                "-map",
                "2:s:0",
                "-map",
                "3:s:0",
                "-metadata:s:s:0",
                "language=eng",
                "-metadata:s:s:1",
                "language=chi",
                "-c:v",
                "libx264",
                "-pix_fmt",
                "yuv420p",
                "-c:a",
                "aac",
                "-c:s",
                "srt",
                mkv.to_str().unwrap(),
            ])
            .status()
            .expect("ffmpeg mux sample");
        assert!(status.success());

        let probe = probe_media(&mkv);
        assert!(probe.probed_via_ffprobe);
        assert!(probe.has_video && probe.has_audio);
        assert_eq!(probe.width, 320);
        assert_eq!(probe.height, 240);
        assert!(probe.duration >= 3.5);
        assert_eq!(probe.text_subtitle_streams().len(), 2);
        assert_eq!(probe.text_subtitle_streams()[0].language.as_deref(), Some("chi"));

        // Multi-track subtitles must capture BOTH track 1 (chi) and track 0 (eng).
        let subs = extract_soft_subtitles_with_probe(&mkv, &probe).unwrap().unwrap();
        assert!(subs.full_text.contains("测试中文字幕"));
        assert!(subs.full_text.contains("hello world"));

        // Single-pass raw RGB24 multi-frame scan across 4 distinct timestamps.
        let res = scan_video_multiframe_ocr_with_probe(
            &mkv,
            &probe,
            &[0.0, 1.0, 2.0, 3.0],
            None,
            false,
            true,
            |_| false,
        );
        assert_eq!(res.frames_requested, 4);
        assert_eq!(res.frames_scanned + res.frames_skipped_dup, 4);

        let jpeg = extract_video_frame_jpeg(&mkv, 1.5, "thumb_blur").unwrap();
        assert!(jpeg.starts_with(&[0xFF, 0xD8]));

        let _ = std::fs::remove_dir_all(&dir);
    }
}
