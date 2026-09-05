use std::cell::RefCell;

use fast_image_resize::{FilterType, ResizeAlg, ResizeOptions, Resizer};
use fast_image_resize::images::Image as FirImage;
use fast_image_resize::pixels::PixelType;
use image::DynamicImage;
use ndarray::Array4;

thread_local! {
    static RESIZER: RefCell<Resizer> = RefCell::new(Resizer::new());
}

fn resize_options() -> ResizeOptions {
    ResizeOptions::new()
        .resize_alg(ResizeAlg::Convolution(FilterType::CatmullRom))
        .use_alpha(false)
}

/// Preprocess an image to NHWC float32 tensor [1, dim, dim, 3].
/// Matches Python: resize(BICUBIC) then /255.0, no ImageNet normalize.
pub fn preprocess_image(img: &DynamicImage, dim: u32) -> Array4<f32> {
    let rgb = img.to_rgb8();
    let (src_w, src_h) = rgb.dimensions();
    let dim_us = dim as usize;

    let resized = if src_w == dim && src_h == dim {
        rgb.into_raw()
    } else {
        let src = FirImage::from_vec_u8(src_w, src_h, rgb.into_raw(), PixelType::U8x3)
            .expect("RGB8 buffer size matches dimensions");
        let mut dst = FirImage::new(dim, dim, PixelType::U8x3);
        RESIZER.with(|resizer| {
            resizer
                .borrow_mut()
                .resize(&src, &mut dst, &resize_options())
                .expect("SIMD resize");
        });
        dst.buffer().to_vec()
    };

    let mut tensor = Array4::<f32>::zeros((1, dim_us, dim_us, 3));
    let out = tensor.as_slice_mut().expect("contiguous NHWC tensor");
    const SCALE: f32 = 1.0 / 255.0;
    for (dst, src) in out.iter_mut().zip(resized.iter()) {
        *dst = *src as f32 * SCALE;
    }
    tensor
}

/// Round like Python `_format_predictions` (8 decimal places).
pub fn round8(v: f64) -> f64 {
    (v * 1e8).round() / 1e8
}
