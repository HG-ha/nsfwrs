use std::io::Read;
use std::path::Path;
use std::process::{Command, ExitStatus, Stdio};
use std::sync::mpsc::{self, RecvTimeoutError};
use std::sync::OnceLock;
use std::thread;
use std::time::{Duration, Instant};

use crate::error::NsfwError;

const FFMPEG_DOWNLOAD: &str = "https://ffmpeg.org/download.html";
const MAX_STDERR_TAIL_BYTES: usize = 16 * 1024;
const MAX_STDERR_LINE_BYTES: usize = 4 * 1024;
const MAX_PROBE_STDOUT_BYTES: usize = 1024 * 1024;
const POLL_INTERVAL: Duration = Duration::from_millis(20);
const GRACE_EXIT_WINDOW: Duration = Duration::from_secs(2);

static FFMPEG_OK: OnceLock<bool> = OnceLock::new();
static FFPROBE_MISSING: OnceLock<bool> = OnceLock::new();

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SubtitleStreamInfo {
    /// Zero-based index among subtitle streams (`0:s:<sub_index>`).
    pub sub_index: usize,
    /// Global stream index inside the container (`0:<stream_index>`).
    pub stream_index: usize,
    pub codec_name: String,
    pub language: Option<String>,
    pub title: Option<String>,
}

impl SubtitleStreamInfo {
    /// True for text-based subtitle codecs that FFmpeg can convert directly to SRT.
    pub fn is_text_codec(&self) -> bool {
        matches!(
            self.codec_name.as_str(),
            "subrip"
                | "srt"
                | "ass"
                | "ssa"
                | "mov_text"
                | "webvtt"
                | "text"
                | "ttml"
                | "microdvd"
                | "subviewer"
                | "subviewer1"
                | "jacosub"
                | "realtext"
                | "sami"
                | "stl"
                | "mpl2"
                | "pjs"
                | "vplayer"
        )
    }

    /// Lower score sorts earlier (prefer Chinese, then English/undetermined, then others).
    pub fn language_priority(&self) -> u8 {
        match self
            .language
            .as_deref()
            .map(|s| s.to_ascii_lowercase())
            .as_deref()
        {
            Some("zh" | "chi" | "zho" | "cmn" | "zh-cn" | "zh-hans" | "zh-tw" | "zh-hant") => 0,
            Some("en" | "eng") => 1,
            None | Some("und" | "") => 2,
            _ => 3,
        }
    }
}

#[derive(Debug, Clone, Default)]
pub struct MediaProbe {
    /// True when metadata came from `ffprobe -of json` (negative stream checks are reliable).
    pub probed_via_ffprobe: bool,
    pub has_video: bool,
    pub has_audio: bool,
    pub audio_streams: usize,
    pub subtitle_streams: Vec<SubtitleStreamInfo>,
    pub fps: f64,
    pub duration: f64,
    pub total_frames: u64,
    /// Display width after accounting for ±90°/±270° rotation metadata.
    pub width: u32,
    /// Display height after accounting for ±90°/±270° rotation metadata.
    pub height: u32,
}

impl MediaProbe {
    /// Returns text subtitle streams sorted by language priority (Chinese first).
    pub fn text_subtitle_streams(&self) -> Vec<&SubtitleStreamInfo> {
        let mut out: Vec<&SubtitleStreamInfo> = self
            .subtitle_streams
            .iter()
            .filter(|s| s.is_text_codec())
            .collect();
        out.sort_by_key(|s| (s.language_priority(), s.sub_index));
        out
    }
}

#[derive(Debug, Clone)]
pub struct FfmpegRunOutcome {
    pub status: Option<ExitStatus>,
    pub timed_out: bool,
    pub stopped_early: bool,
    pub stderr_tail: String,
}

impl FfmpegRunOutcome {
    pub fn success(&self) -> bool {
        !self.timed_out && !self.stopped_early && self.status.is_some_and(|s| s.success())
    }

    pub fn stderr_summary(&self) -> &str {
        self.stderr_tail.trim()
    }
}

enum WatchSignal {
    FinishGracefully,
    KillNow,
}

/// Optional global override via `NSFWRS_FFMPEG_TIMEOUT_SECS` (clamped 5..=1800s).
pub fn ffmpeg_timeout(default_secs: u64) -> Duration {
    let secs = std::env::var("NSFWRS_FFMPEG_TIMEOUT_SECS")
        .ok()
        .and_then(|v| v.trim().parse::<u64>().ok())
        .map(|v| v.clamp(5, 1800))
        .unwrap_or(default_secs);
    Duration::from_secs(secs)
}

pub fn ffmpeg_required_error() -> NsfwError {
    NsfwError::VideoError(format!(
        "Video/audio processing requires ffmpeg on PATH. Download it from {} , install it, then retry.",
        FFMPEG_DOWNLOAD
    ))
}

pub fn map_ffmpeg_spawn_error(err: std::io::Error) -> NsfwError {
    if err.kind() == std::io::ErrorKind::NotFound {
        ffmpeg_required_error()
    } else {
        NsfwError::VideoError(format!(
            "Failed to run ffmpeg: {}. If it is not installed, download it from {}.",
            err, FFMPEG_DOWNLOAD
        ))
    }
}

/// Verify `ffmpeg` exists on PATH, caching success via `OnceLock` so it runs once per process.
pub fn ensure_ffmpeg() -> Result<(), NsfwError> {
    if FFMPEG_OK.get().copied() == Some(true) {
        return Ok(());
    }
    let mut cmd = Command::new("ffmpeg");
    cmd.args(["-hide_banner", "-nostdin", "-version"]);
    let (_, outcome) = run_command_bytes(cmd, Duration::from_secs(10), 64 * 1024)?;
    if outcome.success() {
        let _ = FFMPEG_OK.set(true);
        Ok(())
    } else if outcome.timed_out {
        Err(NsfwError::VideoError("ffmpeg -version timed out".into()))
    } else {
        Err(ffmpeg_required_error())
    }
}

/// Run a single `ffprobe` JSON pass (falling back to `ffmpeg -i` stderr) to discover
/// video dimensions (rotation-adjusted), fps, duration, audio streams, and subtitle streams.
pub fn probe_media(path: &Path) -> MediaProbe {
    if let Some(probe) = probe_ffprobe(path) {
        return probe;
    }
    probe_ffmpeg_stderr(path).unwrap_or_default()
}

fn probe_ffprobe(path: &Path) -> Option<MediaProbe> {
    if FFPROBE_MISSING.get().copied() == Some(true) {
        return None;
    }
    let mut cmd = Command::new("ffprobe");
    cmd.args([
        "-v",
        "error",
        "-show_entries",
        "stream=index,codec_type,codec_name,width,height,nb_frames,avg_frame_rate,r_frame_rate,duration:stream_tags=language,title,rotate:stream_side_data=rotation:format=duration",
        "-of",
        "json",
    ])
    .arg(path.as_os_str());

    let (stdout, outcome) = match run_command_bytes(
        cmd,
        Duration::from_secs(15),
        MAX_PROBE_STDOUT_BYTES,
    ) {
        Ok(res) => res,
        Err(NsfwError::VideoError(msg)) if msg.contains("requires ffmpeg") => {
            let _ = FFPROBE_MISSING.set(true);
            return None;
        }
        Err(_) => return None,
    };
    if !outcome.success() {
        return None;
    }
    parse_ffprobe_json(&stdout)
}

pub fn parse_ffprobe_json(bytes: &[u8]) -> Option<MediaProbe> {
    let json: serde_json::Value = serde_json::from_slice(bytes).ok()?;
    let streams = json.get("streams")?.as_array()?;
    let format_duration = json
        .get("format")
        .and_then(|f| f.get("duration"))
        .and_then(|v| v.as_str())
        .and_then(|s| s.parse::<f64>().ok())
        .filter(|v| v.is_finite() && *v > 0.0)
        .unwrap_or(0.0);

    let mut probe = MediaProbe {
        probed_via_ffprobe: true,
        duration: format_duration,
        ..MediaProbe::default()
    };
    let mut sub_index = 0usize;

    for stream in streams {
        let codec_type = stream
            .get("codec_type")
            .and_then(|v| v.as_str())
            .unwrap_or("");
        match codec_type {
            "video" => {
                // Skip attached cover art pictures (e.g. MP3/MP4 album art) if we already have a real video stream.
                let is_first = !probe.has_video;
                let codec_name = stream
                    .get("codec_name")
                    .and_then(|v| v.as_str())
                    .unwrap_or("");
                if !is_first && matches!(codec_name, "mjpeg" | "png") {
                    continue;
                }
                if is_first {
                    probe.has_video = true;
                    probe.fps = parse_rate(stream.get("avg_frame_rate").and_then(|v| v.as_str()))
                        .or_else(|| parse_rate(stream.get("r_frame_rate").and_then(|v| v.as_str())))
                        .unwrap_or(0.0);
                    if let Some(d) = stream
                        .get("duration")
                        .and_then(|v| v.as_str())
                        .and_then(|s| s.parse::<f64>().ok())
                        .filter(|v| v.is_finite() && *v > 0.0)
                    {
                        probe.duration = d;
                    }
                    probe.total_frames = stream
                        .get("nb_frames")
                        .and_then(|v| v.as_str())
                        .and_then(|s| s.parse::<u64>().ok())
                        .unwrap_or(0);

                    let mut w = stream
                        .get("width")
                        .and_then(|v| v.as_u64())
                        .unwrap_or(0) as u32;
                    let mut h = stream
                        .get("height")
                        .and_then(|v| v.as_u64())
                        .unwrap_or(0) as u32;
                    let rot = extract_rotation_deg(stream);
                    if is_quarter_turn(rot) {
                        std::mem::swap(&mut w, &mut h);
                    }
                    probe.width = w;
                    probe.height = h;
                }
            }
            "audio" => {
                probe.has_audio = true;
                probe.audio_streams += 1;
            }
            "subtitle" => {
                let codec_name = stream
                    .get("codec_name")
                    .and_then(|v| v.as_str())
                    .unwrap_or("")
                    .to_ascii_lowercase();
                let stream_index = stream
                    .get("index")
                    .and_then(|v| v.as_u64())
                    .unwrap_or(sub_index as u64) as usize;
                let tags = stream.get("tags");
                let language = tags
                    .and_then(|t| t.get("language"))
                    .and_then(|v| v.as_str())
                    .map(|s| s.trim().to_string())
                    .filter(|s| !s.is_empty());
                let title = tags
                    .and_then(|t| t.get("title"))
                    .and_then(|v| v.as_str())
                    .map(|s| s.trim().to_string())
                    .filter(|s| !s.is_empty());
                probe.subtitle_streams.push(SubtitleStreamInfo {
                    sub_index,
                    stream_index,
                    codec_name,
                    language,
                    title,
                });
                sub_index += 1;
            }
            _ => {}
        }
    }

    Some(probe)
}

fn extract_rotation_deg(stream: &serde_json::Value) -> i32 {
    if let Some(list) = stream.get("side_data_list").and_then(|v| v.as_array()) {
        for item in list {
            if let Some(r) = item.get("rotation").and_then(|v| v.as_f64()) {
                return r.round() as i32;
            }
        }
    }
    if let Some(r) = stream
        .get("tags")
        .and_then(|t| t.get("rotate"))
        .and_then(|v| v.as_str())
        .and_then(|s| s.parse::<f64>().ok())
    {
        return r.round() as i32;
    }
    0
}

fn is_quarter_turn(deg: i32) -> bool {
    matches!(deg.rem_euclid(180), 90)
}

fn probe_ffmpeg_stderr(path: &Path) -> Option<MediaProbe> {
    let mut cmd = Command::new("ffmpeg");
    cmd.args(["-hide_banner", "-nostdin", "-i"]).arg(path.as_os_str());
    let (_, outcome) = run_command_bytes(cmd, Duration::from_secs(15), 64 * 1024).ok()?;
    let text = &outcome.stderr_tail;
    let mut probe = MediaProbe::default();

    if let Some(idx) = text.find("Duration: ") {
        let rest = &text[idx + 10..];
        if let Some(end) = rest.find(',') {
            probe.duration = parse_ffmpeg_duration(&rest[..end]).unwrap_or(0.0);
        }
    }
    for line in text.lines() {
        let trimmed = line.trim();
        if trimmed.starts_with("Stream #") {
            if trimmed.contains(": Video:") && !probe.has_video {
                probe.has_video = true;
                for token in [" fps,", " fps ", " tbr,"] {
                    if let Some(idx) = trimmed.find(token) {
                        let before = &trimmed[..idx];
                        if let Some(space) = before.rfind(' ') {
                            if let Ok(v) = before[space + 1..].trim().parse::<f64>() {
                                probe.fps = v;
                                break;
                            }
                        }
                    }
                }
            } else if trimmed.contains(": Audio:") {
                probe.has_audio = true;
                probe.audio_streams += 1;
            } else if let Some(idx) = trimmed.find(": Subtitle:") {
                let codec = trimmed[idx + 11..]
                    .split(|c: char| c.is_whitespace() || c == ',' || c == '(')
                    .find(|s| !s.is_empty())
                    .unwrap_or("")
                    .to_ascii_lowercase();
                let sub_index = probe.subtitle_streams.len();
                probe.subtitle_streams.push(SubtitleStreamInfo {
                    sub_index,
                    stream_index: sub_index,
                    codec_name: codec,
                    language: None,
                    title: None,
                });
            }
        }
    }
    Some(probe)
}

fn parse_ffmpeg_duration(s: &str) -> Option<f64> {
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

pub fn parse_showinfo_pts(line: &str) -> Option<f64> {
    let idx = line.find("pts_time:")?;
    let rest = &line[idx + "pts_time:".len()..];
    let token = rest.split_whitespace().next()?;
    token.parse::<f64>().ok().filter(|v| v.is_finite())
}

pub fn read_full_frame(reader: &mut impl Read, buf: &mut [u8]) -> Result<bool, NsfwError> {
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

/// Execute an external media command while streaming `stdout`, draining `stderr` in a bounded
/// tail buffer (preventing pipe deadlocks), and enforcing a hard wall-clock timeout via a watchdog
/// thread that kills and reaps hung processes cross-platform.
///
/// The `consumer` closure returns `(value, stopped_early)`. Returning `stopped_early = true`
/// immediately terminates the subprocess; `false` gives it a short grace window to exit cleanly
/// so its true exit code and stderr diagnostics are preserved.
pub fn run_command_stream<F, R>(
    mut cmd: Command,
    timeout: Duration,
    mut on_stderr_line: Option<Box<dyn FnMut(&str) + Send>>,
    consumer: F,
) -> Result<(R, FfmpegRunOutcome), NsfwError>
where
    F: FnOnce(&mut std::process::ChildStdout) -> (R, bool),
{
    let mut child = cmd
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(map_ffmpeg_spawn_error)?;

    let mut stdout = child
        .stdout
        .take()
        .ok_or_else(|| NsfwError::VideoError("failed to open subprocess stdout pipe".into()))?;
    let mut stderr = child
        .stderr
        .take()
        .ok_or_else(|| NsfwError::VideoError("failed to open subprocess stderr pipe".into()))?;

    let stderr_handle = thread::spawn(move || {
        let mut tail: Vec<u8> = Vec::new();
        let mut head: Vec<u8> = Vec::new();
        let mut line_buf: Vec<u8> = Vec::new();
        let mut chunk = [0u8; 4096];
        loop {
            match stderr.read(&mut chunk) {
                Ok(0) => break,
                Ok(n) => {
                    let slice = &chunk[..n];
                    if head.len() < 4096 {
                        let take = (4096 - head.len()).min(slice.len());
                        head.extend_from_slice(&slice[..take]);
                    }
                    tail.extend_from_slice(slice);
                    if tail.len() > MAX_STDERR_TAIL_BYTES * 2 {
                        let drop_n = tail.len() - MAX_STDERR_TAIL_BYTES;
                        tail.drain(..drop_n);
                    }
                    if let Some(ref mut cb) = on_stderr_line {
                        for &b in slice {
                            if b == b'\n' || b == b'\r' {
                                if !line_buf.is_empty() {
                                    let text = String::from_utf8_lossy(&line_buf);
                                    cb(&text);
                                    line_buf.clear();
                                }
                            } else if line_buf.len() < MAX_STDERR_LINE_BYTES {
                                line_buf.push(b);
                            }
                        }
                    }
                }
                Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
                Err(_) => break,
            }
        }
        if let Some(ref mut cb) = on_stderr_line {
            if !line_buf.is_empty() {
                let text = String::from_utf8_lossy(&line_buf);
                cb(&text);
            }
        }
        if tail.len() > MAX_STDERR_TAIL_BYTES {
            let mut drop_n = tail.len() - MAX_STDERR_TAIL_BYTES;
            // Advance to a UTF-8 char boundary so slicing doesn't produce leading replacement chars.
            while drop_n < tail.len() && (tail[drop_n] & 0xC0) == 0x80 {
                drop_n += 1;
            }
            tail.drain(..drop_n);
            // Keep initial stderr header lines (e.g. `Duration:` / `Stream #` in fallback probe).
            let mut combined = String::from_utf8_lossy(&head).into_owned();
            combined.push_str("\n...\n");
            combined.push_str(&String::from_utf8_lossy(&tail));
            combined
        } else {
            String::from_utf8_lossy(&tail).into_owned()
        }
    });

    let deadline = Instant::now() + timeout;
    let (sig_tx, sig_rx) = mpsc::channel::<WatchSignal>();
    let wait_handle = thread::spawn(move || -> (Option<ExitStatus>, bool, bool) {
        let mut grace_deadline: Option<Instant> = None;
        loop {
            match child.try_wait() {
                Ok(Some(status)) => return (Some(status), false, false),
                Ok(None) => {}
                Err(_) => return (None, false, false),
            }
            let active_deadline = grace_deadline.unwrap_or(deadline);
            let now = Instant::now();
            if now >= active_deadline {
                let _ = child.kill();
                let st = child.wait().ok();
                return (st, true, false);
            }
            let wait_for = (active_deadline - now).min(POLL_INTERVAL);
            match sig_rx.recv_timeout(wait_for) {
                Ok(WatchSignal::KillNow) => {
                    if let Ok(Some(status)) = child.try_wait() {
                        return (Some(status), false, false);
                    }
                    let _ = child.kill();
                    let st = child.wait().ok();
                    return (st, false, true);
                }
                Ok(WatchSignal::FinishGracefully) => {
                    grace_deadline = Some(deadline.min(Instant::now() + GRACE_EXIT_WINDOW));
                }
                Err(RecvTimeoutError::Disconnected) => {
                    // Only kill on unexpected sender drop before FinishGracefully was sent.
                    if grace_deadline.is_none() {
                        if let Ok(Some(status)) = child.try_wait() {
                            return (Some(status), false, false);
                        }
                        let _ = child.kill();
                        let st = child.wait().ok();
                        return (st, false, true);
                    }
                    // Already in graceful exit window: keep polling until child exits or grace_deadline expires.
                    thread::sleep(wait_for);
                }
                Err(RecvTimeoutError::Timeout) => {}
            }
        }
    });

    let (value, stopped_early) = consumer(&mut stdout);
    drop(stdout);

    let signal = if stopped_early {
        WatchSignal::KillNow
    } else {
        WatchSignal::FinishGracefully
    };
    let _ = sig_tx.send(signal);

    let (status, timed_out, killed_early) = wait_handle.join().unwrap_or((None, false, false));
    drop(sig_tx);
    let stderr_tail = stderr_handle.join().unwrap_or_default();

    Ok((
        value,
        FfmpegRunOutcome {
            status,
            timed_out,
            stopped_early: stopped_early || killed_early,
            stderr_tail,
        },
    ))
}

/// Execute a media command and collect up to `max_stdout_bytes` of stdout with a hard timeout.
pub fn run_command_bytes(
    cmd: Command,
    timeout: Duration,
    max_stdout_bytes: usize,
) -> Result<(Vec<u8>, FfmpegRunOutcome), NsfwError> {
    let (res, outcome) = run_command_stream(cmd, timeout, None, |stdout| {
        let mut out = Vec::new();
        let mut chunk = [0u8; 32 * 1024];
        loop {
            match stdout.read(&mut chunk) {
                Ok(0) => return (Ok(out), false),
                Ok(n) => {
                    if out.len().saturating_add(n) > max_stdout_bytes {
                        return (
                            Err(NsfwError::VideoError(format!(
                                "ffmpeg output exceeded limit of {} bytes",
                                max_stdout_bytes
                            ))),
                            true,
                        );
                    }
                    out.extend_from_slice(&chunk[..n]);
                }
                Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
                Err(e) => {
                    return (
                        Err(NsfwError::VideoError(format!(
                            "ffmpeg pipe read failed: {}",
                            e
                        ))),
                        true,
                    );
                }
            }
        }
    })?;
    if outcome.timed_out {
        return Err(NsfwError::VideoError(format!(
            "ffmpeg command timed out after {:.1}s",
            timeout.as_secs_f64()
        )));
    }
    let bytes = res?;
    Ok((bytes, outcome))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_ffprobe_json_handles_rotation_audio_and_multi_subtitles() {
        let raw = r#"{
            "streams": [
                {
                    "index": 0,
                    "codec_type": "video",
                    "codec_name": "h264",
                    "width": 1920,
                    "height": 1080,
                    "avg_frame_rate": "30000/1001",
                    "nb_frames": "900",
                    "side_data_list": [{ "rotation": -90 }]
                },
                {
                    "index": 1,
                    "codec_type": "audio",
                    "codec_name": "aac"
                },
                {
                    "index": 2,
                    "codec_type": "subtitle",
                    "codec_name": "hdmv_pgs_subtitle",
                    "tags": { "language": "eng" }
                },
                {
                    "index": 3,
                    "codec_type": "subtitle",
                    "codec_name": "subrip",
                    "tags": { "language": "eng", "title": "English" }
                },
                {
                    "index": 4,
                    "codec_type": "subtitle",
                    "codec_name": "ass",
                    "tags": { "language": "chi", "title": "简体中文" }
                }
            ],
            "format": { "duration": "30.03" }
        }"#;
        let probe = parse_ffprobe_json(raw.as_bytes()).expect("should parse");
        assert!(probe.probed_via_ffprobe);
        assert!(probe.has_video);
        assert!(probe.has_audio);
        assert_eq!(probe.audio_streams, 1);
        assert_eq!(probe.width, 1080);
        assert_eq!(probe.height, 1920);
        assert_eq!(probe.total_frames, 900);
        assert!((probe.duration - 30.03).abs() < 1e-4);
        assert!((probe.fps - (30000.0 / 1001.0)).abs() < 1e-3);
        assert_eq!(probe.subtitle_streams.len(), 3);
        let text_subs = probe.text_subtitle_streams();
        assert_eq!(text_subs.len(), 2);
        // Chinese subtitle stream sorted first with exact subtitle-relative index 0:s:2
        assert_eq!(text_subs[0].sub_index, 2);
        assert_eq!(text_subs[0].language.as_deref(), Some("chi"));
        assert_eq!(text_subs[1].sub_index, 1);
        assert_eq!(text_subs[1].language.as_deref(), Some("eng"));
    }

    #[test]
    fn parse_ffprobe_json_handles_legacy_rotate_tag_and_no_audio() {
        let raw = r#"{
            "streams": [
                {
                    "index": 0,
                    "codec_type": "video",
                    "codec_name": "hevc",
                    "width": 1280,
                    "height": 720,
                    "r_frame_rate": "25/1",
                    "tags": { "rotate": "90" }
                }
            ],
            "format": { "duration": "12.5" }
        }"#;
        let probe = parse_ffprobe_json(raw.as_bytes()).expect("should parse");
        assert!(!probe.has_audio);
        assert_eq!(probe.width, 720);
        assert_eq!(probe.height, 1280);
        assert!((probe.fps - 25.0).abs() < 1e-4);
        assert!(probe.subtitle_streams.is_empty());
    }

    #[test]
    fn parse_showinfo_extracts_pts() {
        let line = "[Parsed_showinfo_2 @ 0xabc] n:   3 pts:  45000 pts_time:1.5     duration:  1000";
        assert_eq!(parse_showinfo_pts(line), Some(1.5));
    }

    #[cfg(unix)]
    #[test]
    fn timeout_kills_slow_process() {
        let mut cmd = Command::new("sh");
        cmd.args(["-c", "sleep 5"]);
        let start = Instant::now();
        let err = run_command_bytes(cmd, Duration::from_millis(120), 1024).unwrap_err();
        assert!(err.to_string().contains("timed out"));
        assert!(start.elapsed() < Duration::from_secs(2));
    }

    #[cfg(unix)]
    #[test]
    fn graceful_finish_preserves_exit_status_after_stdout_close() {
        // Simulates ffmpeg finishing stdout slightly before flushing stderr and exiting 0.
        let mut cmd = Command::new("sh");
        cmd.args(["-c", "printf ok; exec >&-; sleep 0.08; exit 0"]);
        let (bytes, outcome) = run_command_bytes(cmd, Duration::from_secs(2), 1024).unwrap();
        assert_eq!(bytes, b"ok");
        assert!(outcome.success(), "expected clean exit, got {:?}", outcome);
        assert!(!outcome.stopped_early);
        assert!(!outcome.timed_out);
    }
}
