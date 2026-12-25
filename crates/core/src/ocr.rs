use std::collections::VecDeque;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::Instant;

use image::imageops::FilterType;
use image::DynamicImage;
use ndarray::Array4;
use ort::session::builder::GraphOptimizationLevel;
use ort::session::Session;
use ort::value::{Tensor, ValueType};
use serde::{Deserialize, Serialize};

use crate::detector::{ensure_ort, execution_providers_ex};
use crate::error::NsfwError;
use crate::model_config::Device;

const DET_DEFAULT_MAX_SIDE: u32 = 768;
const DET_ALIGN: u32 = 64;
const DET_THRESH: f32 = 0.30;
const DET_BOX_THRESH: f32 = 0.55;
const DET_UNCLIP_RATIO: f32 = 1.5;
const DET_MIN_BOX_SIZE: u32 = 4;
const DET_MAX_BOXES: usize = 48;

const REC_HEIGHT: u32 = 48;
const REC_MAX_WIDTH: u32 = 1280;
const REC_MIN_SCORE: f32 = 0.50;
const REC_BATCH_SIZE: usize = 8;
const REC_WIDTH_BUCKETS: [u32; 8] = [64, 128, 256, 384, 512, 768, 1024, 1280];

fn det_max_side() -> u32 {
    std::env::var("NSFWRS_OCR_DET_MAX_SIDE")
        .ok()
        .and_then(|v| v.trim().parse::<u32>().ok())
        .map(|v| v.clamp(320, 1920))
        .unwrap_or(DET_DEFAULT_MAX_SIDE)
}

fn align_up_det(v: f32) -> u32 {
    let aligned = ((v / DET_ALIGN as f32).round() as u32).max(1) * DET_ALIGN;
    aligned.max(DET_ALIGN)
}

fn bucket_rec_width(w: u32) -> u32 {
    REC_WIDTH_BUCKETS
        .iter()
        .copied()
        .find(|&b| b >= w)
        .unwrap_or(REC_MAX_WIDTH)
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct OcrTextBox {
    pub text: String,
    pub score: f32,
    pub bbox: [u32; 4], // [x1, y1, x2, y2] in original image pixels
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct ImageScanResult {
    pub ocr_enabled: bool,
    pub qr_enabled: bool,
    pub ocr_texts: Vec<OcrTextBox>,
    pub ocr_full_text: String,
    pub qr_contents: Vec<String>,
    pub combined_text: String,
    pub scan_ms: f64,
}

/// Offline QR + PP-OCRv5 (det + rec) scanner reusing `ort` execution providers.
pub struct OcrEngine {
    det_session: Mutex<Session>,
    rec_session: Mutex<Session>,
    rec_dynamic_batch: bool,
    det_max_side: u32,
    dict: Vec<String>,
    model_dir: PathBuf,
    providers: Vec<String>,
}

impl OcrEngine {
    /// Load `det.onnx`, `rec.onnx`, and `rec_dict.txt` from `model_dir`.
    pub fn load(model_dir: impl AsRef<Path>, device: &Device) -> Result<Self, NsfwError> {
        let dir = model_dir.as_ref().to_path_buf();
        let det_path = dir.join("det.onnx");
        let rec_path = dir.join("rec.onnx");
        let dict_path = dir.join("rec_dict.txt");

        for (label, p) in [
            ("det.onnx", &det_path),
            ("rec.onnx", &rec_path),
            ("rec_dict.txt", &dict_path),
        ] {
            if !p.is_file() {
                return Err(NsfwError::ModelNotFound(format!(
                    "OCR {} not found at {:?}",
                    label, p
                )));
            }
        }

        let dict_raw = std::fs::read_to_string(&dict_path)
            .map_err(|e| NsfwError::ConfigError(format!("Failed to read rec_dict.txt: {}", e)))?;
        let mut dict: Vec<String> = dict_raw.split('\n').map(|s| s.trim_end_matches('\r').to_string()).collect();
        while dict.last().is_some_and(|s| s.is_empty()) {
            dict.pop();
        }
        if dict.is_empty() {
            return Err(NsfwError::ConfigError("OCR rec_dict.txt is empty".into()));
        }

        let cpu_count = std::thread::available_parallelism()
            .map(|n| n.get())
            .unwrap_or(2);
        let intra = (cpu_count / 2).clamp(1, 8);
        let env = ensure_ort()?;
        // Dynamic OCR shapes thrash `SameAsRequested` CUDA arenas; use `NextPowerOfTwo` for buffer reuse.
        let (eps, providers) = execution_providers_ex(device, true);

        let build_session = |path: &Path| -> Result<Session, NsfwError> {
            let mut b = Session::builder(env).map_err(|e| NsfwError::OrtError(e.to_string()))?;
            b = b
                .with_optimization_level(GraphOptimizationLevel::All)
                .map_err(|e| NsfwError::OrtError(e.to_string()))?
                .with_intra_threads(intra)
                .map_err(|e| NsfwError::OrtError(e.to_string()))?
                .with_inter_threads(1)
                .map_err(|e| NsfwError::OrtError(e.to_string()))?;
            if !eps.is_empty() {
                b = b
                    .with_execution_providers(eps.clone())
                    .map_err(|e| NsfwError::OrtError(e.to_string()))?;
            }
            b.commit_from_file(path)
                .map_err(|e| NsfwError::OrtError(e.to_string()))
        };

        let det_session = build_session(&det_path)?;
        let rec_session = build_session(&rec_path)?;
        let rec_dynamic_batch = rec_session
            .inputs()
            .first()
            .and_then(|inp| match inp.dtype() {
                ValueType::Tensor { shape, .. } if shape.len() == 4 => Some(shape[0] <= 0),
                _ => None,
            })
            .unwrap_or(false);

        Ok(Self {
            det_session: Mutex::new(det_session),
            rec_session: Mutex::new(rec_session),
            rec_dynamic_batch,
            det_max_side: det_max_side(),
            dict,
            model_dir: dir,
            providers,
        })
    }

    /// Run dummy det + rec passes so first real image avoids cold CUDA/cuDNN initialization spikes.
    pub fn warmup(&self) -> Result<f64, NsfwError> {
        let start = Instant::now();
        let det_w = align_up_det(self.det_max_side as f32) as usize;
        let det_h = align_up_det(self.det_max_side as f32 * 0.75) as usize;
        {
            let input = Array4::<f32>::zeros((1, 3, det_h, det_w));
            let tensor = Tensor::from_array(input).map_err(|e| NsfwError::OrtError(e.to_string()))?;
            let mut det = self.det_session.lock().unwrap_or_else(|e| e.into_inner());
            let _ = det
                .run(ort::inputs![tensor])
                .map_err(|e| NsfwError::OrtError(e.to_string()))?;
        }
        {
            let input = Array4::<f32>::zeros((1, 3, REC_HEIGHT as usize, 256));
            let tensor = Tensor::from_array(input).map_err(|e| NsfwError::OrtError(e.to_string()))?;
            let mut rec = self.rec_session.lock().unwrap_or_else(|e| e.into_inner());
            let _ = rec
                .run(ort::inputs![tensor])
                .map_err(|e| NsfwError::OrtError(e.to_string()))?;
        }
        Ok((start.elapsed().as_secs_f64() * 1000.0 * 100.0).round() / 100.0)
    }

    pub fn model_dir(&self) -> &Path {
        &self.model_dir
    }

    pub fn providers(&self) -> &[String] {
        &self.providers
    }

    pub fn dict_len(&self) -> usize {
        self.dict.len()
    }

    /// Run PP-OCRv5 text detection and recognition on an image.
    pub fn recognize(&self, img: &DynamicImage) -> Result<Vec<OcrTextBox>, NsfwError> {
        let orig_w = img.width();
        let orig_h = img.height();
        if orig_w < 8 || orig_h < 8 {
            return Ok(Vec::new());
        }

        let boxes = self.detect_boxes(img)?;
        if boxes.is_empty() {
            return Ok(Vec::new());
        }

        let mut prepared: Vec<(usize, [u32; 4], u32, u32, image::RgbImage)> = Vec::new();
        for (orig_idx, bbox) in boxes.into_iter().enumerate() {
            let [x1, y1, x2, y2] = bbox;
            let cw = x2.saturating_sub(x1);
            let ch = y2.saturating_sub(y1);
            if cw < DET_MIN_BOX_SIZE || ch < DET_MIN_BOX_SIZE {
                continue;
            }
            let target_w = ((cw as f32 * REC_HEIGHT as f32 / ch as f32).ceil() as u32)
                .clamp(16, REC_MAX_WIDTH);
            let bucket_w = bucket_rec_width(target_w);
            let resized = img
                .crop_imm(x1, y1, cw, ch)
                .resize_exact(target_w, REC_HEIGHT, FilterType::Triangle)
                .to_rgb8();
            prepared.push((orig_idx, bbox, target_w, bucket_w, resized));
        }
        if prepared.is_empty() {
            return Ok(Vec::new());
        }

        // Group crops by fixed width bucket to minimize padding and reuse CUDA kernels.
        prepared.sort_by_key(|item| (item.3, item.2, item.0));
        let max_batch = if self.rec_dynamic_batch { REC_BATCH_SIZE } else { 1 };
        let mut decoded: Vec<(usize, OcrTextBox)> = Vec::with_capacity(prepared.len());

        let mut rec_session = self
            .rec_session
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let mut idx = 0usize;
        while idx < prepared.len() {
            let bucket_w = prepared[idx].3;
            let mut end = idx + 1;
            while end < prepared.len() && end - idx < max_batch && prepared[end].3 == bucket_w {
                end += 1;
            }
            let chunk = &prepared[idx..end];
            let outs = self.recognize_bucket_locked(&mut rec_session, bucket_w as usize, chunk)?;
            for ((orig_idx, bbox, _, _, _), (text, score)) in chunk.iter().zip(outs) {
                let trimmed = text.trim().to_string();
                if !trimmed.is_empty() && score >= REC_MIN_SCORE {
                    decoded.push((
                        *orig_idx,
                        OcrTextBox {
                            text: trimmed,
                            score: (score * 1000.0).round() / 1000.0,
                            bbox: *bbox,
                        },
                    ));
                }
            }
            idx = end;
        }
        drop(rec_session);

        decoded.sort_by_key(|(orig_idx, _)| *orig_idx);
        Ok(decoded.into_iter().map(|(_, b)| b).collect())
    }

    fn detect_boxes(&self, img: &DynamicImage) -> Result<Vec<[u32; 4]>, NsfwError> {
        let orig_w = img.width();
        let orig_h = img.height();
        let max_side = orig_w.max(orig_h);
        let scale = if max_side > self.det_max_side {
            self.det_max_side as f32 / max_side as f32
        } else {
            1.0
        };
        let rw = align_up_det(orig_w as f32 * scale);
        let rh = align_up_det(orig_h as f32 * scale);

        let resized = img.resize_exact(rw, rh, FilterType::Triangle).to_rgb8();
        let (h, w) = (rh as usize, rw as usize);
        let hw = h * w;
        let mut input = Array4::<f32>::zeros((1, 3, h, w));
        // PP-OCRv5 det.yml uses BGR channel order with ImageNet mean/std; write flat slices directly.
        const MEAN: [f32; 3] = [0.485, 0.456, 0.406];
        const INV_STD: [f32; 3] = [1.0 / 0.229, 1.0 / 0.224, 1.0 / 0.225];
        const S: f32 = 1.0 / 255.0;
        if let Some(out) = input.as_slice_mut() {
            let (c0, rest) = out.split_at_mut(hw);
            let (c1, c2) = rest.split_at_mut(hw);
            let raw = resized.as_raw();
            for i in 0..hw {
                let o = i * 3;
                c0[i] = (raw[o + 2] as f32 * S - MEAN[0]) * INV_STD[0];
                c1[i] = (raw[o + 1] as f32 * S - MEAN[1]) * INV_STD[1];
                c2[i] = (raw[o] as f32 * S - MEAN[2]) * INV_STD[2];
            }
        }

        let tensor = Tensor::from_array(input).map_err(|e| NsfwError::OrtError(e.to_string()))?;
        let mut session = self
            .det_session
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let outputs = session
            .run(ort::inputs![tensor])
            .map_err(|e| NsfwError::OrtError(e.to_string()))?;
        let (shape, data) = outputs[0]
            .try_extract_tensor::<f32>()
            .map_err(|e| NsfwError::OrtError(e.to_string()))?;
        let (out_h, out_w) = if shape.len() == 4 && shape[2] > 0 && shape[3] > 0 {
            (shape[2] as usize, shape[3] as usize)
        } else {
            (h, w)
        };
        let prob_map = data.to_vec();
        drop(outputs);
        drop(session);

        Ok(extract_db_boxes(&prob_map, out_w, out_h, orig_w, orig_h))
    }

    fn recognize_bucket_locked(
        &self,
        session: &mut Session,
        w: usize,
        chunk: &[(usize, [u32; 4], u32, u32, image::RgbImage)],
    ) -> Result<Vec<(String, f32)>, NsfwError> {
        let batch_len = chunk.len();
        let h = REC_HEIGHT as usize;
        let hw = h * w;
        let chw = 3 * hw;
        let mut input = Array4::<f32>::zeros((batch_len, 3, h, w));
        if let Some(out) = input.as_slice_mut() {
            const INV_127_5: f32 = 1.0 / 127.5;
            for (bi, (_, _, target_w, _, resized)) in chunk.iter().enumerate() {
                let tw = (*target_w as usize).min(w);
                let src_w = *target_w as usize;
                let base = &mut out[bi * chw..(bi + 1) * chw];
                let (c0, rest) = base.split_at_mut(hw);
                let (c1, c2) = rest.split_at_mut(hw);
                let raw = resized.as_raw();
                for y in 0..h {
                    let dst_row = y * w;
                    let src_row = y * src_w * 3;
                    for x in 0..tw {
                        let o = src_row + x * 3;
                        let d = dst_row + x;
                        // BGR normalized to [-1, 1] per PaddleOCR RecResizeImg.
                        c0[d] = raw[o + 2] as f32 * INV_127_5 - 1.0;
                        c1[d] = raw[o + 1] as f32 * INV_127_5 - 1.0;
                        c2[d] = raw[o] as f32 * INV_127_5 - 1.0;
                    }
                }
            }
        }

        let tensor = Tensor::from_array(input).map_err(|e| NsfwError::OrtError(e.to_string()))?;
        let outputs = session
            .run(ort::inputs![tensor])
            .map_err(|e| NsfwError::OrtError(e.to_string()))?;
        let (shape, data) = outputs[0]
            .try_extract_tensor::<f32>()
            .map_err(|e| NsfwError::OrtError(e.to_string()))?;
        if shape.len() != 3 || shape[1] <= 0 || shape[2] <= 0 {
            return Ok(vec![(String::new(), 0.0); batch_len]);
        }
        let out_batch = shape[0].max(1) as usize;
        let steps = shape[1] as usize;
        let classes = shape[2] as usize;
        let stride = steps * classes;
        let flat = data.to_vec();
        drop(outputs);

        let mut out = Vec::with_capacity(batch_len);
        for bi in 0..batch_len.min(out_batch) {
            let start = bi * stride;
            let end = start + stride;
            if end <= flat.len() {
                out.push(ctc_greedy_decode(&flat[start..end], steps, classes, &self.dict));
            } else {
                out.push((String::new(), 0.0));
            }
        }
        while out.len() < batch_len {
            out.push((String::new(), 0.0));
        }
        Ok(out)
    }
}

/// Fast pure-Rust QR code decoder (`rqrr`). Returns deduplicated UTF-8 payloads.
pub fn scan_qr_codes(img: &DynamicImage) -> Vec<String> {
    let luma = if img.width().max(img.height()) > 1600 {
        img.resize(1600, 1600, FilterType::Triangle).to_luma8()
    } else {
        img.to_luma8()
    };
    let mut prepared = rqrr::PreparedImage::prepare(luma);
    let mut out = Vec::new();
    for grid in prepared.detect_grids() {
        if let Ok((_meta, content)) = grid.decode() {
            let trimmed = content.trim().to_string();
            if !trimmed.is_empty() && !out.contains(&trimmed) {
                out.push(trimmed);
            }
        }
    }
    // Retry on original resolution if large image missed tiny QR codes.
    if out.is_empty() && img.width().max(img.height()) > 1600 && img.width().max(img.height()) <= 3200 {
        let mut prep_full = rqrr::PreparedImage::prepare(img.to_luma8());
        for grid in prep_full.detect_grids() {
            if let Ok((_meta, content)) = grid.decode() {
                let trimmed = content.trim().to_string();
                if !trimmed.is_empty() && !out.contains(&trimmed) {
                    out.push(trimmed);
                }
            }
        }
    }
    out
}

/// Run enabled QR and/or OCR scans on an image and combine discovered text for `TextModerator`.
pub fn scan_image(
    img: &DynamicImage,
    ocr_engine: Option<&OcrEngine>,
    enable_ocr: bool,
    enable_qr: bool,
) -> ImageScanResult {
    let start = Instant::now();
    let qr_contents = if enable_qr {
        scan_qr_codes(img)
    } else {
        Vec::new()
    };
    let (ocr_used, ocr_texts) = if enable_ocr {
        if let Some(engine) = ocr_engine {
            match engine.recognize(img) {
                Ok(boxes) => (true, boxes),
                Err(e) => {
                    tracing::warn!("OCR recognize failed: {}", e);
                    (true, Vec::new())
                }
            }
        } else {
            (false, Vec::new())
        }
    } else {
        (false, Vec::new())
    };
    let ocr_full_text = ocr_texts
        .iter()
        .map(|b| b.text.as_str())
        .collect::<Vec<_>>()
        .join("\n");
    let mut combined_parts = Vec::new();
    if !ocr_full_text.is_empty() {
        combined_parts.push(ocr_full_text.clone());
    }
    for qr in &qr_contents {
        combined_parts.push(qr.clone());
    }
    let combined_text = combined_parts.join("\n");
    ImageScanResult {
        ocr_enabled: ocr_used,
        qr_enabled: enable_qr,
        ocr_texts,
        ocr_full_text,
        qr_contents,
        combined_text,
        scan_ms: (start.elapsed().as_secs_f64() * 1000.0 * 100.0).round() / 100.0,
    }
}

/// Pure-Rust connected-component box extractor approximating DBNet unclip.
pub fn extract_db_boxes(
    prob: &[f32],
    w: usize,
    h: usize,
    orig_w: u32,
    orig_h: u32,
) -> Vec<[u32; 4]> {
    let Some(area_max) = w.checked_mul(h) else {
        return Vec::new();
    };
    if w == 0 || h == 0 || prob.len() < area_max {
        return Vec::new();
    }
    let mut visited = vec![0u8; area_max];
    let mut queue = VecDeque::new();
    let mut candidates: Vec<(f32, [u32; 4])> = Vec::new();
    let sx = orig_w as f32 / w as f32;
    let sy = orig_h as f32 / h as f32;

    for y in 0..h {
        let row_off = y * w;
        for x in 0..w {
            let idx = row_off + x;
            if visited[idx] != 0 || prob[idx] < DET_THRESH {
                continue;
            }
            visited[idx] = 1;
            queue.clear();
            queue.push_back((x, y));

            let mut min_x = x;
            let mut max_x = x;
            let mut min_y = y;
            let mut max_y = y;
            let mut area: usize = 0;
            let mut sum_p: f32 = 0.0;

            while let Some((cx, cy)) = queue.pop_front() {
                let p = prob[cy * w + cx];
                area += 1;
                sum_p += p;
                if cx < min_x { min_x = cx; }
                if cx > max_x { max_x = cx; }
                if cy < min_y { min_y = cy; }
                if cy > max_y { max_y = cy; }

                for (nx, ny) in [
                    (cx.wrapping_sub(1), cy),
                    (cx + 1, cy),
                    (cx, cy.wrapping_sub(1)),
                    (cx, cy + 1),
                ] {
                    if nx < w && ny < h {
                        let ni = ny * w + nx;
                        if visited[ni] == 0 && prob[ni] >= DET_THRESH {
                            visited[ni] = 1;
                            queue.push_back((nx, ny));
                        }
                    }
                }
            }

            let bw = (max_x - min_x + 1) as f32;
            let bh = (max_y - min_y + 1) as f32;
            if bw < 3.0 || bh < 3.0 || area < 12 {
                continue;
            }
            let mean_p = sum_p / area as f32;
            if mean_p < DET_BOX_THRESH {
                continue;
            }
            // DBNet unclip expansion proportional to area/perimeter.
            let rect_area = bw * bh;
            let perim = 2.0 * (bw + bh);
            let pad = ((rect_area * DET_UNCLIP_RATIO) / perim.max(1.0)).clamp(1.0, 24.0);
            let pad_x = (pad * 0.55).max(1.5);
            let pad_y = (pad * 0.45).max(1.5);

            let ox1 = ((min_x as f32 - pad_x).max(0.0) * sx).floor() as u32;
            let oy1 = ((min_y as f32 - pad_y).max(0.0) * sy).floor() as u32;
            let ox2 = (((max_x as f32 + 1.0 + pad_x) * sx).ceil() as u32).min(orig_w);
            let oy2 = (((max_y as f32 + 1.0 + pad_y) * sy).ceil() as u32).min(orig_h);

            if ox2.saturating_sub(ox1) >= DET_MIN_BOX_SIZE
                && oy2.saturating_sub(oy1) >= DET_MIN_BOX_SIZE
            {
                candidates.push((mean_p, [ox1, oy1, ox2, oy2]));
            }
        }
    }

    // Keep highest-confidence candidates when noisy images produce many blobs.
    candidates.sort_by(|a, b| b.0.total_cmp(&a.0));
    candidates.truncate(DET_MAX_BOXES);
    let mut boxes: Vec<[u32; 4]> = candidates.into_iter().map(|(_, b)| b).collect();
    // Sort reading order: top-to-bottom bands, then left-to-right.
    boxes.sort_by(|a, b| {
        let ay = a[1] / 16;
        let by = b[1] / 16;
        ay.cmp(&by).then_with(|| a[0].cmp(&b[0]))
    });
    boxes
}

/// CTC greedy decoder for PP-OCRv5 output tensor `[1, steps, classes]`.
pub fn ctc_greedy_decode(flat: &[f32], steps: usize, classes: usize, dict: &[String]) -> (String, f32) {
    if steps == 0 || classes == 0 || flat.len() < steps * classes {
        return (String::new(), 0.0);
    }
    let mut text = String::new();
    let mut prev_idx: usize = 0;
    let mut score_sum: f32 = 0.0;
    let mut score_cnt: usize = 0;

    for t in 0..steps {
        let row = &flat[t * classes..(t + 1) * classes];
        let mut best_idx = 0usize;
        let mut best_val = f32::NEG_INFINITY;
        for (i, &v) in row.iter().enumerate() {
            if v > best_val {
                best_val = v;
                best_idx = i;
            }
        }
        if best_idx != 0 && best_idx != prev_idx {
            let dict_idx = best_idx - 1;
            if let Some(ch) = dict.get(dict_idx) {
                text.push_str(ch);
                score_sum += best_val.clamp(0.0, 1.0);
                score_cnt += 1;
            } else if dict_idx == dict.len() {
                text.push(' ');
                score_sum += best_val.clamp(0.0, 1.0);
                score_cnt += 1;
            }
        }
        prev_idx = best_idx;
    }

    let avg = if score_cnt > 0 {
        score_sum / score_cnt as f32
    } else {
        0.0
    };
    (text, avg)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ctc_decode_collapses_repeats_and_skips_blank() {
        let dict = vec!["你".into(), "好".into(), "A".into()];
        // blank=0, 你=1, 好=2, A=3, space=4
        let seq = [0, 1, 1, 0, 2, 4, 3, 3, 0];
        let classes = 5;
        let mut flat = vec![0.0f32; seq.len() * classes];
        for (t, &idx) in seq.iter().enumerate() {
            flat[t * classes + idx] = 0.9;
        }
        let (txt, score) = ctc_greedy_decode(&flat, seq.len(), classes, &dict);
        assert_eq!(txt, "你好 A");
        assert!(score > 0.85);
    }

    #[test]
    fn db_box_extractor_finds_text_region() {
        let (w, h) = (64, 32);
        let mut prob = vec![0.0f32; w * h];
        for y in 10..18 {
            for x in 12..44 {
                prob[y * w + x] = 0.92;
            }
        }
        let boxes = extract_db_boxes(&prob, w, h, 640, 320);
        assert_eq!(boxes.len(), 1);
        let [x1, y1, x2, y2] = boxes[0];
        assert!(x1 <= 120 && x2 >= 440 && y1 <= 100 && y2 >= 180, "{:?}", boxes[0]);
    }

    #[test]
    fn bucket_rec_width_aligns_to_fixed_tiers() {
        assert_eq!(bucket_rec_width(16), 64);
        assert_eq!(bucket_rec_width(64), 64);
        assert_eq!(bucket_rec_width(65), 128);
        assert_eq!(bucket_rec_width(300), 384);
        assert_eq!(bucket_rec_width(1280), 1280);
        assert_eq!(bucket_rec_width(1500), 1280);
    }
}
