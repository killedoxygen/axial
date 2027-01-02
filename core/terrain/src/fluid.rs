//! Water and lava below the ground, in pools that know nothing of each other.

use crate::cells::Chunk;
use crate::column::{Column, Tools};
use crate::graph::{Graph, Node, Sum, clamp};
use crate::noise::lerp;
use crate::random::Chances;
use crate::shape::{AIR, LAVA, STONE, Surface, WATER};
use std::sync::atomic::{AtomicU64, Ordering};

/// The sums that pools are made of.
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Pools {
    pub wall: Node,
    pub flooded: Node,
    pub spread: Node,
    pub lava: Node,
    /// Where it is deep and the land is flat, everything stays dry.
    pub erosion: Node,
    pub depth: Node,
    pub chances: Chances,
}

/// How high a fluid stands, and which one it is.
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Level {
    pub top: i32,
    pub fluid: u8,
}

/// No fluid at all.
const DRY: i32 = -2048 << 4;
/// Above this distance two pools don't touch.
const TOUCH: f64 = 25.0;
/// Up to this one, a fluid may flow.
const FLOWS: i32 = 144 - 100;

impl Level {
    pub(crate) fn at(&self, y: i32) -> u8 {
        if y < self.top { self.fluid } else { AIR }
    }
}

/// The fluid of the world itself: lava in the depth, and the sea.
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Sea {
    pub deep: Level,
    pub sea: Level,
}

impl Sea {
    /// Below this there is only the fluid of the depth.
    pub fn border(&self) -> i32 {
        self.deep.top.min(self.sea.top)
    }

    pub(crate) fn level(&self, y: i32) -> Level {
        if y < self.border() {
            self.deep
        } else {
            self.sea
        }
    }
}

/// Everything that a question about a pool needs.
pub(crate) struct Asking<'a> {
    pub graph: &'a Graph,
    pub pools: &'a Pools,
    pub sea: &'a Sea,
    pub surface: &'a Surface,
    /// What is known from other chunks, if it is the same for all of them.
    pub levels: Option<&'a Levels>,
    pub tools: &'a mut Tools,
    pub chunk: &'a mut Chunk,
    pub loose: &'a mut Column,
}

impl Asking<'_> {
    fn value(&mut self, node: Node, at: [i32; 3]) -> f64 {
        if let Sum::Noise { noise, across, up } = self.graph.sum(node) {
            let [x, y, z] = at.map(f64::from);
            return self.graph.noises[noise as usize].at([x * across, y * up, z * across]);
        }
        self.chunk
            .value(self.graph, self.tools, self.loose, node, at)
    }

    fn surface(&mut self, x: i32, z: i32) -> i32 {
        let at = [x >> 2 << 2, z >> 2 << 2];
        self.surface
            .height(self.graph, self.tools, self.chunk, self.loose, at)
    }

    fn top(&mut self, at: [i32; 3], sea: Level, least: i32, open: bool) -> i32 {
        let dry = self.value(self.pools.erosion, at) < f64::from(-0.225_f32)
            && self.value(self.pools.depth, at) > f64::from(0.9_f32);
        if dry {
            return DRY;
        }
        let deep = least.wrapping_add(8).wrapping_sub(at[1]);
        let near = if open {
            let part = (f64::from(deep) - 0.0) / (64.0 - 0.0);
            clamped(part, 1.0, 0.0)
        } else {
            0.0
        };
        let flooded = clamp(self.value(self.pools.flooded, at), -1.0, 1.0);
        let part = (near - 1.0) / (0.0 - 1.0);
        if flooded - lerp(part, -0.3, 0.8) > 0.0 {
            sea.top
        } else if flooded - lerp(part, -0.8, 0.4) > 0.0 {
            let [x, y, z] = at;
            let place = [x.div_euclid(16), y.div_euclid(40), z.div_euclid(16)];
            let more = self.value(self.pools.spread, place) * 10.0;
            let more = (more / 3.0).floor() as i32 * 3;
            least.min(place[1] * 40 + 20 + more)
        } else {
            DRY
        }
    }

    fn level(&mut self, at: [i32; 3]) -> Level {
        const PLACES: [[i32; 2]; 13] = [
            [0, 0],
            [-2, -1],
            [-1, -1],
            [0, -1],
            [1, -1],
            [-3, 0],
            [-2, 0],
            [-1, 0],
            [1, 0],
            [-2, 1],
            [-1, 1],
            [0, 1],
            [1, 1],
        ];
        let [x, y, z] = at;
        let sea = self.sea.level(y);
        let (mut least, mut open) = (i32::MAX, false);
        for (i, [dx, dz]) in PLACES.into_iter().enumerate() {
            let height = self.surface(x + dx * 16, z + dz * 16);
            let (own, above) = (i == 0, height.wrapping_add(8));
            if own && y - 12 > above {
                return sea;
            }
            let reaches = y + 12 > above;
            if reaches || own {
                let there = self.sea.level(above);
                if there.at(above) != AIR {
                    open |= own;
                    if reaches {
                        return there;
                    }
                }
            }
            least = least.min(height);
        }
        let top = self.top(at, sea, least, open);
        let mut fluid = sea.fluid;
        if top <= -10 && top != DRY && fluid != LAVA {
            let place = [x.div_euclid(64), y.div_euclid(40), z.div_euclid(64)];
            if self.value(self.pools.lava, place).abs() > f64::from(0.3_f32) {
                fluid = LAVA;
            }
        }
        Level { top, fluid }
    }
}

fn clamped(part: f64, from: f64, to: f64) -> f64 {
    if part < 0.0 {
        from
    } else if part > 1.0 {
        to
    } else {
        lerp(part, from, to)
    }
}

/// What a cell holds besides stone.
#[derive(Clone, Copy, PartialEq)]
pub(crate) enum Filling {
    /// The same everywhere, and nothing that would flow.
    Only(u8),
    /// No walls, because the fluid stands equally high in all pools around.
    Same(Level),
    /// Each block has to be looked at.
    Mixed,
}

/// The pools that one place looks at.
#[derive(Default)]
struct Near {
    grid: Option<[i32; 3]>,
    /// Where they are, side by side.
    places: [[i32; POOLS]; 3],
}

const POOLS: usize = 12;

impl Near {
    /// Which pool has this number.
    fn pool(&self, i: usize) -> [i32; 3] {
        let [x, y, z] = self.grid.unwrap_or_default();
        let i = i as i32;
        [x + i / 6, y + i / 2 % 3 - 1, z + i % 2]
    }

    /// The closest pools to four blocks side by side, as sixteen times the squared distance and a
    /// number. Of two that are as far, the game takes the later one.
    fn closest(&self, [x, y, z]: [i32; 3]) -> Closest {
        let least = |a: [i32; ROW], b: [i32; ROW]| -> [i32; ROW] {
            std::array::from_fn(|k| if a[k] < b[k] { a[k] } else { b[k] })
        };
        let most = |a: [i32; ROW], b: [i32; ROW]| -> [i32; ROW] {
            std::array::from_fn(|k| if a[k] > b[k] { a[k] } else { b[k] })
        };
        let [mut first, mut second, mut third] = [[i32::MAX; ROW]; 3];
        for i in 0..POOLS {
            let [a, b, c] = self.places.each_ref().map(|places| places[i]);
            let (a, b) = (a - x, b - y);
            let flat = (a * a + b * b) << 4 | (POOLS - 1 - i) as i32;
            let away = std::array::from_fn(|k| {
                let c = c - z - k as i32;
                flat + ((c * c) << 4)
            });
            let middle = most(away, first);
            first = least(first, away);
            let last = most(middle, second);
            second = least(second, middle);
            third = least(third, last);
        }
        [first, second, third]
    }
}

type Closest = [[i32; ROW]; 3];

/// How many blocks are looked at together. No cell is narrower.
pub(crate) const ROW: usize = 4;

/// The pools around one chunk.
#[derive(Default)]
pub(crate) struct Around {
    first: [i32; 3],
    size: [usize; 3],
    places: Vec<Option<[i32; 3]>>,
    levels: Vec<Option<Level>>,
    rows: [Row; 2],
}

/// The last row of blocks that was looked at.
#[derive(Default)]
struct Row {
    near: Near,
    from: Option<[i32; 3]>,
    closest: Closest,
}

/// How high pools stand, which chunks next to each other ask for again and again.
pub(crate) struct Levels(Box<[[AtomicU64; 2]]>);

impl Levels {
    const PLACES: usize = 1 << 14;

    pub(crate) fn new() -> Self {
        Self((0..Self::PLACES).map(|_| Default::default()).collect())
    }

    /// The pool in this place, if it is known. `near` says whether its chunk keeps flat land there.
    fn key([x, y, z]: [i32; 3], near: bool) -> (u64, usize) {
        let [x, y, z] = [(x, 24), (y, 14), (z, 24)].map(|(at, bits)| at as u64 & ((1 << bits) - 1));
        let key = x << 40 | z << 16 | y << 2 | u64::from(near) << 1 | 1;
        (
            key,
            (key.wrapping_mul(0x9E37_79B9_7F4A_7C15) >> 50) as usize,
        )
    }

    fn get(&self, (key, place): (u64, usize)) -> Option<Level> {
        let [value, check] = self.0[place]
            .each_ref()
            .map(|half| half.load(Ordering::Relaxed));
        // Another thread may have written half of another one.
        (value ^ check == key).then_some(Level {
            top: (value >> 8) as i32,
            fluid: value as u8,
        })
    }

    fn set(&self, (key, place): (u64, usize), level: Level) {
        let value = u64::from(level.top as u32) << 8 | u64::from(level.fluid);
        self.0[place][0].store(value, Ordering::Relaxed);
        self.0[place][1].store(value ^ key, Ordering::Relaxed);
    }
}

impl Around {
    pub(crate) fn begin(&mut self, [x, z]: [i32; 2], bottom: i32, height: i32) {
        let grid = |at: i32, size: i32| at.div_euclid(size);
        self.first = [grid(x, 16) - 1, grid(bottom, 12) - 1, grid(z, 16) - 1];
        let last = [
            grid(x + 15, 16) + 1,
            grid(bottom + height, 12) + 1,
            grid(z + 15, 16) + 1,
        ];
        self.size = std::array::from_fn(|i| (last[i] - self.first[i] + 1) as usize);
        let count = self.size.iter().product();
        self.places.clear();
        self.places.resize(count, None);
        self.levels.clear();
        self.levels.resize(count, None);
        self.rows = Default::default();
    }

    fn index(&self, at: [i32; 3]) -> usize {
        let [x, y, z]: [usize; 3] = std::array::from_fn(|i| (at[i] - self.first[i]) as usize);
        (y * self.size[2] + z) * self.size[0] + x
    }

    fn place(&mut self, chances: &Chances, at: [i32; 3]) -> [i32; 3] {
        let index = self.index(at);
        *self.places[index].get_or_insert_with(|| {
            let mut chance = chances.at(at);
            let [x, y, z] = [10, 9, 10].map(|most| chance.below(most));
            [at[0] * 16 + x, at[1] * 12 + y, at[2] * 16 + z]
        })
    }

    fn level(&mut self, asking: &mut Asking, at: [i32; 3]) -> Level {
        let index = self.index(at);
        if let Some(level) = self.levels[index] {
            return level;
        }
        let place = self.place(&asking.pools.chances, at);
        let key = Levels::key(at, asking.chunk.near([place[0], place[2]]));
        let known = asking.levels.and_then(|levels| levels.get(key));
        let level = known.unwrap_or_else(|| asking.level(place));
        if let (None, Some(levels)) = (known, asking.levels) {
            levels.set(key, level);
        }
        self.levels[index] = Some(level);
        level
    }

    /// What can be said about a whole cell without its blocks.
    pub(crate) fn filling(
        &mut self,
        asking: &mut Asking,
        from: [i32; 3],
        size: [i32; 3],
    ) -> Filling {
        let to: [i32; 3] = std::array::from_fn(|i| from[i] + size[i] - 1);
        let border = asking.sea.border();
        if asking.sea.deep.fluid == LAVA && to[1] < border {
            return Filling::Only(LAVA);
        }
        if from[1] < border {
            return Filling::Mixed;
        }
        let (low, high) = (grid(from), grid(to));
        let (mut most, mut only) = (i32::MIN, None);
        let (mut same, mut open) = (true, true);
        for x in low[0]..=high[0] + 1 {
            for y in low[1] - 1..=high[1] + 1 {
                for z in low[2]..=high[2] + 1 {
                    let level = self.level(asking, [x, y, z]);
                    open &= level.at(from[1]) == AIR;
                    most = most.max(level.top);
                    same &= *only.get_or_insert(level) == level;
                    if !open && !same {
                        return Filling::Mixed;
                    }
                }
            }
        }
        match only {
            Some(level) if !open => Filling::Same(level),
            // Further above, the walls between pools end.
            _ if same || f64::from(from[1]) + 0.5 - f64::from(most) > 5.0 => Filling::Only(AIR),
            _ => Filling::Mixed,
        }
    }

    /// Whether a fluid may flow that stands equally high in all pools around.
    pub(crate) fn flows(&mut self, chances: &Chances, at: [i32; 3]) -> bool {
        let (row, back) = self.row(chances, at);
        let [first, second, _] = &self.rows[row].closest;
        (second[back] >> 4) - (first[back] >> 4) <= FLOWS
    }

    /// The closest pools to a block: how far each is, and which one.
    fn closest(&mut self, chances: &Chances, at: [i32; 3]) -> [(i32, [i32; 3]); 3] {
        let (row, back) = self.row(chances, at);
        let Row { near, closest, .. } = &self.rows[row];
        closest.map(|each| {
            let pool = near.pool(POOLS - 1 - (each[back] & 15) as usize);
            (each[back] >> 4, pool)
        })
    }

    /// The row that a block is in, and its place there.
    fn row(&mut self, chances: &Chances, at: [i32; 3]) -> (usize, usize) {
        let [x, y, z] = at;
        // Blocks from the fifth on look at other pools than the ones before.
        let from = match z & 15 {
            5..=7 => z & !15 | 5,
            _ => z & !(ROW as i32 - 1),
        };
        let row = (from & 1) as usize;
        if self.rows[row].from != Some([x, y, from]) {
            let grid = grid([x, y, from]);
            if self.rows[row].near.grid != Some(grid) {
                self.rows[row].near.grid = Some(grid);
                for i in 0..POOLS {
                    let place = self.place(chances, self.rows[row].near.pool(i));
                    let places = &mut self.rows[row].near.places;
                    (0..3).for_each(|side| places[side][i] = place[side]);
                }
            }
            let row = &mut self.rows[row];
            row.from = Some([x, y, from]);
            row.closest = row.near.closest([x, y, from]);
        }
        (row, (z - from) as usize)
    }

    /// One block that isn't solid by itself, and whether a fluid in it may flow.
    pub(crate) fn block(&mut self, asking: &mut Asking, at: [i32; 3], solid: f64) -> (u8, bool) {
        let y = at[1];
        if asking.sea.level(y).at(y) == LAVA {
            return (LAVA, false);
        }
        let near = self.closest(&asking.pools.chances, at);
        let first = self.level(asking, near[0].1);
        let here = first.at(y);
        let edge = alike(near[0].0, near[1].0);
        if edge <= 0.0 {
            return (here, near[1].0 - near[0].0 <= FLOWS);
        }
        if here == WATER && asking.sea.level(y - 1).at(y - 1) == LAVA {
            return (here, true);
        }
        let mut wall = None;
        let second = self.level(asking, near[1].1);
        let own = edge * pressure(asking, at, &mut wall, first, second);
        if solid + own > 0.0 {
            return (STONE, false);
        }
        let third = self.level(asking, near[2].1);
        let far = alike(near[0].0, near[2].0);
        if far > 0.0 {
            let own = edge * far * pressure(asking, at, &mut wall, first, third);
            if solid + own > 0.0 {
                return (STONE, false);
            }
        }
        let far = alike(near[1].0, near[2].0);
        if far > 0.0 {
            let own = edge * far * pressure(asking, at, &mut wall, second, third);
            if solid + own > 0.0 {
                return (STONE, false);
            }
        }
        (here, true)
    }
}

/// The corner of the twelve pools that a block looks at.
fn grid(at: [i32; 3]) -> [i32; 3] {
    [
        (at[0] - 5).div_euclid(16),
        (at[1] + 1).div_euclid(12),
        (at[2] - 5).div_euclid(16),
    ]
}

/// How much two distances are the same.
fn alike(a: i32, b: i32) -> f64 {
    1.0 - f64::from((b - a).abs()) / TOUCH
}

/// How much two pools want a wall between them.
fn pressure(asking: &mut Asking, at: [i32; 3], wall: &mut Option<f64>, a: Level, b: Level) -> f64 {
    let y = at[1];
    if matches!((a.at(y), b.at(y)), (LAVA, WATER) | (WATER, LAVA)) {
        return 2.0;
    }
    let apart = (a.top - b.top).abs();
    if apart == 0 {
        return 0.0;
    }
    let middle = 0.5 * f64::from(a.top + b.top);
    let above = f64::from(y) + 0.5 - middle;
    let inside = f64::from(apart) / 2.0 - above.abs();
    let part = if above > 0.0 {
        let inside = 0.0 + inside;
        if inside > 0.0 {
            inside / 1.5
        } else {
            inside / 2.5
        }
    } else {
        let inside = 3.0 + inside;
        if inside > 0.0 {
            inside / 3.0
        } else {
            inside / 10.0
        }
    };
    let wall = if (-2.0..=2.0).contains(&part) {
        *wall.get_or_insert_with(|| asking.value(asking.pools.wall, at))
    } else {
        0.0
    };
    2.0 * (wall + part)
}
