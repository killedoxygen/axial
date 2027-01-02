//! Which sides of a section can be seen through it from which others.

use crate::{DOWN, EAST, NORTH, SOUTH, UP, WEST};

/// A bit for every pair of sides, six for each side.
pub(crate) fn sight(closed: &[u16; 256]) -> u64 {
    const ALL: u64 = (1 << 36) - 1;
    let solid: u32 = closed.iter().map(|row| row.count_ones()).sum();
    if solid < 256 {
        return ALL;
    }
    if solid == 4096 {
        return 0;
    }
    let mut left = closed.map(|row| !row);
    let mut pairs = 0;
    let mut work: Vec<(u8, u16)> = Vec::new();
    for start in 0..256usize {
        let (y, z) = (start >> 4, start & 15);
        let rim = if y == 0 || y == 15 || z == 0 || z == 15 {
            0xFFFF
        } else {
            0x8001
        };
        while left[start] & rim != 0 {
            let first = left[start] & rim;
            work.push((start as u8, first & first.wrapping_neg()));
            let mut sides = 0u64;
            while let Some((row, seeds)) = work.pop() {
                let open = left[row as usize];
                let mut run = seeds & open;
                if run == 0 {
                    continue;
                }
                // Along the row as far as it is open.
                loop {
                    let wider = (run | run << 1 | run >> 1) & open;
                    if wider == run {
                        break;
                    }
                    run = wider;
                }
                left[row as usize] &= !run;
                let (y, z) = (row >> 4, row & 15);
                sides |= u64::from(run & 1 != 0) << WEST | u64::from(run >> 15 != 0) << EAST;
                sides |= u64::from(y == 0) << DOWN
                    | u64::from(y == 15) << UP
                    | u64::from(z == 0) << NORTH
                    | u64::from(z == 15) << SOUTH;
                if z > 0 {
                    work.push((row - 1, run));
                }
                if z < 15 {
                    work.push((row + 1, run));
                }
                if y > 0 {
                    work.push((row - 16, run));
                }
                if y < 15 {
                    work.push((row + 16, run));
                }
            }
            for side in 0..6 {
                if sides >> side & 1 != 0 {
                    pairs |= sides << (side * 6);
                }
            }
        }
    }
    pairs
}
