//! The grid follows image proportions, so the reader does not need the
//! original pixel dimensions. No whole-image resampling is required.

use super::{CELLS, SIDE};
use crate::{color, prng, ImageBufferRef};

const PHASES: usize = 4;

struct Axis {
    bounds: [usize; SIDE + 1],
    weights: [Vec<f32>; PHASES],
}

impl Axis {
    fn new(length: u32) -> Self {
        let bounds: [usize; SIDE + 1] = std::array::from_fn(|i| {
            ((i as u64 * length as u64 + SIDE as u64 / 2) / SIDE as u64) as usize
        });
        let weights = std::array::from_fn(|phase| Self::weights(length, &bounds, phase));
        Self { bounds, weights }
    }

    fn weights(length: u32, bounds: &[usize; SIDE + 1], phase: usize) -> Vec<f32> {
        let mut weights = vec![0.0; length as usize];
        let scale = SIDE as f64 / length as f64;
        for cell in 0..SIDE {
            let start = bounds[cell];
            let samples = &mut weights[start..bounds[cell + 1]];
            let n = samples.len() as f32;
            for (i, sample) in samples.iter_mut().enumerate() {
                let t = (start as f64 + i as f64 + 0.5) * scale - cell as f64;
                *sample = (std::f64::consts::TAU * t + std::f64::consts::FRAC_PI_4 * phase as f64)
                    .sin() as f32;
            }
            // Fractional boundaries can produce a nonzero mean. Remove it
            // so a change in brightness cannot bias a cell's decision.
            let mean = samples.iter().sum::<f32>() / n;
            let energy = samples.iter().map(|v| (v - mean).powi(2)).sum::<f32>();
            let normalizer = (n / energy).sqrt();
            for sample in samples {
                *sample = (*sample - mean) * normalizer;
            }
        }
        weights
    }

    fn cell(&self, index: usize, phase: usize) -> (usize, &[f32]) {
        let start = self.bounds[index];
        (start, &self.weights[phase][start..self.bounds[index + 1]])
    }
}

pub(super) struct Grid {
    x: Axis,
    y: Axis,
    texture_gain: f32,
    phases: Vec<u8>,
}

impl Grid {
    pub(super) fn new(image: ImageBufferRef<'_>, schedule: &prng::KeySchedule) -> Self {
        let pitch = image.width.min(image.height) as f32 / SIDE as f32;
        // Different phases in adjacent cells suppress a regular lattice on
        // flat backgrounds. They do not depend on the pixel dimensions.
        let mut phases = vec![0; CELLS];
        prng::xor_keystream(&mut phases, &schedule.placement, b"resilient-phase-v1");
        Self {
            x: Axis::new(image.width),
            y: Axis::new(image.height),
            texture_gain: (6.0 / pitch).powi(2).min(1.0),
            phases,
        }
    }

    pub(super) fn cell(&self, index: usize, image: ImageBufferRef<'_>) -> Cell<'_> {
        let phase = self.phases[index] as usize;
        let (x, wx) = self.x.cell(index % SIDE, phase % PHASES);
        let (y, wy) = self.y.cell(index / SIDE, phase / PHASES % PHASES);
        let channels = image.pixel_format.channels();
        Cell {
            start: y * image.stride + x * channels,
            texture_gain: self.texture_gain,
            wx,
            wy,
        }
    }
}

pub(super) struct Cell<'a> {
    start: usize,
    texture_gain: f32,
    wx: &'a [f32],
    wy: &'a [f32],
}

impl Cell<'_> {
    pub(super) fn measure(&self, image: ImageBufferRef<'_>, base: f32) -> (f32, f32) {
        let channels = image.pixel_format.channels();
        let mut sum = 0.0;
        let mut light = 0.0;
        let mut squared = 0.0;
        for (y, &wy) in self.wy.iter().enumerate() {
            let row = self.start + y * image.stride;
            let mut horizontal = 0.0;
            for (x, &wx) in self.wx.iter().enumerate() {
                let offset = row + x * channels;
                let value = color::luma(&image.data[offset..], image.pixel_format) - 128.0;
                horizontal += wx * value;
                light += value;
                squared += value * value;
            }
            sum += horizontal * wy;
        }
        let n = (self.wx.len() * self.wy.len()) as f32;
        let projected = sum / n;
        // Remove the carrier's energy before estimating the local texture,
        // so the reader can use the same estimate after embedding.
        let mean = light / n;
        let variance = squared / n - mean.powi(2) - projected.powi(2);
        let deviation = variance.max(0.0).sqrt();
        let texture = (deviation / 24.0).min(2.0);
        let flat = (1.0 - deviation / 10.0).max(0.0);
        // Small cells need more signal after JPEG encoding. Reduce the
        // amplitude on smooth backgrounds, except where clipping would
        // discard one half of the signal on near-black or near-white cells.
        let headroom = 127.5 - (mean + 0.5).abs();
        let clipping = (1.0 - headroom / 5.0).clamp(0.0, 1.0);
        let gain = 1.0 + texture * self.texture_gain - 0.60 * flat * (1.0 - self.texture_gain);
        (projected, base * gain * (1.0 + 0.85 * flat * clipping))
    }

    pub(super) fn embed(
        &self,
        image: ImageBufferRef<'_>,
        output: &mut [u8],
        sign: f32,
        margin: f32,
    ) {
        let (value, margin) = self.measure(image, margin);
        let adjustment = margin - value * sign;
        // Leave strong edges alone. Their projections cannot carry a
        // reliable bit without conspicuous changes to the image.
        if adjustment <= 0.0 || adjustment > margin * 3.0 {
            return;
        }
        let channels = image.pixel_format.channels();
        for (y, &wy) in self.wy.iter().enumerate() {
            let row = self.start + y * image.stride;
            for (x, &wx) in self.wx.iter().enumerate() {
                let offset = row + x * channels;
                let delta = (adjustment * sign * wy * wx).clamp(-20.0, 20.0);
                color::add_luma_delta(&mut output[offset..], image.pixel_format, delta);
            }
        }
    }
}
