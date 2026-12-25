use std::io::Cursor;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Duration;

use image::codecs::jpeg::JpegEncoder;
use image::imageops::FilterType;
use nsfwrs::{is_offline_mode, now_unix_secs};
use sha2::{Digest, Sha256};

use crate::l2::is_local_or_private_url;

#[derive(Clone)]
pub struct S3Config {
    pub endpoint: String,
    pub bucket: String,
    pub region: String,
    pub access_key: String,
    pub secret_key: String,
    pub prefix: String,
    pub client: reqwest::Client,
}

#[derive(Clone)]
pub struct EvidenceStore {
    local_dir: PathBuf,
    s3: Option<S3Config>,
}

pub struct S3Params {
    pub endpoint: String,
    pub bucket: String,
    pub region: String,
    pub access_key: String,
    pub secret_key: String,
    pub prefix: String,
}

impl EvidenceStore {
    pub fn from_params(local_dir: PathBuf, s3_params: Option<S3Params>) -> Result<Self, String> {
        let s3 = match s3_params {
            Some(p) => {
                let endpoint = p.endpoint.trim().trim_end_matches('/').to_string();
                let bucket = p.bucket.trim().to_string();
                if endpoint.is_empty() || bucket.is_empty() {
                    return Err("对象存储 Endpoint 和 Bucket 不能为空".into());
                }
                if is_offline_mode() && !is_local_or_private_url(&endpoint) {
                    return Err(format!(
                        "NSFWRS_OFFLINE=1 阻止公网对象存储 Endpoint: {}（仅允许本机/内网 RustFS/MinIO）",
                        endpoint
                    ));
                }
                let client = reqwest::Client::builder()
                    .redirect(reqwest::redirect::Policy::none())
                    .timeout(Duration::from_secs(15))
                    .build()
                    .map_err(|e| format!("Failed to create S3 HTTP client: {}", e))?;
                Some(S3Config {
                    endpoint,
                    bucket,
                    region: if p.region.trim().is_empty() {
                        "us-east-1".into()
                    } else {
                        p.region.trim().to_string()
                    },
                    access_key: p.access_key.trim().to_string(),
                    secret_key: p.secret_key.trim().to_string(),
                    prefix: p.prefix.trim().trim_matches('/').to_string(),
                    client,
                })
            }
            None => None,
        };
        Ok(Self { local_dir, s3 })
    }

    pub fn backend_name(&self) -> &'static str {
        if self.s3.is_some() {
            "s3"
        } else {
            "local"
        }
    }

    pub fn local_dir(&self) -> &Path {
        &self.local_dir
    }

    pub fn s3_endpoint(&self) -> Option<&str> {
        self.s3.as_ref().map(|s| s.endpoint.as_str())
    }

    pub async fn put_bytes(&self, object_key: &str, bytes: Vec<u8>, content_type: &str) -> Result<String, String> {
        if let Some(ref s3) = self.s3 {
            let full_key = join_s3_key(&s3.prefix, object_key);
            s3_request(s3, "PUT", &full_key, Some(content_type), &bytes).await?;
            Ok("s3".into())
        } else {
            let path = self.safe_local_path(object_key)?;
            if let Some(parent) = path.parent() {
                tokio::fs::create_dir_all(parent)
                    .await
                    .map_err(|e| e.to_string())?;
            }
            tokio::fs::write(&path, &bytes)
                .await
                .map_err(|e| e.to_string())?;
            Ok("local".into())
        }
    }

    pub async fn get_bytes(&self, backend: &str, object_key: &str) -> Result<Vec<u8>, String> {
        if backend == "s3" {
            let s3 = self
                .s3
                .as_ref()
                .ok_or_else(|| "S3 backend not configured".to_string())?;
            let full_key = join_s3_key(&s3.prefix, object_key);
            s3_request(s3, "GET", &full_key, None, &[]).await
        } else {
            let path = self.safe_local_path(object_key)?;
            tokio::fs::read(&path).await.map_err(|e| e.to_string())
        }
    }

    pub async fn delete_object(&self, backend: &str, object_key: &str) -> Result<(), String> {
        if backend == "s3" {
            if let Some(ref s3) = self.s3 {
                let full_key = join_s3_key(&s3.prefix, object_key);
                let _ = s3_request(s3, "DELETE", &full_key, None, &[]).await?;
            }
            Ok(())
        } else {
            let path = self.safe_local_path(object_key)?;
            let _ = tokio::fs::remove_file(&path).await;
            Ok(())
        }
    }

    fn safe_local_path(&self, object_key: &str) -> Result<PathBuf, String> {
        if object_key.contains("..") || object_key.starts_with('/') {
            return Err("invalid object_key".into());
        }
        Ok(self.local_dir.join(object_key))
    }
}

pub fn make_object_key(project_slug: &str, sha256: &str, audit_id: i64) -> String {
    let day = now_unix_secs() / 86_400;
    let short = &sha256[..sha256.len().min(12)];
    format!("d{}/{}/{}_{}.jpg", day, project_slug, short, audit_id)
}

pub fn encode_evidence_jpeg_from_image(img: &image::DynamicImage, mode: &str) -> Result<Vec<u8>, String> {
    let (max_edge, quality) = match mode {
        "compressed" => (1024u32, 82u8),
        "thumb_blur" => (320u32, 72u8),
        _ => return Err("evidence mode disabled".into()),
    };
    let resized = if img.width().max(img.height()) > max_edge {
        img.resize(max_edge, max_edge, FilterType::Triangle)
    } else {
        img.clone()
    };
    let rgb = resized.to_rgb8();
    let mut out = Vec::new();
    let mut enc = JpegEncoder::new_with_quality(Cursor::new(&mut out), quality);
    enc.encode(
        rgb.as_raw(),
        rgb.width(),
        rgb.height(),
        image::ExtendedColorType::Rgb8,
    )
    .map_err(|e| e.to_string())?;
    Ok(out)
}

pub fn encode_evidence_jpeg(raw_bytes: &[u8], mode: &str) -> Result<Vec<u8>, String> {
    match mode {
        "compressed" | "thumb_blur" => {}
        _ => return Err("evidence mode disabled".into()),
    }
    let img = image::load_from_memory(raw_bytes).map_err(|e| e.to_string())?;
    encode_evidence_jpeg_from_image(&img, mode)
}

/// Extract a single compressed peak-risk frame from a video file using ffmpeg (never saves the raw video).
pub fn extract_video_frame_jpeg(video_path: &Path, time_secs: f64, mode: &str) -> Result<Vec<u8>, String> {
    let (max_edge, qv) = match mode {
        "compressed" => (1024u32, "4"),
        "thumb_blur" => (320u32, "6"),
        _ => return Err("evidence mode disabled".into()),
    };
    nsfwrs::ensure_ffmpeg().map_err(|e| e.to_string())?;
    let ts = format!("{:.3}", time_secs.max(0.0));
    let scale = format!("scale='min({},iw)':-2", max_edge);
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
        "-q:v",
        qv,
        "-f",
        "image2pipe",
        "-vcodec",
        "mjpeg",
        "pipe:1",
    ]);
    let (stdout, outcome) = nsfwrs::run_command_bytes(
        cmd,
        nsfwrs::ffmpeg_timeout(30),
        16 * 1024 * 1024,
    )
    .map_err(|e| format!("ffmpeg error: {}", e))?;
    if !outcome.success() || stdout.is_empty() {
        let err = outcome.stderr_summary();
        return Err(if err.is_empty() {
            "failed to extract peak frame".into()
        } else {
            format!("failed to extract peak frame: {}", err)
        });
    }
    Ok(stdout)
}

pub fn evidence_ttl_secs_ex(decision: &str, retention_days: u64, pass_retention_days: u64) -> u64 {
    let days = match decision {
        "pass" => retention_days.min(pass_retention_days.max(1)),
        "review" => retention_days.min(30),
        _ => retention_days,
    };
    days.saturating_mul(86_400)
}

#[allow(dead_code)]
pub fn evidence_ttl_secs(decision: &str, retention_days: u64) -> u64 {
    evidence_ttl_secs_ex(decision, retention_days, 30)
}

fn join_s3_key(prefix: &str, key: &str) -> String {
    if prefix.is_empty() {
        key.to_string()
    } else {
        format!("{}/{}", prefix, key.trim_start_matches('/'))
    }
}

/// Minimal path-style AWS Signature Version 4 request (works with MinIO, AWS S3, and Aliyun OSS S3-compat endpoints).
async fn s3_request(
    s3: &S3Config,
    method: &str,
    full_key: &str,
    content_type: Option<&str>,
    body: &[u8],
) -> Result<Vec<u8>, String> {
    let url_str = format!("{}/{}/{}", s3.endpoint, s3.bucket, full_key);
    let parsed = reqwest::Url::parse(&url_str).map_err(|e| e.to_string())?;
    let host = match parsed.port() {
        Some(p) => format!("{}:{}", parsed.host_str().unwrap_or(""), p),
        None => parsed.host_str().unwrap_or("").to_string(),
    };
    let canonical_uri = parsed.path();
    let payload_hash = sha256_hex_raw(body);
    let (amz_date, date_stamp) = utc_amz_timestamps(now_unix_secs());

    let canonical_headers = format!(
        "host:{}\nx-amz-content-sha256:{}\nx-amz-date:{}\n",
        host, payload_hash, amz_date
    );
    let signed_headers = "host;x-amz-content-sha256;x-amz-date";
    let canonical_request = format!(
        "{}\n{}\n\n{}\n{}\n{}",
        method, canonical_uri, canonical_headers, signed_headers, payload_hash
    );

    let scope = format!("{}/{}/s3/aws4_request", date_stamp, s3.region);
    let string_to_sign = format!(
        "AWS4-HMAC-SHA256\n{}\n{}\n{}",
        amz_date,
        scope,
        sha256_hex_raw(canonical_request.as_bytes())
    );

    let k_date = hmac_sha256(format!("AWS4{}", s3.secret_key).as_bytes(), date_stamp.as_bytes());
    let k_region = hmac_sha256(&k_date, s3.region.as_bytes());
    let k_service = hmac_sha256(&k_region, b"s3");
    let k_signing = hmac_sha256(&k_service, b"aws4_request");
    let signature = hex_encode(&hmac_sha256(&k_signing, string_to_sign.as_bytes()));

    let auth_header = format!(
        "AWS4-HMAC-SHA256 Credential={}/{}, SignedHeaders={}, Signature={}",
        s3.access_key, scope, signed_headers, signature
    );

    let http_method = reqwest::Method::from_bytes(method.as_bytes()).map_err(|e| e.to_string())?;
    let mut req = s3
        .client
        .request(http_method, &url_str)
        .header("x-amz-date", &amz_date)
        .header("x-amz-content-sha256", &payload_hash)
        .header("Authorization", auth_header);
    if let Some(ct) = content_type {
        req = req.header("Content-Type", ct);
    }
    if !body.is_empty() {
        req = req.body(body.to_vec());
    }

    let resp = req.send().await.map_err(|e| format!("S3 {} error: {}", method, e))?;
    if !resp.status().is_success() {
        return Err(format!("S3 {} HTTP {}", method, resp.status()));
    }
    if method == "GET" {
        crate::l2::read_response_limited(resp, 32 * 1024 * 1024).await
    } else {
        Ok(Vec::new())
    }
}

/// Pure-Rust RFC 2104 HMAC-SHA256 (avoids digest crate version conflicts).
pub fn hmac_sha256(key: &[u8], msg: &[u8]) -> [u8; 32] {
    const BLOCK: usize = 64;
    let mut k_block = [0u8; BLOCK];
    if key.len() > BLOCK {
        let h = Sha256::digest(key);
        k_block[..32].copy_from_slice(&h);
    } else {
        k_block[..key.len()].copy_from_slice(key);
    }
    let mut ipad = [0x36u8; BLOCK];
    let mut opad = [0x5cu8; BLOCK];
    for i in 0..BLOCK {
        ipad[i] ^= k_block[i];
        opad[i] ^= k_block[i];
    }
    let mut inner = Sha256::new();
    inner.update(ipad);
    inner.update(msg);
    let inner_hash = inner.finalize();

    let mut outer = Sha256::new();
    outer.update(opad);
    outer.update(inner_hash);
    let out = outer.finalize();
    let mut arr = [0u8; 32];
    arr.copy_from_slice(&out);
    arr
}

fn sha256_hex_raw(data: &[u8]) -> String {
    hex_encode(&Sha256::digest(data))
}

fn hex_encode(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(bytes.len() * 2);
    for b in bytes {
        use std::fmt::Write;
        let _ = write!(&mut out, "{:02x}", b);
    }
    out
}

/// Convert unix epoch seconds to `(YYYYMMDDTHHMMSSZ, YYYYMMDD)` (Howard Hinnant civil-from-days).
fn utc_amz_timestamps(secs: i64) -> (String, String) {
    let days = secs.div_euclid(86_400);
    let sod = secs.rem_euclid(86_400);
    let hh = sod / 3600;
    let mm = (sod % 3600) / 60;
    let ss = sod % 60;

    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = (z - era * 146_097) as u64;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = (yoe as i64) + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = if m <= 2 { y + 1 } else { y };

    let date = format!("{:04}{:02}{:02}", y, m, d);
    let full = format!("{}T{:02}{:02}{:02}Z", date, hh, mm, ss);
    (full, date)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hmac_sha256_matches_rfc4231_case2() {
        let mac = hmac_sha256(b"Jefe", b"what do ya want for nothing?");
        assert_eq!(
            hex_encode(&mac),
            "5bdcc146bf60754e6a042426089575c75a003f089d2739839dec58b964ec3843"
        );
        let (full, date) = utc_amz_timestamps(0);
        assert_eq!(date, "19700101");
        assert_eq!(full, "19700101T000000Z");
    }
}
