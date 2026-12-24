use bwm::{
    geometric, ImageBufferRef, PixelFormat, ThreadConfig, WatermarkConfig, WatermarkError,
    WatermarkKey,
};
use image::{codecs::jpeg::JpegEncoder, imageops, ExtendedColorType, Rgb, RgbImage};
use std::thread;

const ID: [u8; 12] = [0x65, 0x4f, 0, 1, 2, 3, 250, 251, 252, 253, 254, 0];

fn config() -> WatermarkConfig {
    WatermarkConfig {
        threads: ThreadConfig::Auto,
        ..WatermarkConfig::new(WatermarkKey::from_bytes([42; 32]))
    }
}

fn view(image: &RgbImage) -> ImageBufferRef<'_> {
    ImageBufferRef::new(
        image,
        image.width(),
        image.height(),
        image.width() as usize * 3,
        PixelFormat::Rgb8,
    )
}

fn fixture() -> RgbImage {
    let image = image::load_from_memory(include_bytes!("fixtures/test.jpg"))
        .unwrap()
        .into_rgb8();
    imageops::resize(&image, 1200, 500, imageops::FilterType::Triangle)
}

fn embed(image: &RgbImage, bytes: &[u8]) -> RgbImage {
    let marked = geometric::embed_payload(view(image), bytes, &config()).unwrap();
    RgbImage::from_raw(marked.width, marked.height, marked.data).unwrap()
}

fn jpeg(image: &RgbImage, quality: u8) -> RgbImage {
    let mut data = Vec::new();
    JpegEncoder::new_with_quality(&mut data, quality)
        .encode(
            image,
            image.width(),
            image.height(),
            ExtendedColorType::Rgb8,
        )
        .unwrap();
    image::load_from_memory(&data).unwrap().into_rgb8()
}

/// Bilinear warp. `map` gives the source position of an output pixel.
fn warp(image: &RgbImage, w: u32, h: u32, map: impl Fn(f32, f32) -> (f32, f32)) -> RgbImage {
    let at = |x: i64, y: i64| {
        let inside = x >= 0 && y >= 0 && x < image.width().into() && y < image.height().into();
        if inside {
            image.get_pixel(x as u32, y as u32).0
        } else {
            [0; 3]
        }
    };
    RgbImage::from_fn(w, h, |x, y| {
        let (u, v) = map(x as f32, y as f32);
        let (i, j) = (u.floor(), v.floor());
        let (fx, fy) = (u - i, v - j);
        let (i, j) = (i as i64, j as i64);
        let (a, b, c, d) = (at(i, j), at(i + 1, j), at(i, j + 1), at(i + 1, j + 1));
        Rgb(std::array::from_fn(|k| {
            let mix = |p: [u8; 3], q: [u8; 3]| p[k] as f32 * (1.0 - fx) + q[k] as f32 * fx;
            (mix(a, b) * (1.0 - fy) + mix(c, d) * fy).round() as u8
        }))
    })
}

fn rotated(image: &RgbImage, degrees: f32) -> RgbImage {
    let (sin, cos) = degrees.to_radians().sin_cos();
    let (cx, cy) = (image.width() as f32 / 2.0, image.height() as f32 / 2.0);
    warp(image, image.width(), image.height(), |x, y| {
        let (x, y) = (x - cx, y - cy);
        (cos * x + sin * y + cx, cos * y - sin * x + cy)
    })
}

#[test]
fn identifier_survives_single_edits() {
    let marked = embed(&fixture(), &ID);
    let (w, h) = marked.dimensions();
    let small = |s: f32| {
        let side = |v: u32| (v as f32 * s) as u32;
        imageops::resize(&marked, side(w), side(h), imageops::FilterType::Triangle)
    };
    let keystone = |x: f32, y: f32| {
        let s = 1.0 + 0.12 * (y / h as f32);
        ((x - w as f32 / 2.0) / s + w as f32 / 2.0, y / s * 1.12)
    };
    let mut replaced = marked.clone();
    for (x, y, p) in replaced.enumerate_pixels_mut() {
        if (w / 4..3 * w / 4).contains(&x) && (h / 4..3 * h / 4).contains(&y) {
            *p = Rgb([(x / 5) as u8, (y / 3) as u8, 140]);
        }
    }
    let edits = [
        ("none", marked.clone()),
        ("replaced center", jpeg(&replaced, 80)),
        ("jpeg 40", jpeg(&marked, 40)),
        ("resize 0.5", jpeg(&small(0.5), 80)),
        ("resize 1.3", jpeg(&small(1.3), 80)),
        (
            "crop",
            imageops::crop_imm(&marked, 171, 63, 850, 400).to_image(),
        ),
        ("mirror", imageops::flip_horizontal(&marked)),
        ("quarter turn", imageops::rotate90(&marked)),
        ("half turn", imageops::rotate180(&marked)),
        ("rotation", jpeg(&rotated(&marked, 7.3), 80)),
        ("perspective", jpeg(&warp(&marked, w, h, keystone), 85)),
    ];
    thread::scope(|scope| {
        for (name, edited) in &edits {
            scope.spawn(move || {
                let read = geometric::extract_payload(view(edited), &config());
                assert_eq!(read.as_deref(), Ok(&ID[..]), "{name}");
            });
        }
    });
}

#[test]
fn identifier_survives_combined_edits() {
    let marked = embed(&fixture(), &ID);
    let crop = imageops::crop_imm(&rotated(&marked, -4.0), 150, 60, 900, 380).to_image();
    let small = imageops::resize(&crop, 700, 296, imageops::FilterType::Triangle);
    let edited = imageops::flip_horizontal(&jpeg(&small, 70));
    assert_eq!(
        geometric::extract_payload(view(&edited), &config()).unwrap(),
        ID
    );
}

#[test]
fn identifier_survives_a_strong_perspective() {
    let marked = embed(&fixture(), &ID);
    let (w, h) = (marked.width() as f32, marked.height() as f32);
    // The far edge has two thirds of the size of the near edge.
    let edited = warp(&marked, marked.width(), marked.height(), |x, y| {
        let (x, y) = (x / w - 0.5, y / h - 0.5);
        let depth = 1.0 + 0.4 * x + 0.08 * y;
        ((0.95 * x / depth + 0.5) * w, (0.95 * y / depth + 0.5) * h)
    });
    let mut config = config();
    for threads in [ThreadConfig::Single, ThreadConfig::Auto] {
        config.threads = threads;
        let read = geometric::extract_payload(view(&jpeg(&edited, 80)), &config);
        assert_eq!(read.as_deref(), Ok(&ID[..]));
    }
}

#[test]
fn quality_stays_high() {
    let original = fixture();
    let marked = embed(&original, &ID);
    let quality = psnr(&original, &marked);
    assert!(quality >= 42.0, "PSNR {quality} dB");
}

#[test]
fn every_payload_length_is_exact() {
    let image = fixture();
    // Zero bytes at the end must not look like padding.
    let mut bytes: Vec<u8> = (0..24).map(|i| i * 11 + 1).collect();
    bytes[7] = 0;
    bytes[19] = 0;
    thread::scope(|scope| {
        for length in [1, 7, 8, 12, 13, 20, 24] {
            let (image, bytes) = (&image, &bytes[..length]);
            scope.spawn(move || {
                let marked = jpeg(&embed(image, bytes), 75);
                let read = geometric::extract_payload(view(&marked), &config());
                assert_eq!(read.as_deref(), Ok(bytes));
            });
        }
    });
}

#[test]
fn rejects_wrong_input() {
    let image = fixture();
    let marked = embed(&image, &ID);
    let other = WatermarkConfig::new(WatermarkKey::from_bytes([43; 32]));
    let missing = Err(WatermarkError::NoWatermarkFound);
    assert_eq!(geometric::extract_payload(view(&image), &config()), missing);
    assert_eq!(geometric::extract_payload(view(&marked), &other), missing);

    let long = geometric::embed_payload(view(&image), &[1; 25], &config());
    assert!(matches!(long, Err(WatermarkError::CapacityExceeded { .. })));
    let empty = geometric::embed_payload(view(&image), &[], &config());
    assert!(matches!(empty, Err(WatermarkError::InvalidConfig(_))));
    let blank = RgbImage::from_pixel(300, 200, Rgb([128; 3]));
    assert_eq!(geometric::extract_payload(view(&blank), &config()), missing);
    for (w, h) in [(400, 100), (200, 2001)] {
        let image = RgbImage::from_pixel(w, h, Rgb([90; 3]));
        let result = geometric::embed_payload(view(&image), &ID, &config());
        assert!(matches!(
            result,
            Err(WatermarkError::InvalidImageDimensions(_))
        ));
    }
}

#[test]
fn keeps_alpha_stride_and_padding() {
    let image = fixture();
    let (w, h) = (image.width() as usize, image.height() as usize);
    let stride = w * 4 + 20;
    let mut data = vec![7; stride * h];
    for (x, y, p) in image.enumerate_pixels() {
        let at = y as usize * stride + x as usize * 4;
        data[at..at + 4].copy_from_slice(&[p[0], p[1], p[2], (x % 251) as u8]);
    }
    let source = ImageBufferRef::new(
        &data,
        image.width(),
        image.height(),
        stride,
        PixelFormat::Rgba8,
    );
    let marked = geometric::embed_text(source, "order-7731", &config()).unwrap();
    assert_eq!((marked.stride, marked.data.len()), (stride, data.len()));
    for (before, after) in data.chunks(stride).zip(marked.data.chunks(stride)) {
        assert_eq!(before[w * 4..], after[w * 4..]);
        let alpha = |row: &[u8]| {
            row[..w * 4]
                .iter()
                .skip(3)
                .step_by(4)
                .copied()
                .collect::<Vec<_>>()
        };
        assert_eq!(alpha(before), alpha(after));
    }
    assert_eq!(
        geometric::extract_text(marked.as_ref(), &config()).unwrap(),
        "order-7731"
    );
}

fn psnr(a: &RgbImage, b: &RgbImage) -> f64 {
    let square = |(a, b): (&u8, &u8)| (f64::from(*a) - f64::from(*b)).powi(2);
    let mse = a.iter().zip(b.iter()).map(square).sum::<f64>() / a.len() as f64;
    10.0 * (255.0_f64.powi(2) / mse).log10()
}

#[test]
fn flat_images_keep_their_quality() {
    thread::scope(|scope| {
        for (w, h) in [(640, 480), (1200, 500), (300, 200), (192, 1100)] {
            scope.spawn(move || {
                for gray in [0, 128, 255] {
                    let image = RgbImage::from_pixel(w, h, Rgb([gray; 3]));
                    let marked = embed(&image, &ID);
                    let quality = psnr(&image, &marked);
                    assert!(quality > 42.0, "{w}x{h} gray {gray}: {quality} dB");
                    let read = geometric::extract_payload(view(&jpeg(&marked, 90)), &config());
                    assert_eq!(read.as_deref(), Ok(&ID[..]), "{w}x{h} gray {gray}");
                }
            });
        }
    });
}

/// Pictures without natural statistics must not get a visible change.
#[test]
fn unusual_images_keep_their_quality() {
    type Pattern = (&'static str, fn(u32, u32) -> u8);
    let patterns: [Pattern; 5] = [
        ("halves", |x, _| if x < 300 { 0 } else { 255 }),
        ("pixels", |x, y| if (x + y) % 2 == 0 { 0 } else { 255 }),
        ("ramp", |x, _| (x / 3) as u8),
        ("lines", |_, y| if y % 16 == 0 { 0 } else { 250 }),
        (
            "spot",
            |x, y| if x / 8 == 40 && y / 8 == 30 { 0 } else { 200 },
        ),
    ];
    thread::scope(|scope| {
        for (name, pattern) in patterns {
            scope.spawn(move || {
                let image = RgbImage::from_fn(700, 520, |x, y| Rgb([pattern(x, y); 3]));
                // A refusal is safe. A damaged picture is not.
                match geometric::embed_payload(view(&image), &ID, &config()) {
                    Ok(marked) => {
                        let marked = RgbImage::from_raw(700, 520, marked.data).unwrap();
                        let quality = psnr(&image, &marked);
                        assert!(quality > 36.0, "{name}: {quality} dB");
                    }
                    Err(error) => assert!(matches!(error, WatermarkError::DecodeError(_))),
                }
            });
        }
    });
}
