use blind_watermark::{
    capacity, embed_payload, embed_text, extract_payload, extract_text, ColorMode, ImageBufferRef,
    PixelFormat, RobustnessProfile, ThreadConfig, WatermarkConfig, WatermarkError, WatermarkKey,
    WatermarkStrength,
};

fn config() -> WatermarkConfig {
    WatermarkConfig {
        key: WatermarkKey::from_bytes([7u8; 32]),
        strength: WatermarkStrength::High,
        robustness: RobustnessProfile::Balanced,
        color_mode: ColorMode::LumaOnly,
        threads: ThreadConfig::Single,
    }
}

fn rgb_image(width: usize, height: usize) -> Vec<u8> {
    let mut data = vec![0u8; width * height * 3];
    for y in 0..height {
        for x in 0..width {
            let offset = (y * width + x) * 3;
            data[offset] = (48 + ((x * 5 + y * 3) % 150)) as u8;
            data[offset + 1] = (58 + ((x * 2 + y * 7) % 145)) as u8;
            data[offset + 2] = (68 + ((x * 11 + y * 13) % 135)) as u8;
        }
    }
    data
}

fn rgba_image(width: usize, height: usize) -> Vec<u8> {
    let mut data = vec![0u8; width * height * 4];
    for y in 0..height {
        for x in 0..width {
            let offset = (y * width + x) * 4;
            data[offset] = (48 + ((x * 5 + y * 3) % 150)) as u8;
            data[offset + 1] = (58 + ((x * 2 + y * 7) % 145)) as u8;
            data[offset + 2] = (68 + ((x * 11 + y * 13) % 135)) as u8;
            data[offset + 3] = ((x * 17 + y * 19) % 251) as u8;
        }
    }
    data
}

fn rgb_ref(data: &[u8], width: usize, height: usize) -> ImageBufferRef<'_> {
    ImageBufferRef::new(
        data,
        width as u32,
        height as u32,
        width * 3,
        PixelFormat::Rgb8,
    )
}

fn rgba_ref(data: &[u8], width: usize, height: usize) -> ImageBufferRef<'_> {
    ImageBufferRef::new(
        data,
        width as u32,
        height as u32,
        width * 4,
        PixelFormat::Rgba8,
    )
}

#[test]
fn embeds_and_extracts_ascii_text() {
    let width = 384;
    let height = 384;
    let data = rgb_image(width, height);
    let watermarked =
        embed_text(rgb_ref(&data, width, height), "hello watermark", &config()).expect("embed");

    let extracted = extract_text(watermarked.as_ref(), &config()).expect("extract");
    assert_eq!(extracted, "hello watermark");
}

#[test]
fn embeds_and_extracts_utf8_text() {
    let width = 448;
    let height = 448;
    let data = rgb_image(width, height);
    let text = "watermark こんにちは 世界";
    let watermarked = embed_text(rgb_ref(&data, width, height), text, &config()).expect("embed");

    let extracted = extract_text(watermarked.as_ref(), &config()).expect("extract");
    assert_eq!(extracted, text);
}

#[test]
fn embeds_and_extracts_binary_payload() {
    let width = 384;
    let height = 384;
    let data = rgb_image(width, height);
    let payload = b"\x00\x01payload\xfe\xff";
    let watermarked =
        embed_payload(rgb_ref(&data, width, height), payload, &config()).expect("embed");

    let extracted = extract_payload(watermarked.as_ref(), &config()).expect("extract");
    assert_eq!(extracted, payload);
}

#[test]
fn wrong_key_fails_cleanly() {
    let width = 384;
    let height = 384;
    let data = rgb_image(width, height);
    let watermarked =
        embed_text(rgb_ref(&data, width, height), "secret", &config()).expect("embed");

    let mut wrong = config();
    wrong.key = WatermarkKey::from_bytes([8u8; 32]);
    let error = extract_text(watermarked.as_ref(), &wrong).expect_err("wrong key must fail");
    assert!(matches!(
        error,
        WatermarkError::NoWatermarkFound | WatermarkError::WrongKeyOrCorrupted
    ));
}

#[test]
fn unwatermarked_image_fails_cleanly() {
    let width = 384;
    let height = 384;
    let data = rgb_image(width, height);

    let error = extract_text(rgb_ref(&data, width, height), &config()).expect_err("no watermark");
    assert!(matches!(
        error,
        WatermarkError::NoWatermarkFound | WatermarkError::WrongKeyOrCorrupted
    ));
}

#[test]
fn rejects_payload_over_capacity() {
    let width = 64;
    let height = 64;
    let data = rgb_image(width, height);
    let payload = vec![b'x'; 64];

    let error = embed_payload(rgb_ref(&data, width, height), &payload, &config())
        .expect_err("payload should not fit");
    assert!(matches!(error, WatermarkError::CapacityExceeded { .. }));
}

#[test]
fn reports_capacity() {
    let width = 384;
    let height = 384;
    let data = rgb_image(width, height);
    let info = capacity(rgb_ref(&data, width, height), &config()).expect("capacity");

    assert_eq!(info.tile_count, 48 * 48);
    assert_eq!(info.repetition_factor, 3);
    assert!(info.max_payload_bytes > 0);
}

#[test]
fn preserves_alpha_channel() {
    let width = 384;
    let height = 384;
    let data = rgba_image(width, height);
    let watermarked =
        embed_text(rgba_ref(&data, width, height), "alpha", &config()).expect("embed");

    for pixel in 0..(width * height) {
        assert_eq!(watermarked.data[pixel * 4 + 3], data[pixel * 4 + 3]);
    }

    let extracted = extract_text(watermarked.as_ref(), &config()).expect("extract");
    assert_eq!(extracted, "alpha");
}

#[test]
fn deterministic_for_same_inputs() {
    let width = 384;
    let height = 384;
    let data = rgb_image(width, height);

    let one = embed_text(rgb_ref(&data, width, height), "deterministic", &config()).expect("one");
    let two = embed_text(rgb_ref(&data, width, height), "deterministic", &config()).expect("two");

    assert_eq!(one.data, two.data);
}

#[test]
fn invalid_stride_is_an_error() {
    let data = vec![0u8; 100];
    let image = ImageBufferRef::new(&data, 16, 16, 1, PixelFormat::Rgb8);

    let error = embed_text(image, "bad", &config()).expect_err("invalid image");
    assert!(matches!(error, WatermarkError::InvalidImageDimensions(_)));
}

#[test]
fn survives_mild_brightness_change() {
    let width = 512;
    let height = 512;
    let data = rgb_image(width, height);
    let watermarked =
        embed_text(rgb_ref(&data, width, height), "brightness", &config()).expect("embed");

    let mut brightened = watermarked.data.clone();
    for channel in brightened.iter_mut() {
        *channel = ((*channel as f32 * 1.08).round()).clamp(0.0, 255.0) as u8;
    }

    let image = rgb_ref(&brightened, width, height);
    let extracted = extract_text(image, &config()).expect("extract after brightness");
    assert_eq!(extracted, "brightness");
}

#[test]
fn survives_small_deterministic_noise() {
    let width = 512;
    let height = 512;
    let data = rgb_image(width, height);
    let watermarked = embed_text(rgb_ref(&data, width, height), "noise", &config()).expect("embed");

    let mut noisy = watermarked.data.clone();
    for (index, channel) in noisy.iter_mut().enumerate() {
        let delta = match index % 5 {
            0 => -2,
            1 => 1,
            2 => 2,
            3 => -1,
            _ => 0,
        };
        *channel = (*channel as i16 + delta).clamp(0, 255) as u8;
    }

    let image = rgb_ref(&noisy, width, height);
    let extracted = extract_text(image, &config()).expect("extract after noise");
    assert_eq!(extracted, "noise");
}
