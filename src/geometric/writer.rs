//! Add the signal to the pixels, with the least visible change that the
//! picture and later compression permit.

use super::{
    carrier::{band, canonical_size, Carrier, HIGH, SIZE},
    code,
    plane::Plane,
    reader,
    rehearse::compress,
    view::{Map, View},
    Frame,
};
use crate::{prng, ImageBufferRef, WatermarkConfig, WatermarkError, WatermarkedImage};

/// Signal over the visibility threshold for a unit level.
const UNIT: f32 = 0.1;
/// Larger images compute the signal at this area, to bound the memory use.
const WORK_AREA: f32 = 1600.0 * 1600.0;
/// JPEG quality that the signal must survive.
const REHEARSAL: f32 = 30.0;
/// Luma weights of the channels.
const WEIGHTS: [f32; 3] = [0.299, 0.587, 0.114];

/// Overall gain for the configured strength. Medium has the image quality
/// of current neural watermarks (47 dB PSNR).
fn gain(config: &WatermarkConfig) -> f32 {
    0.965 * (config.strength.coefficient_margin() / 30.0).sqrt()
}

pub(super) fn embed(
    image: ImageBufferRef<'_>,
    bytes: &[u8],
    config: &WatermarkConfig,
) -> Result<WatermarkedImage, WatermarkError> {
    let schedule = prng::KeySchedule::derive(&config.key);
    let carrier = Carrier::new(&schedule);
    let band = band(HIGH);
    let frame = Frame::new(bytes)?;
    let coded = code::encode(&frame.bits(&schedule));

    let (w, h) = (image.width as usize, image.height as usize);
    let shrink = (WORK_AREA / (w as f32 * h as f32)).sqrt().min(1.0);
    let work = |n: usize| ((n as f32 * shrink).round() as usize).max(1);
    let luma = Plane::read(image, work(w), work(h));
    let (cw, ch) = canonical_size(w, h);
    let mask = luma.visibility();

    // The signal for the amplitudes of the coded bits and of the pilots.
    let render = |data: &[f32], pilot: f32| {
        let signed: Vec<f32> = data.iter().zip(&coded).map(|(a, c)| a * c).collect();
        let field = carrier.field(&signed, pilot, &band);
        let part = field
            .as_chunks::<SIZE>()
            .0
            .iter()
            .take(ch)
            .flat_map(|r| &r[..cw])
            .copied()
            .collect();
        let mut out = Plane {
            w: cw,
            h: ch,
            data: part,
        }
        .resize(luma.w, luma.h);
        out.data
            .iter_mut()
            .zip(&mask.data)
            .for_each(|(v, m)| *v *= m * UNIT);
        out
    };
    // What the reader gets for each coded bit. Positive values are correct.
    let read = |luma: &Plane| -> Result<Vec<f32>, WatermarkError> {
        let canvas = View::new(luma)
            .rectify(&Map::scale(1.0, 1.0))
            .ok_or_else(super::unsuitable)?;
        let mut soft = carrier.collect(&carrier.matched(&band, canvas.canvas), coded.len());
        soft.iter_mut().zip(&coded).for_each(|(s, c)| *s *= c);
        Ok(soft)
    };

    let host = read(&luma)?;
    let uniform = vec![1.0; coded.len()];
    let marked = luma.plus(&render(&uniform, 1.0));
    let seen = read(&marked)?;
    let response = (mean(&seen) - mean(&host)).max(1e-9);

    // A busy picture is more noise for the reader, but it also hides more.
    // Compression erases weak detail in a smooth picture. Smooth and large
    // pictures need the least.
    let noise = (host.iter().map(|v| v * v).sum::<f32>() / host.len() as f32).sqrt() / response;
    let after = read(&compress(&marked, REHEARSAL))?;
    let kept = mean(&after).max(1e-9);
    let spread = after.iter().map(|v| (v - kept).powi(2)).sum::<f32>() / after.len() as f32;
    let busy = (noise / 0.36).powf(0.8);
    let fragile = (spread.sqrt() / kept / 0.8).sqrt();
    let level = busy.max(fragile).clamp(0.6, 1.4) * gain(config);

    // The writer knows the interference from the picture. Bits that it helps
    // need less amplitude, and bits that it disturbs get more.
    let mut data = uniform;
    let mut seen = seen;
    for round in 0..2 {
        if round > 0 {
            seen = read(&luma.plus(&render(&data, level)))?;
        }
        let offset: Vec<f32> = seen
            .iter()
            .zip(&data)
            .map(|(s, a)| s / response - a)
            .collect();
        data = fill(&offset, level);
    }

    let mut out = image.data.to_vec();
    let channels = image.pixel_format.channels();
    // Follow the luma weights in part. It takes a smaller total change.
    let share = WEIGHTS.map(|v| 0.7 + 0.3 * v / WEIGHTS.iter().map(|w| w * w).sum::<f32>());
    render(&data, level).resized_rows(w, h, |y, row| {
        let line = &mut out[y * image.stride..][..w * channels];
        for (pixel, delta) in line.chunks_exact_mut(channels).zip(row) {
            for (v, k) in pixel.iter_mut().zip(share) {
                *v = (*v as f32 + delta * k).round().clamp(0.0, 255.0) as u8;
            }
        }
    });
    let result = WatermarkedImage {
        data: out,
        width: image.width,
        height: image.height,
        stride: image.stride,
        pixel_format: image.pixel_format,
    };
    if reader::unedited(result.as_ref(), &carrier, &schedule).as_deref() == Some(bytes) {
        Ok(result)
    } else {
        Err(WatermarkError::DecodeError(
            "geometric watermark failed read-back verification".into(),
        ))
    }
}

fn mean(v: &[f32]) -> f32 {
    v.iter().sum::<f32>() / v.len() as f32
}

/// Amplitudes that lift every bit to one common level. The mean power never
/// exceeds the square of `level`, so the picture is safe for any offsets.
fn fill(offset: &[f32], level: f32) -> Vec<f32> {
    let amplitudes = |t: f32| offset.iter().map(move |h| (t - h).max(0.0));
    let mut low = offset.iter().copied().fold(f32::INFINITY, f32::min);
    let mut high = offset.iter().copied().fold(f32::NEG_INFINITY, f32::max) + level;
    for _ in 0..40 {
        let t = (low + high) / 2.0;
        let power = amplitudes(t).map(|a| a * a).sum::<f32>() / offset.len() as f32;
        if power > level * level {
            high = t;
        } else {
            low = t;
        }
    }
    amplitudes(low).collect()
}

#[cfg(test)]
mod tests {
    use super::fill;

    #[test]
    fn power_has_a_limit_for_any_offset() {
        for scale in [0.0, 1.0, 1e3, 1e8] {
            let offset: Vec<f32> = (0..512).map(|i| (i % 37) as f32 * scale - 300.0).collect();
            let data = fill(&offset, 0.8);
            let power = data.iter().map(|a| a * a).sum::<f32>() / 512.0;
            assert!(power <= 0.65, "scale {scale}: {power}");
        }
    }
}
