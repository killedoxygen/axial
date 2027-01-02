//! Chance that depends on a place and nothing else.

/// Gives every place its own chance.
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Chances {
    New([i64; 2]),
    Old(i64),
}

pub(crate) enum Chance {
    New([u64; 2]),
    Old(i64),
}

fn place([x, y, z]: [i32; 3]) -> i64 {
    let mix = i64::from(x.wrapping_mul(3_129_871))
        ^ i64::from(z).wrapping_mul(116_129_781)
        ^ i64::from(y);
    let mix = mix
        .wrapping_mul(mix)
        .wrapping_mul(42_317_861)
        .wrapping_add(mix.wrapping_mul(11));
    mix >> 16
}

impl Chances {
    pub(crate) fn at(&self, at: [i32; 3]) -> Chance {
        match *self {
            Self::New([low, high]) => match [(place(at) ^ low) as u64, high as u64] {
                [0, 0] => Chance::New([0x9E37_79B9_7F4A_7C15, 0x6A09_E667_F3BC_C909]),
                seed => Chance::New(seed),
            },
            Self::Old(seed) => Chance::Old(((place(at) ^ seed) ^ 0x5_DEEC_E66D) & ((1 << 48) - 1)),
        }
    }
}

impl Chance {
    fn long(seed: &mut [u64; 2]) -> u64 {
        let [low, mut high] = *seed;
        let out = low.wrapping_add(high).rotate_left(17).wrapping_add(low);
        high ^= low;
        *seed = [
            low.rotate_left(49) ^ high ^ high << 21,
            high.rotate_left(28),
        ];
        out
    }

    fn bits(seed: &mut i64, bits: u32) -> i32 {
        *seed = seed.wrapping_mul(0x5_DEEC_E66D).wrapping_add(11) & ((1 << 48) - 1);
        (*seed >> (48 - bits)) as i32
    }

    pub(crate) fn below(&mut self, most: i32) -> i32 {
        match self {
            Self::New(seed) => {
                let mut next = || (Self::long(seed) & 0xFFFF_FFFF) * most as u64;
                let mut product = next();
                if product & 0xFFFF_FFFF < most as u64 {
                    let rest = (most as u32).wrapping_neg() % most as u32;
                    while product & 0xFFFF_FFFF < u64::from(rest) {
                        product = next();
                    }
                }
                (product >> 32) as i32
            }
            Self::Old(seed) if most & (most - 1) == 0 => {
                ((i64::from(most) * i64::from(Self::bits(seed, 31))) >> 31) as i32
            }
            Self::Old(seed) => loop {
                let bits = Self::bits(seed, 31);
                let value = bits % most;
                if bits.wrapping_sub(value).wrapping_add(most - 1) >= 0 {
                    return value;
                }
            },
        }
    }

    pub(crate) fn part(&mut self) -> f32 {
        let bits = match self {
            Self::New(seed) => (Self::long(seed) >> 40) as i32,
            Self::Old(seed) => Self::bits(seed, 24),
        };
        bits as f32 * 5.960_464_5e-8
    }
}
