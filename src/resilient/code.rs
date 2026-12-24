//! A rate 1/3, constraint length 7 convolutional code. The six zero tail
//! bits return the encoder to state zero for Viterbi traceback.

use crate::payload;

const GENERATORS: [usize; 3] = [0o171, 0o133, 0o165];
pub(super) const RATE: usize = GENERATORS.len();
const MEMORY: usize = 6;
const STATES: usize = 1 << MEMORY;

pub(super) fn frame_bytes(channel_bits: usize) -> usize {
    (channel_bits / RATE).saturating_sub(MEMORY) / 8
}

fn sign(register: usize, generator: usize) -> f32 {
    if (register & generator).count_ones() & 1 == 0 {
        -1.0
    } else {
        1.0
    }
}

pub(super) fn encode(bytes: &[u8]) -> Vec<f32> {
    let bits = bytes.len() * 8;
    let mut symbols = Vec::with_capacity((bits + MEMORY) * RATE);
    let mut state = 0;
    for i in 0..bits + MEMORY {
        let bit = i < bits && payload::byte_bit(bytes, i);
        let register = (state << 1) | usize::from(bit);
        symbols.extend(GENERATORS.map(|generator| sign(register, generator)));
        state = register % STATES;
    }
    symbols
}

/// Each observation is signed evidence for one encoded bit. Zero means
/// no evidence. Only the authenticated frame decoder can accept the result.
pub(super) fn decode(observations: &[f32]) -> Vec<u8> {
    let bytes = frame_bytes(observations.len());
    let steps = bytes * 8 + MEMORY;
    let mut scores = [f32::NEG_INFINITY; STATES];
    scores[0] = 0.0;
    let mut decisions = vec![0_u64; steps];
    for (chosen, sample) in decisions.iter_mut().zip(observations.as_chunks::<RATE>().0) {
        let mut next = [0.0; STATES];
        for (state, score) in next.iter_mut().enumerate() {
            // The two predecessors differ in the oldest bit. Each generator
            // includes that bit, so their expected symbols have opposite signs.
            let parent = state >> 1;
            let metric = sign(state, GENERATORS[0]) * sample[0]
                + sign(state, GENERATORS[1]) * sample[1]
                + sign(state, GENERATORS[2]) * sample[2];
            let low = scores[parent] + metric;
            let high = scores[parent + STATES / 2] - metric;
            if high > low {
                *chosen |= 1_u64 << state;
                *score = high;
            } else {
                *score = low;
            }
        }
        scores = next;
    }

    let mut frame = vec![0; bytes];
    let mut state = 0;
    for (i, chosen) in decisions.iter().enumerate().rev() {
        if i < bytes * 8 {
            payload::set_byte_bit(&mut frame, i, state & 1 != 0);
        }
        let high = ((chosen >> state) & 1) as usize;
        state = (state >> 1) | (high << (MEMORY - 1));
    }
    frame
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn matches_msb_first_impulse_response() {
        let expected = [0b111, 0b010, 0b001, 0b110, 0b111, 0b101, 0b111];
        let encoded = encode(&[0x80]);
        let response: Vec<_> = encoded
            .as_chunks::<RATE>()
            .0
            .iter()
            .map(|group| group.iter().fold(0, |n, &v| (n << 1) | i32::from(v > 0.0)))
            .collect();
        assert_eq!(response[..MEMORY + 1], expected);
        assert!(response[MEMORY + 1..].iter().all(|v| *v == 0));
    }

    #[test]
    fn corrects_scattered_errors_and_erasures() {
        let data: Vec<u8> = (0..=255).collect();
        let mut coded = encode(&data);
        for i in (0..coded.len()).step_by(13) {
            coded[i] *= -1.0;
        }
        for i in (7..coded.len()).step_by(11) {
            coded[i] = 0.0;
        }
        assert_eq!(decode(&coded), data);
    }
}
