//! A small radix-2 FFT over split real and imaginary planes. The column
//! pass works on whole rows, so the compiler can vectorize it.

pub(super) struct Fft {
    n: usize,
    cos: Vec<f32>,
    sin: Vec<f32>,
}

#[derive(Clone)]
pub(super) struct Spectrum {
    pub re: Vec<f32>,
    pub im: Vec<f32>,
}

impl Fft {
    pub(super) fn new(n: usize) -> Self {
        assert!(n.is_power_of_two());
        let angle = |i: usize| -std::f64::consts::TAU * i as f64 / n as f64;
        Self {
            n,
            cos: (0..n / 2).map(|i| angle(i).cos() as f32).collect(),
            sin: (0..n / 2).map(|i| angle(i).sin() as f32).collect(),
        }
    }

    /// Transform a real square plane.
    pub(super) fn forward(&self, plane: Vec<f32>) -> Spectrum {
        let mut s = Spectrum {
            im: vec![0.0; plane.len()],
            re: plane,
        };
        self.square(&mut s);
        s
    }

    /// Return the real part of the inverse transform.
    pub(super) fn inverse(&self, mut s: Spectrum) -> Vec<f32> {
        // Swapping the planes turns a forward transform into an inverse.
        std::mem::swap(&mut s.re, &mut s.im);
        self.square(&mut s);
        let scale = 1.0 / (self.n * self.n) as f32;
        s.im.iter_mut().for_each(|v| *v *= scale);
        s.im
    }

    fn square(&self, s: &mut Spectrum) {
        for _ in 0..2 {
            self.columns(&mut s.re, &mut s.im);
            transpose(&mut s.re, self.n);
            transpose(&mut s.im, self.n);
        }
    }

    fn columns(&self, re: &mut [f32], im: &mut [f32]) {
        let n = self.n;
        let bits = n.trailing_zeros();
        for i in 0..n {
            let j = i.reverse_bits() >> (usize::BITS - bits);
            if i < j {
                for plane in [&mut *re, &mut *im] {
                    let (a, b) = plane.split_at_mut(j * n);
                    a[i * n..(i + 1) * n].swap_with_slice(&mut b[..n]);
                }
            }
        }
        let mut half = 1;
        while half < n {
            let step = n / (2 * half);
            for (re, im) in re
                .chunks_exact_mut(2 * half * n)
                .zip(im.chunks_exact_mut(2 * half * n))
            {
                let (re_a, re_b) = re.split_at_mut(half * n);
                let (im_a, im_b) = im.split_at_mut(half * n);
                let rows = re_a.chunks_exact_mut(n).zip(re_b.chunks_exact_mut(n));
                let rows = rows.zip(im_a.chunks_exact_mut(n).zip(im_b.chunks_exact_mut(n)));
                for (k, ((ra, rb), (ia, ib))) in rows.enumerate() {
                    let (c, s) = (self.cos[k * step], self.sin[k * step]);
                    for (((ra, rb), ia), ib) in ra.iter_mut().zip(rb).zip(ia).zip(ib) {
                        let (x, y) = (*rb * c - *ib * s, *rb * s + *ib * c);
                        *rb = *ra - x;
                        *ib = *ia - y;
                        *ra += x;
                        *ia += y;
                    }
                }
            }
            half *= 2;
        }
    }
}

fn transpose(plane: &mut [f32], n: usize) {
    const B: usize = 16;
    for by in (0..n).step_by(B) {
        for bx in (by..n).step_by(B) {
            for y in by..(by + B).min(n) {
                for x in bx.max(y + 1)..(bx + B).min(n) {
                    plane.swap(y * n + x, x * n + y);
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn matches_a_direct_transform_and_inverts() {
        let n = 16;
        let plane: Vec<f32> = (0..n * n)
            .map(|i| ((i * 37 + 11) % 101) as f32 - 50.0)
            .collect();
        let fft = Fft::new(n);
        let s = fft.forward(plane.clone());
        for (v, u) in [(0, 0), (1, 0), (0, 3), (5, 9), (15, 2)] {
            let (mut re, mut im) = (0.0_f64, 0.0_f64);
            for (i, &p) in plane.iter().enumerate() {
                let a = -std::f64::consts::TAU * ((i / n * v + i % n * u) as f64) / n as f64;
                re += p as f64 * a.cos();
                im += p as f64 * a.sin();
            }
            assert!((s.re[v * n + u] as f64 - re).abs() < 0.01);
            assert!((s.im[v * n + u] as f64 - im).abs() < 0.01);
        }
        for (a, b) in fft.inverse(s).iter().zip(&plane) {
            assert!((a - b).abs() < 1e-3);
        }
    }
}
