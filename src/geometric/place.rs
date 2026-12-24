//! Find the position of the canvas from the phases of the pilots.

use super::{
    carrier::{smooth_power, Carrier, POWER_RADIUS, SIZE},
    fft::Spectrum,
    search::FLOOR,
    view::{Map, View},
};

const N: f32 = SIZE as f32;

/// Positions in the view: left, top, right and bottom.
pub(super) type Area = [f64; 4];

/// Find the translation, and decide between the two half turns. `base` maps
/// positions that miss only the translation.
pub(super) fn place(view: &View, carrier: &Carrier, base: &Map, area: Area) -> Vec<(f32, Map)> {
    let back = base.inverse();
    let [x0, y0, x1, y1] = area;
    let corners = [(x0, y0), (x1, y0), (x0, y1), (x1, y1)].map(|(x, y)| back.apply(x, y));
    let low = corners
        .iter()
        .fold((f64::MAX, f64::MAX), |a, c| (a.0.min(c.0), a.1.min(c.1)));
    let high = corners
        .iter()
        .fold((f64::MIN, f64::MIN), |a, c| (a.0.max(c.0), a.1.max(c.1)));
    let (low, extent) = (
        (low.0.floor(), low.1.floor()),
        (high.0 - low.0, high.1 - low.1),
    );
    let base = base.after(&Map::shift(low.0, low.1));
    let Some(patch) = view.rectify(&base) else {
        return Vec::new();
    };
    let mut canvas = patch.canvas;
    if x1 - x0 < view.luma.w as f64 || y1 - y0 < view.luma.h as f64 {
        for (i, v) in canvas.iter_mut().enumerate() {
            let (x, y) = base.apply((i % SIZE) as f64, (i / SIZE) as f64);
            if x < x0 || y < y0 || x > x1 || y > y1 {
                *v = 0.0;
            }
        }
    }
    let s = carrier.fft.forward(canvas);
    let smooth = smooth_power(&s, POWER_RADIUS, FLOOR);
    let mut out = Vec::new();
    for turned in [false, true] {
        let mut lines = Spectrum {
            re: vec![0.0; SIZE * SIZE],
            im: vec![0.0; SIZE * SIZE],
        };
        let mut energy = 0.0;
        for p in &carrier.pilots {
            let bin = p.bin();
            let k = 1.0 / smooth[bin].sqrt();
            let (re, im) = (
                s.re[bin] * k,
                if turned {
                    -s.im[bin] * k
                } else {
                    s.im[bin] * k
                },
            );
            let limit = (3.0 / re.hypot(im)).min(1.0);
            let (sin, cos) = p.phase.sin_cos();
            lines.re[bin] = (re * cos + im * sin) * limit;
            lines.im[bin] = (im * cos - re * sin) * limit;
            energy += (re * re + im * im) * limit * limit;
        }
        let surface = carrier.fft.inverse(lines);
        let scale = N * N / (energy / 2.0).sqrt();
        let start = (0, f32::MIN);
        let (index, peak) =
            surface
                .iter()
                .enumerate()
                .fold(start, |a, (i, &v)| if v > a.1 { (i, v) } else { a });
        // The area covers [origin, origin + extent] on the canvas. After a
        // half turn, pixel i is at -i, which moves pixel centers by one.
        let shift = |t: usize, extent: f64| {
            let far = if turned { extent } else { 0.0 };
            let origin = -(t as f64) - far;
            (origin + 64.0).rem_euclid(N as f64) - 64.0 + far + if turned { 1.0 } else { 0.0 }
        };
        let (x, y) = (shift(index % SIZE, extent.0), shift(index / SIZE, extent.1));
        let sign = if turned { -1.0 } else { 1.0 };
        let patch = Map([sign, 0.0, -sign * x, 0.0, sign, -sign * y, 0.0, 0.0, 1.0]);
        out.push((peak * scale, base.after(&patch)));
    }
    out
}
