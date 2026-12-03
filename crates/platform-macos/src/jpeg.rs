//! BGRA pixels to JPEG, and the scaled frame size. Pure, so it runs in
//! tests on any OS.

use image::codecs::jpeg::JpegEncoder;

/// `width` x `height` scaled to `percent`, each side at least 1 pixel.
pub fn scaled_size(width: usize, height: usize, percent: u32) -> (usize, usize) {
    let scale = |v: usize| ((v as u64 * u64::from(percent)) / 100).max(1) as usize;
    (scale(width), scale(height))
}

/// Encodes 8-bit BGRA rows (ScreenCaptureKit's SDR format, `stride` bytes
/// per row) as a JPEG of `quality`. Alpha is dropped. `None` when the
/// buffer is smaller than the size says, or the encoder fails.
pub fn encode_bgra(
    width: usize,
    height: usize,
    stride: usize,
    bgra: &[u8],
    quality: u8,
) -> Option<Vec<u8>> {
    if width == 0 || height == 0 || stride < width * 4 {
        return None;
    }
    let needed = stride.checked_mul(height - 1)?.checked_add(width * 4)?;
    if bgra.len() < needed {
        return None;
    }
    let mut rgb = Vec::with_capacity(width * height * 3);
    for row in bgra.chunks(stride).take(height) {
        for px in row[..width * 4].as_chunks::<4>().0 {
            rgb.extend_from_slice(&[px[2], px[1], px[0]]);
        }
    }
    let mut out = Vec::new();
    JpegEncoder::new_with_quality(&mut out, quality)
        .encode(
            &rgb,
            u32::try_from(width).ok()?,
            u32::try_from(height).ok()?,
            image::ExtendedColorType::Rgb8,
        )
        .ok()?;
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scaling_rounds_down_and_never_reaches_zero() {
        assert_eq!(scaled_size(1000, 500, 60), (600, 300));
        assert_eq!(scaled_size(1, 1, 10), (1, 1));
        assert_eq!(scaled_size(2560, 1440, 100), (2560, 1440));
    }

    #[test]
    fn bgra_rows_with_padding_encode_to_a_jpeg_with_the_right_colours() {
        let (w, h, stride) = (8usize, 8usize, 40usize);
        let mut bgra = vec![0u8; stride * h];
        for y in 0..h {
            for x in 0..w {
                let i = y * stride + x * 4;
                // Pure red in BGRA.
                bgra[i..i + 4].copy_from_slice(&[0, 0, 255, 255]);
            }
        }
        let jpeg = encode_bgra(w, h, stride, &bgra, 90).expect("jpeg");
        assert_eq!(&jpeg[..2], &[0xFF, 0xD8]);
        let img = image::load_from_memory(&jpeg).expect("decode").to_rgb8();
        assert_eq!(img.dimensions(), (8, 8));
        let p = img.get_pixel(4, 4);
        assert!(p[0] > 200 && p[1] < 60 && p[2] < 60, "{p:?}");
    }

    #[test]
    fn short_buffers_and_bad_strides_are_refused() {
        assert!(encode_bgra(4, 4, 16, &[0; 63], 70).is_none());
        assert!(encode_bgra(4, 4, 12, &[0; 64], 70).is_none());
        assert!(encode_bgra(0, 4, 16, &[0; 64], 70).is_none());
        assert!(encode_bgra(4, 4, 16, &[0; 64], 70).is_some());
    }
}
