//! Predict what lossy compression does to the luma plane, so the writer can
//! give more strength to a picture whose weak detail compression would erase.

use super::plane::Plane;

/// Luma quantization table from Annex K of the JPEG standard.
#[rustfmt::skip]
const TABLE: [f32; 64] = [
    16.0, 11.0, 10.0, 16.0, 24.0, 40.0, 51.0, 61.0,
    12.0, 12.0, 14.0, 19.0, 26.0, 58.0, 60.0, 55.0,
    14.0, 13.0, 16.0, 24.0, 40.0, 57.0, 69.0, 56.0,
    14.0, 17.0, 22.0, 29.0, 51.0, 87.0, 80.0, 62.0,
    18.0, 22.0, 37.0, 56.0, 68.0, 109.0, 103.0, 77.0,
    24.0, 35.0, 55.0, 64.0, 81.0, 104.0, 113.0, 92.0,
    49.0, 64.0, 78.0, 87.0, 103.0, 121.0, 120.0, 101.0,
    72.0, 92.0, 95.0, 98.0, 112.0, 100.0, 103.0, 99.0,
];

type Block = [[f32; 8]; 8];

fn product(a: &Block, b: &Block) -> Block {
    let mut out = [[0.0; 8]; 8];
    for (row, o) in a.iter().zip(&mut out) {
        for (k, line) in row.iter().zip(b) {
            o.iter_mut().zip(line).for_each(|(o, v)| *o += k * v);
        }
    }
    out
}

/// Quantize 8x8 blocks as a JPEG encoder does at the given quality.
pub(super) fn compress(plane: &Plane, quality: f32) -> Plane {
    let basis: Block = std::array::from_fn(|k| {
        std::array::from_fn(|x| {
            let scale = if k == 0 { 0.125_f32 } else { 0.25 }.sqrt();
            scale * ((2 * x + 1) as f32 * k as f32 * std::f32::consts::PI / 16.0).cos()
        })
    });
    let turned: Block = std::array::from_fn(|i| std::array::from_fn(|j| basis[j][i]));
    let scale = if quality < 50.0 {
        50.0 / quality
    } else {
        2.0 - quality / 50.0
    };
    let steps = TABLE.map(|v| (v * scale).round().max(1.0));
    let mut out = plane.clone();
    for by in (0..plane.h).step_by(8) {
        for bx in (0..plane.w).step_by(8) {
            let block: Block = std::array::from_fn(|y| {
                let row = (by + y).min(plane.h - 1) * plane.w;
                std::array::from_fn(|x| plane.data[row + (bx + x).min(plane.w - 1)] - 128.0)
            });
            let mut c = product(&product(&basis, &block), &turned);
            for (row, steps) in c.iter_mut().zip(steps.as_chunks::<8>().0) {
                row.iter_mut()
                    .zip(steps)
                    .for_each(|(v, s)| *v = (*v / s).round() * s);
            }
            let restored = product(&product(&turned, &c), &basis);
            for (y, row) in restored.iter().enumerate().take(plane.h - by) {
                let start = (by + y) * plane.w + bx;
                let width = (plane.w - bx).min(8);
                for (o, v) in out.data[start..start + width].iter_mut().zip(row) {
                    *o = (v + 128.0).clamp(0.0, 255.0);
                }
            }
        }
    }
    out
}
