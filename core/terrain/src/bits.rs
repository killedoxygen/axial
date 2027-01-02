/// A set of heights.
#[derive(Clone, Copy, PartialEq, Default)]
pub(crate) struct Bits([u64; WORDS]);

const WORDS: usize = 4;
/// The highest world has fewer cells of the usual size.
pub(crate) const MOST: usize = WORDS * 64;

impl Bits {
    pub(crate) fn first(count: usize) -> Self {
        let mut bits = Self::default();
        for (i, word) in bits.0.iter_mut().enumerate() {
            let left = count.saturating_sub(i * 64);
            *word = if left >= 64 {
                u64::MAX
            } else {
                (1 << left) - 1
            };
        }
        bits
    }

    pub(crate) fn set(&mut self, at: usize) {
        self.0[at / 64] |= 1 << (at % 64);
    }

    pub(crate) fn is_empty(&self) -> bool {
        self.0 == [0; WORDS]
    }

    pub(crate) fn without(&self, other: &Self) -> Self {
        Self(std::array::from_fn(|i| self.0[i] & !other.0[i]))
    }

    pub(crate) fn with(&self, other: &Self) -> Self {
        Self(std::array::from_fn(|i| self.0[i] | other.0[i]))
    }

    /// Every height and the one above it: the corners of cells.
    pub(crate) fn corners(&self) -> Self {
        Self(std::array::from_fn(|i| {
            let below = if i == 0 { 0 } else { self.0[i - 1] >> 63 };
            self.0[i] | self.0[i] << 1 | below
        }))
    }

    pub(crate) fn has(&self, at: usize) -> bool {
        self.0[at / 64] >> (at % 64) & 1 != 0
    }

    pub(crate) fn each(self) -> impl Iterator<Item = usize> {
        self.runs().flatten()
    }

    /// The set as heights that follow each other.
    pub(crate) fn runs(self) -> Runs {
        Runs { left: self, at: 0 }
    }
}

pub(crate) struct Runs {
    left: Bits,
    at: usize,
}

impl Iterator for Runs {
    type Item = std::ops::Range<usize>;

    fn next(&mut self) -> Option<Self::Item> {
        while self.left.0[self.at] == 0 {
            if self.at == WORDS - 1 {
                return None;
            }
            self.at += 1;
        }
        let word = &mut self.left.0[self.at];
        let from = word.trailing_zeros();
        // With the lowest bit added, the run turns into the one bit after it.
        let (after, over) = word.overflowing_add(1 << from);
        let to = if over { 64 } else { after.trailing_zeros() };
        *word = if over { 0 } else { *word & after };
        let base = self.at * 64;
        Some(base + from as usize..base + to as usize)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn corners_cross_words() {
        let mut bits = Bits::default();
        bits.set(63);
        bits.set(100);
        assert!(bits.corners().each().eq([63, 64, 100, 101]));
        assert!(bits.corners().runs().eq([63..64, 64..65, 100..102]));
        assert!(Bits::first(64).runs().eq([0..64]));
        assert_eq!(Bits::first(70).each().count(), 70);
        assert!(Bits::first(3).without(&Bits::first(3)).is_empty());
    }
}
