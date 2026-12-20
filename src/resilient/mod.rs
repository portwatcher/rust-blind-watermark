//! Opt-in watermarking for short identifiers. The carrier uses a fixed
//! relative grid and a convolutional code with soft-decision decoding.
//! The original `bwm` functions keep their original wire format.

mod code;
mod grid;

use crate::{
    color, payload, prng, CapacityInfo, ImageBufferRef, RobustnessProfile, WatermarkConfig,
    WatermarkError, WatermarkedImage,
};

const SIDE: usize = 72;
const CELLS: usize = SIDE * SIDE;
/// Minimum input width and height for embedding, in pixels.
pub const MIN_SIDE: u32 = (SIDE * 4) as u32;
/// A resampled image still needs three samples per carrier period.
pub const MIN_READ_SIDE: u32 = (SIDE * 3) as u32;

/// Return the net payload capacity after channel coding and authentication.
pub fn capacity(
    image: ImageBufferRef<'_>,
    config: &WatermarkConfig,
) -> Result<CapacityInfo, WatermarkError> {
    layout(image, config, MIN_SIDE)
}

fn layout(
    image: ImageBufferRef<'_>,
    config: &WatermarkConfig,
    minimum: u32,
) -> Result<CapacityInfo, WatermarkError> {
    color::validate_image(image)?;
    config.validate()?;
    if image.width < minimum || image.height < minimum {
        return Err(WatermarkError::InvalidImageDimensions(format!(
            "resilient watermark requires both dimensions to be at least {minimum}"
        )));
    }
    let copies = match config.robustness {
        RobustnessProfile::Fast => 1,
        RobustnessProfile::Balanced => 2,
        RobustnessProfile::Robust => 3,
    };
    let frame_bytes = code::frame_bytes(CELLS / copies);
    Ok(CapacityInfo {
        width: image.width,
        height: image.height,
        tile_count: CELLS,
        repetition_factor: copies,
        usable_bits: frame_bytes * 8,
        frame_overhead_bytes: payload::HEADER_LEN,
        max_payload_bytes: frame_bytes - payload::HEADER_LEN,
    })
}

/// Embed UTF-8 text. The output keeps the input dimensions, stride and format.
/// A read-back check verifies the returned pixels, before any file encoding.
pub fn embed_text(
    image: ImageBufferRef<'_>,
    text: &str,
    config: &WatermarkConfig,
) -> Result<WatermarkedImage, WatermarkError> {
    embed(image, text.as_bytes(), payload::TYPE_TEXT_UTF8, config)
}

/// Embed arbitrary bytes in the resilient format.
pub fn embed_payload(
    image: ImageBufferRef<'_>,
    bytes: &[u8],
    config: &WatermarkConfig,
) -> Result<WatermarkedImage, WatermarkError> {
    embed(image, bytes, payload::TYPE_BINARY, config)
}

fn positions(schedule: &prng::KeySchedule) -> Vec<usize> {
    prng::shuffled_indices(CELLS, &schedule.placement, b"resilient-grid-v1")
}

fn margin(config: &WatermarkConfig) -> f32 {
    // Projected luma units. The High preset targets about 1.92 units
    // before the local adjustment for cell size, texture and clipping.
    config.strength.coefficient_margin() / 24.0
}

fn embed(
    image: ImageBufferRef<'_>,
    bytes: &[u8],
    kind: u8,
    config: &WatermarkConfig,
) -> Result<WatermarkedImage, WatermarkError> {
    let info = capacity(image, config)?;
    if bytes.len() > info.max_payload_bytes {
        return Err(WatermarkError::CapacityExceeded {
            required_bits: bytes
                .len()
                .saturating_add(payload::HEADER_LEN)
                .saturating_mul(8),
            available_bits: info.usable_bits,
        });
    }
    let mut frame = payload::build_frame(bytes, kind, &config.key)?;
    let end = frame.len();
    frame.resize(info.usable_bits / 8, 0);
    let schedule = prng::KeySchedule::derive(&config.key);
    prng::xor_keystream(
        &mut frame[end..],
        &schedule.whitening,
        b"resilient-padding-v1",
    );
    let symbols = code::encode(&frame);
    let grid = grid::Grid::new(image, &schedule);
    // Scatter the symbols, then visit pixels in spatial order in both
    // passes. The encoded frame can leave a few cells unused.
    let mut assignments = vec![0.0; CELLS];
    for (tiles, &symbol) in positions(&schedule)
        .chunks_exact(info.repetition_factor)
        .zip(&symbols)
    {
        for &tile in tiles {
            assignments[tile] = symbol;
        }
    }
    let mut data = image.data.to_vec();
    let scale = margin(config);
    for (tile, symbol) in assignments.into_iter().enumerate() {
        if symbol != 0.0 {
            grid.cell(tile, image)
                .embed(image, &mut data, symbol, scale);
        }
    }
    let result = WatermarkedImage {
        data,
        width: image.width,
        height: image.height,
        stride: image.stride,
        pixel_format: image.pixel_format,
    };
    match recover(result.as_ref(), config) {
        Ok(decoded) if decoded.kind == kind && decoded.bytes == bytes => Ok(result),
        _ => Err(WatermarkError::DecodeError(
            "resilient watermark failed read-back verification".into(),
        )),
    }
}

/// Authenticate and read text. Also accepts legacy images with the same config.
pub fn extract_text(
    image: ImageBufferRef<'_>,
    config: &WatermarkConfig,
) -> Result<String, WatermarkError> {
    match recover(image, config) {
        Ok(frame) => crate::extract::decoded_text(frame),
        Err(_) => crate::extract_text(image, config),
    }
}

/// Authenticate and read bytes, including legacy frames with the same config.
pub fn extract_payload(
    image: ImageBufferRef<'_>,
    config: &WatermarkConfig,
) -> Result<Vec<u8>, WatermarkError> {
    match recover(image, config) {
        Ok(frame) => Ok(frame.bytes),
        Err(_) => crate::extract_payload(image, config),
    }
}

fn recover(
    image: ImageBufferRef<'_>,
    config: &WatermarkConfig,
) -> Result<payload::DecodedPayload, WatermarkError> {
    let info = layout(image, config, MIN_READ_SIDE)?;
    let schedule = prng::KeySchedule::derive(&config.key);
    let grid = grid::Grid::new(image, &schedule);
    let scale = margin(config);
    let evidence: Vec<f32> = (0..CELLS)
        .map(|tile| {
            let (value, target) = grid.cell(tile, image).measure(image, scale);
            value / target
        })
        .collect();
    let order = positions(&schedule);
    // Recompression can attenuate the carrier. A second pass reweights
    // the same observations without re-reading the pixels. In either
    // pass, unusually large projections are likely to be natural edges.
    let decode = |gain: f32| {
        let symbols: Vec<f32> = order
            .chunks_exact(info.repetition_factor)
            .map(|copies| {
                copies
                    .iter()
                    .map(|&i| evidence[i] * gain)
                    .filter(|v| v.abs() <= 1.8)
                    .map(|v| v.clamp(-1.0, 1.0))
                    .sum()
            })
            .collect();
        payload::decode_frame(&code::decode(&symbols), &config.key)
    };
    decode(1.0).or_else(|_| decode(2.0))
}
