//! Turns the sums of a world into the blocks of a chunk.

use crate::bits::{Bits, MOST};
use crate::cells::{Blocks, Chunk, Cut, Ground, Shared};
use crate::column::{Column, Tools};
use crate::fluid::{Around, Asking, Filling, Levels, Pools, Sea};
use crate::graph::{Graph, Node, Sum, Unknown, slope};
use crate::random::Chances;
use std::sync::atomic::{AtomicU64, Ordering};

pub const AIR: u8 = 0;
/// What the land is made of, before anything grows on it.
pub const STONE: u8 = 1;
pub const WATER: u8 = 2;
pub const LAVA: u8 = 3;
/// Another fluid instead of water.
pub const OTHER: u8 = 4;
/// Ore, a block of it, and the stone around it: first of copper, then of iron.
pub const VEINS: u8 = 5;
pub const KINDS: usize = 11;

/// Long veins of ore in the depth.
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Veins {
    pub toggle: Node,
    pub ridged: Node,
    pub gap: Node,
    pub chances: Chances,
}

/// Everything that decides the blocks of a world before anything grows.
pub struct World {
    pub graph: Graph,
    pub cut: Cut,
    pub solid: Node,
    pub sea: Sea,
    pub pools: Option<Pools>,
    pub veins: Option<Veins>,
    pub surface: Surface,
    /// The solid land with what structures add.
    whole: Node,
    shared: Shared,
    levels: Option<Levels>,
}

/// How high the land is without caves. Chunks next to each other ask for the same places.
pub struct Surface {
    pub(crate) node: Node,
    cut: Cut,
    /// Whether flat land is the same inside of a chunk and outside.
    known: Option<Box<[AtomicU64]>>,
}

const KNOWN: usize = 1 << 14;

impl Surface {
    pub fn new(node: Node, cut: Cut) -> Self {
        let known = (0..KNOWN).map(|_| AtomicU64::new(0)).collect();
        Self {
            node,
            cut,
            known: Some(known),
        }
    }

    pub(crate) fn height(
        &self,
        graph: &Graph,
        tools: &mut Tools,
        chunk: &mut Chunk,
        loose: &mut Column,
        at: [i32; 2],
    ) -> i32 {
        let known = self.known.as_ref().map(|known| {
            let [x, z] = at.map(|at| u64::from((at >> 2) as u32 & 0xFF_FFFF));
            // One more, so that nothing looks like an empty place.
            let key = x << 24 | z;
            let index = (key.wrapping_mul(0x9E37_79B9_7F4A_7C15) >> 50) as usize;
            (key, &known[index])
        });
        if let Some((key, place)) = known {
            let found = place.load(Ordering::Relaxed);
            if found != 0 && found >> 16 == key {
                return match (found & 0xFFFF) as u16 {
                    u16::MAX => i32::MAX,
                    height => i32::from(height) - 0x7FFF,
                };
            }
        }
        let height = self.find(graph, tools, chunk, loose, at);
        if let Some((key, place)) = known {
            let low = if height == i32::MAX {
                u16::MAX
            } else {
                (height + 0x7FFF) as u16
            };
            place.store(key << 16 | u64::from(low), Ordering::Relaxed);
        }
        height
    }

    fn find(
        &self,
        graph: &Graph,
        tools: &mut Tools,
        chunk: &mut Chunk,
        loose: &mut Column,
        at: [i32; 2],
    ) -> i32 {
        let Cut { high, count, .. } = self.cut;
        let bottom = self.cut.bottom();
        let heights = (0..=count as i32).map(|i| bottom + i * high as i32);
        let near = chunk.near(at);
        loose.begin(graph, at, near, heights);
        let all = Bits::first(count + 1);
        let mut beside = |tools: &mut Tools, node: Node| chunk.flat(graph, tools, at, node);
        loose.fill(graph, tools, &mut Some(&mut beside), self.node, &all);
        let solid = |value: &f64| *value > 0.390625;
        match loose.values(self.node)[..=count].iter().rposition(solid) {
            Some(top) => bottom + (top * high) as i32,
            None => i32::MAX,
        }
    }
}

/// What a thread needs to make chunks. It keeps its room from one to the next.
#[derive(Default)]
pub struct Workshop {
    tools: Tools,
    chunk: Chunk,
    loose: Column,
    around: Around,
    room: Blocks,
    /// A cell without anything solid.
    open: Vec<f64>,
    fillings: Vec<Filling>,
    toggles: Vec<f64>,
    /// The blocks that were made: one height after the other, in them one z after the other.
    pub blocks: Vec<u8>,
    /// Blocks with a fluid that may flow, in the order of the game.
    pub flowing: Vec<[i32; 3]>,
}

impl World {
    pub fn new(
        mut graph: Graph,
        cut: Cut,
        solid: Node,
        surface: Node,
        sea: Sea,
        pools: Option<Pools>,
        veins: Option<Veins>,
    ) -> Result<Self, Unknown> {
        if !matches!(cut.wide, 4 | 8 | 16) || cut.high == 0 || cut.count + 1 >= MOST {
            return Err(Unknown("cells of this size"));
        }
        let ground = graph.add(Sum::Ground);
        let whole = graph.add(Sum::Add(solid, ground));
        graph.check(whole)?;
        if let Some(pools) = &pools {
            for node in [
                surface,
                pools.wall,
                pools.flooded,
                pools.spread,
                pools.lava,
                pools.erosion,
                pools.depth,
            ] {
                // The game asks for these at single places.
                graph.check_single(node)?;
            }
        }
        if let Some(veins) = &veins {
            for node in [veins.toggle, veins.ridged, veins.gap] {
                graph.check(node)?;
            }
        }
        graph.finish();
        let mut surface = Surface::new(surface, cut);
        if !graph.same_everywhere(surface.node) {
            surface.known = None;
        }
        let levels = pools.as_ref().filter(|pools| {
            let mut nodes = [pools.erosion, pools.depth].into_iter();
            nodes.all(|node| graph.same_everywhere(node))
        });
        let levels = levels.map(|_| Levels::new());
        Ok(Self {
            graph,
            cut,
            solid,
            sea,
            pools,
            veins,
            surface,
            whole,
            shared: Shared::new(),
            levels,
        })
    }

    /// Makes the blocks of a chunk. `at` is its first block.
    pub fn make(&self, shop: &mut Workshop, at: [i32; 2], ground: &dyn Ground) {
        let Workshop {
            tools,
            chunk,
            loose,
            around,
            room,
            open,
            fillings,
            toggles,
            blocks,
            flowing,
        } = shop;
        let (graph, cut) = (&self.graph, self.cut);
        let height = cut.count * cut.high;
        blocks.clear();
        blocks.resize(256 * height, AIR);
        flowing.clear();
        open.resize(cut.blocks(), 0.0);
        chunk.begin(graph, at, cut, &self.shared);
        around.begin(at, cut.bottom(), height as i32);
        let all = chunk.all_cells();
        chunk.ranges(graph, tools, ground, self.whole, &all);

        // First what needs no single block.
        let across = cut.across();
        let size = [cut.wide, cut.high, cut.wide].map(|size| size as i32);
        let row = |[x, y, z]: [usize; 3], up: usize, back: usize| {
            (y * cut.high + up) * 256 + (z * cut.wide + back) * 16 + x * cut.wide
        };
        let mut fill = |cell: [usize; 3], kind: u8| {
            for up in 0..cut.high {
                for back in 0..cut.wide {
                    blocks[row(cell, up, back)..][..cut.wide].fill(kind);
                }
            }
        };
        let (mut mixed, mut needed) = (chunk.no_cells(), chunk.no_cells());
        fillings.clear();
        for column in 0..across * across {
            let (x, z) = (column / across, column % across);
            for y in 0..cut.count {
                fillings.push(Filling::Mixed);
                let (low, high) = chunk.range(self.whole, column * cut.count + y);
                if low > 0.0 {
                    fill([x, y, z], STONE);
                    continue;
                }
                let from = chunk.block([x, y, z]);
                let filling = if let Some(pools) = &self.pools {
                    let mut asking = Asking {
                        graph,
                        pools,
                        sea: &self.sea,
                        surface: &self.surface,
                        levels: self.levels.as_ref(),
                        tools,
                        chunk,
                        loose,
                    };
                    around.filling(&mut asking, from, size)
                } else {
                    self.sea_in(from[1], size[1])
                };
                fillings[column * cut.count + y] = filling;
                match filling {
                    Filling::Only(AIR) if high <= 0.0 => {}
                    Filling::Only(kind) if high <= 0.0 => fill([x, y, z], kind),
                    // What a fluid does without walls doesn't depend on the land.
                    Filling::Same(_) if high <= 0.0 => mixed[column].set(y),
                    _ => {
                        mixed[column].set(y);
                        needed[column].set(y);
                    }
                }
            }
        }

        // Then the cells where that wasn't enough.
        chunk.prepare(graph, tools, ground, self.whole, &needed);
        for (column, mixed) in mixed.iter().enumerate() {
            let (x, z) = (column / across, column % across);
            let heights: Vec<usize> = mixed.each().collect();
            for &y in heights.iter().rev() {
                let cell = [x, y, z];
                let solid = if needed[column].has(y) {
                    chunk.blocks(graph, tools, (ground, loose), self.whole, cell, room)
                } else {
                    &*open
                };
                let filling = fillings[column * cut.count + y];
                let from = chunk.block(cell);
                for up in (0..cut.high).rev() {
                    for i in 0..cut.wide {
                        for k in 0..cut.wide {
                            let solid = solid[(i * cut.wide + k) * cut.high + up];
                            let at = [from[0] + i as i32, from[1] + up as i32, from[2] + k as i32];
                            let (kind, flows) = match (filling, &self.pools) {
                                _ if solid > 0.0 => (STONE, false),
                                (Filling::Only(kind), _) => (kind, false),
                                (_, None) => (self.sea.level(at[1]).at(at[1]), false),
                                (Filling::Same(level), Some(pools)) => {
                                    let kind = level.at(at[1]);
                                    (kind, kind != AIR && around.flows(&pools.chances, at))
                                }
                                (Filling::Mixed, Some(pools)) => {
                                    let mut asking = Asking {
                                        graph,
                                        pools,
                                        sea: &self.sea,
                                        surface: &self.surface,
                                        levels: self.levels.as_ref(),
                                        tools,
                                        chunk,
                                        loose,
                                    };
                                    around.block(&mut asking, at, solid)
                                }
                            };
                            blocks[row(cell, up, k) + i] = kind;
                            if flows && matches!(kind, WATER | LAVA | OTHER) {
                                flowing.push(at);
                            }
                        }
                    }
                }
            }
        }
        if let Some(veins) = &self.veins {
            self.add_veins(veins, tools, chunk, (ground, loose), (toggles, blocks));
        }
        chunk.end(&self.shared);
    }

    fn sea_in(&self, from: i32, high: i32) -> Filling {
        let at = |y: i32| self.sea.level(y).at(y);
        let first = at(from);
        if (from..from + high).all(|y| at(y) == first) {
            Filling::Only(first)
        } else {
            Filling::Mixed
        }
    }

    fn add_veins(
        &self,
        veins: &Veins,
        tools: &mut Tools,
        chunk: &mut Chunk,
        (ground, loose): (&dyn Ground, &mut Column),
        (toggles, blocks): (&mut Vec<f64>, &mut [u8]),
    ) {
        // Copper, then iron.
        const HEIGHTS: [[i32; 2]; 2] = [[0, 50], [-60, -8]];
        const ENOUGH: f64 = 0.4_f32 as f64;
        let (graph, cut) = (&self.graph, self.cut);
        let across = cut.across();
        let mut wanted = chunk.no_cells();
        for y in 0..cut.count {
            let low = chunk.block([0, y, 0])[1];
            let high = low + cut.high as i32 - 1;
            if HEIGHTS.iter().any(|[from, to]| high >= *from && low <= *to) {
                wanted.iter_mut().for_each(|column| column.set(y));
            }
        }
        chunk.ranges(graph, tools, ground, veins.toggle, &wanted);
        let mut rich = chunk.no_cells();
        for (column, wanted) in wanted.iter().enumerate() {
            for y in wanted.each() {
                let (low, high) = chunk.range(veins.toggle, column * cut.count + y);
                let row = y * cut.high * 256 + column % across * cut.wide * 16;
                let solid = (0..cut.high).any(|up| {
                    (0..cut.wide).any(|back| {
                        let row = row + up * 256 + back * 16 + column / across * cut.wide;
                        blocks[row..][..cut.wide].contains(&STONE)
                    })
                });
                if solid && (high >= ENOUGH || low <= -ENOUGH) {
                    rich[column].set(y);
                }
            }
        }
        for node in [veins.toggle, veins.ridged, veins.gap] {
            chunk.prepare(graph, tools, ground, node, &rich);
        }
        for (column, rich) in rich.iter().enumerate() {
            let (x, z) = (column / across, column % across);
            for y in rich.each() {
                let cell = [x, y, z];
                let from = chunk.block(cell);
                let all = chunk.steps(graph, veins.toggle, cell, toggles);
                toggles.resize(cut.blocks(), 0.0);
                for (i, &toggle) in toggles.iter().enumerate() {
                    let (a, c, b) = (
                        i % cut.wide,
                        i / cut.wide % cut.wide,
                        i / cut.wide / cut.wide,
                    );
                    let row = (y * cut.high + b) * 256 + (z * cut.wide + c) * 16;
                    let block = &mut blocks[row + x * cut.wide + a];
                    if *block != STONE {
                        continue;
                    }
                    let at = [from[0] + a as i32, from[1] + b as i32, from[2] + c as i32];
                    let mut ask = |node: Node| {
                        chunk.single(graph, tools, (ground, loose), node, (cell, [a, b, c]), at)
                    };
                    let toggle = if all { toggle } else { ask(veins.toggle) };
                    let kind = if toggle > 0.0 { 0 } else { 1 };
                    let [least, most] = HEIGHTS[kind];
                    let inside = (most - at[1]).min(at[1] - least);
                    if inside < 0 {
                        continue;
                    }
                    let strength = toggle.abs();
                    if strength + slope(inside, [0, 20], [-0.2, 0.0]) < ENOUGH {
                        continue;
                    }
                    let mut chance = veins.chances.at(at);
                    if chance.part() > 0.7 || ask(veins.ridged) >= 0.0 {
                        continue;
                    }
                    let part = (strength - ENOUGH) / (f64::from(0.6_f32) - ENOUGH);
                    let (few, many) = (f64::from(0.1_f32), f64::from(0.3_f32));
                    let rich = if part < 0.0 {
                        few
                    } else if part > 1.0 {
                        many
                    } else {
                        crate::noise::lerp(part, few, many)
                    };
                    let ore =
                        f64::from(chance.part()) < rich && ask(veins.gap) > f64::from(-0.3_f32);
                    let what = match ore {
                        true if chance.part() < 0.02 => 1,
                        true => 0,
                        false => 2,
                    };
                    *block = VEINS + kind as u8 * 3 + what;
                }
            }
        }
    }
}
