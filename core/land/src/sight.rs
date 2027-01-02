//! Which sides of a section can be seen through it from which others.

use crate::{DOWN, EAST, NORTH, SOUTH, UP, WEST};

const ALL: u64 = (1 << 36) - 1;

fn solid(closed: &[u16; 256]) -> u32 {
    closed.iter().map(|row| row.count_ones()).sum()
}

/// A bit for every pair of sides, six for each side.
pub(crate) fn sight(closed: &[u16; 256]) -> u64 {
    let solid = solid(closed);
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

/// The same for the four kinds of ways that never turn back: down, up, south or east, and always
/// towards two others.
pub(crate) fn ways(closed: &[u16; 256], to: &mut Vec<u64>) {
    match solid(closed) {
        ..256 => return to.push(ALL),
        4096 => return to.push(0),
        _ => {}
    }
    const KINDS: [[usize; 3]; 4] = [
        [DOWN, NORTH, WEST],
        [UP, NORTH, WEST],
        [DOWN, SOUTH, WEST],
        [DOWN, NORTH, EAST],
    ];
    to.extend(KINDS.map(|kind| {
        let mut pairs = 0u64;
        for from in kind.map(|side| side ^ 1) {
            let sides = reached(closed, kind, from);
            for side in (0..6).filter(|side| sides >> side & 1 != 0) {
                pairs |= 1 << (from * 6 + side) | 1 << (side * 6 + from);
            }
        }
        pairs
    }));
}

/// The sides that are reached from one of them in three directions, with itself if it is open.
fn reached(closed: &[u16; 256], [high, deep, wide]: [usize; 3], from: usize) -> u8 {
    let mut rows = [0u16; 256];
    let mut sides = 0;
    // Every row follows those that lead into it.
    for i in 0..16 {
        for j in 0..16 {
            let y = if high == UP { i } else { 15 - i };
            let z = if deep == SOUTH { j } else { 15 - j };
            let at = y << 4 | z;
            let open = !closed[at];
            let mut row = match from {
                DOWN | UP if i == 0 => open,
                NORTH | SOUTH if j == 0 => open,
                WEST => open & 1,
                EAST => open & 0x8000,
                _ => 0,
            };
            if i > 0 {
                row |= rows[if high == UP { at - 16 } else { at + 16 }];
            }
            if j > 0 {
                row |= rows[if deep == SOUTH { at - 1 } else { at + 1 }];
            }
            row &= open;
            let mut through = open;
            for by in [1, 2, 4, 8] {
                if wide == EAST {
                    row |= through & row << by;
                    through &= through << by;
                } else {
                    row |= through & row >> by;
                    through &= through >> by;
                }
            }
            rows[at] = row;
            if row == 0 {
                continue;
            }
            sides |= 1 << from;
            sides |= u8::from(i == 15) << high | u8::from(j == 15) << deep;
            let end = if wide == EAST { 0x8000 } else { 1 };
            sides |= u8::from(row & end != 0) << wide;
        }
    }
    sides
}
