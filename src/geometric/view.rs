//! The read image, and maps between it and the canonical canvas.

use super::{
    carrier::{canonical_size, SIZE},
    plane::{Front, Plane},
};

/// Projective map from canonical positions to positions in the read image.
#[derive(Clone, Copy, Debug)]
pub(super) struct Map(pub [f64; 9]);

impl Map {
    pub(super) fn scale(x: f64, y: f64) -> Self {
        Self([x, 0.0, 0.0, 0.0, y, 0.0, 0.0, 0.0, 1.0])
    }

    pub(super) fn shift(x: f64, y: f64) -> Self {
        Self([1.0, 0.0, x, 0.0, 1.0, y, 0.0, 0.0, 1.0])
    }

    pub(super) fn apply(&self, x: f64, y: f64) -> (f64, f64) {
        let m = &self.0;
        let d = m[6] * x + m[7] * y + m[8];
        (
            (m[0] * x + m[1] * y + m[2]) / d,
            (m[3] * x + m[4] * y + m[5]) / d,
        )
    }

    pub(super) fn after(&self, first: &Self) -> Self {
        Self(std::array::from_fn(|i| {
            (0..3)
                .map(|k| self.0[i / 3 * 3 + k] * first.0[k * 3 + i % 3])
                .sum()
        }))
    }

    pub(super) fn inverse(&self) -> Self {
        let m = &self.0;
        let c = |a: usize, b: usize, c: usize, d: usize| m[a] * m[d] - m[b] * m[c];
        Self([
            c(4, 5, 7, 8),
            -c(1, 2, 7, 8),
            c(1, 2, 4, 5),
            -c(3, 5, 6, 8),
            c(0, 2, 6, 8),
            -c(0, 2, 3, 5),
            c(3, 4, 6, 7),
            -c(0, 1, 6, 7),
            c(0, 1, 3, 4),
        ])
    }
}

/// The read image at canonical scale or below.
pub(super) struct View {
    pub luma: Plane,
    pub white: Plane,
}

/// The canvas in original coordinates, with zeros where nothing was read.
pub(super) struct Rectified {
    pub canvas: Vec<f32>,
    /// Left, top, right and bottom of the part that was read.
    pub bounds: [usize; 4],
}

impl View {
    pub(super) fn new(full: &Plane) -> Self {
        let (w, h) = canonical_size(full.w, full.h);
        Self::weighted(full.resize(w, h), Front::FIRST)
    }

    fn weighted(luma: Plane, front: Front) -> Self {
        let white = luma.normalized(front);
        Self { luma, white }
    }

    /// The same pixels with another estimate of the local noise.
    pub(super) fn reweighted(&self, front: Front) -> Self {
        Self::weighted(self.luma.clone(), front)
    }

    /// The same view at the scale of the writer, if this one is finer.
    pub(super) fn matched_scale(&self, map: &Map) -> Option<(Self, Map)> {
        let (w, h) = (self.luma.w as f64, self.luma.h as f64);
        let (x, y) = map.inverse().apply(w / 2.0, h / 2.0);
        let (o, a, b) = (
            map.apply(x, y),
            map.apply(x + 1.0, y),
            map.apply(x, y + 1.0),
        );
        let area = (a.0 - o.0) * (b.1 - o.1) - (a.1 - o.1) * (b.0 - o.0);
        let step = area.abs().sqrt();
        if !(1.03..8.0).contains(&step) {
            return None;
        }
        let (nw, nh) = ((w / step).round().max(1.0), (h / step).round().max(1.0));
        let small = self.luma.resize(nw as usize, nh as usize);
        Some((
            Self::weighted(small, Front::FIRST),
            Map::scale(nw / w, nh / h).after(map),
        ))
    }

    /// Resample the normalized image to the canvas.
    pub(super) fn rectify(&self, map: &Map) -> Option<Rectified> {
        let (w, h) = (self.luma.w as f64, self.luma.h as f64);
        let back = map.inverse();
        let corners = [(0.0, 0.0), (w, 0.0), (0.0, h), (w, h)].map(|(x, y)| back.apply(x, y));
        let limit = |v: f64| v.clamp(0.0, SIZE as f64) as usize;
        let fold = |f: fn(f64, f64) -> f64, s: f64| {
            corners
                .iter()
                .fold((s, s), |a, c| (f(a.0, c.0), f(a.1, c.1)))
        };
        let (low, high) = (fold(f64::min, f64::MAX), fold(f64::max, f64::MIN));
        let [x0, y0, x1, y1] = [
            limit(low.0.floor()),
            limit(low.1.floor()),
            limit(high.0.ceil()),
            limit(high.1.ceil()),
        ];
        if x1 < x0 + 64 || y1 < y0 + 64 {
            return None;
        }
        let (bw, bh) = (x1 - x0, y1 - y0);
        // Suppress detail that the canonical grid cannot represent.
        let step = {
            let (a, b) = (
                map.apply(x0 as f64, y0 as f64),
                map.apply(x0 as f64 + 1.0, y0 as f64),
            );
            (b.0 - a.0).hypot(b.1 - a.1) as f32
        };
        let filtered = (step > 1.3).then(|| self.white.blur(0.35 * step));
        let source = filtered.as_ref().unwrap_or(&self.white);
        let mut patch = Plane {
            w: bw,
            h: bh,
            data: vec![0.0; bw * bh],
        };
        let mut inside = vec![false; bw * bh];
        for y in 0..bh {
            for x in 0..bw {
                let (u, v) = map.apply((x0 + x) as f64 + 0.5, (y0 + y) as f64 + 0.5);
                inside[y * bw + x] = u > 1.5 && v > 1.5 && u < w - 1.5 && v < h - 1.5;
                patch.data[y * bw + x] = source.sample(u as f32, v as f32);
            }
        }
        let mut canvas = vec![0.0; SIZE * SIZE];
        for y in 0..bh {
            for x in 0..bw {
                if inside[y * bw + x] {
                    canvas[(y0 + y) * SIZE + x0 + x] = patch.data[y * bw + x];
                }
            }
        }
        Some(Rectified {
            canvas,
            bounds: [x0, y0, x1, y1],
        })
    }
}
