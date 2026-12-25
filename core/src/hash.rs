use image::imageops::FilterType;
use image::DynamicImage;

use crate::detector::{decode_image_safe, sha256_file_hex, sha256_hex};
use crate::error::NsfwError;

pub use crate::detector::{sha256_file_hex as file_sha256_hex, sha256_hex as bytes_sha256_hex};

/// Compute a 64-bit difference hash (dHash) for near-duplicate image matching.
/// Resizes to 9x8 first (avoids converting full-resolution image to grayscale).
pub fn compute_dhash_64(img: &DynamicImage) -> u64 {
    let gray = img.resize_exact(9, 8, FilterType::Triangle).to_luma8();
    let mut hash = 0u64;
    let mut bit = 0u32;
    for y in 0..8 {
        for x in 0..8 {
            let left = gray.get_pixel(x, y)[0];
            let right = gray.get_pixel(x + 1, y)[0];
            if left > right {
                hash |= 1u64 << bit;
            }
            bit += 1;
        }
    }
    hash
}

pub fn compute_dhash_from_bytes(data: &[u8]) -> Result<(u64, String), NsfwError> {
    let img = decode_image_safe(data)?;
    let h = compute_dhash_64(&img);
    Ok((h, dhash_to_hex(h)))
}

pub fn compute_sha256_bytes(data: &[u8]) -> String {
    sha256_hex(data)
}

pub fn compute_sha256_file(path: &std::path::Path) -> Result<String, NsfwError> {
    sha256_file_hex(path)
}

pub fn dhash_to_hex(h: u64) -> String {
    format!("{:016x}", h)
}

pub fn dhash_from_hex(s: &str) -> Option<u64> {
    let trimmed = s.trim();
    if trimmed.len() != 16 {
        return None;
    }
    u64::from_str_radix(trimmed, 16).ok()
}

pub fn hamming_distance(a: u64, b: u64) -> u32 {
    (a ^ b).count_ones()
}

pub fn sha256_text_hex(normalized_text: &str) -> String {
    sha256_hex(normalized_text.as_bytes())
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::{Rgb, RgbImage};

    #[test]
    fn dhash_is_stable_across_resize_and_distinguishes_patterns() {
        let mut img_a = RgbImage::new(64, 64);
        let mut img_b = RgbImage::new(64, 64);
        for y in 0..64 {
            for x in 0..64 {
                let g = (x * 4) as u8;
                img_a.put_pixel(x, y, Rgb([g, g, g]));
                let inv = (255 - x * 4) as u8;
                img_b.put_pixel(x, y, Rgb([inv, inv, inv]));
            }
        }
        let dyn_a = DynamicImage::ImageRgb8(img_a);
        let dyn_a_big = dyn_a.resize_exact(128, 128, FilterType::Triangle);
        let dyn_b = DynamicImage::ImageRgb8(img_b);

        let ha = compute_dhash_64(&dyn_a);
        let ha_big = compute_dhash_64(&dyn_a_big);
        let hb = compute_dhash_64(&dyn_b);

        assert_eq!(hamming_distance(ha, ha_big), 0);
        assert!(hamming_distance(ha, hb) >= 48);
        assert_eq!(dhash_from_hex(&dhash_to_hex(ha)), Some(ha));
    }
}
