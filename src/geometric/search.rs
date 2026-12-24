//! Find the original coordinates of an edited image from the magnitudes of
//! the pilot waves, which do not depend on the position.

use super::{
    carrier::{blurred, smooth_power, Carrier, Pilot, POWER_RADIUS, SIZE},
    fft::Spectrum,
    place::{place, Area},
    plane::Plane,
    view::{Map, View},
};
use std::{f32::consts::PI, thread};

const N: f32 = SIZE as f32;
/// Noise floor for the search, relative to the mean power.
pub(super) const FLOOR: f32 = 0.05;
/// One strong line, such as a printed screen, must not outvote the rest.
const LINE_LIMIT: f32 = 10.0;
/// Largest reduction in scale that the search covers.
const LARGEST: f32 = 3.6;

/// Perspectives to try, in steps per 512 pixels from the center. One step
/// blurs the waves by less than one bin over most of a canonical image.
const TILT_STEP: f64 = 0.06;
pub(super) const RINGS: i32 = 6;

/// Frequencies near the Nyquist limit have no evidence.
const LIMIT: f32 = 0.48 * N;

/// Index on one axis for a frequency in cycles per canvas side.
fn bin(v: f32) -> usize {
    // Adding a large offset turns truncation into rounding.
    (v + 4096.5) as usize % SIZE
}

/// Power over noise at each frequency.
struct Power(Vec<f32>);

impl Power {
    fn new(s: &Spectrum) -> Self {
        let smooth = smooth_power(s, POWER_RADIUS, FLOOR);
        let over = |((a, b), p): ((&f32, &f32), &f32)| ((a * a + b * b) / p).min(LINE_LIMIT);
        Self(s.re.iter().zip(&s.im).zip(&smooth).map(over).collect())
    }

    fn blurred(&self, radius: usize) -> Self {
        Self(blurred(&self.0, radius))
    }

    fn at(&self, x: f32, y: f32) -> f32 {
        if x.abs().max(y.abs()) > LIMIT {
            return 1.0;
        }
        self.0[bin(y) * SIZE + bin(x)]
    }

    fn between(&self, x: f32, y: f32) -> f32 {
        let (i, j) = (x.floor(), y.floor());
        let (fx, fy) = (x - i, y - j);
        (1.0 - fy) * ((1.0 - fx) * self.at(i, j) + fx * self.at(i + 1.0, j))
            + fy * ((1.0 - fx) * self.at(i, j + 1.0) + fx * self.at(i + 1.0, j + 1.0))
    }
}

/// Linear map from canonical to observed frequencies, by rows.
type Model = [f32; 4];

fn observed(m: &Model, p: &Pilot) -> (f32, f32) {
    let (x, y) = (p.x as f32, p.y as f32);
    (m[0] * x + m[1] * y, m[2] * x + m[3] * y)
}

fn score(power: &Power, pilots: &[Pilot], m: &Model) -> f32 {
    let at = |p| observed(m, p);
    pilots
        .iter()
        .map(at)
        .map(|(x, y)| power.between(x, y))
        .sum()
}

/// Climb to the best score with turns, scales, stretches and shears.
fn climb(power: &Power, pilots: &[Pilot], m: &mut Model, first: f32) -> f32 {
    let mut best = score(power, pilots, m);
    let mut step = first;
    while step > first * 0.1 {
        let mut improved = false;
        for i in 0..8 {
            let d = if i % 2 == 0 { step } else { -step };
            let [a, b, c, e] = *m;
            let n = match i / 2 {
                0 => [a - d * c, b - d * e, c + d * a, e + d * b],
                1 => m.map(|v| v * (1.0 + d)),
                2 => [a * (1.0 + d), b * (1.0 + d), c, e],
                _ => [a + d * b, b, c + d * e, e],
            };
            let s = score(power, pilots, &n);
            if s > best {
                (best, *m, improved) = (s, n, true);
            }
        }
        if !improved {
            step *= 0.5;
        }
    }
    best
}

fn descending<T>(found: &mut [(f32, T)]) {
    found.sort_by(|a, b| b.0.total_cmp(&a.0));
}

/// Score rotations with a uniform scale, and stretches along the axes.
fn sweep(power: &Power, pilots: &[Pilot], smallest: f32, keep: usize) -> Vec<Model> {
    let (low, high, step) = (smallest.ln(), LARGEST.ln(), 0.006);
    let scales: Vec<f32> = (0..((high - low) / step) as usize)
        .map(|i| (-(low + step * i as f32)).exp())
        .collect();
    let mut found: Vec<(f32, Model)> = Vec::new();
    let turn = 0.3_f32.to_radians();
    for t in 0..(PI / turn) as usize {
        let (sin, cos) = (t as f32 * turn).sin_cos();
        let turned: Vec<(f32, f32)> = pilots
            .iter()
            .map(|p| observed(&[cos, -sin, sin, cos], p))
            .collect();
        for &k in &scales {
            let s = turned.iter().map(|&(x, y)| power.at(x * k, y * k)).sum();
            found.push((s, [cos, -sin, sin, cos].map(|v| v * k)));
        }
    }
    for &kx in &scales {
        for &ky in scales
            .iter()
            .filter(|ky| (0.6..1.0 / 0.6).contains(&(kx / *ky)))
        {
            let s = pilots
                .iter()
                .map(|p| power.at(p.x as f32 * kx, p.y as f32 * ky))
                .sum();
            found.push((s, [kx, 0.0, 0.0, ky]));
        }
    }
    let count = found.len() as f32;
    let mean = found.iter().map(|f| f.0).sum::<f32>() / count;
    let variance = found.iter().map(|f| (f.0 - mean).powi(2)).sum::<f32>() / count;
    found.retain(|f| f.0 > mean + 2.0 * variance.sqrt());
    descending(&mut found);
    let mut out: Vec<Model> = Vec::new();
    for (_, m) in found {
        if out.iter().all(|c| differ(c, &m, 0.01)) {
            out.push(m);
            if out.len() == keep {
                break;
            }
        }
    }
    out
}

fn differ(a: &Model, b: &Model, limit: f32) -> bool {
    a.iter().zip(b).any(|(a, b)| (a - b).abs() >= limit)
}

/// Score every stretch and shear near the original orientation.
fn nearby(power: &Power, pilots: &[Pilot], keep: usize) -> Vec<Model> {
    const STEP: f32 = 0.025;
    // Rows and columns of a model are independent. Tabulate the positions of
    // the pilots for each, so a model costs one addition for each pilot.
    let table = |unit: usize, coordinates: fn(&Pilot) -> (i32, i32)| {
        let mut out: Vec<([f32; 2], Vec<usize>)> = Vec::new();
        for i in 0..=24 {
            for j in -8..=8 {
                let (along, across) = (0.8 + STEP * i as f32, STEP * j as f32);
                let position = |p: &Pilot| {
                    let (x, y) = coordinates(p);
                    along * x as f32 + across * y as f32
                };
                if pilots.iter().all(|p| position(p).abs() < LIMIT) {
                    let index = |p| bin(position(p)) * unit;
                    out.push(([along, across], pilots.iter().map(index).collect()));
                }
            }
        }
        out
    };
    let columns = table(1, |p| (p.x, p.y));
    let rows = table(SIZE, |p| (p.y, p.x));
    let mut found: Vec<(f32, Model)> = Vec::new();
    let mut floor = 0.0;
    for ([d, c], ys) in &rows {
        for ([a, b], xs) in &columns {
            let s: f32 = xs.iter().zip(ys).map(|(x, y)| power.0[x + y]).sum();
            if s > floor {
                found.push((s, [*a, *b, *c, *d]));
                if found.len() == 4 * keep {
                    descending(&mut found);
                    found.truncate(keep);
                    floor = found[keep - 1].0;
                }
            }
        }
    }
    descending(&mut found);
    found.truncate(keep);
    found.into_iter().map(|f| f.1).collect()
}

/// The pilots, and the pilots of a mirrored image.
fn variants(carrier: &Carrier) -> [(f64, Vec<Pilot>); 2] {
    [1.0, -1.0].map(|sign| {
        let flip = |p: &Pilot| Pilot {
            x: p.x * sign as i32,
            ..*p
        };
        (sign, carrier.pilots.iter().map(flip).collect())
    })
}

/// Smallest scale to search. The writer never enlarges, so a small image may
/// have been shrunk.
fn smallest(view: &View) -> f32 {
    0.8 * (((view.luma.w * view.luma.h) as f32).sqrt() / 512.0).clamp(0.5, 1.0)
}

/// Copy a plane to the corner of a canvas, with soft borders.
fn window(plane: &Plane) -> Vec<f32> {
    let taper = |i: usize, n: usize| ((i.min(n - 1 - i) as f32 + 0.5) / (0.08 * n as f32)).min(1.0);
    let (w, h) = (plane.w.min(SIZE), plane.h.min(SIZE));
    let mut out = vec![0.0; SIZE * SIZE];
    for y in 0..h {
        for x in 0..w {
            out[y * SIZE + x] = plane.data[y * plane.w + x] * taper(x, w) * taper(y, h);
        }
    }
    out
}

/// Move the origin to the center of the view.
fn centered(view: &View) -> Map {
    Map::shift(-(view.luma.w as f64) / 2.0, -(view.luma.h as f64) / 2.0)
}

/// Map from the view to canonical positions, without the translation.
/// Positions follow the transpose of the map between frequencies.
fn unplaced(m: &Model, sign: f64, flat: &Map) -> Map {
    let m = m.map(f64::from);
    Map([
        sign * m[0],
        sign * m[2],
        0.0,
        m[1],
        m[3],
        0.0,
        0.0,
        0.0,
        1.0,
    ])
    .after(flat)
}

/// Place the best maps. Decreasing order of evidence.
fn resolve(view: &View, carrier: &Carrier, mut found: Vec<(f32, Map)>, area: Area) -> Vec<Map> {
    descending(&mut found);
    let best = found.into_iter().take(6);
    let mut maps: Vec<(f32, Map)> = best
        .flat_map(|(_, back)| place(view, carrier, &back.inverse(), area))
        .collect();
    descending(&mut maps);
    maps.into_iter().map(|m| m.1).collect()
}

/// Search without perspective. This finds rotations, resizing and crops.
pub(super) fn locate(view: &View, carrier: &Carrier) -> Vec<Map> {
    let power = Power::new(&carrier.fft.forward(window(&view.white)));
    let mut found = Vec::new();
    for (sign, pilots) in variants(carrier) {
        for mut m in sweep(&power, &pilots, smallest(view), 4) {
            let s = climb(&power, &pilots, &mut m, 0.004);
            found.push((s, unplaced(&m, sign, &centered(view))));
        }
    }
    let (w, h) = (view.luma.w as f64, view.luma.h as f64);
    resolve(view, carrier, found, [0.0, 0.0, w, h])
}

/// Area that places a perspective. The hypothesis is exact at the center only.
pub(super) fn middle(view: &View) -> Area {
    let (w, h) = (view.luma.w as f64, view.luma.h as f64);
    [0.15 * w, 0.15 * h, 0.85 * w, 0.85 * h]
}

/// Search with one ring of hypotheses for the perspective. Ring 0 has none,
/// and each further ring is stronger. Undoing a perspective first makes the
/// waves regular, so the whole image contributes to one spectrum.
pub(super) fn locate_tilted(view: &View, carrier: &Carrier, ring: i32, threads: usize) -> Vec<Map> {
    let square = (-ring..=ring).flat_map(|y| (-ring..=ring).map(move |x| (x, y)));
    let distance = |t: &(i32, i32)| f64::from(t.0).hypot(f64::from(t.1)).round() as i32;
    let tilts: Vec<(i32, i32)> = square.filter(|t| distance(t) == ring).collect();
    let found = thread::scope(|scope| {
        let share = tilts.len().div_ceil(threads.max(1));
        let work = |part: &[(i32, i32)]| -> Vec<(f32, Map)> {
            part.iter()
                .flat_map(|t| hypothesis(view, carrier, *t))
                .collect()
        };
        let mut parts = tilts.chunks(share);
        let first = parts.next().unwrap_or_default();
        let handles: Vec<_> = parts.map(|part| scope.spawn(move || work(part))).collect();
        let mut found = work(first);
        for handle in handles {
            found.extend(handle.join().unwrap_or_default());
        }
        found
    });
    resolve(view, carrier, found, middle(view))
}

fn hypothesis(view: &View, carrier: &Carrier, tilt: (i32, i32)) -> Vec<(f32, Map)> {
    let (w, h) = (view.luma.w, view.luma.h);
    let [x, y] = [tilt.0, tilt.1].map(|v| v as f64 * TILT_STEP / 512.0);
    let flat = Map([1.0, 0.0, 0.0, 0.0, 1.0, 0.0, x, y, 1.0]).after(&centered(view));
    let source = flat.inverse().after(&centered(view));
    let mut data = vec![0.0; w * h];
    for (i, v) in data.iter_mut().enumerate() {
        let (x, y) = source.apply((i % w) as f64 + 0.5, (i / w) as f64 + 0.5);
        if x > 1.0 && y > 1.0 && x < w as f64 - 1.0 && y < h as f64 - 1.0 {
            *v = view.white.sample(x as f32, y as f32);
        }
    }
    let power = Power::new(&carrier.fft.forward(window(&Plane { w, h, data })));
    let (coarse, fine) = (power.blurred(2), power.blurred(1));
    let mut out = Vec::new();
    for (sign, pilots) in variants(carrier) {
        let mut starts = nearby(&coarse, &pilots, 24);
        // Large rotations together with a strong perspective are rare.
        if tilt.0.abs().max(tilt.1.abs()) <= 1 {
            starts.extend(sweep(&coarse, &pilots, smallest(view), 16));
        }
        let mut best: Vec<(f32, Model)> = Vec::new();
        for mut m in starts {
            climb(&coarse, &pilots, &mut m, 0.01);
            let s = climb(&fine, &pilots, &mut m, 0.004);
            if best.iter().all(|b| differ(&b.1, &m, 0.004)) {
                best.push((s, m));
            }
        }
        descending(&mut best);
        out.extend(
            best.iter()
                .take(2)
                .map(|(s, m)| (*s, unplaced(m, sign, &flat))),
        );
    }
    out
}
