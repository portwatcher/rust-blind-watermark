//! Tail-biting convolutional code, rate 1/4 and constraint length 13. It has
//! no tail overhead, so short identifiers keep the full coding gain.

const GENERATORS: [usize; 4] = [0o11145, 0o12477, 0o15537, 0o16727];
pub(super) const RATE: usize = GENERATORS.len();
const MEMORY: usize = 12;
const STATES: usize = 1 << MEMORY;

fn outputs(register: usize) -> usize {
    GENERATORS.iter().fold(0, |acc, g| {
        (acc << 1) | ((register & g).count_ones() as usize & 1)
    })
}

fn signs(output: usize) -> [f32; RATE] {
    std::array::from_fn(|i| {
        if output >> (RATE - 1 - i) & 1 == 1 {
            1.0
        } else {
            -1.0
        }
    })
}

pub(super) fn encode(bits: &[bool]) -> Vec<f32> {
    let mut state = bits[bits.len() - MEMORY..]
        .iter()
        .fold(0, |s, &b| (s << 1) | usize::from(b));
    let mut out = Vec::with_capacity(bits.len() * RATE);
    for &bit in bits {
        let register = (state << 1) | usize::from(bit);
        out.extend(signs(outputs(register)));
        state = register & (STATES - 1);
    }
    out
}

/// Circular Viterbi decoding. Passing over the ring more than once removes
/// the dependence on the unknown start state.
pub(super) fn decode(soft: &[f32]) -> Vec<bool> {
    let steps = soft.len() / RATE;
    let warm = (6 * MEMORY).div_ceil(steps) * steps;
    let total = 2 * warm + steps;
    // Both predecessors of a state share a butterfly. Tabulate outputs once.
    let table: Vec<[u8; 2]> = (0..STATES)
        .map(|s| [outputs(s) as u8, outputs(s | STATES) as u8])
        .collect();
    let mut scores = vec![0.0_f32; STATES];
    let mut next = vec![0.0_f32; STATES];
    let mut chosen = vec![0_u64; total * STATES / 64];
    for t in 0..total {
        let sample = &soft[t % steps * RATE..][..RATE];
        let metric: [f32; 1 << RATE] =
            std::array::from_fn(|o| signs(o).iter().zip(sample).map(|(a, b)| a * b).sum());
        let words = &mut chosen[t * STATES / 64..][..STATES / 64];
        for (w, word) in words.iter_mut().enumerate() {
            let mut bits = 0;
            for i in 0..64 {
                let state = w * 64 + i;
                let [a, b] = table[state];
                let low = scores[state >> 1] + metric[a as usize];
                let high = scores[(state >> 1) + STATES / 2] + metric[b as usize];
                bits |= u64::from(high > low) << i;
                next[state] = low.max(high);
            }
            *word = bits;
        }
        std::mem::swap(&mut scores, &mut next);
    }
    let mut state = (0..STATES).fold(0, |best, s| if scores[s] > scores[best] { s } else { best });
    let mut bits = vec![false; steps];
    for t in (0..total).rev() {
        if (warm..warm + steps).contains(&t) {
            bits[t % steps] = state & 1 == 1;
        }
        let high = chosen[t * STATES / 64 + state / 64] >> (state % 64) & 1;
        state = (state >> 1) | ((high as usize) << (MEMORY - 1));
    }
    bits
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn recovers_noisy_rings() {
        let bits: Vec<bool> = (0..128).map(|i| (i * i * 7 + i / 3) % 5 < 2).collect();
        let mut soft = encode(&bits);
        assert_eq!(decode(&soft), bits);
        let mut state = 1_u32;
        for v in &mut soft {
            // A uniform error up to 1.9 flips many signs.
            state = state.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            *v += (state >> 16) as f32 / 65_535.0 * 3.8 - 1.9;
        }
        assert_eq!(decode(&soft), bits);
    }
}
