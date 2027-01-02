//! The sums of one column of places, each computed once and only where something asks for it.

use crate::bits::Bits;
use crate::graph::{Bend, Graph, Node, Sum, change, clamp, rarity, slope};
use crate::noise::{OldRoom, Room};

/// What doesn't change with the height at one place.
#[derive(Default)]
pub(crate) struct Flats {
    at: [i32; 2],
    /// Whether flat land is known here at height zero.
    near: bool,
    round: u32,
    /// The round in which a sum was computed, and its value.
    known: Vec<(u32, f64)>,
}

#[derive(Default)]
pub(crate) struct Column {
    pub(crate) flats: Flats,
    heights: Vec<i32>,
    round: u32,
    values: Vec<Values>,
}

#[derive(Default)]
struct Values {
    round: u32,
    ready: Bits,
    values: Vec<f64>,
}

/// Room for sums of noise, one for each thread.
#[derive(Default)]
pub(crate) struct Tools {
    room: Room,
    old: OldRoom,
    asked: Vec<f64>,
    places: Vec<usize>,
    found: Vec<f64>,
}

/// Flat land that lies beside this column: the chunk knows it for its own four by four columns.
pub(crate) type Beside<'a> = Option<&'a mut dyn FnMut(&mut Tools, Node) -> f64>;

impl Flats {
    /// Starts over at another place. `near` says whether the chunk keeps flat land here.
    pub(crate) fn begin(&mut self, graph: &Graph, at: [i32; 2], near: bool) {
        (self.at, self.near) = (at, near);
        self.round = self.round.wrapping_add(1);
        if self.known.len() != graph.sums.len() || self.round == 0 {
            self.round = 1;
            self.known.clear();
            self.known.resize(graph.sums.len(), (0, 0.0));
        }
    }

    pub(crate) fn get(
        &mut self,
        graph: &Graph,
        tools: &mut Tools,
        beside: &mut Beside,
        node: Node,
    ) -> f64 {
        let (round, value) = self.known[node as usize];
        if round == self.round {
            return value;
        }
        if let Sum::Flat(a, low) = graph.sum(node) {
            let value = match beside {
                Some(beside) if self.near => beside(tools, low),
                _ => self.get(graph, tools, beside, if self.near { low } else { a }),
            };
            self.known[node as usize] = (self.round, value);
            return value;
        }
        let [x, z] = self.at.map(f64::from);
        let mut ask = |node: Node| self.get(graph, tools, beside, node);
        let value = match graph.sum(node) {
            Sum::Constant(value) => value,
            Sum::Noise { noise, across, .. } => {
                graph.noises[noise as usize].at([x * across, 0.0, z * across])
            }
            Sum::Moved {
                by, noise, across, ..
            } => {
                let [a, b, c] = by.map(ask);
                graph.noises[noise as usize].at([x * across + a, 0.0 + b, z * across + c])
            }
            Sum::Shift(noise, shift) => {
                let noise = &graph.noises[noise as usize];
                4.0 * match shift {
                    crate::graph::Shift::Z => noise.at([z * 0.25, x * 0.25, 0.0]),
                    _ => noise.at([x * 0.25, 0.0, z * 0.25]),
                }
            }
            Sum::Islands(islands) => graph.islands[islands as usize].at(self.at[0], self.at[1]),
            Sum::Change(what, a) => change(what, ask(a)),
            Sum::Clamp { input, least, most } => clamp(ask(input), least, most),
            Sum::Plus(a, b) => ask(a) + b,
            Sum::Times(a, b) => ask(a) * b,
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
            Sum::Spline(curve) => f64::from(bend(graph, curve, &mut |node| ask(node) as f32)),
            Sum::Column(a) | Sum::Once(a) => ask(a),
            Sum::Flat(..) => unreachable!("it was found above"),
            Sum::Slope { .. } | Sum::Old(_) | Sum::Rare { .. } | Sum::Ground | Sum::Between(_) => {
                unreachable!("it changes with the height")
            }
        };
        self.known[node as usize] = (self.round, value);
        value
    }
}

impl Column {
    /// Starts over at another place.
    pub(crate) fn begin(
        &mut self,
        graph: &Graph,
        at: [i32; 2],
        near: bool,
        heights: impl Iterator<Item = i32>,
    ) {
        self.flats.begin(graph, at, near);
        self.heights.clear();
        self.heights.extend(heights);
        self.restart(graph);
    }

    /// Starts over at the place that [`Column::flats`] has now.
    pub(crate) fn restart(&mut self, graph: &Graph) {
        self.round = self.round.wrapping_add(1);
        if self.values.len() != graph.sums.len() || self.round == 0 {
            self.round = 1;
            self.values.clear();
            self.values.resize_with(graph.sums.len(), Values::default);
        }
    }

    /// What [`Column::fill`] has computed.
    pub(crate) fn values(&self, node: Node) -> &[f64] {
        &self.values[node as usize].values
    }

    /// A sum that doesn't change with the height.
    pub(crate) fn flat(
        &mut self,
        graph: &Graph,
        tools: &mut Tools,
        beside: &mut Beside,
        node: Node,
    ) -> f64 {
        self.flats.get(graph, tools, beside, node)
    }

    /// Computes a sum at the heights that are wanted and not known yet.
    pub(crate) fn fill(
        &mut self,
        graph: &Graph,
        tools: &mut Tools,
        beside: &mut Beside,
        node: Node,
        wanted: &Bits,
    ) {
        let count = self.heights.len();
        let own = &mut self.values[node as usize];
        if own.round != self.round {
            own.round = self.round;
            own.ready = Bits::default();
            own.values.resize(count, 0.0);
        }
        let want = wanted.without(&own.ready);
        if want.is_empty() {
            return;
        }
        own.ready = own.ready.with(&want);
        let mut into = std::mem::take(&mut own.values);
        if graph.level(node) {
            let value = self.flat(graph, tools, beside, node);
            want.runs().for_each(|run| into[run].fill(value));
            self.values[node as usize].values = into;
            return;
        }
        /// Another sum at all wanted heights, changed a little.
        macro_rules! same {
            ($a:expr, $with:expr) => {{
                self.fill(graph, tools, beside, $a, &want);
                let (a, with) = (self.values($a), $with);
                for run in want.runs() {
                    for (into, a) in into[run.clone()].iter_mut().zip(&a[run]) {
                        *into = with(*a);
                    }
                }
            }};
        }
        match graph.sum(node) {
            Sum::Slope { heights, values } => {
                for i in want.each() {
                    into[i] = slope(self.heights[i], heights, values);
                }
            }
            Sum::Noise { noise, across, up } => {
                let at = self.flats.at.map(|x| f64::from(x) * across);
                self.ask(graph, tools, noise, at, &want, &mut into, |y| y * up);
            }
            Sum::Moved {
                by,
                noise,
                across,
                up,
            } if by.iter().all(|by| graph.level(*by)) => {
                let [a, b, c] = by.map(|by| self.flat(graph, tools, beside, by));
                let [x, z] = self.flats.at.map(|x| f64::from(x) * across);
                let at = [x + a, z + c];
                self.ask(graph, tools, noise, at, &want, &mut into, |y| y * up + b);
            }
            Sum::Moved {
                by,
                noise,
                across,
                up,
            } => {
                for by in by {
                    self.fill(graph, tools, beside, by, &want);
                }
                let [x, z] = self.flats.at.map(|x| f64::from(x) * across);
                let noise = &graph.noises[noise as usize];
                for i in want.each() {
                    let [a, b, c] = by.map(|by| self.values(by)[i]);
                    let y = f64::from(self.heights[i]) * up;
                    into[i] = noise.at([x + a, y + b, z + c]);
                }
            }
            Sum::Shift(noise, _) => {
                let at = self.flats.at.map(|x| f64::from(x) * 0.25);
                self.ask(graph, tools, noise, at, &want, &mut into, |y| y * 0.25);
                want.each().for_each(|i| into[i] *= 4.0);
            }
            Sum::Old(old) => {
                let old = &graph.old[old as usize];
                let heights = want.each().map(|i| self.heights[i]);
                old.column(self.flats.at, heights, &mut tools.old);
                for (i, value) in want.each().zip(&tools.old.found) {
                    into[i] = *value;
                }
            }
            Sum::Rare {
                input,
                noise,
                rarity: kind,
            } => {
                self.fill(graph, tools, beside, input, &want);
                let mut left = want;
                while let Some(first) = left.each().next() {
                    let sizes = self.values(input);
                    let size = rarity(kind, sizes[first]);
                    let some = only(&left, |i| rarity(kind, sizes[i]) == size);
                    left = left.without(&some);
                    let at = self.flats.at.map(|x| f64::from(x) / size);
                    self.ask(graph, tools, noise, at, &some, &mut into, |y| y / size);
                    some.each().for_each(|i| into[i] = size * into[i].abs());
                }
            }
            Sum::Change(what, a) => same!(a, |a| change(what, a)),
            Sum::Clamp { input, least, most } => same!(input, |a| clamp(a, least, most)),
            Sum::Plus(a, b) => same!(a, |a| a + b),
            Sum::Times(a, b) => same!(a, |a| a * b),
            Sum::Add(a, b) => {
                same!(a, |a| a);
                self.fill(graph, tools, beside, b, &want);
                let b = self.values(b);
                for run in want.runs() {
                    for (into, b) in into[run.clone()].iter_mut().zip(&b[run]) {
                        *into += b;
                    }
                }
            }
            Sum::Multiply(a, b) => {
                same!(a, |a| a);
                let some = only(&want, |i| into[i] != 0.0);
                self.fill(graph, tools, beside, b, &some);
                let b = self.values(b);
                for run in want.runs() {
                    for (into, b) in into[run.clone()].iter_mut().zip(&b[run]) {
                        *into = if *into == 0.0 { 0.0 } else { *into * b };
                    }
                }
            }
            Sum::Least(a, b, least) => {
                same!(a, |a| a);
                let some = only(&want, |i| into[i] >= least);
                self.fill(graph, tools, beside, b, &some);
                let b = self.values(b);
                some.each().for_each(|i| into[i] = into[i].min(b[i]));
            }
            Sum::Most(a, b, most) => {
                same!(a, |a| a);
                let some = only(&want, |i| into[i] <= most);
                self.fill(graph, tools, beside, b, &some);
                let b = self.values(b);
                some.each().for_each(|i| into[i] = into[i].max(b[i]));
            }
            Sum::Choice {
                input,
                from,
                to,
                inside,
                outside,
            } => {
                self.fill(graph, tools, beside, input, &want);
                let input = self.values(input);
                let some = only(&want, |i| input[i] >= from && input[i] < to);
                for (node, some) in [(inside, some), (outside, want.without(&some))] {
                    self.fill(graph, tools, beside, node, &some);
                    let value = self.values(node);
                    some.runs()
                        .for_each(|run| into[run.clone()].copy_from_slice(&value[run]));
                }
            }
            Sum::Spline(curve) => {
                let mut along = Vec::new();
                graph.along(curve, &mut along);
                for node in along {
                    self.fill(graph, tools, beside, node, &want);
                }
                for i in want.each() {
                    let mut ask = |node: Node| self.values(node)[i] as f32;
                    into[i] = f64::from(bend(graph, curve, &mut ask));
                }
            }
            Sum::Flat(_, low) if self.flats.near => {
                let value = match beside {
                    Some(beside) => beside(tools, low),
                    None => self.flat(graph, tools, beside, low),
                };
                want.runs().for_each(|run| into[run].fill(value));
            }
            Sum::Flat(a, _) | Sum::Between(a) | Sum::Column(a) | Sum::Once(a) => {
                same!(a, |a| a);
            }
            // The ground of structures belongs to blocks, not to places.
            Sum::Ground => want.runs().for_each(|run| into[run].fill(0.0)),
            Sum::Constant(_) | Sum::Islands(_) => unreachable!("the height changes nothing"),
        }
        self.values[node as usize].values = into;
    }

    #[allow(clippy::too_many_arguments)]
    fn ask(
        &self,
        graph: &Graph,
        tools: &mut Tools,
        noise: u32,
        at: [f64; 2],
        want: &Bits,
        into: &mut [f64],
        height: impl Fn(f64) -> f64,
    ) {
        tools.asked.clear();
        tools.places.clear();
        tools.places.extend(want.each());
        let heights = tools.places.iter();
        let heights = heights.map(|i| height(f64::from(self.heights[*i])));
        tools.asked.extend(heights);
        let noise = &graph.noises[noise as usize];
        noise.column(at, &tools.asked, &mut tools.room, &mut tools.found);
        for (i, value) in tools.places.iter().zip(&tools.found) {
            into[*i] = *value;
        }
    }
}

fn only(of: &Bits, wanted: impl Fn(usize) -> bool) -> Bits {
    let mut some = Bits::default();
    of.each().filter(|i| wanted(*i)).for_each(|i| some.set(i));
    some
}

impl Graph {
    fn along(&self, curve: u32, to: &mut Vec<Node>) {
        let curve = &self.curves[curve as usize];
        to.push(curve.along);
        for value in &curve.values {
            if let Bend::Curve(inner) = value {
                self.along(*inner, to);
            }
        }
    }
}

fn bend(graph: &Graph, curve: u32, ask: &mut dyn FnMut(Node) -> f32) -> f32 {
    let curve = &graph.curves[curve as usize];
    let x = ask(curve.along);
    let after = curve.places.partition_point(|place| x >= *place);
    let mut value = |i: usize| match curve.values[i] {
        Bend::Value(value) => value,
        Bend::Curve(inner) => bend(graph, inner, ask),
    };
    let beyond = |i: usize, value: f32| match curve.slopes[i] {
        0.0 => value,
        slope => value + slope * (x - curve.places[i]),
    };
    if after == 0 {
        return beyond(0, value(0));
    }
    let last = curve.places.len() - 1;
    if after == last + 1 {
        return beyond(last, value(last));
    }
    let i = after - 1;
    let wide = curve.places[i + 1] - curve.places[i];
    let part = (x - curve.places[i]) / wide;
    let (from, to) = (value(i), value(i + 1));
    let a = curve.slopes[i] * wide - (to - from);
    let b = -curve.slopes[i + 1] * wide + (to - from);
    let lerp = |from: f32, to: f32| from + part * (to - from);
    lerp(from, to) + part * (1.0 - part) * lerp(a, b)
}
