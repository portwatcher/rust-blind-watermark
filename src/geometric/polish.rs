//! Refine a map with the phases of the pilots in small blocks.

use super::{
    carrier::{Carrier, Pilot, PILOTS, SIZE},
    view::{Map, Rectified, View},
};
use std::f32::consts::TAU;

const N: f32 = SIZE as f32;
const BLOCK: usize = 64;
const ROUNDS: usize = 3;
/// Growth of the trusted area in each step from a window.
const GROWTH: f64 = 1.35;

/// Pilot evidence in one block of the canvas.
struct Block {
    u: f32,
    v: f32,
    re: [f32; PILOTS],
    im: [f32; PILOTS],
}

fn blocks(r: &Rectified, carrier: &Carrier) -> Vec<Block> {
    let [x0, y0, x1, y1] = r.bounds;
    let mut out = Vec::new();
    for by in y0 / BLOCK..y1.div_ceil(BLOCK) {
        for bx in x0 / BLOCK..x1.div_ceil(BLOCK) {
            let (sx, sy) = (bx * BLOCK, by * BLOCK);
            let mut b = Block {
                u: 0.0,
                v: 0.0,
                re: [0.0; PILOTS],
                im: [0.0; PILOTS],
            };
            b.u = (sx as f32 + BLOCK as f32 / 2.0) * 2.0 / N - 1.0;
            b.v = (sy as f32 + BLOCK as f32 / 2.0) * 2.0 / N - 1.0;
            for (k, p) in carrier.pilots.iter().enumerate() {
                let wave: [(f32, f32); BLOCK] =
                    std::array::from_fn(|x| (TAU * p.x as f32 * (x as f32) / N).sin_cos());
                let (mut re, mut im) = (0.0, 0.0);
                for y in 0..BLOCK {
                    let row = &r.canvas[(sy + y) * SIZE + sx..][..BLOCK];
                    let (mut a, mut b) = (0.0, 0.0);
                    for (v, (sin, cos)) in row.iter().zip(&wave) {
                        a += v * cos;
                        b -= v * sin;
                    }
                    let phase = (p.y * (sy + y) as i32).rem_euclid(SIZE as i32) as f32 / N * TAU;
                    let (sin, cos) = phase.sin_cos();
                    re += a * cos + b * sin;
                    im += b * cos - a * sin;
                }
                let start = (p.x * sx as i32).rem_euclid(SIZE as i32) as f32 / N * TAU + p.phase;
                let (sin, cos) = start.sin_cos();
                b.re[k] = re * cos + im * sin;
                b.im[k] = im * cos - re * sin;
            }
            if b.re.iter().any(|v| *v != 0.0) {
                out.push(b);
            }
        }
    }
    // Equalize the pilots, so a strong texture direction has no extra vote.
    for k in 0..PILOTS {
        let e: f32 = out
            .iter()
            .map(|b| b.re[k] * b.re[k] + b.im[k] * b.im[k])
            .sum();
        let scale = (out.len() as f32 / e.max(1e-9)).sqrt();
        out.iter_mut().for_each(|b| {
            b.re[k] *= scale;
            b.im[k] *= scale;
        });
    }
    out
}

/// Fit a small projective correction by Newton steps on the pilot phases.
/// Returns the coherent sum in standard deviations.
fn fit(blocks: &[Block], pilots: &[Pilot], limit: f32, params: &mut [f64; 8]) -> f32 {
    let offset = |p: &[f64; 8], u: f64, v: f64| {
        let q = p[6] * u + p[7] * v;
        (
            p[0] + p[1] * u + p[2] * v + u * q,
            p[3] + p[4] * u + p[5] * v + v * q,
        )
    };
    let used: Vec<usize> = (0..PILOTS)
        .filter(|&k| (pilots[k].x as f32).hypot(pilots[k].y as f32) < limit * N)
        .collect();
    let mut value = f32::MIN;
    let mut damping = 0.05;
    let mut current = *params;
    for _ in 0..25 {
        let mut gradient = [0.0_f64; 8];
        let mut hessian = [[0.0_f64; 8]; 8];
        let (mut sum, mut energy) = (0.0_f32, 0.0_f32);
        for b in blocks {
            let (dx, dy) = offset(&current, b.u as f64, b.v as f64);
            let (mut g, mut h) = ([0.0_f64; 2], [0.0_f64; 3]);
            for &k in &used {
                let (fx, fy) = (TAU * pilots[k].x as f32 / N, TAU * pilots[k].y as f32 / N);
                let (sin, cos) = (fx * dx as f32 + fy * dy as f32).sin_cos();
                let re = b.re[k] * cos + b.im[k] * sin;
                let im = b.im[k] * cos - b.re[k] * sin;
                sum += re;
                energy += b.re[k] * b.re[k] + b.im[k] * b.im[k];
                g[0] += (im * fx) as f64;
                g[1] += (im * fy) as f64;
                let c = re.max(0.0);
                h[0] += (c * fx * fx) as f64;
                h[1] += (c * fx * fy) as f64;
                h[2] += (c * fy * fy) as f64;
            }
            let (u, v) = (b.u as f64, b.v as f64);
            let jx = [1.0, u, v, 0.0, 0.0, 0.0, u * u, u * v];
            let jy = [0.0, 0.0, 0.0, 1.0, u, v, u * v, v * v];
            for i in 0..8 {
                gradient[i] += g[0] * jx[i] + g[1] * jy[i];
                for j in 0..8 {
                    hessian[i][j] += h[0] * jx[i] * jx[j]
                        + h[1] * (jx[i] * jy[j] + jy[i] * jx[j])
                        + h[2] * jy[i] * jy[j];
                }
            }
        }
        let z = sum / (energy / 2.0).max(1e-9).sqrt();
        if z > value {
            value = z;
            *params = current;
            damping *= 0.4;
        } else {
            damping *= 6.0;
            if damping > 1e4 {
                break;
            }
        }
        let trace = (0..8).map(|i| hessian[i][i]).sum::<f64>() / 8.0 + 1e-9;
        // Perspective needs more evidence than a shift or a rotation.
        (0..8).for_each(|i| hessian[i][i] += trace * damping * if i > 5 { 4.0 } else { 1.0 });
        let Some(step) = solve(hessian, gradient) else {
            break;
        };
        current = std::array::from_fn(|i| params[i] + step[i]);
        if z >= value && step.iter().all(|s| s.abs() < 0.01) {
            break;
        }
    }
    value
}

fn solve(mut a: [[f64; 8]; 8], mut b: [f64; 8]) -> Option<[f64; 8]> {
    for i in 0..8 {
        let pivot = (i..8).max_by(|&x, &y| a[x][i].abs().total_cmp(&a[y][i].abs()))?;
        a.swap(i, pivot);
        b.swap(i, pivot);
        if a[i][i].abs() < 1e-12 {
            return None;
        }
        for j in i + 1..8 {
            let f = a[j][i] / a[i][i];
            let row = a[i];
            a[j].iter_mut()
                .zip(row)
                .skip(i)
                .for_each(|(v, r)| *v -= f * r);
            b[j] -= f * b[i];
        }
    }
    for i in (0..8).rev() {
        b[i] = (b[i] - (i + 1..8).map(|j| a[i][j] * b[j]).sum::<f64>()) / a[i][i];
    }
    Some(b)
}

/// Improve a map until the whole canvas is in phase with the pilots. A map
/// from a part of the view starts there and grows, which follows a
/// perspective. Returns the pilot evidence in standard deviations.
pub(super) fn polish(
    view: &View,
    carrier: &Carrier,
    mut map: Map,
    area: Option<[f64; 4]>,
) -> Option<(f32, Map, Rectified)> {
    let mut last = view.rectify(&map)?;
    let mut best = f32::MIN;
    let half = N as f64 / 2.0;
    let mut region = area.map(|[x0, y0, x1, y1]| {
        let back = map.inverse();
        let (a, b) = (back.apply(x0, y0), back.apply(x1, y1));
        let radius = (b.0 - a.0).abs().max((b.1 - a.1).abs()) / 2.0;
        ((a.0 + b.0) / 2.0, (a.1 + b.1) / 2.0, radius)
    });
    let mut settled = 0;
    while settled < ROUNDS {
        let mut evidence = blocks(&last, carrier);
        let total = evidence.len();
        if let Some((x, y, radius)) = &mut region {
            evidence.retain(|b| {
                let d = |v: f32, c: f64| ((v as f64 + 1.0) * half - c).abs();
                d(b.u, *x).max(d(b.v, *y)) < *radius
            });
            if evidence.len() < 4 {
                return None;
            }
            *radius *= GROWTH;
            if evidence.len() == total {
                region = None;
            }
        }
        let mut p = [0.0; 8];
        if settled == 0 {
            fit(&evidence, &carrier.pilots, 0.13, &mut p);
        }
        best = fit(&evidence, &carrier.pilots, 1.0, &mut p);
        // New canonical position = old position + offset. Invert to first order.
        let q = p.map(|v| v / half);
        let step = Map([
            1.0 - q[1],
            -q[2],
            -q[0],
            -q[4],
            1.0 - q[5],
            -q[3],
            q[6],
            q[7],
            1.0,
        ]);
        let center = Map([half, 0.0, half, 0.0, half, half, 0.0, 0.0, 1.0]);
        let uncenter = Map([1.0 / half, 0.0, -1.0, 0.0, 1.0 / half, -1.0, 0.0, 0.0, 1.0]);
        map = map.after(&center.after(&step.after(&uncenter)));
        last = view.rectify(&map)?;
        if region.is_none() {
            settled += 1;
            if p.iter().all(|v| v.abs() < 0.05) {
                break;
            }
        }
    }
    Some((best, map, last))
}
