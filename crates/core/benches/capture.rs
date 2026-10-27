//! Baselines for the CPU-bound capture step: dHash of a 1280x800 frame and
//! decoding a 60 %-scaled JPEG. The images are generated here, deterministically.

#![allow(clippy::expect_used)]

use criterion::{Criterion, criterion_group, criterion_main};
use image::{DynamicImage, ImageFormat, RgbImage, imageops::FilterType};
use std::hint::black_box;
use std::io::Cursor;
use worklens_core::capture::dhash::{compute_dhash, dhash_jpeg};

const WIDTH: u32 = 1280;
const HEIGHT: u32 = 800;

/// A gradient with blocky detail: not flat, so the codec and the resize do real work.
fn screen() -> DynamicImage {
    let img = RgbImage::from_fn(WIDTH, HEIGHT, |x, y| {
        let block = ((x / 40 + y / 40) % 2) as u8 * 60;
        image::Rgb([
            (x * 255 / WIDTH) as u8,
            (y * 255 / HEIGHT) as u8,
            block.wrapping_add(((x ^ y) & 0x1f) as u8),
        ])
    });
    DynamicImage::ImageRgb8(img)
}

/// The frame as stored: scaled to 60 % and JPEG encoded.
fn scaled_jpeg(screen: &DynamicImage) -> Vec<u8> {
    let scaled = screen.resize_exact(WIDTH * 6 / 10, HEIGHT * 6 / 10, FilterType::Triangle);
    let mut out = Cursor::new(Vec::new());
    scaled
        .write_to(&mut out, ImageFormat::Jpeg)
        .expect("encode the bench JPEG");
    out.into_inner()
}

fn benches(c: &mut Criterion) {
    let screen = screen();
    let jpeg = scaled_jpeg(&screen);

    c.bench_function("dhash_1280x800", |b| {
        b.iter(|| compute_dhash(black_box(&screen)));
    });
    c.bench_function("jpeg_decode_60pct", |b| {
        b.iter(|| {
            image::load_from_memory_with_format(black_box(&jpeg), ImageFormat::Jpeg)
                .expect("decode")
        });
    });
    c.bench_function("decode_and_dhash_60pct", |b| {
        b.iter(|| dhash_jpeg(black_box(&jpeg)).expect("hash"));
    });
}

criterion_group!(group, benches);
criterion_main!(group);
