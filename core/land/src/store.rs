//! The copy of the land that only the engine reads. The storage of the game stays the truth.

use crate::{CELLS, SIDE};
use std::collections::HashMap;

/// The blocks of one section by height, depth and width, sixteen each.
pub const BLOCKS: usize = 4096;

/// One section of the copy.
#[derive(Clone)]
pub struct Stored {
    pub cells: [u16; BLOCKS],
    /// Sky in the upper and block light in the lower half.
    pub light: [u8; BLOCKS],
}

/// All sections that the engine knows.
pub struct Store {
    sections: HashMap<[i32; 3], Box<Stored>>,
    /// What lies where no section is known.
    nothing: Stored,
}

/// The cells of a section and two more on every side.
pub struct Around {
    pub cells: Box<[u16; CELLS]>,
    pub light: Box<[u8; CELLS]>,
}

impl Default for Around {
    fn default() -> Self {
        Self {
            cells: Box::new([0; CELLS]),
            light: Box::new([0; CELLS]),
        }
    }
}

impl Store {
    /// Nothing is known yet: everywhere is this state under the open sky.
    pub fn new(air: u16) -> Self {
        Self {
            sections: HashMap::new(),
            nothing: Stored {
                cells: [air; BLOCKS],
                light: [0xF0; BLOCKS],
            },
        }
    }

    pub fn put(&mut self, at: [i32; 3], section: Box<Stored>) {
        self.sections.insert(at, section);
    }

    pub fn take(&mut self, at: [i32; 3]) -> Option<Box<Stored>> {
        self.sections.remove(&at)
    }

    pub fn change(&mut self, at: [i32; 3]) -> Option<&mut Stored> {
        self.sections.get_mut(&at).map(|section| &mut **section)
    }

    /// Reads a section with its surroundings.
    pub fn read(&self, at: [i32; 3], into: &mut Around) {
        // For each of three neighbours in a row: where it starts there, where it goes, how many.
        const PARTS: [(usize, usize, usize); 3] = [(14, 0, 2), (0, 2, 16), (0, 18, 2)];
        for (dy, &(from_y, to_y, high)) in PARTS.iter().enumerate() {
            for (dz, &(from_z, to_z, deep)) in PARTS.iter().enumerate() {
                for (dx, &(from_x, to_x, wide)) in PARTS.iter().enumerate() {
                    let near = [
                        at[0] + dx as i32 - 1,
                        at[1] + dy as i32 - 1,
                        at[2] + dz as i32 - 1,
                    ];
                    let section = self.sections.get(&near).map_or(&self.nothing, |s| s);
                    for y in 0..high {
                        for z in 0..deep {
                            let from = (from_y + y) << 8 | (from_z + z) << 4 | from_x;
                            let to = ((to_y + y) * SIDE + to_z + z) * SIDE + to_x;
                            if wide == 16 {
                                copy::<16>(section, from, into, to);
                            } else {
                                copy::<2>(section, from, into, to);
                            }
                        }
                    }
                }
            }
        }
    }
}

#[inline(always)]
fn copy<const N: usize>(section: &Stored, from: usize, into: &mut Around, to: usize) {
    into.cells[to..to + N].copy_from_slice(&section.cells[from..from + N]);
    into.light[to..to + N].copy_from_slice(&section.light[from..from + N]);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cell;

    #[test]
    fn a_section_is_read_with_its_surroundings() {
        let mut store = Store::new(7);
        for x in -1..=1 {
            for y in -1..=1 {
                for z in -1..=1 {
                    if [x, y, z] == [1, 0, 0] {
                        continue;
                    }
                    let number =
                        |i: usize| ((x + 1) * 9 + (y + 1) * 3 + z + 1) as usize * 4096 % 60000 + i;
                    store.put(
                        [x, y, z],
                        Box::new(Stored {
                            cells: std::array::from_fn(|i| number(i) as u16),
                            light: std::array::from_fn(|i| number(i) as u8),
                        }),
                    );
                }
            }
        }
        let mut around = Around::default();
        store.read([0, 0, 0], &mut around);
        for y in -2i32..18 {
            for z in -2i32..18 {
                for x in -2i32..18 {
                    let at = ((y + 2) * 20 + z + 2) as usize * 20 + (x + 2) as usize;
                    let of = [x, y, z].map(|i| i.div_euclid(16));
                    let [bx, by, bz] = [x, y, z].map(|i| i.rem_euclid(16) as usize);
                    let section = store.sections.get(&of).map_or(&store.nothing, |s| s);
                    let from = by << 8 | bz << 4 | bx;
                    assert_eq!(around.cells[at], section.cells[from]);
                    assert_eq!(around.light[at], section.light[from]);
                }
            }
        }
        assert_eq!(around.cells[cell(15, 0, 0) + 1], 7);
    }
}
