use std::borrow::Cow;
use std::cell::RefCell;

use fast_image_resize::images::{Image as FirImage, ImageRef as FirImageRef};
use fast_image_resize::pixels::PixelType;
use fast_image_resize::{FilterType, ResizeAlg, ResizeOptions, Resizer};
use image::{DynamicImage, GenericImageView};
use ndarray::Array4;

use crate::model_config::{ModelSpec, NormalizeSpec, ResizeMode, TensorLayout};

thread_local! {
    static RESIZER: RefCell<Resizer> = RefCell::new(Resizer::new());
}

fn resize_options(mode: ResizeMode, src_w: u32, src_h: u32) -> ResizeOptions {
    let opts = ResizeOptions::new()
        .resize_alg(ResizeAlg::Convolution(FilterType::CatmullRom))
        .use_alpha(false);
    if matches!(mode, ResizeMode::Center) && src_w != src_h {
        let side = src_w.min(src_h) as f64;
        let left = (src_w as f64 - side) * 0.5;
        let top = (src_h as f64 - side) * 0.5;
        opts.crop(left, top, side, side)
    } else {
        opts
    }
}

/// Resize an RGB8 buffer to `(dim, dim)` RGB8 using SIMD `CatmullRom` (bicubic) without cloning input.
pub fn resize_rgb8(width: u32, height: u32, rgb: &[u8], dim: u32, mode: ResizeMode) -> Vec<u8> {
    let expected = (width as usize)
        .saturating_mul(height as usize)
        .saturating_mul(3);
    if rgb.len() != expected || width == 0 || height == 0 || dim == 0 {
        return vec![0u8; (dim as usize).saturating_mul(dim as usize).saturating_mul(3)];
    }

    if width == dim && height == dim {
        return rgb.to_vec();
    }

    let Ok(src) = FirImageRef::new(width, height, rgb, PixelType::U8x3) else {
        return vec![0u8; (dim as usize).saturating_mul(dim as usize).saturating_mul(3)];
    };
    let mut dst = FirImage::new(dim, dim, PixelType::U8x3);
    let opts = resize_options(mode, width, height);
    let ok = RESIZER.with(|resizer| resizer.borrow_mut().resize(&src, &mut dst, &opts).is_ok());
    if ok {
        dst.into_vec()
    } else {
        vec![0u8; (dim as usize).saturating_mul(dim as usize).saturating_mul(3)]
    }
}

/// Preprocess a single image according to `spec` into `[1, H, W, 3]` (NHWC) or `[1, 3, H, W]` (NCHW).
pub fn preprocess_image_with_spec(img: &DynamicImage, spec: &ModelSpec) -> Array4<f32> {
    let (w, h) = img.dimensions();
    if let Some(rgb) = img.as_rgb8() {
        preprocess_rgb8_with_spec(w, h, rgb.as_raw(), spec)
    } else {
        let rgb = img.to_rgb8();
        preprocess_rgb8_with_spec(w, h, rgb.as_raw(), spec)
    }
}

/// Legacy helper: preprocess an image to NHWC float32 tensor `[1, dim, dim, 3]` scaled to `[0, 1]`.
pub fn preprocess_image(img: &DynamicImage, dim: u32) -> Array4<f32> {
    let (src_w, src_h) = img.dimensions();
    if let Some(rgb) = img.as_rgb8() {
        preprocess_rgb8(src_w, src_h, rgb.as_raw(), dim)
    } else {
        let rgb = img.to_rgb8();
        preprocess_rgb8(src_w, src_h, rgb.as_raw(), dim)
    }
}

/// Legacy helper: preprocess a tightly packed RGB8 buffer to NHWC `[1, dim, dim, 3]` scaled to `[0, 1]`.
pub fn preprocess_rgb8(width: u32, height: u32, rgb: &[u8], dim: u32) -> Array4<f32> {
    let spec = ModelSpec {
        name: "legacy".into(),
        input_size: dim,
        layout: TensorLayout::Nhwc,
        normalize: NormalizeSpec::Scale01,
        resize_mode: ResizeMode::Squash,
        labels: vec![],
        apply_softmax: false,
        sha256: None,
        risk_weights: Default::default(),
        review_threshold: 0.25,
        block_threshold: 0.80,
    };
    preprocess_rgb8_with_spec(width, height, rgb, &spec)
}

/// Preprocess a single RGB8 buffer using `spec`.
pub fn preprocess_rgb8_with_spec(width: u32, height: u32, rgb: &[u8], spec: &ModelSpec) -> Array4<f32> {
    let dim = spec.input_size;
    let resized = if width == dim && height == dim {
        Cow::Borrowed(rgb)
    } else {
        Cow::Owned(resize_rgb8(width, height, rgb, dim, spec.resize_mode))
    };
    pack_batch_from_resized(&[resized.as_ref()], spec)
}

/// Pack a batch of already-resized `(dim x dim x 3)` RGB8 frames into one contiguous tensor.
/// Layout is `[B, dim, dim, 3]` for NHWC or `[B, 3, dim, dim]` for NCHW.
pub fn pack_batch_from_resized(frames: &[&[u8]], spec: &ModelSpec) -> Array4<f32> {
    let batch = frames.len();
    let dim = spec.input_size as usize;
    let hw = dim * dim;
    const SCALE: f32 = 1.0 / 255.0;

    let (mean, inv_std) = match spec.normalize {
        NormalizeSpec::Scale01 => ([0.0f32; 3], [SCALE; 3]),
        NormalizeSpec::MeanStd { mean, std } => (
            mean,
            [SCALE / std[0], SCALE / std[1], SCALE / std[2]],
        ),
    };
    let shift = match spec.normalize {
        NormalizeSpec::Scale01 => [0.0f32; 3],
        NormalizeSpec::MeanStd { mean, std } => [
            mean[0] / std[0],
            mean[1] / std[1],
            mean[2] / std[2],
        ],
    };
    let _ = mean;

    match spec.layout {
        TensorLayout::Nhwc => {
            let mut tensor = Array4::<f32>::zeros((batch, dim, dim, 3));
            let out = tensor.as_slice_mut().expect("contiguous NHWC tensor");
            let frame_elems = hw * 3;
            for (b, frame) in frames.iter().enumerate() {
                debug_assert_eq!(frame.len(), frame_elems);
                let dst = &mut out[b * frame_elems..(b + 1) * frame_elems];
                if matches!(spec.normalize, NormalizeSpec::Scale01) {
                    for (d, &s) in dst.iter_mut().zip(frame.iter()) {
                        *d = s as f32 * SCALE;
                    }
                } else {
                    for i in 0..hw {
                        let o = i * 3;
                        dst[o] = frame[o] as f32 * inv_std[0] - shift[0];
                        dst[o + 1] = frame[o + 1] as f32 * inv_std[1] - shift[1];
                        dst[o + 2] = frame[o + 2] as f32 * inv_std[2] - shift[2];
                    }
                }
            }
            tensor
        }
        TensorLayout::Nchw => {
            let mut tensor = Array4::<f32>::zeros((batch, 3, dim, dim));
            let out = tensor.as_slice_mut().expect("contiguous NCHW tensor");
            let frame_elems = hw * 3;
            for (b, frame) in frames.iter().enumerate() {
                debug_assert_eq!(frame.len(), frame_elems);
                let base = b * frame_elems;
                let (c0, rest) = out[base..base + frame_elems].split_at_mut(hw);
                let (c1, c2) = rest.split_at_mut(hw);
                if matches!(spec.normalize, NormalizeSpec::Scale01) {
                    for i in 0..hw {
                        let o = i * 3;
                        c0[i] = frame[o] as f32 * SCALE;
                        c1[i] = frame[o + 1] as f32 * SCALE;
                        c2[i] = frame[o + 2] as f32 * SCALE;
                    }
                } else {
                    for i in 0..hw {
                        let o = i * 3;
                        c0[i] = frame[o] as f32 * inv_std[0] - shift[0];
                        c1[i] = frame[o + 1] as f32 * inv_std[1] - shift[1];
                        c2[i] = frame[o + 2] as f32 * inv_std[2] - shift[2];
                    }
                }
            }
            tensor
        }
    }
}

/// Generate resized RGB8 crops for an image: always includes the full image, and
/// optionally adds sliding crops for tall/wide screenshots or a 2x2 grid for large collages.
pub fn build_image_tiles(img: &DynamicImage, spec: &ModelSpec, enable_tiling: bool) -> Vec<Vec<u8>> {
    let owned;
    let rgb = match img.as_rgb8() {
        Some(r) => r.as_raw().as_slice(),
        None => {
            owned = img.to_rgb8();
            owned.as_raw().as_slice()
        }
    };
    let (w, h) = img.dimensions();
    let dim = spec.input_size;
    let mut tiles = Vec::new();
    // Tile 0: full image.
    tiles.push(resize_rgb8(w, h, rgb, dim, spec.resize_mode));

    if !enable_tiling || w == 0 || h == 0 {
        return tiles;
    }

    let rects = compute_tile_rects(w, h, dim);
    for (x, y, rw, rh) in rects {
        let crop = crop_rgb8(rgb, w, x, y, rw, rh);
        tiles.push(resize_rgb8(rw, rh, &crop, dim, ResizeMode::Squash));
    }
    tiles
}

/// Compute adaptive tile crop rectangles `(x, y, width, height)` excluding the full image.
/// - Extreme aspect ratio (long screenshots / banners): overlapping square windows along the long axis.
/// - High-res near-square collages (`>= 2 * dim` on both sides): 2x2 overlapping quadrants.
pub fn compute_tile_rects(w: u32, h: u32, dim: u32) -> Vec<(u32, u32, u32, u32)> {
    let mut rects = Vec::new();
    let min_side = w.min(h);
    let max_side = w.max(h);
    if min_side == 0 || max_side < dim.saturating_mul(3) / 2 {
        return rects;
    }

    let aspect = max_side as f32 / min_side as f32;
    if aspect >= 2.2 {
        // Sliding square windows with ~25% overlap (capped at 6 windows).
        let win = min_side;
        let max_offset = max_side - win;
        let stride = (win as f32 * 0.75).max(1.0) as u32;
        let mut offsets = Vec::new();
        let mut pos = 0u32;
        while pos < max_offset && offsets.len() < 5 {
            offsets.push(pos);
            pos = pos.saturating_add(stride);
        }
        offsets.push(max_offset);
        offsets.dedup();
        if offsets.len() > 6 {
            let step = (offsets.len() - 1) as f32 / 5.0;
            offsets = (0..6)
                .map(|i| offsets[(i as f32 * step).round() as usize])
                .collect();
        }
        for off in offsets {
            if h >= w {
                rects.push((0, off, w, win));
            } else {
                rects.push((off, 0, win, h));
            }
        }
    } else if min_side >= dim.saturating_mul(2) {
        // 2x2 overlapping quadrants (55% width/height each) for multi-panel collages.
        let tw = (w as f32 * 0.55).round() as u32;
        let th = (h as f32 * 0.55).round() as u32;
        let x1 = w - tw;
        let y1 = h - th;
        rects.push((0, 0, tw, th));
        rects.push((x1, 0, tw, th));
        rects.push((0, y1, tw, th));
        rects.push((x1, y1, tw, th));
    }

    rects
}

fn crop_rgb8(rgb: &[u8], src_w: u32, x: u32, y: u32, crop_w: u32, crop_h: u32) -> Vec<u8> {
    let mut out = vec![0u8; crop_w as usize * crop_h as usize * 3];
    let src_stride = src_w as usize * 3;
    let dst_stride = crop_w as usize * 3;
    for row in 0..crop_h as usize {
        let s = (y as usize + row) * src_stride + x as usize * 3;
        let d = row * dst_stride;
        out[d..d + dst_stride].copy_from_slice(&rgb[s..s + dst_stride]);
    }
    out
}

/// Numerically stable softmax over logits.
pub fn softmax(logits: &[f32]) -> Vec<f32> {
    if logits.is_empty() {
        return Vec::new();
    }
    let max = logits.iter().copied().fold(f32::NEG_INFINITY, f32::max);
    let mut exps = Vec::with_capacity(logits.len());
    let mut sum = 0.0f64;
    for &x in logits {
        let e = ((x - max) as f64).exp();
        sum += e;
        exps.push(e);
    }
    if sum <= 0.0 || !sum.is_finite() {
        let uniform = 1.0 / logits.len() as f32;
        return vec![uniform; logits.len()];
    }
    exps.into_iter().map(|e| (e / sum) as f32).collect()
}

/// Round like Python `_format_predictions` (8 decimal places).
pub fn round8(v: f64) -> f64 {
    (v * 1e8).round() / 1e8
}
