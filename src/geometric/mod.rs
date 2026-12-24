//! Authenticated identifiers that survive crops, rotations, resizing,
//! mirroring, perspective and compression. No model and no original image is
//! necessary to read them.
//!
//! Each part of the image carries every bit of the identifier, and a sparse
//! set of keyed waves tells the reader how the image was transformed.

mod carrier;
mod code;
mod fft;
mod place;
mod plane;
mod polish;
mod reader;
mod rehearse;
mod search;
mod view;
mod writer;

use crate::{
    color, payload, prng, ImageBufferRef, ThreadConfig, WatermarkConfig, WatermarkError,
    WatermarkedImage,
};
use std::thread;

/// Longest identifier in bytes. Identifiers up to 12 bytes are the strongest
/// choice, because fewer bits share the same signal.
pub const MAX_PAYLOAD: usize = 24;
/// Minimum width and height for embedding, in pixels. Recovery after edits
/// is reliable from approximately 320 pixels.
pub const MIN_SIDE: u32 = 192;
/// Largest ratio between the sides for embedding. Split a longer strip, and
/// embed each part. Crops of a strip are reliable up to a ratio of 7.
pub const MAX_RATIO: u32 = 10;
/// Authentication tag in bytes. A read checks fewer than 2^10 candidates, so
/// a false identifier has a probability below 2^-22.
const TAG: usize = 4;
/// Payload lengths on the wire. Shorter identifiers get zero padding.
const CLASSES: [usize; 5] = [8, 12, 16, 20, 24];

/// Embed 1 to 24 bytes. The output keeps the dimensions, stride and format.
/// A read-back check verifies the returned pixels, before any file encoding.
/// `config.robustness` has no effect on this format.
pub fn embed_payload(
    image: ImageBufferRef<'_>,
    bytes: &[u8],
    config: &WatermarkConfig,
) -> Result<WatermarkedImage, WatermarkError> {
    color::validate_image(image)?;
    config.validate()?;
    let (short, long) = (image.width.min(image.height), image.width.max(image.height));
    if short < MIN_SIDE || long.div_ceil(MAX_RATIO) > short {
        return Err(unsuitable());
    }
    writer::embed(image, bytes, config)
}

/// Embed UTF-8 text of 1 to 24 bytes.
pub fn embed_text(
    image: ImageBufferRef<'_>,
    text: &str,
    config: &WatermarkConfig,
) -> Result<WatermarkedImage, WatermarkError> {
    embed_payload(image, text.as_bytes(), config)
}

/// Read an identifier. The strength in `config` has no effect. The search for
/// a perspective uses `config.threads`. It runs only if simpler reads fail.
pub fn extract_payload(
    image: ImageBufferRef<'_>,
    config: &WatermarkConfig,
) -> Result<Vec<u8>, WatermarkError> {
    color::validate_image(image)?;
    config.validate()?;
    if image.width < MIN_SIDE / 2 || image.height < MIN_SIDE / 2 {
        return Err(WatermarkError::NoWatermarkFound);
    }
    let schedule = prng::KeySchedule::derive(&config.key);
    let threads = match config.threads {
        ThreadConfig::Auto => thread::available_parallelism().map_or(1, |n| n.get().min(8)),
        ThreadConfig::Single => 1,
        ThreadConfig::Fixed(count) => count,
    };
    reader::extract(image, &schedule, threads).ok_or(WatermarkError::NoWatermarkFound)
}

/// Read an identifier that is UTF-8 text.
pub fn extract_text(
    image: ImageBufferRef<'_>,
    config: &WatermarkConfig,
) -> Result<String, WatermarkError> {
    String::from_utf8(extract_payload(image, config)?)
        .map_err(|_| WatermarkError::DecodeError("payload is not UTF-8 text".into()))
}

fn unsuitable() -> WatermarkError {
    WatermarkError::InvalidImageDimensions(format!(
        "geometric watermark requires sides of at least {MIN_SIDE} pixels \
         and a ratio of at most {MAX_RATIO}:1"
    ))
}

/// The identifier with its padding.
struct Frame<'a> {
    bytes: &'a [u8],
    class: usize,
}

impl<'a> Frame<'a> {
    fn new(bytes: &'a [u8]) -> Result<Self, WatermarkError> {
        if bytes.is_empty() {
            return Err(WatermarkError::InvalidConfig("the payload is empty".into()));
        }
        let class = CLASSES.into_iter().find(|c| *c >= bytes.len());
        let class = class.ok_or(WatermarkError::CapacityExceeded {
            required_bits: bytes.len().saturating_mul(8),
            available_bits: MAX_PAYLOAD * 8,
        })?;
        Ok(Self { bytes, class })
    }

    /// Number of coded bits for a payload class.
    fn coded_len(class: usize) -> usize {
        (class + TAG) * 8 * code::RATE
    }

    fn tag(&self, schedule: &prng::KeySchedule) -> [u8; TAG] {
        let mut hasher = blake3::Hasher::new_keyed(&schedule.mac);
        hasher.update(b"geometric-tag-v1");
        hasher.update(&[self.class as u8, self.bytes.len() as u8]);
        hasher.update(self.bytes);
        let hash = hasher.finalize();
        std::array::from_fn(|i| hash.as_bytes()[i])
    }

    fn bits(&self, schedule: &prng::KeySchedule) -> Vec<bool> {
        let mut raw = self.bytes.to_vec();
        raw.resize(self.class, 0);
        raw.extend(self.tag(schedule));
        prng::xor_keystream(&mut raw, &schedule.whitening, b"geometric-frame-v1");
        (0..raw.len() * 8)
            .map(|i| payload::byte_bit(&raw, i))
            .collect()
    }

    /// Authenticate decoded bits. The tag also covers the length, so each
    /// possible padding needs one check.
    fn open(bits: &[bool], schedule: &prng::KeySchedule) -> Option<Vec<u8>> {
        let mut raw = vec![0; bits.len() / 8];
        bits.iter()
            .enumerate()
            .for_each(|(i, b)| payload::set_byte_bit(&mut raw, i, *b));
        prng::xor_keystream(&mut raw, &schedule.whitening, b"geometric-frame-v1");
        let (padded, tag) = raw.split_at(raw.len() - TAG);
        let used = padded.iter().rposition(|b| *b != 0).map_or(1, |i| i + 1);
        (used..=padded.len()).find_map(|length| {
            let frame = Frame {
                bytes: &padded[..length],
                class: padded.len(),
            };
            (frame.tag(schedule) == tag).then(|| frame.bytes.to_vec())
        })
    }
}
