//! The keyed signal: a sparse set of pilot waves that locate the image, and
//! a pseudorandom field that spreads every coded bit over the whole canvas.

use super::fft::{Fft, Spectrum};
use crate::prng;

/// Side of the square canvas, in canonical pixels.
pub(super) const SIZE: usize = 1024;
const AREA_SIDE: f32 = 512.0;
const MAX_SIDE: f32 = 1000.0;
const CELL_BLOCK: usize = 32;
pub(super) const PILOTS: usize = 32;
/// Radial range of the pilots, in cycles per canonical pixel.
const PILOT_RANGE: (f64, f64) = (0.06, 0.25);
/// Upper limit of the data signal, in cycles per canonical pixel.
pub(super) const HIGH: f32 = 0.25;
/// Share of the pilots in the power of the signal.
const PILOT_SHARE: f32 = 0.35;
/// Radius of the mean that estimates noise power, in frequency bins.
pub(super) const POWER_RADIUS: usize = 9;

/// Noise power that is always present. Without it, a flat picture would turn
/// rounding errors into evidence.
const QUIET: f32 = 100.0;

/// Dimensions at which the signal is defined. Small images keep their size.
pub(super) fn canonical_size(w: usize, h: usize) -> (usize, usize) {
    let scale = (AREA_SIDE / ((w * h) as f32).sqrt())
        .min(MAX_SIDE / w.max(h) as f32)
        .min(1.0);
    let fit = |n: usize| ((n as f32 * scale).round() as usize).max(1);
    (fit(w), fit(h))
}

#[derive(Clone, Copy)]
pub(super) struct Pilot {
    /// Frequency in cycles per canvas side.
    pub x: i32,
    pub y: i32,
    pub phase: f32,
}

impl Pilot {
    pub(super) fn bin(self) -> usize {
        let wrap = |v: i32| v.rem_euclid(SIZE as i32) as usize;
        wrap(self.y) * SIZE + wrap(self.x)
    }
}

pub(super) struct Carrier {
    pub fft: Fft,
    pub pilots: Vec<Pilot>,
    /// Sign in the top bit. The rest selects the coded bit, modulo their count.
    cells: Vec<u16>,
}

/// Pass band from 0.05 to `high` cycles per canonical pixel, as an amplitude
/// for each frequency bin.
pub(super) fn band(high: f32) -> Vec<f32> {
    let gain = |i: usize| {
        let r = i.max(1) as f32 / SIZE as f32;
        (1.0 / (1.0 + (0.05 / r).powi(8)) / (1.0 + (r / high).powi(12))).sqrt()
    };
    let radial: Vec<f32> = (0..=SIZE).map(gain).collect();
    let f = |i: usize| {
        if i > SIZE / 2 {
            i as f32 - SIZE as f32
        } else {
            i as f32
        }
    };
    (0..SIZE * SIZE)
        .map(|i| radial[f(i / SIZE).hypot(f(i % SIZE)).round() as usize])
        .collect()
}

impl Carrier {
    pub(super) fn new(schedule: &prng::KeySchedule) -> Self {
        let mut stream = prng::Blake3Stream::new(&schedule.placement, b"geometric-pilot-v1");
        let mut unit = || stream.next_u64() as f64 / u64::MAX as f64;
        let mut pilots: Vec<Pilot> = Vec::with_capacity(PILOTS);
        let (low, high) = PILOT_RANGE;
        while pilots.len() < PILOTS {
            let radius = (low * low + unit() * (high * high - low * low)).sqrt() * SIZE as f64;
            let (sin, cos) = (unit() * std::f64::consts::PI).sin_cos();
            let p = Pilot {
                x: (radius * cos).round() as i32,
                y: (radius * sin).round() as i32,
                phase: (unit() * std::f64::consts::TAU) as f32,
            };
            // Close neighbours would share one spectral peak.
            if pilots
                .iter()
                .all(|q| (q.x - p.x).pow(2) + (q.y - p.y).pow(2) > 144)
            {
                pilots.push(p);
            }
        }

        // Each block visits its cells in a random order, so every part of
        // the image holds nearly the same number of cells for each bit.
        let mut cells = vec![0_u16; SIZE * SIZE];
        let mut stream = prng::Blake3Stream::new(&schedule.placement, b"geometric-cells-v1");
        const N: usize = CELL_BLOCK * CELL_BLOCK;
        let mut order: Vec<u16> = (0..N as u16).collect();
        for block in 0..(SIZE / CELL_BLOCK).pow(2) {
            for i in (1..N).rev() {
                let r = u16::from_le_bytes([stream.next_u8(), stream.next_u8()]) as usize;
                order.swap(i, (r * (i + 1)) >> 16);
            }
            let base = stream.next_u64() as u16 & (N as u16 - 1);
            let start = block / (SIZE / CELL_BLOCK) * CELL_BLOCK * SIZE
                + block % (SIZE / CELL_BLOCK) * CELL_BLOCK;
            for (i, &v) in order.iter().enumerate() {
                cells[start + i / CELL_BLOCK * SIZE + i % CELL_BLOCK] = v + base;
            }
            for y in 0..CELL_BLOCK {
                for x in (0..CELL_BLOCK).step_by(8) {
                    let bits = stream.next_u8();
                    for i in 0..8 {
                        cells[start + y * SIZE + x + i] |= u16::from(bits >> i & 1) << 15;
                    }
                }
            }
        }
        Self {
            fft: Fft::new(SIZE),
            pilots,
            cells,
        }
    }

    /// Whitened matched filter. It divides out the noise at each frequency.
    pub(super) fn matched(&self, band: &[f32], canvas: Vec<f32>) -> Vec<f32> {
        let mut s = self.fft.forward(canvas);
        let smooth = smooth_power(&s, POWER_RADIUS, 1.0);
        for (((re, im), b), p) in s.re.iter_mut().zip(&mut s.im).zip(band).zip(&smooth) {
            let k = b / p;
            *re *= k;
            *im *= k;
        }
        self.fft.inverse(s)
    }

    /// Sum the whitened canvas over the cells of each coded bit.
    pub(super) fn collect(&self, canvas: &[f32], count: usize) -> Vec<f32> {
        // Gather by raw index first. It avoids a division for each cell.
        let mut raw = vec![0.0_f64; 2 * CELL_BLOCK * CELL_BLOCK];
        for (&cell, &v) in self.cells.iter().zip(canvas) {
            let v = if cell >> 15 == 1 { v } else { -v };
            raw[(cell & 0x7fff) as usize] += v as f64;
        }
        let mut out = vec![0.0_f32; count];
        raw.iter()
            .enumerate()
            .for_each(|(i, v)| out[i % count] += *v as f32);
        out
    }

    /// Build the canonical field for signed data amplitudes and a pilot
    /// amplitude. Unit amplitudes give a unit mean square.
    pub(super) fn field(&self, data: &[f32], pilot: f32, band: &[f32]) -> Vec<f32> {
        let plane = self
            .cells
            .iter()
            .map(|&c| {
                let v = data[(c & 0x7fff) as usize % data.len()];
                if c >> 15 == 1 {
                    v
                } else {
                    -v
                }
            })
            .collect();
        let mut s = self.fft.forward(plane);
        let power: f32 = band.iter().map(|b| b * b).sum::<f32>() / band.len() as f32;
        let scale = ((1.0 - PILOT_SHARE) / power).sqrt();
        for ((re, im), b) in s.re.iter_mut().zip(&mut s.im).zip(band) {
            *re *= b * scale;
            *im *= b * scale;
        }
        let line = pilot * (PILOT_SHARE * 2.0 / PILOTS as f32).sqrt() * (SIZE * SIZE) as f32 / 2.0;
        for p in &self.pilots {
            let (sin, cos) = p.phase.sin_cos();
            let mirrored = Pilot {
                x: -p.x,
                y: -p.y,
                ..*p
            };
            for (bin, sin) in [(p.bin(), sin), (mirrored.bin(), -sin)] {
                s.re[bin] += line * cos;
                s.im[bin] += line * sin;
            }
        }
        self.fft.inverse(s)
    }
}

/// Local mean of the power spectrum. It estimates the noise at each
/// frequency, including directional texture and JPEG block harmonics.
pub(super) fn smooth_power(s: &Spectrum, radius: usize, floor: f32) -> Vec<f32> {
    let power: Vec<f32> = s.re.iter().zip(&s.im).map(|(a, b)| a * a + b * b).collect();
    let mut out = blurred(&power, radius);
    // A floor keeps bands that compression removed from dominating.
    let mean = power.iter().sum::<f32>() / power.len() as f32;
    out.iter_mut()
        .for_each(|v| *v = v.max(0.0) + floor * mean + QUIET);
    out
}

/// Mean over a square of bins, with wrapped borders.
pub(super) fn blurred(power: &[f32], radius: usize) -> Vec<f32> {
    let size = power.len().isqrt();
    let norm = 1.0 / (2 * radius + 1) as f64;
    let mut rows = vec![0.0_f32; power.len()];
    let mut line = vec![0.0_f32; size + 2 * radius + 1];
    for (row, out) in power.chunks_exact(size).zip(rows.chunks_exact_mut(size)) {
        for (i, v) in line.iter_mut().enumerate() {
            *v = row[(i + size - radius) % size];
        }
        let mut sum: f64 = line[..2 * radius + 1].iter().map(|v| *v as f64).sum();
        for (i, o) in out.iter_mut().enumerate() {
            *o = (sum * norm) as f32;
            sum += line[i + 2 * radius + 1] as f64 - line[i] as f64;
        }
    }
    let row = |i: usize| &rows[(i % size) * size..][..size];
    let mut sums = vec![0.0_f64; size];
    for i in 0..2 * radius + 1 {
        sums.iter_mut()
            .zip(row(i + size - radius))
            .for_each(|(s, v)| *s += *v as f64);
    }
    let mut out = vec![0.0_f32; power.len()];
    for (y, line) in out.chunks_exact_mut(size).enumerate() {
        let (enter, leave) = (row(y + radius + 1), row(y + size - radius));
        for (((s, a), b), o) in sums.iter_mut().zip(enter).zip(leave).zip(line) {
            *o = (*s * norm) as f32;
            *s += *a as f64 - *b as f64;
        }
    }
    out
}
