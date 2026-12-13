//! Deterministic sampling sequences shared conceptually with WGSL.

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SampleSequence {
    Pcg = 0,
    Halton = 1,
    Sobol = 2,
}

impl SampleSequence {
    pub const OPTIONS: &'static [&'static str] = &["PCG", "Halton", "Sobol"];

    pub fn index(self) -> u32 {
        self as u32
    }

    pub fn from_index(index: u32) -> Self {
        match index {
            1 => Self::Halton,
            2 => Self::Sobol,
            _ => Self::Pcg,
        }
    }
}

const GOLDEN: u32 = 0x9E37_79B9;
const SOBOL_X: [u32; 16] = [
    0x8000_0000,
    0x4000_0000,
    0x2000_0000,
    0x1000_0000,
    0x0800_0000,
    0x0400_0000,
    0x0200_0000,
    0x0100_0000,
    0x0080_0000,
    0x0040_0000,
    0x0020_0000,
    0x0010_0000,
    0x0008_0000,
    0x0004_0000,
    0x0002_0000,
    0x0001_0000,
];
const SOBOL_Y: [u32; 16] = [
    0x8000_0000,
    0xC000_0000,
    0x6000_0000,
    0x3000_0000,
    0x1800_0000,
    0x0C00_0000,
    0x0600_0000,
    0x0300_0000,
    0x0180_0000,
    0x00C0_0000,
    0x0060_0000,
    0x0030_0000,
    0x0018_0000,
    0x000C_0000,
    0x0006_0000,
    0x0003_0000,
];

pub fn pcg_hash(value: u32) -> u32 {
    let state = value.wrapping_mul(747_796_405).wrapping_add(2_891_336_453);
    let word = ((state >> ((state >> 28) + 4)) ^ state).wrapping_mul(277_803_737);
    (word >> 22) ^ word
}

pub fn random01(seed: u32, dimension: u32) -> f32 {
    pcg_hash(seed ^ dimension.wrapping_mul(GOLDEN)) as f32 / 4_294_967_296.0
}

pub fn halton(index: u32, base: u32) -> f32 {
    let mut fraction = 1.0f32 / base as f32;
    let mut result = 0.0f32;
    let mut value = index.max(1);
    while value > 0 {
        result += fraction * (value % base) as f32;
        value /= base;
        fraction /= base as f32;
    }
    result
}

fn sobol_component(index: u32, directions: &[u32; 16]) -> f32 {
    let mut result = 0u32;
    let mut value = index;
    let mut bit = 0usize;
    while value > 0 && bit < directions.len() {
        if value & 1 == 1 {
            result ^= directions[bit];
        }
        value >>= 1;
        bit += 1;
    }
    result as f32 / 4_294_967_296.0
}

pub fn sobol2(index: u32) -> [f32; 2] {
    [
        sobol_component(index, &SOBOL_X),
        sobol_component(index, &SOBOL_Y),
    ]
}

/// Two uniform dimensions for one sample. `dimension` is the starting
/// dimension so pixel, lens, BSDF and HDRI draws cannot overlap.
pub fn sample2d(sequence: SampleSequence, dimension: u32, index: u32, seed: u32) -> [f32; 2] {
    match sequence {
        SampleSequence::Pcg => [
            random01(seed, dimension),
            random01(seed, dimension.wrapping_add(1)),
        ],
        SampleSequence::Halton => [halton(index + 1, 2), halton(index + 1, 3)],
        SampleSequence::Sobol => {
            let [x, y] = sobol2(index);
            [
                (x + random01(seed, dimension) / 4096.0) % 1.0,
                (y + random01(seed, dimension.wrapping_add(1)) / 4096.0) % 1.0,
            ]
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pcg_is_stable_and_seed_sensitive() {
        assert_eq!(pcg_hash(1234), pcg_hash(1234));
        assert_ne!(pcg_hash(1234), pcg_hash(1235));
    }

    #[test]
    fn all_sequences_stay_in_unit_square() {
        for sequence in [
            SampleSequence::Pcg,
            SampleSequence::Halton,
            SampleSequence::Sobol,
        ] {
            for index in 0..32u32 {
                let [x, y] = sample2d(sequence, 6, index, 0x1234_5678);
                assert!((0.0..1.0).contains(&x), "{sequence:?} x = {x}");
                assert!((0.0..1.0).contains(&y), "{sequence:?} y = {y}");
            }
        }
    }

    #[test]
    fn sample_index_is_independent_of_visit_order() {
        for sequence in [
            SampleSequence::Pcg,
            SampleSequence::Halton,
            SampleSequence::Sobol,
        ] {
            let first = sample2d(sequence, 6, 7, 42);
            let _ = sample2d(sequence, 6, 19, 42);
            assert_eq!(first, sample2d(sequence, 6, 7, 42));
        }
    }
}
