//! The sums of a whole chunk: what its cells can be at all, and the blocks of the cells where
//! that isn't enough.

use crate::bits::Bits;
use crate::column::{Column, Flats, Tools};
use crate::graph::{Graph, Node, Sum, change, clamp, slope};
use crate::noise::lerp;
use std::sync::Mutex;

/// A set of cells, as heights in every column of cells.
pub(crate) type Cells = Vec<Bits>;

/// Every value that a cell can have lies between these.
pub(crate) type Range = (f64, f64);

const ALL: Range = (f64::NEG_INFINITY, f64::INFINITY);

/// How a chunk is cut into cells.
#[derive(Clone, Copy, PartialEq, Default, Debug)]
pub struct Cut {
    /// Blocks along a cell, and up.
    pub wide: usize,
    pub high: usize,
    /// How many cells lie on top of each other, and the height of the first, in cells.
    pub count: usize,
    pub first: i32,
}

impl Cut {
    pub(crate) fn across(&self) -> usize {
        16 / self.wide
    }

    pub(crate) fn blocks(&self) -> usize {
        self.wide * self.wide * self.high
    }

    pub fn bottom(&self) -> i32 {
        self.first * self.high as i32
    }
}

#[derive(Default)]
pub(crate) struct Chunk {
    pub(crate) at: [i32; 2],
    pub(crate) cut: Cut,
    corners: Vec<Corner>,
    /// Flat land where the corners lie too far apart.
    quarters: Vec<Flats>,
    /// Where the corners are computed, one after the other.
    work: Column,
    ranges: Vec<Ranges>,
    round: u32,
}

/// The corners above one place.
#[derive(Default)]
struct Corner {
    flats: Flats,
    kept: Kept,
}

/// The sums that cells know at their corners, for all heights above one place.
#[derive(Default, Clone)]
struct Kept {
    at: Option<[i32; 2]>,
    /// For every such sum, where it is known.
    known: Vec<Bits>,
    /// One sum after the other.
    values: Vec<f64>,
    /// How many heights there are.
    count: usize,
}

impl Kept {
    fn begin(&mut self, graph: &Graph, at: [i32; 2], count: usize) {
        (self.at, self.count) = (Some(at), count);
        self.known.clear();
        self.known.resize(graph.kept, Default::default());
        self.values.resize(graph.kept * count, 0.0);
    }

    fn take(&mut self, from: &Self) {
        (self.at, self.count) = (from.at, from.count);
        self.known.clone_from(&from.known);
        self.values.clone_from(&from.values);
    }

    fn of(&self, slot: usize) -> &[f64] {
        &self.values[slot * self.count..][..self.count]
    }
}

/// Corners between chunks, which both of them need.
pub(crate) struct Shared(Box<[Mutex<Kept>]>);

impl Shared {
    /// Enough for about a hundred chunks.
    const PLACES: usize = 1 << 11;

    pub(crate) fn new() -> Self {
        Self((0..Self::PLACES).map(|_| Mutex::default()).collect())
    }

    fn at(&self, [x, z]: [i32; 2]) -> std::sync::MutexGuard<'_, Kept> {
        let key = u64::from(x as u32) << 32 | u64::from(z as u32);
        let index = key.wrapping_mul(0x9E37_79B9_7F4A_7C15) >> 53;
        let place = self.0[index as usize].lock();
        place.unwrap_or_else(|held| held.into_inner())
    }
}

#[derive(Default)]
struct Ranges {
    round: u32,
    ready: Cells,
    values: Vec<Range>,
}

/// Blocks of one cell, for every sum that was needed.
#[derive(Default)]
pub(crate) struct Blocks {
    values: Vec<Vec<f64>>,
}

/// What structures add to the ground.
pub trait Ground {
    /// Whether they add something within these blocks.
    fn touches(&self, from: [i32; 3], to: [i32; 3]) -> bool;
    fn at(&self, at: [i32; 3]) -> f64;
}

impl Chunk {
    pub(crate) fn begin(&mut self, graph: &Graph, at: [i32; 2], cut: Cut, shared: &Shared) {
        (self.at, self.cut) = (at, cut);
        let across = cut.across() + 1;
        self.corners.resize_with(across * across, Corner::default);
        for (i, corner) in self.corners.iter_mut().enumerate() {
            let place = [i / across, i % across].map(|i| i * cut.wide);
            let at = [at[0] + place[0] as i32, at[1] + place[1] as i32];
            corner.flats.begin(graph, at, true);
            if place.iter().any(|place| place % 16 == 0) {
                let old = shared.at(at);
                if old.at == Some(at) {
                    corner.kept.take(&old);
                    continue;
                }
            }
            corner.kept.begin(graph, at, cut.count + 1);
        }
        let heights = (0..=cut.count as i32).map(|i| (cut.first + i) * cut.high as i32);
        self.work.begin(graph, at, true, heights);
        self.quarters.resize_with(25, Flats::default);
        if cut.wide != 4 {
            for (i, flats) in self.quarters.iter_mut().enumerate() {
                let place = [i / 5, i % 5].map(|i| i as i32 * 4);
                flats.begin(graph, [at[0] + place[0], at[1] + place[1]], true);
            }
        }
        self.ranges.resize_with(graph.sums.len(), Ranges::default);
        self.round = self.round.wrapping_add(1);
        if self.round == 0 {
            self.round = 1;
            self.ranges.iter_mut().for_each(|ranges| ranges.round = 0);
        }
    }

    /// Leaves the corners that other chunks need.
    pub(crate) fn end(&self, shared: &Shared) {
        for corner in &self.corners {
            if let Some(at) = corner.kept.at
                && at.iter().any(|at| at % 16 == 0)
            {
                shared.at(at).take(&corner.kept);
            }
        }
    }

    /// Whether the chunk keeps flat land here.
    pub(crate) fn near(&self, [x, z]: [i32; 2]) -> bool {
        let inside = |at: i32, own: i32| (0..=4).contains(&((at >> 2) - (own >> 2)));
        inside(x, self.at[0]) && inside(z, self.at[1])
    }

    /// Flat land of the chunk.
    pub(crate) fn flat(
        &mut self,
        graph: &Graph,
        tools: &mut Tools,
        [x, z]: [i32; 2],
        node: Node,
    ) -> f64 {
        let at = ((x >> 2) - (self.at[0] >> 2)) * 5 + (z >> 2) - (self.at[1] >> 2);
        let flats = if self.cut.wide == 4 {
            &mut self.corners[at as usize].flats
        } else {
            &mut self.quarters[at as usize]
        };
        flats.get(graph, tools, &mut None, node)
    }

    pub(crate) fn no_cells(&self) -> Cells {
        vec![Bits::default(); self.cut.across() * self.cut.across()]
    }

    pub(crate) fn all_cells(&self) -> Cells {
        vec![Bits::first(self.cut.count); self.cut.across() * self.cut.across()]
    }

    /// Computes a sum at the corners of some cells.
    fn fill(&mut self, graph: &Graph, tools: &mut Tools, node: Node, wanted: &Cells) {
        let across = self.cut.across();
        let slot = graph.slot(node);
        for (i, corner) in self.corners.iter_mut().enumerate() {
            let (x, z) = (i / (across + 1), i % (across + 1));
            let mut want = Bits::default();
            for near_x in x.saturating_sub(1)..=x.min(across - 1) {
                for near_z in z.saturating_sub(1)..=z.min(across - 1) {
                    want = want.with(&wanted[near_x * across + near_z]);
                }
            }
            let Kept {
                known,
                values,
                count,
                ..
            } = &mut corner.kept;
            let values = &mut values[slot * *count..][..*count];
            let want = want.corners().without(&known[slot]);
            if want.is_empty() {
                continue;
            }
            std::mem::swap(&mut self.work.flats, &mut corner.flats);
            self.work.restart(graph);
            self.work.fill(graph, tools, &mut None, node, &want);
            std::mem::swap(&mut self.work.flats, &mut corner.flats);
            let found = self.work.values(node);
            for run in want.runs() {
                values[run.clone()].copy_from_slice(&found[run]);
            }
            known[slot] = known[slot].with(&want);
        }
    }

    /// The corners of a cell: the one of the next x is four further, of the next height two, of
    /// the next z one.
    fn around(&self, graph: &Graph, node: Node, [x, y, z]: [usize; 3]) -> [f64; 8] {
        let across = self.cut.across() + 1;
        let slot = graph.slot(node);
        let mut all = [0.0; 8];
        for i in 0..4 {
            let corner = &self.corners[(x + (i >> 1)) * across + z + (i & 1)];
            let own = &corner.kept.of(slot)[y..y + 2];
            let at = (i >> 1) * 4 + (i & 1);
            (all[at], all[at + 2]) = (own[0], own[1]);
        }
        all
    }

    pub(crate) fn range(&self, node: Node, at: usize) -> Range {
        self.ranges[node as usize].values[at]
    }

    /// Finds what some cells can be. Where a part already says that a cell is open, the rest isn't
    /// asked.
    pub(crate) fn ranges(
        &mut self,
        graph: &Graph,
        tools: &mut Tools,
        ground: &dyn Ground,
        node: Node,
        wanted: &Cells,
    ) {
        let count = self.cut.count;
        let own = &mut self.ranges[node as usize];
        if own.round != self.round {
            own.round = self.round;
            own.ready.clear();
            own.ready.resize(wanted.len(), Bits::default());
            own.values.resize(wanted.len() * count, ALL);
        }
        let want: Cells = own
            .ready
            .iter()
            .zip(wanted)
            .map(|(ready, wanted)| wanted.without(ready))
            .collect();
        if want.iter().all(Bits::is_empty) {
            return;
        }
        for (ready, want) in own.ready.iter_mut().zip(&want) {
            *ready = ready.with(want);
        }
        let mut into = std::mem::take(&mut own.values);
        let each = |want: &Cells, to: &mut dyn FnMut(usize)| {
            for (column, want) in want.iter().enumerate() {
                want.each().for_each(|y| to(column * count + y));
            }
        };
        let some = |from: &Cells, wanted: &dyn Fn(usize) -> bool| -> Cells {
            let mut some = vec![Bits::default(); from.len()];
            for (column, from) in from.iter().enumerate() {
                from.each()
                    .filter(|y| wanted(column * count + y))
                    .for_each(|y| some[column].set(y));
            }
            some
        };
        let mut ask = |node: Node, want: &Cells| self.ranges(graph, tools, ground, node, want);
        match graph.sum(node) {
            Sum::Constant(value) => each(&want, &mut |i| into[i] = (value, value)),
            Sum::Slope { heights, values } => each(&want, &mut |i| {
                let low = (self.cut.first + (i % count) as i32) * self.cut.high as i32;
                let high = low + self.cut.high as i32 - 1;
                let ends = [low, high].map(|y| slope(y, heights, values));
                into[i] = around(ends);
            }),
            Sum::Between(a) => {
                self.fill(graph, tools, a, &want);
                let across = self.cut.across();
                each(&want, &mut |i| {
                    let (column, y) = (i / count, i % count);
                    let cell = [column / across, y, column % across];
                    into[i] = around(self.around(graph, a, cell));
                });
            }
            Sum::Change(what, a) => {
                ask(a, &want);
                each(&want, &mut |i| {
                    let (low, high) = self.range(a, i);
                    let ends = [change(what, low), change(what, high)];
                    into[i] = around(ends);
                    let turns = matches!(
                        what,
                        crate::graph::Change::Abs | crate::graph::Change::Square
                    );
                    if turns && low < 0.0 && high > 0.0 {
                        into[i].0 = 0.0;
                    }
                });
            }
            Sum::Clamp { input, least, most } => {
                ask(input, &want);
                each(&want, &mut |i| {
                    let (low, high) = self.range(input, i);
                    into[i] = (clamp(low, least, most), clamp(high, least, most));
                });
            }
            Sum::Plus(a, b) => {
                ask(a, &want);
                each(&want, &mut |i| {
                    let (low, high) = self.range(a, i);
                    into[i] = (low + b, high + b);
                });
            }
            Sum::Times(a, b) => {
                ask(a, &want);
                each(&want, &mut |i| {
                    let (low, high) = self.range(a, i);
                    into[i] = product((low, high), (b, b));
                });
            }
            Sum::Add(a, b) => {
                ask(a, &want);
                ask(b, &want);
                each(&want, &mut |i| {
                    let (a, b) = (self.range(a, i), self.range(b, i));
                    into[i] = (a.0 + b.0, a.1 + b.1);
                });
            }
            Sum::Multiply(a, b) => {
                ask(a, &want);
                ask(b, &want);
                each(&want, &mut |i| {
                    into[i] = product(self.range(a, i), self.range(b, i));
                });
            }
            Sum::Least(a, b, _) => {
                ask(a, &want);
                let open = |i: usize| self.ranges[a as usize].values[i].1 <= 0.0;
                let rest = some(&want, &|i| !open(i));
                let shut = some(&want, &open);
                self.ranges(graph, tools, ground, b, &rest);
                each(&rest, &mut |i| {
                    let (a, b) = (self.range(a, i), self.range(b, i));
                    into[i] = (a.0.min(b.0), a.1.min(b.1));
                });
                each(&shut, &mut |i| {
                    into[i] = (f64::NEG_INFINITY, self.range(a, i).1);
                });
            }
            Sum::Most(a, b, _) => {
                ask(a, &want);
                ask(b, &want);
                each(&want, &mut |i| {
                    let (a, b) = (self.range(a, i), self.range(b, i));
                    into[i] = (a.0.max(b.0), a.1.max(b.1));
                });
            }
            Sum::Choice {
                input,
                from,
                to,
                inside,
                outside,
            } => {
                ask(input, &want);
                let can = |i: usize| {
                    let (low, high) = self.ranges[input as usize].values[i];
                    (high >= from && low < to, !(low >= from && high < to))
                };
                let (ins, outs) = (some(&want, &|i| can(i).0), some(&want, &|i| can(i).1));
                self.ranges(graph, tools, ground, inside, &ins);
                self.ranges(graph, tools, ground, outside, &outs);
                each(&want, &mut |i| into[i] = (f64::INFINITY, f64::NEG_INFINITY));
                for (node, cells) in [(inside, ins), (outside, outs)] {
                    each(&cells, &mut |i| {
                        let (low, high) = self.range(node, i);
                        into[i] = (into[i].0.min(low), into[i].1.max(high));
                    });
                }
            }
            Sum::Ground => {
                let across = self.cut.across();
                each(&want, &mut |i| {
                    let from = self.block([i / count / across, i % count, i / count % across]);
                    let size = [self.cut.wide, self.cut.high, self.cut.wide];
                    let to = std::array::from_fn(|i| from[i] + size[i] as i32 - 1);
                    into[i] = if ground.touches(from, to) {
                        ALL
                    } else {
                        (0.0, 0.0)
                    };
                });
            }
            Sum::Column(a) | Sum::Once(a) => {
                ask(a, &want);
                each(&want, &mut |i| into[i] = self.range(a, i));
            }
            _ => each(&want, &mut |i| into[i] = ALL),
        }
        self.ranges[node as usize].values = into;
    }

    /// The first block of a cell.
    pub(crate) fn block(&self, [x, y, z]: [usize; 3]) -> [i32; 3] {
        [
            self.at[0] + (x * self.cut.wide) as i32,
            self.cut.bottom() + (y * self.cut.high) as i32,
            self.at[1] + (z * self.cut.wide) as i32,
        ]
    }

    /// Computes the corners that [`Chunk::blocks`] needs, for many cells at once.
    pub(crate) fn prepare(
        &mut self,
        graph: &Graph,
        tools: &mut Tools,
        ground: &dyn Ground,
        node: Node,
        wanted: &Cells,
    ) {
        if wanted.iter().all(Bits::is_empty) {
            return;
        }
        let mut ask = |node: Node| self.prepare(graph, tools, ground, node, wanted);
        match graph.sum(node) {
            Sum::Between(a) => self.fill(graph, tools, a, wanted),
            Sum::Change(_, a) | Sum::Clamp { input: a, .. } => ask(a),
            Sum::Plus(a, _) | Sum::Times(a, _) | Sum::Column(a) | Sum::Once(a) => ask(a),
            Sum::Rare { input: a, .. } => ask(a),
            Sum::Add(a, b) | Sum::Multiply(a, b) => [a, b].into_iter().for_each(ask),
            Sum::Least(a, b, _) | Sum::Most(a, b, _) => [a, b].into_iter().for_each(ask),
            Sum::Moved { by, .. } => by.into_iter().for_each(ask),
            Sum::Choice {
                input,
                from,
                to,
                inside,
                outside,
            } => {
                ask(input);
                self.ranges(graph, tools, ground, input, wanted);
                let (mut ins, mut outs) = (self.no_cells(), self.no_cells());
                for (column, wanted) in wanted.iter().enumerate() {
                    for y in wanted.each() {
                        let (low, high) = self.range(input, column * self.cut.count + y);
                        if high >= from && low < to {
                            ins[column].set(y);
                        }
                        if !(low >= from && high < to) {
                            outs[column].set(y);
                        }
                    }
                }
                self.prepare(graph, tools, ground, inside, &ins);
                self.prepare(graph, tools, ground, outside, &outs);
            }
            Sum::Constant(_) | Sum::Slope { .. } | Sum::Noise { .. } | Sum::Shift(..) => {}
            Sum::Old(_) | Sum::Islands(_) | Sum::Spline(_) | Sum::Ground | Sum::Flat(..) => {}
        }
    }

    /// The blocks of a cell, one x after the other, in them one z after the other, in them from
    /// the bottom up.
    pub(crate) fn blocks<'a>(
        &mut self,
        graph: &Graph,
        tools: &mut Tools,
        (ground, loose): (&dyn Ground, &mut Column),
        node: Node,
        cell: [usize; 3],
        room: &'a mut Blocks,
    ) -> &'a [f64] {
        room.values.resize_with(graph.sums.len(), Vec::new);
        self.fill_blocks(graph, tools, (ground, loose), node, cell, room);
        &room.values[node as usize]
    }

    fn fill_blocks(
        &mut self,
        graph: &Graph,
        tools: &mut Tools,
        (ground, loose): (&dyn Ground, &mut Column),
        node: Node,
        cell: [usize; 3],
        room: &mut Blocks,
    ) {
        let mut into = std::mem::take(&mut room.values[node as usize]);
        into.clear();
        let Cut { wide, high, .. } = self.cut;
        let mut ask = |node: Node, room: &mut Blocks| {
            self.fill_blocks(graph, tools, (ground, loose), node, cell, room);
        };
        match graph.sum(node) {
            Sum::Between(a) => {
                let corners = self.around(graph, a, cell);
                between(corners, wide, high, &mut into);
            }
            Sum::Change(what, a) => {
                ask(a, room);
                into.extend(room.of(a).iter().map(|a| change(what, *a)));
            }
            Sum::Clamp { input, least, most } => {
                ask(input, room);
                into.extend(room.of(input).iter().map(|a| clamp(*a, least, most)));
            }
            Sum::Plus(a, b) => {
                ask(a, room);
                into.extend(room.of(a).iter().map(|a| a + b));
            }
            Sum::Times(a, b) => {
                ask(a, room);
                into.extend(room.of(a).iter().map(|a| a * b));
            }
            Sum::Once(a) | Sum::Column(a) => {
                ask(a, room);
                into.extend_from_slice(room.of(a));
            }
            Sum::Add(a, b) => {
                ask(a, room);
                ask(b, room);
                into.extend(room.of(a).iter().zip(room.of(b)).map(|(a, b)| a + b));
            }
            Sum::Multiply(a, b) => {
                ask(a, room);
                ask(b, room);
                let both = room.of(a).iter().zip(room.of(b));
                into.extend(both.map(|(a, b)| if *a == 0.0 { 0.0 } else { a * b }));
            }
            Sum::Least(a, b, least) => {
                ask(a, room);
                into.extend_from_slice(room.of(a));
                if into.iter().any(|a| *a >= least) {
                    ask(b, room);
                    for (into, b) in into.iter_mut().zip(room.of(b)) {
                        *into = if *into < least { *into } else { into.min(*b) };
                    }
                }
            }
            Sum::Most(a, b, most) => {
                ask(a, room);
                into.extend_from_slice(room.of(a));
                if into.iter().any(|a| *a <= most) {
                    ask(b, room);
                    for (into, b) in into.iter_mut().zip(room.of(b)) {
                        *into = if *into > most { *into } else { into.max(*b) };
                    }
                }
            }
            Sum::Choice {
                input,
                from,
                to,
                inside,
                outside,
            } => {
                ask(input, room);
                into.extend_from_slice(room.of(input));
                let inner = |a: f64| a >= from && a < to;
                let (some, all) = into.iter().fold((false, true), |(some, all), a| {
                    (some | inner(*a), all & inner(*a))
                });
                if some {
                    ask(inside, room);
                }
                if !all {
                    ask(outside, room);
                }
                for (i, into) in into.iter_mut().enumerate() {
                    let node = if inner(*into) { inside } else { outside };
                    *into = room.of(node)[i];
                }
            }
            Sum::Ground => {
                let from = self.block(cell);
                let each = (0..wide * wide * high).map(|i| {
                    let (x, z, y) = (i / high / wide, i / high % wide, i % high);
                    ground.at([from[0] + x as i32, from[1] + y as i32, from[2] + z as i32])
                });
                into.extend(each);
            }
            _ => {
                let from = self.block(cell);
                let heights = Bits::first(high);
                for column in 0..wide * wide {
                    let (x, z) = ((column / wide) as i32, (column % wide) as i32);
                    let at = [from[0] + x, from[2] + z];
                    loose.begin(graph, at, true, (0..high as i32).map(|y| from[1] + y));
                    let mut beside =
                        |tools: &mut Tools, node: Node| self.flat(graph, tools, at, node);
                    loose.fill(graph, tools, &mut Some(&mut beside), node, &heights);
                    into.extend_from_slice(loose.values(node));
                }
            }
        }
        room.values[node as usize] = into;
    }

    /// A sum at a place anywhere, as the game computes it there.
    pub(crate) fn value(
        &mut self,
        graph: &Graph,
        tools: &mut Tools,
        loose: &mut Column,
        node: Node,
        [x, y, z]: [i32; 3],
    ) -> f64 {
        let at = [x, z];
        let near = self.near(at);
        loose.begin(graph, at, near, std::iter::once(y));
        let mut beside = |tools: &mut Tools, node: Node| self.flat(graph, tools, at, node);
        let beside = &mut Some(&mut beside as &mut dyn FnMut(&mut Tools, Node) -> f64);
        if graph.level(node) {
            return loose.flat(graph, tools, beside, node);
        }
        loose.fill(graph, tools, beside, node, &Bits::first(1));
        loose.values(node)[0]
    }

    /// A sum in one block of a cell whose corners are known.
    pub(crate) fn single(
        &mut self,
        graph: &Graph,
        tools: &mut Tools,
        (ground, loose): (&dyn Ground, &mut Column),
        node: Node,
        (cell, inside): ([usize; 3], [usize; 3]),
        at: [i32; 3],
    ) -> f64 {
        let mut ask =
            |node: Node| self.single(graph, tools, (ground, loose), node, (cell, inside), at);
        match graph.sum(node) {
            Sum::Between(a) => self.step(graph, a, cell, inside),
            Sum::Noise { noise, across, up } => {
                let [x, y, z] = at.map(f64::from);
                graph.noises[noise as usize].at([x * across, y * up, z * across])
            }
            Sum::Slope { heights, values } => slope(at[1], heights, values),
            Sum::Change(what, a) => change(what, ask(a)),
            Sum::Clamp { input, least, most } => clamp(ask(input), least, most),
            Sum::Plus(a, b) => ask(a) + b,
            Sum::Times(a, b) => ask(a) * b,
            Sum::Column(a) | Sum::Once(a) => ask(a),
            Sum::Add(a, b) => ask(a) + ask(b),
            Sum::Multiply(a, b) => match ask(a) {
                0.0 => 0.0,
                a => a * ask(b),
            },
            Sum::Least(a, b, least) => match ask(a) {
                a if a < least => a,
                a => a.min(ask(b)),
            },
            Sum::Most(a, b, most) => match ask(a) {
                a if a > most => a,
                a => a.max(ask(b)),
            },
            Sum::Choice {
                input,
                from,
                to,
                inside,
                outside,
            } => {
                let input = ask(input);
                ask(if input >= from && input < to {
                    inside
                } else {
                    outside
                })
            }
            Sum::Ground => ground.at(at),
            _ => self.value(graph, tools, loose, node, at),
        }
    }

    /// One block of a cell, in the order of steps that the game uses when it goes through the
    /// blocks one by one.
    fn step(&self, graph: &Graph, node: Node, cell: [usize; 3], [x, y, z]: [usize; 3]) -> f64 {
        let Cut { wide, high, .. } = self.cut;
        let part = |at: usize, of: usize| at as f64 / of as f64;
        let a = self.around(graph, node, cell);
        let up = |i: usize| lerp(part(y, high), a[i], a[i + 2]);
        let near = lerp(part(x, wide), up(0), up(4));
        let far = lerp(part(x, wide), up(1), up(5));
        lerp(part(z, wide), near, far)
    }

    /// The same for all blocks of a cell, one height after the other, in it one z after the other.
    /// Only what lies between corners itself can be asked for.
    pub(crate) fn steps(
        &self,
        graph: &Graph,
        node: Node,
        cell: [usize; 3],
        into: &mut Vec<f64>,
    ) -> bool {
        into.clear();
        let Sum::Between(node) = graph.sum(node) else {
            return false;
        };
        let Cut { wide, high, .. } = self.cut;
        let a = self.around(graph, node, cell);
        let part = |at: usize, of: usize| at as f64 / of as f64;
        for y in 0..high {
            let [near, far, next, next_far] =
                [0, 1, 4, 5].map(|i| lerp(part(y, high), a[i], a[i + 2]));
            let mut row = [[0.0; 2]; 16];
            for (x, row) in row[..wide].iter_mut().enumerate() {
                let x = part(x, wide);
                *row = [lerp(x, near, next), lerp(x, far, next_far)];
            }
            for z in 0..wide {
                let z = part(z, wide);
                let row = row[..wide].iter();
                into.extend(row.map(|[near, far]| lerp(z, *near, *far)));
            }
        }
        true
    }
}

impl Blocks {
    fn of(&self, node: Node) -> &[f64] {
        &self.values[node as usize]
    }
}

fn between(a: [f64; 8], wide: usize, high: usize, into: &mut Vec<f64>) {
    for x in 0..wide {
        let part = x as f64 / wide as f64;
        let [low, low_far, top, top_far] = [0, 1, 2, 3].map(|i| lerp(part, a[i], a[i + 4]));
        for z in 0..wide {
            let back = z as f64 / wide as f64;
            into.extend((0..high).map(|y| {
                let up = y as f64 / high as f64;
                lerp(back, lerp(up, low, top), lerp(up, low_far, top_far))
            }));
        }
    }
}

/// A range around some values, a little wider than what rounding can do.
fn around<const N: usize>(values: [f64; N]) -> Range {
    let low = values.iter().copied().fold(f64::INFINITY, f64::min);
    let high = values.iter().copied().fold(f64::NEG_INFINITY, f64::max);
    let size = |x: f64| if x.is_finite() { x.abs() } else { 0.0 };
    let more = (size(low).max(size(high)) * 1.0e-12).min(1.0);
    (low - more, high + more)
}

fn product(a: Range, b: Range) -> Range {
    // No end times nothing is nothing.
    let times = |a: f64, b: f64| if a == 0.0 || b == 0.0 { 0.0 } else { a * b };
    around([
        times(a.0, b.0),
        times(a.0, b.1),
        times(a.1, b.0),
        times(a.1, b.1),
    ])
}
