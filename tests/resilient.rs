use bwm::{
    resilient, ImageBufferRef, PixelFormat, RobustnessProfile, WatermarkConfig, WatermarkError,
    WatermarkKey, WatermarkStrength,
};
use image::{codecs::jpeg::JpegEncoder, imageops, ExtendedColorType, Rgb, RgbImage};

const TEXT: &str = "bwm-recovery-test-01234567890123456789";

fn config() -> WatermarkConfig {
    WatermarkConfig {
        strength: WatermarkStrength::High,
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

fn texture(n: u32) -> RgbImage {
    RgbImage::from_fn(n, n, |x, y| {
        Rgb([
            (x * 37 + y * 17 + (x ^ y)) as u8,
            (x * 11 + y * 53 + x / 3) as u8,
            (x * 29 + y * 7 + y / 5) as u8,
        ])
    })
}

fn as_image(marked: bwm::WatermarkedImage) -> RgbImage {
    RgbImage::from_raw(marked.width, marked.height, marked.data).unwrap()
}

fn inpaint(image: &RgbImage) -> RgbImage {
    use std::io::Write;
    use std::process::{Command, Stdio};

    assert_eq!(image.dimensions(), (1920, 800));
    let mut child = Command::new("node")
        .arg("tests/support/migan.cjs")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .expect("Install Node.js to run this optional test");
    child.stdin.take().unwrap().write_all(image).unwrap();
    let result = child.wait_with_output().unwrap();
    assert!(result.status.success());
    let edited = RgbImage::from_raw(1920, 800, result.stdout).unwrap();
    let changed = edited
        .enumerate_pixels()
        .filter(|(x, y, p)| {
            (480..1440).contains(x) && (300..500).contains(y) && *p != image.get_pixel(*x, *y)
        })
        .count();
    assert!(
        changed > 960 * 200 / 2,
        "model did not replace the test region"
    );
    edited
}

#[test]
#[ignore = "requires local MI-GAN weights and ONNX Runtime. See README"]
fn recovers_text_after_migan_inpainting_and_resize() {
    let original = image::load_from_memory(include_bytes!("fixtures/test.jpg"))
        .unwrap()
        .into_rgb8();
    let cfg = config();
    let pixels = as_image(resilient::embed_text(view(&original), TEXT, &cfg).unwrap());
    let edited = inpaint(&jpeg(&pixels, 95));
    let smaller = imageops::resize(&edited, 1440, 600, imageops::FilterType::Triangle);
    for image in [edited, smaller] {
        assert_eq!(
            resilient::extract_text(view(&jpeg(&image, 95)), &cfg).unwrap(),
            TEXT
        );
    }
}

#[test]
fn robust_mode_keeps_text_after_resize_below_embedding_limit() {
    let mut cfg = config();
    cfg.robustness = RobustnessProfile::Robust;
    let image = RgbImage::from_pixel(451, 300, Rgb([123, 145, 80]));
    let marked = as_image(resilient::embed_text(view(&image), TEXT, &cfg).unwrap());
    let smaller = imageops::resize(&marked, 338, 225, imageops::FilterType::Triangle);
    assert!(resilient::capacity(view(&smaller), &cfg).is_err());
    assert_eq!(resilient::extract_text(view(&smaller), &cfg).unwrap(), TEXT);
}

#[test]
fn saturated_backgrounds_survive_jpeg_without_excessive_changes() {
    let cfg = config();
    for gray in [0, 255] {
        let image = RgbImage::from_pixel(384, 384, Rgb([gray; 3]));
        let marked = as_image(resilient::embed_text(view(&image), TEXT, &cfg).unwrap());
        assert!(marked.iter().all(|v| v.abs_diff(gray) <= 20));
        assert_eq!(
            resilient::extract_text(view(&jpeg(&marked, 80)), &cfg).unwrap(),
            TEXT
        );
    }
}

#[test]
fn full_text_survives_center_replacement_resize_and_jpeg() {
    let cfg = config();
    let original = image::load_from_memory(include_bytes!("fixtures/test.jpg"))
        .unwrap()
        .into_rgb8();
    let (w, h) = original.dimensions();
    let marked = as_image(resilient::embed_text(view(&original), TEXT, &cfg).unwrap());
    let mse = marked
        .iter()
        .zip(original.iter())
        .map(|(a, b)| (f64::from(*a) - f64::from(*b)).powi(2))
        .sum::<f64>()
        / original.len() as f64;
    let psnr = 10.0 * (255.0_f64.powi(2) / mse).log10();
    assert!(psnr >= 39.0, "fixture PSNR {psnr} dB");

    let mut delivered = jpeg(&marked, 95);
    let area = imageops::crop_imm(&original, w / 4, 3 * h / 8, w / 2, h / 4);
    imageops::replace(
        &mut delivered,
        &area.to_image(),
        (w / 4).into(),
        (3 * h / 8).into(),
    );
    let resized = imageops::resize(&delivered, w / 2, h / 2, imageops::FilterType::Triangle);
    let edited = jpeg(&resized, 85);
    assert_eq!(resilient::extract_text(view(&edited), &cfg).unwrap(), TEXT);
}

#[test]
fn dense_small_image_survives_local_damage_and_recompression() {
    let original = texture(384);
    for seed in [3, 7, 31] {
        let mut cfg = config();
        cfg.key = WatermarkKey::from_bytes([seed; 32]);
        let marked = as_image(resilient::embed_text(view(&original), TEXT, &cfg).unwrap());
        let mut edited = jpeg(&marked, 95);
        let patch = imageops::crop_imm(&original, 96, 160, 192, 64).to_image();
        imageops::replace(&mut edited, &patch, 96, 160);
        let result = jpeg(&edited, 85);
        assert_eq!(resilient::extract_text(view(&result), &cfg).unwrap(), TEXT);
    }
}

#[test]
fn net_capacity_matches_the_encoder_for_every_profile() {
    let image = RgbImage::from_pixel(411, 397, Rgb([90, 120, 180]));
    let mut cfg = config();
    for (profile, maximum) in [
        (RobustnessProfile::Fast, 187),
        (RobustnessProfile::Balanced, 79),
        (RobustnessProfile::Robust, 43),
    ] {
        cfg.robustness = profile;
        let info = resilient::capacity(view(&image), &cfg).unwrap();
        assert_eq!(info.max_payload_bytes, maximum);
        let payload = vec![0xfe; maximum];
        let marked = resilient::embed_payload(view(&image), &payload, &cfg).unwrap();
        assert_eq!(
            resilient::extract_payload(marked.as_ref(), &cfg).unwrap(),
            payload
        );
        assert!(matches!(
            resilient::extract_text(marked.as_ref(), &cfg),
            Err(WatermarkError::DecodeError(_))
        ));
        assert!(matches!(
            resilient::embed_payload(view(&image), &vec![0; maximum + 1], &cfg),
            Err(WatermarkError::CapacityExceeded { .. })
        ));
    }
}

#[test]
fn preserves_alpha_and_padding_without_requiring_last_row_padding() {
    let (w, h) = (313usize, 331usize);
    let stride = w * 4 + 13;
    let data = vec![133; stride * h - 13];
    let input = ImageBufferRef::new(&data, w as u32, h as u32, stride, PixelFormat::Rgba8);
    let text = "作品 こんにちは 🎵";
    let cfg = WatermarkConfig::new(WatermarkKey::from_bytes([8; 32]));
    let marked = resilient::embed_text(input, text, &cfg).unwrap();
    assert_eq!(marked, resilient::embed_text(input, text, &cfg).unwrap());
    assert_eq!(marked.data.len(), data.len());
    for (i, byte) in marked.data.iter().enumerate() {
        let col = i % stride;
        if col >= w * 4 || col % 4 == 3 {
            assert_eq!(*byte, data[i]);
        }
    }
    assert_eq!(
        resilient::extract_text(marked.as_ref(), &cfg).unwrap(),
        text
    );
}

#[test]
fn reads_both_legacy_formats_and_keeps_legacy_encoder_unchanged() {
    let cfg = config();
    let image = texture(384);
    let old = bwm::embed_text(view(&image), TEXT, &cfg).unwrap();
    assert_eq!(resilient::extract_text(old.as_ref(), &cfg).unwrap(), TEXT);
    let binary = bwm::embed_payload(view(&image), &[0, 0x80, 0xff], &cfg).unwrap();
    assert_eq!(
        resilient::extract_payload(binary.as_ref(), &cfg).unwrap(),
        [0, 0x80, 0xff]
    );
    let new = resilient::embed_text(view(&image), TEXT, &cfg).unwrap();
    assert!(bwm::extract_text(new.as_ref(), &cfg).is_err());
}

#[test]
fn rejects_absent_damaged_and_wrong_key_images() {
    let cfg = config();
    let image = texture(384);
    assert!(resilient::extract_payload(view(&image), &cfg).is_err());
    let mut marked = resilient::embed_text(view(&image), TEXT, &cfg).unwrap();
    let mut wrong = cfg.clone();
    wrong.key = WatermarkKey::from_bytes([0; 32]);
    assert!(resilient::extract_text(marked.as_ref(), &wrong).is_err());
    let end = marked.data.len() * 9 / 10;
    marked.data[..end].fill(0);
    assert!(resilient::extract_text(marked.as_ref(), &cfg).is_err());
}

#[test]
fn rejects_invalid_layout_and_unreadable_output() {
    let mut cfg = config();
    let data = texture(resilient::MIN_SIDE);
    let input = view(&data);
    assert!(resilient::embed_text(
        ImageBufferRef {
            height: input.height - 1,
            ..input
        },
        TEXT,
        &cfg
    )
    .is_err());
    let broken = ImageBufferRef { stride: 1, ..input };
    assert!(resilient::extract_text(broken, &cfg).is_err());
    assert!(resilient::embed_text(broken, TEXT, &cfg).is_err());
    cfg.strength = WatermarkStrength::Custom {
        d1: 0.001,
        d2: None,
    };
    assert!(matches!(
        resilient::embed_text(input, TEXT, &cfg),
        Err(WatermarkError::DecodeError(_))
    ));
}
