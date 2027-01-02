//! What the whole shape of a block leaves open of a fluid that stands in it or beside it.

use crate::build::Work;
use crate::catalog::State;
use crate::{Catalog, DOWN, EAST, NORTH, SIDE, SOUTH, UP, WEST, step};

const NEAR: f32 = 1.0E-7;

/// Two ends along the first and two along the second direction of a side.
type Patch = [f32; 4];

/// The part of its place that a block fills.
#[derive(Clone, Debug, Default)]
pub struct Mass {
    /// By its boxes, with the lower corner first.
    boxes: Vec<[f32; 6]>,
    /// What it fills of its sides.
    sides: [Vec<Patch>; 6],
    /// The sides that it fills as a whole.
    whole: u8,
    /// From where to where it fills its place from wall to wall.
    decks: Vec<[f32; 2]>,
}

/// How far up everything is covered.
fn covered<'a>(patches: impl Iterator<Item = &'a Patch> + Clone) -> f32 {
    let mut ends: Vec<f32> = patches.clone().flat_map(|p| [p[0], p[1]]).collect();
    ends.extend([0.0, 1.0]);
    ends.sort_by(f32::total_cmp);
    let columns = ends.windows(2).filter(|ends| ends[1] - ends[0] > NEAR);
    let heights = columns.map(|ends| {
        let middle = (ends[0] + ends[1]) / 2.0;
        let there = patches.clone().filter(|p| p[0] < middle && middle < p[1]);
        let mut height = 0.0;
        while let Some(more) = there
            .clone()
            .find(|p| p[2] <= height + NEAR && p[3] > height + NEAR)
        {
            height = more[3];
        }
        height
    });
    heights.fold(1.0, f32::min)
}

impl Mass {
    fn new(boxes: Vec<[f32; 6]>) -> Self {
        let sides: [Vec<Patch>; 6] = std::array::from_fn(|side| {
            let axis = [1, 1, 2, 2, 0, 0][side];
            let wall = if side % 2 == 0 { NEAR } else { 1.0 - NEAR };
            let there = boxes
                .iter()
                .filter(|b| b[axis] <= wall && wall < b[axis + 3]);
            let across = if axis == 0 { 2 } else { 0 };
            let up = if axis == 1 { 2 } else { 1 };
            there
                .map(|b| [b[across], b[across + 3], b[up], b[up + 3]])
                .collect()
        });
        let whole = (0..6).filter(|&side| covered(sides[side].iter()) >= 1.0 - NEAR);
        let whole = whole.fold(0, |all, side| all | 1 << side);
        let mut ends: Vec<f32> = boxes.iter().flat_map(|b| [b[1], b[4]]).collect();
        ends.sort_by(f32::total_cmp);
        let mut decks: Vec<[f32; 2]> = Vec::new();
        for ends in ends.windows(2).filter(|ends| ends[1] - ends[0] > NEAR) {
            let middle = (ends[0] + ends[1]) / 2.0;
            let there = boxes.iter().filter(|b| b[1] < middle && middle < b[4]);
            let there: Vec<Patch> = there.map(|b| [b[0], b[3], b[2], b[5]]).collect();
            if covered(there.iter()) < 1.0 - NEAR {
                continue;
            }
            match decks.last_mut() {
                Some(last) if last[1] >= ends[0] => last[1] = ends[1],
                _ => decks.push([ends[0], ends[1]]),
            }
        }
        Self {
            boxes,
            sides,
            whole,
            decks,
        }
    }
}

impl Catalog {
    /// The number of what these boxes fill.
    pub fn mass(&mut self, boxes: Vec<[f32; 6]>) -> u16 {
        let known = self.masses.iter().position(|mass| mass.boxes == boxes);
        known.unwrap_or_else(|| {
            self.masses.push(Mass::new(boxes));
            self.masses.len() - 1
        }) as u16
    }
}

impl Work<'_> {
    fn state(&self, at: usize) -> &State {
        &self.catalog.states[self.section.cells[at] as usize]
    }

    fn mass(&self, at: usize) -> Option<&Mass> {
        self.state(at)
            .mass
            .map(|number| &self.catalog.masses[number as usize])
    }

    /// Whether a fluid that fills its place would touch this side from within.
    pub(crate) fn touches(&self, at: usize, side: usize) -> bool {
        self.mass(at).is_none_or(|own| own.whole >> side & 1 == 0)
    }

    /// Whether the block there leaves something open of a fluid of this height that looks at it.
    pub(crate) fn open(&self, at: usize, side: usize, height: f32) -> bool {
        if height <= 0.0 {
            return false;
        }
        let Some(near) = self.mass(step(at, side)) else {
            return true;
        };
        let patches = &near.sides[side ^ 1];
        if side == UP && height < 1.0 || patches.is_empty() {
            return true;
        }
        if near.whole >> (side ^ 1) & 1 != 0 {
            return false;
        }
        let own = self.mass(at).map_or(&[][..], |own| &own.sides[side]);
        let covered = covered(patches.iter().chain(own));
        // Above and below there is no height, but everything has to be covered.
        covered < if side < 2 { 1.0 } else { height } - NEAR
    }

    /// Whether the block that holds a fluid leaves something of its surface open.
    pub(crate) fn surfaces(&self, at: usize, low: f32, high: f32) -> bool {
        if low >= 1.0 {
            return self.touches(at, UP);
        }
        let high = high.min(1.0 - NEAR);
        self.mass(at)
            .is_none_or(|own| !own.decks.iter().any(|d| d[0] <= low && high < d[1]))
    }

    /// From where the top of still water is seen: from nowhere, from above or from both sides.
    pub(crate) fn seen_from(&self, at: usize, fluid: u8, far: bool) -> u8 {
        const BOTH: u8 = 3;
        let source = |at: usize| {
            let there = self.state(at).fluid;
            there.is_some_and(|f| f.fluid == fluid && f.source)
        };
        let radius = if far { 2 } else { 1 };
        let (mut met, mut seen) = (0u32, 0);
        let mut todo = vec![(0i32, 0i32)];
        while let Some((x, z)) = todo.pop() {
            let bit = 1 << ((z + 2) * 5 + x + 2);
            if met & bit != 0 {
                continue;
            }
            met |= bit;
            let there = (at as i32 + z * SIDE as i32 + x) as usize;
            if self.state(there).solid {
                continue;
            }
            let above = step(there, UP);
            let covered = source(above);
            if source(there) {
                if !covered {
                    let near = [(x + 1, z), (x - 1, z), (x, z + 1), (x, z - 1)];
                    let near = near.into_iter();
                    todo.extend(near.filter(|(x, z)| x.abs() <= radius && z.abs() <= radius));
                }
            } else {
                seen |= 1;
            }
            let over = self.state(above);
            if !covered && !over.solid {
                if over.overlay == 0 {
                    return BOTH;
                }
                seen |= 1;
            }
        }
        seen
    }

    /// The height where a fluid meets two of its neighbours, each with its side, its height and
    /// whether the fluid reaches it.
    pub(crate) fn meets(
        &self,
        at: usize,
        fluid: u8,
        own: f32,
        [a, b]: [(usize, f32, bool); 2],
        shaped: bool,
    ) -> f32 {
        let (mut sum, mut count) = (0f32, 0f32);
        let mut add = |height: f32| {
            if height >= 0.8 {
                sum += height * 10.0;
                count += 10.0;
            } else if height >= 0.0 {
                sum += height;
                count += 1.0;
            }
        };
        let corner = self.height(step(step(at, a.0), b.0), fluid);
        if shaped {
            let reached = |(_, height, reached): (usize, f32, bool)| {
                if reached { height } else { -1.0 }
            };
            let (near_a, near_b) = (reached(a), reached(b));
            if near_a >= 1.0 || near_b >= 1.0 {
                return 1.0;
            }
            let mut around = false;
            if near_a > 0.0 || near_b > 0.0 {
                let on = |from: usize, to: usize| {
                    let from = step(at, from);
                    self.touches(from, to) && self.open(from, to, 1.0)
                };
                let (past_a, past_b) = (on(a.0, b.0), on(b.0, a.0));
                around = past_a && past_b;
                if a.2 && past_a || b.2 && past_b {
                    if corner >= 1.0 {
                        return 1.0;
                    }
                    add(corner);
                }
            }
            if a.2 || b.2 && around {
                add(a.1);
            }
            if b.2 || a.2 && around {
                add(b.1);
            }
        } else {
            if a.1 >= 1.0 || b.1 >= 1.0 {
                return 1.0;
            }
            if a.1 > 0.0 || b.1 > 0.0 {
                if corner >= 1.0 {
                    return 1.0;
                }
                add(corner);
            }
            add(a.1);
            add(b.1);
        }
        add(own);
        sum / count
    }

    /// Whether the bottom of a fluid is seen from below.
    pub(crate) fn seen_below(&self, at: usize, fluid: u8) -> bool {
        let below = step(at, DOWN);
        self.state(below).overlay == 0
            && [NORTH, SOUTH, WEST, EAST]
                .into_iter()
                .any(|side| self.same(step(below, side), fluid))
    }
}
