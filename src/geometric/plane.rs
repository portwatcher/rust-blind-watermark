//! Single-channel image planes: resampling, noise normalization and the
//! visibility mask.

use crate::{color, ImageBufferRef};

#[derive(Clone)]
pub(super) struct Plane {
    pub w: usize,
    pub h: usize,
    pub data: Vec<f32>,
}

/// How the reader estimates the local noise.
#[derive(Clone, Copy)]
pub(super) struct Front {
    /// Radius of the area for the estimate, as a standard deviation.
    pub radius: f32,
    /// Noise that is present even in flat areas.
    pub floor: f32,
}

impl Front {
    pub(super) const FIRST: Self = Self {
        radius: 2.0,
        floor: 0.4,
    };
}

fn cubic(t: f32) -> f32 {
    let t = t.abs();
    if t < 1.0 {
        (1.5 * t - 2.5) * t * t + 1.0
    } else if t < 2.0 {
        ((-0.5 * t + 2.5) * t - 4.0) * t + 2.0
    } else {
        0.0
    }
}

/// Weights for one axis. Widen the kernel when shrinking, to avoid aliasing.
fn axis(from: usize, to: usize) -> Vec<(usize, Vec<f32>)> {
    let ratio = from as f32 / to as f32;
    let width = ratio.max(1.0);
    (0..to)
        .map(|i| {
            let center = (i as f32 + 0.5) * ratio - 0.5;
            let first = (center - 2.0 * width).ceil().max(0.0) as usize;
            let last = ((center + 2.0 * width).floor() as usize).min(from - 1);
            let mut w: Vec<f32> = (first..=last)
                .map(|j| cubic((j as f32 - center) / width))
                .collect();
            let sum: f32 = w.iter().sum();
            w.iter_mut().for_each(|v| *v /= sum);
            (first, w)
        })
        .collect()
}

fn shrink_row(columns: &[(usize, Vec<f32>)], row: &[f32], out: &mut [f32]) {
    for ((first, weights), o) in columns.iter().zip(out) {
        *o = weights.iter().zip(&row[*first..]).map(|(a, b)| a * b).sum();
    }
}

impl Plane {
    /// Luma of an image, resized while it is read. A large image never
    /// needs a full-size plane.
    pub(super) fn read(image: ImageBufferRef<'_>, w: usize, h: usize) -> Self {
        let (from_w, from_h) = (image.width as usize, image.height as usize);
        let channels = image.pixel_format.channels();
        let (columns, rows) = (axis(from_w, w), axis(from_h, h));
        let mut out = Self {
            w,
            h,
            data: vec![0.0; w * h],
        };
        let (mut line, mut narrow) = (vec![0.0; from_w], vec![0.0; w]);
        let mut first = 0;
        for y in 0..from_h {
            let source = &image.data[y * image.stride..][..from_w * channels];
            for (v, p) in line.iter_mut().zip(source.chunks_exact(channels)) {
                *v = color::luma(p, image.pixel_format);
            }
            shrink_row(&columns, &line, &mut narrow);
            while first < h && rows[first].0 + rows[first].1.len() <= y {
                first += 1;
            }
            for (i, (start, weights)) in rows.iter().enumerate().skip(first) {
                if *start > y {
                    break;
                }
                if let Some(k) = weights.get(y - start) {
                    let row = &mut out.data[i * w..][..w];
                    row.iter_mut().zip(&narrow).for_each(|(o, v)| *o += k * v);
                }
            }
        }
        out
    }

    /// Visit the rows of a resized plane without storing the result.
    pub(super) fn resized_rows(&self, w: usize, h: usize, mut visit: impl FnMut(usize, &[f32])) {
        let columns = axis(self.w, w);
        let (mut mixed, mut row) = (vec![0.0; self.w], vec![0.0; w]);
        for (y, (first, weights)) in axis(self.h, h).iter().enumerate() {
            mixed.fill(0.0);
            for (i, &k) in weights.iter().enumerate() {
                let source = &self.data[(first + i) * self.w..][..self.w];
                mixed.iter_mut().zip(source).for_each(|(o, v)| *o += k * v);
            }
            shrink_row(&columns, &mixed, &mut row);
            visit(y, &row);
        }
    }

    pub(super) fn resize(&self, w: usize, h: usize) -> Self {
        if (w, h) == (self.w, self.h) {
            return self.clone();
        }
        let mut data = Vec::with_capacity(w * h);
        self.resized_rows(w, h, |_, row| data.extend_from_slice(row));
        Self { w, h, data }
    }

    /// Gaussian blur with mirrored borders.
    pub(super) fn blur(&self, sigma: f32) -> Self {
        let radius = (3.0 * sigma).ceil() as usize;
        let mut kernel: Vec<f32> = (0..=radius)
            .map(|i| (-0.5 * (i as f32 / sigma).powi(2)).exp())
            .collect();
        let sum = kernel[0] + 2.0 * kernel[1..].iter().sum::<f32>();
        kernel.iter_mut().for_each(|v| *v /= sum);
        let mirror = |i: isize, n: usize| {
            let n = n as isize;
            let i = i.rem_euclid(2 * n);
            (if i < n { i } else { 2 * n - 1 - i }) as usize
        };
        let mut rows = vec![0.0; self.data.len()];
        let mut padded = vec![0.0; self.w + 2 * radius];
        for (row, out) in self
            .data
            .chunks_exact(self.w)
            .zip(rows.chunks_exact_mut(self.w))
        {
            for (i, p) in padded.iter_mut().enumerate() {
                *p = row[mirror(i as isize - radius as isize, self.w)];
            }
            for (o, v) in out.iter_mut().zip(&padded[radius..]) {
                *o = kernel[0] * v;
            }
            for (i, &k) in kernel.iter().enumerate().skip(1) {
                let (a, b) = (&padded[radius - i..], &padded[radius + i..]);
                out.iter_mut()
                    .zip(a.iter().zip(b))
                    .for_each(|(o, (a, b))| *o += k * (a + b));
            }
        }
        let mut data = vec![0.0; self.data.len()];
        for (y, out) in data.chunks_exact_mut(self.w).enumerate() {
            let row = |d: isize| &rows[mirror(y as isize + d, self.h) * self.w..][..self.w];
            out.iter_mut()
                .zip(row(0))
                .for_each(|(o, v)| *o = kernel[0] * v);
            for (i, &k) in kernel.iter().enumerate().skip(1) {
                let (a, b) = (row(-(i as isize)), row(i as isize));
                out.iter_mut()
                    .zip(a.iter().zip(b))
                    .for_each(|(o, (a, b))| *o += k * (a + b));
            }
        }
        Self {
            w: self.w,
            h: self.h,
            data,
        }
    }

    fn map(&self, other: &Self, f: impl Fn(f32, f32) -> f32) -> Self {
        let data = self
            .data
            .iter()
            .zip(&other.data)
            .map(|(&a, &b)| f(a, b))
            .collect();
        Self {
            w: self.w,
            h: self.h,
            data,
        }
    }

    /// Sum of two planes, as 8-bit pixels would store it.
    pub(super) fn plus(&self, other: &Self) -> Self {
        self.map(other, |a, b| (a + b).round().clamp(0.0, 255.0))
    }

    /// Weigh local detail by the expected signal over the local noise.
    /// Edges are strong noise, so they must not outvote the quiet areas.
    pub(super) fn normalized(&self, front: Front) -> Self {
        let detail = self.map(&self.blur(1.5), |a, b| a - b);
        let power = detail.map(&detail, |a, b| a * b).blur(front.radius);
        let deviation = power.map(&power, |a, _| (a + 1e-3).sqrt() + front.floor);
        let weight = self
            .visibility()
            .map(&deviation, |g, s| (g / s / 8.0).powf(0.6).min(4.0));
        self.map(&self.blur(4.0), |a, b| a - b)
            .map(&deviation, |a, s| (a / s).clamp(-6.0, 6.0))
            .map(&weight, |a, w| a * w)
    }

    /// Largest change in luma that is hard to see, from the background
    /// brightness and the local gradient (Wu et al., 2017).
    pub(super) fn visibility(&self) -> Self {
        // Five padded rows at a time, so each sum runs along whole rows.
        let mut padded: Vec<Vec<f32>> = Vec::new();
        let pad = |y: isize| -> Vec<f32> {
            let row = &self.data[y.clamp(0, self.h as isize - 1) as usize * self.w..][..self.w];
            let (first, last) = (row[0], row[self.w - 1]);
            [&[first; 2], row, &[last; 2]].concat()
        };
        (-2..2).for_each(|y| padded.push(pad(y)));
        padded.insert(0, Vec::new());
        let mut data = Vec::with_capacity(self.data.len());
        for y in 0..self.h as isize {
            padded.remove(0);
            padded.push(pad(y + 2));
            let [r0, r1, r2, r3, r4] = &padded[..] else {
                unreachable!()
            };
            let column = |rows: &[&Vec<f32>]| -> Vec<f32> {
                (0..self.w + 4)
                    .map(|x| rows.iter().map(|r| r[x]).sum())
                    .collect()
            };
            let (outer, inner) = (column(&[r0, r1, r2, r3, r4]), column(&[r1, r2, r3]));
            // The Sobel operator, split into its two factors.
            let across: Vec<f32> = (0..self.w + 4).map(|x| inner[x] + r2[x]).collect();
            let down: Vec<f32> = (0..self.w + 4).map(|x| r3[x] - r1[x]).collect();
            data.extend((2..self.w + 2).map(|x| {
                let wide: f32 = outer[x - 2..=x + 2].iter().sum();
                let near = inner[x - 1] + inner[x] + inner[x + 1];
                let background = (wide + near - 2.0 * r2[x]) / 32.0;
                let light = if background <= 127.0 {
                    17.0 * (1.0 - (background.max(0.0) / 127.0).sqrt()) + 3.0
                } else {
                    3.0 / 128.0 * (background - 127.0) + 3.0
                };
                let gx = across[x + 1] - across[x - 1];
                let gy = down[x - 1] + 2.0 * down[x] + down[x + 1];
                let g2 = gx * gx + gy * gy;
                let contrast = 0.117 * 16.0 * g2.powf(1.2) / (g2 + 676.0);
                light + contrast - 0.3 * light.min(contrast)
            }));
        }
        Self {
            w: self.w,
            h: self.h,
            data,
        }
    }

    /// Cubic sample at pixel-center coordinates. Repeats the border outside.
    pub(super) fn sample(&self, x: f32, y: f32) -> f32 {
        let (x, y) = (x - 0.5, y - 0.5);
        let (i, j) = (x.floor(), y.floor());
        let (fx, fy) = (x - i, y - j);
        let wx = [cubic(fx + 1.0), cubic(fx), cubic(1.0 - fx), cubic(2.0 - fx)];
        let wy = [cubic(fy + 1.0), cubic(fy), cubic(1.0 - fy), cubic(2.0 - fy)];
        let clamp = |v: isize, n: usize| v.clamp(0, n as isize - 1) as usize;
        let mut sum = 0.0;
        for (b, wy) in wy.iter().enumerate() {
            let row = clamp(j as isize - 1 + b as isize, self.h) * self.w;
            for (a, wx) in wx.iter().enumerate() {
                sum += wy * wx * self.data[row + clamp(i as isize - 1 + a as isize, self.w)];
            }
        }
        sum
    }
}
