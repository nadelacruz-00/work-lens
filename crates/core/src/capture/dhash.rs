//! Difference hash (dHash), ported from V1 `PerceptualHash.cs`.

use super::CaptureError;
use image::{DynamicImage, imageops::FilterType};

const HASH_WIDTH: u32 = 9;
const HASH_HEIGHT: u32 = 8;
/// Number of bits in a hash: 8 comparisons per row, 8 rows.
const HASH_BIT_COUNT: u32 = (HASH_WIDTH - 1) * HASH_HEIGHT;

/// Computes the 64-bit dHash of an image.
///
/// The image is resized to 9x8 and each of the 8 left/right neighbour pairs per
/// row sets a bit (row-major, LSB first) when the left luminance is strictly
/// greater than the right, with luminance `0.299 R + 0.587 G + 0.114 B`
/// exactly as V1.
///
/// Resize filter: V1 draws with GDI+ `InterpolationMode.Low` and
/// `PixelOffsetMode.HighSpeed`. Pure nearest-neighbour (the `image` crate's
/// `Nearest`) was tried first and fails V1's `DifferentLayouts` case, because
/// its 9x8 sample points miss the small dark rectangles on a 64x64 frame
/// (both hashes become 0). GDI+ "Low" evidently averages, so this uses
/// `FilterType::Triangle` (bilinear with a support that widens when
/// downscaling, i.e. area-like averaging), which satisfies every V1 case.
/// Hashes are not bit-identical to V1 for arbitrary input, and V1 hashes are
/// never persisted across versions.
///
/// A flat (single-colour) image has no strictly-greater neighbour pair, so its
/// hash is `0`. Callers must not treat `0` as "no hash".
pub fn compute_dhash(image: &DynamicImage) -> u64 {
    let small = image
        .resize_exact(HASH_WIDTH, HASH_HEIGHT, FilterType::Triangle)
        .to_rgb8();
    let lum = |x: u32, y: u32| {
        let [r, g, b] = small.get_pixel(x, y).0;
        0.299 * f64::from(r) + 0.587 * f64::from(g) + 0.114 * f64::from(b)
    };
    let mut hash = 0u64;
    let mut bit = 0;
    for y in 0..HASH_HEIGHT {
        for x in 0..HASH_WIDTH - 1 {
            if lum(x, y) > lum(x + 1, y) {
                hash |= 1u64 << bit;
            }
            bit += 1;
        }
    }
    hash
}

/// Decodes JPEG bytes and hashes them. Empty or undecodable input yields
/// [`CaptureError::Decode`].
pub fn dhash_jpeg(bytes: &[u8]) -> Result<u64, CaptureError> {
    if bytes.is_empty() {
        return Err(CaptureError::Decode("empty input".to_string()));
    }
    let image = image::load_from_memory_with_format(bytes, image::ImageFormat::Jpeg)
        .map_err(|e| CaptureError::Decode(e.to_string()))?;
    Ok(compute_dhash(&image))
}

/// Number of differing bits.
pub fn hamming_distance(left: u64, right: u64) -> u32 {
    (left ^ right).count_ones()
}

/// Fraction of differing bits, in `0.0..=1.0`.
pub fn change_ratio(left: u64, right: u64) -> f64 {
    f64::from(hamming_distance(left, right)) / f64::from(HASH_BIT_COUNT)
}

/// True when the change ratio is at least `threshold`.
pub fn has_changed(previous: u64, current: u64, threshold: f64) -> bool {
    change_ratio(previous, current) >= threshold
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use super::*;
    use image::{Rgb, RgbImage};

    fn solid(w: u32, h: u32, v: u8) -> DynamicImage {
        DynamicImage::ImageRgb8(RgbImage::from_pixel(w, h, Rgb([v, v, v])))
    }

    /// V1 CreatePattern: 64x64 white with a black rectangle (x, y, w, h).
    fn pattern(x0: u32, y0: u32, w: u32, h: u32) -> DynamicImage {
        let mut img = RgbImage::from_pixel(64, 64, Rgb([255, 255, 255]));
        for y in y0..y0 + h {
            for x in x0..x0 + w {
                img.put_pixel(x, y, Rgb([0, 0, 0]));
            }
        }
        DynamicImage::ImageRgb8(img)
    }

    /// V1 CreateStripes: black 8px-wide stripes every 16px on white.
    fn stripes() -> DynamicImage {
        let mut img = RgbImage::from_pixel(64, 64, Rgb([255, 255, 255]));
        for x in (0..64).step_by(16) {
            for y in 0..64 {
                for dx in 0..8 {
                    img.put_pixel(x + dx, y, Rgb([0, 0, 0]));
                }
            }
        }
        DynamicImage::ImageRgb8(img)
    }

    fn gradient(w: u32, h: u32) -> DynamicImage {
        DynamicImage::ImageRgb8(RgbImage::from_fn(w, h, |x, _| {
            let v = (x * 255 / w.max(1)) as u8;
            Rgb([v, v, v])
        }))
    }

    #[test]
    fn identical_images_have_zero_distance() {
        let image = pattern(4, 4, 30, 20);
        let first = compute_dhash(&image);
        let second = compute_dhash(&image);
        assert_eq!(hamming_distance(first, second), 0);
        assert_eq!(change_ratio(first, second), 0.0);
    }

    #[test]
    fn different_layouts_are_detected_as_changed() {
        let first = compute_dhash(&pattern(2, 2, 24, 16));
        let second = compute_dhash(&pattern(38, 44, 24, 16));
        assert_ne!(first, second);
        assert!(has_changed(first, second, 0.05));
    }

    #[test]
    fn changed_screen_is_detected_at_realistic_thresholds() {
        let first = compute_dhash(&solid(64, 64, 255));
        let second = compute_dhash(&stripes());
        assert!(change_ratio(first, second) > 0.25);
        assert!(has_changed(first, second, 0.05));
    }

    #[test]
    fn nearly_identical_images_stay_below_the_threshold() {
        let first = compute_dhash(&pattern(4, 4, 40, 40));
        let second = compute_dhash(&pattern(5, 5, 40, 40));
        assert!(!has_changed(first, second, 0.25));
    }

    /// A flat image has no left>right comparison that holds, so its hash is 0.
    #[test]
    fn flat_image_hashes_to_zero() {
        assert_eq!(compute_dhash(&solid(64, 64, 255)), 0);
        assert_eq!(compute_dhash(&solid(64, 64, 0)), 0);
    }

    #[test]
    fn one_by_one_image_does_not_panic_and_is_flat() {
        assert_eq!(compute_dhash(&solid(1, 1, 128)), 0);
    }

    #[test]
    fn four_thousand_by_three_thousand_darkening_gradient_sets_every_bit() {
        let row: Vec<u8> = (0..4000u32)
            .flat_map(|x| {
                let v = 255 - (x * 255 / 4000) as u8;
                [v, v, v]
            })
            .collect();
        let raw = row.repeat(3000);
        let img = RgbImage::from_raw(4000, 3000, raw).unwrap();
        assert_eq!(compute_dhash(&DynamicImage::ImageRgb8(img)), u64::MAX);
    }

    #[test]
    fn non_square_wide_image_is_hashed() {
        let rev = DynamicImage::ImageRgb8(RgbImage::from_fn(1000, 10, |x, _| {
            let v = 255 - (x * 255 / 1000) as u8;
            Rgb([v, v, v])
        }));
        assert_eq!(compute_dhash(&rev), u64::MAX);
        assert_eq!(compute_dhash(&gradient(1000, 10)), 0);
    }

    #[test]
    fn hamming_and_ratio_basics() {
        assert_eq!(hamming_distance(0, u64::MAX), 64);
        assert_eq!(change_ratio(0, u64::MAX), 1.0);
        assert_eq!(change_ratio(0b1111, 0), 4.0 / 64.0);
        assert!(has_changed(0, 0b111, 3.0 / 64.0));
        assert!(!has_changed(0, 0b11, 3.0 / 64.0));
    }

    #[test]
    fn dhash_jpeg_matches_compute_dhash_on_decoded_image() {
        let mut bytes = Vec::new();
        let img = stripes().to_rgb8();
        image::codecs::jpeg::JpegEncoder::new_with_quality(&mut bytes, 95)
            .encode_image(&img)
            .unwrap();
        let decoded = image::load_from_memory(&bytes).unwrap();
        assert_eq!(dhash_jpeg(&bytes).unwrap(), compute_dhash(&decoded));
        assert_ne!(dhash_jpeg(&bytes).unwrap(), 0);
    }

    #[test]
    fn dhash_jpeg_rejects_empty_and_invalid_bytes() {
        assert!(matches!(dhash_jpeg(&[]), Err(CaptureError::Decode(_))));
        assert!(matches!(
            dhash_jpeg(b"not a jpeg"),
            Err(CaptureError::Decode(_))
        ));
    }
}
