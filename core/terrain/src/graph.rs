//! What a place is made of, as a graph of small sums that the game and its data packs describe.

use crate::noise::{Islands, Noise, Old};

pub type Node = u32;

#[derive(Clone, Copy, PartialEq, Eq, Debug, Hash)]
pub enum Change {
    Abs,
    Square,
    Cube,
    HalfNegative,
    QuarterNegative,
    Squeeze,
}

/// Which places a shift asks its noise for.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Hash)]
pub enum Shift {
    X,
    Z,
    Whole,
}

/// How a tunnel gets wider where it is rare.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Hash)]
pub enum Rarity {
    Caves,
    Tunnels,
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Sum {
    Constant(f64),
    /// From one height to another.
    Slope {
        heights: [i32; 2],
        values: [f64; 2],
    },
    Noise {
        noise: u32,
        across: f64,
        up: f64,
    },
    Moved {
        by: [Node; 3],
        noise: u32,
        across: f64,
        up: f64,
    },
    Shift(u32, Shift),
    Old(u32),
    Rare {
        input: Node,
        noise: u32,
        rarity: Rarity,
    },
    Islands(u32),
    Change(Change, Node),
    Clamp {
        input: Node,
        least: f64,
        most: f64,
    },
    Plus(Node, f64),
    Times(Node, f64),
    Add(Node, Node),
    Multiply(Node, Node),
    /// With the least value that the second can have: below it the second isn't asked.
    Least(Node, Node, f64),
    Most(Node, Node, f64),
    Choice {
        input: Node,
        from: f64,
        to: f64,
        inside: Node,
        outside: Node,
    },
    Spline(u32),
    /// The ground that structures want.
    Ground,
    /// Known at the corners of a cell only, and between them in between.
    Between(Node),
    /// The same for four by four columns. The second is the value at height zero.
    Flat(Node, Node),
    /// The same for a whole column.
    Column(Node),
    /// Computed once. It changes nothing.
    Once(Node),
}

#[derive(Clone, PartialEq, Debug)]
pub struct Curve {
    pub along: Node,
    pub places: Vec<f32>,
    pub values: Vec<Bend>,
    pub slopes: Vec<f32>,
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Bend {
    Value(f32),
    Curve(u32),
}

/// A graph. The same sum is in it once.
#[derive(Default)]
pub struct Graph {
    pub(crate) sums: Vec<Sum>,
    /// Whether the height changes nothing.
    pub(crate) level: Vec<bool>,
    pub(crate) noises: Vec<Noise>,
    pub(crate) old: Vec<Old>,
    pub(crate) islands: Vec<Islands>,
    pub(crate) curves: Vec<Curve>,
    /// The sums that cells know at their corners, by their number.
    pub(crate) slots: Vec<usize>,
    pub(crate) kept: usize,
}

/// Something in the graph that this engine can't compute the way the game does.
#[derive(Debug)]
pub struct Unknown(pub &'static str);

impl Graph {
    pub fn noise(&mut self, noise: Noise) -> u32 {
        once(&mut self.noises, noise)
    }

    pub fn old(&mut self, old: Old) -> u32 {
        once(&mut self.old, old)
    }

    pub fn islands(&mut self, islands: Islands) -> u32 {
        once(&mut self.islands, islands)
    }

    pub fn curve(&mut self, curve: Curve) -> u32 {
        once(&mut self.curves, curve)
    }

    pub fn add(&mut self, sum: Sum) -> Node {
        let sum = self.simple(sum);
        if let Some(at) = self.sums.iter().position(|old| *old == sum) {
            return at as Node;
        }
        let level = self.is_level(&sum);
        self.sums.push(sum);
        self.level.push(level);
        self.sums.len() as Node - 1
    }

    /// The same sum with fewer steps, if there is one. Every step that is left gives the same bits.
    fn simple(&self, sum: Sum) -> Sum {
        let number = |node: Node| match self.sum(node) {
            Sum::Constant(value) => Some(value),
            _ => None,
        };
        match sum {
            Sum::Add(a, b) => match (number(a), number(b)) {
                (Some(a), Some(b)) => Sum::Constant(a + b),
                (Some(a), None) => Sum::Plus(b, a),
                (None, Some(b)) => Sum::Plus(a, b),
                _ => sum,
            },
            // The game takes nothing times something for nothing without looking at it.
            Sum::Multiply(a, b) => match (number(a), number(b)) {
                (Some(0.0), _) => Sum::Constant(0.0),
                (Some(a), Some(b)) => Sum::Constant(a * b),
                (Some(a), None) => Sum::Times(b, a),
                _ => sum,
            },
            _ => sum,
        }
    }

    /// The same for four by four columns, which the game computes at height zero.
    pub fn flat(&mut self, input: Node) -> Node {
        let low = self.at_zero(input);
        self.add(Sum::Flat(input, low))
    }

    /// Numbers the sums that cells know at their corners. Nothing may be added after that.
    pub(crate) fn finish(&mut self) {
        self.slots = vec![usize::MAX; self.sums.len()];
        self.kept = 0;
        for sum in &self.sums {
            if let Sum::Between(a) = *sum
                && self.slots[a as usize] == usize::MAX
            {
                self.slots[a as usize] = self.kept;
                self.kept += 1;
            }
        }
    }

    pub(crate) fn slot(&self, node: Node) -> usize {
        self.slots[node as usize]
    }

    pub(crate) fn sum(&self, node: Node) -> Sum {
        self.sums[node as usize]
    }

    pub(crate) fn level(&self, node: Node) -> bool {
        self.level[node as usize]
    }

    fn bend_is_level(&self, curve: u32) -> bool {
        let curve = &self.curves[curve as usize];
        self.level(curve.along)
            && curve.values.iter().all(|value| match value {
                Bend::Value(_) => true,
                Bend::Curve(curve) => self.bend_is_level(*curve),
            })
    }

    fn is_level(&self, sum: &Sum) -> bool {
        let level = |node: Node| self.level(node);
        match *sum {
            Sum::Constant(_) | Sum::Shift(_, Shift::X | Shift::Z) | Sum::Islands(_) => true,
            Sum::Flat(a, _) | Sum::Column(a) => level(a),
            Sum::Slope { .. } | Sum::Shift(..) | Sum::Old(_) => false,
            Sum::Ground | Sum::Between(_) | Sum::Rare { .. } => false,
            Sum::Noise { up, .. } => up == 0.0,
            Sum::Moved { by, up, .. } => up == 0.0 && by.into_iter().all(level),
            Sum::Change(_, a) | Sum::Clamp { input: a, .. } => level(a),
            Sum::Plus(a, _) | Sum::Times(a, _) | Sum::Once(a) => level(a),
            Sum::Add(a, b) | Sum::Multiply(a, b) => level(a) && level(b),
            Sum::Least(a, b, _) | Sum::Most(a, b, _) => level(a) && level(b),
            Sum::Choice {
                input,
                inside,
                outside,
                ..
            } => level(input) && level(inside) && level(outside),
            Sum::Spline(curve) => self.bend_is_level(curve),
        }
    }

    /// The same sum for a place at height zero.
    fn at_zero(&mut self, node: Node) -> Node {
        if self.level(node) {
            return node;
        }
        let sum = match self.sum(node) {
            Sum::Slope { heights, values } => Sum::Constant(slope(0, heights, values)),
            Sum::Noise { noise, across, .. } => Sum::Noise {
                noise,
                across,
                up: 0.0,
            },
            Sum::Moved {
                by, noise, across, ..
            } => Sum::Moved {
                by: by.map(|by| self.at_zero(by)),
                noise,
                across,
                up: 0.0,
            },
            Sum::Change(change, a) => Sum::Change(change, self.at_zero(a)),
            Sum::Clamp { input, least, most } => Sum::Clamp {
                input: self.at_zero(input),
                least,
                most,
            },
            Sum::Plus(a, b) => Sum::Plus(self.at_zero(a), b),
            Sum::Times(a, b) => Sum::Times(self.at_zero(a), b),
            Sum::Add(a, b) => Sum::Add(self.at_zero(a), self.at_zero(b)),
            Sum::Multiply(a, b) => Sum::Multiply(self.at_zero(a), self.at_zero(b)),
            Sum::Least(a, b, c) => Sum::Least(self.at_zero(a), self.at_zero(b), c),
            Sum::Most(a, b, c) => Sum::Most(self.at_zero(a), self.at_zero(b), c),
            Sum::Choice {
                input,
                from,
                to,
                inside,
                outside,
            } => Sum::Choice {
                input: self.at_zero(input),
                from,
                to,
                inside: self.at_zero(inside),
                outside: self.at_zero(outside),
            },
            Sum::Spline(curve) => Sum::Spline(self.curve_at_zero(curve)),
            Sum::Once(a) | Sum::Column(a) => return self.at_zero(a),
            Sum::Flat(_, low) => return low,
            // [`Graph::check`] finds these.
            other => other,
        };
        self.add(sum)
    }

    fn curve_at_zero(&mut self, curve: u32) -> u32 {
        let mut curve = self.curves[curve as usize].clone();
        curve.along = self.at_zero(curve.along);
        for value in &mut curve.values {
            if let Bend::Curve(inner) = *value {
                *value = Bend::Curve(self.curve_at_zero(inner));
            }
        }
        self.curve(curve)
    }

    /// What a sum is made of.
    pub(crate) fn each(&self, node: Node, to: &mut dyn FnMut(Node)) {
        match self.sum(node) {
            Sum::Moved { by, .. } => by.into_iter().for_each(to),
            Sum::Rare { input: a, .. } | Sum::Change(_, a) | Sum::Clamp { input: a, .. } => to(a),
            Sum::Plus(a, _) | Sum::Times(a, _) | Sum::Between(a) => to(a),
            Sum::Column(a) | Sum::Once(a) => to(a),
            Sum::Add(a, b) | Sum::Multiply(a, b) | Sum::Flat(a, b) => {
                to(a);
                to(b);
            }
            Sum::Least(a, b, _) | Sum::Most(a, b, _) => {
                to(a);
                to(b);
            }
            Sum::Choice {
                input,
                inside,
                outside,
                ..
            } => [input, inside, outside].into_iter().for_each(to),
            Sum::Spline(curve) => self.each_of_curve(curve, to),
            Sum::Constant(_) | Sum::Slope { .. } | Sum::Noise { .. } | Sum::Shift(..) => {}
            Sum::Old(_) | Sum::Islands(_) | Sum::Ground => {}
        }
    }

    fn each_of_curve(&self, curve: u32, to: &mut dyn FnMut(Node)) {
        let curve = &self.curves[curve as usize];
        to(curve.along);
        for value in &curve.values {
            if let Bend::Curve(inner) = value {
                self.each_of_curve(*inner, to);
            }
        }
    }

    /// Whether the steps of the game and the ones of this engine give the same for this sum. The
    /// game remembers values in ways that an unusual graph could see.
    pub fn check(&self, node: Node) -> Result<(), Unknown> {
        let mut seen = vec![[false; 2]; self.sums.len()];
        self.check_in(node, false, &mut seen)
    }

    /// The same for a sum that the game asks at single places, where it remembers nothing.
    pub(crate) fn check_single(&self, node: Node) -> Result<(), Unknown> {
        self.check_in(node, true, &mut vec![[false; 2]; self.sums.len()])
    }

    /// Whether a place has the same value for every chunk.
    pub(crate) fn same_everywhere(&self, node: Node) -> bool {
        let mut same = !matches!(self.sum(node), Sum::Flat(a, low) if a != low);
        self.each(node, &mut |inner| {
            same = same && self.same_everywhere(inner)
        });
        same
    }

    fn check_in(&self, node: Node, between: bool, seen: &mut [[bool; 2]]) -> Result<(), Unknown> {
        if std::mem::replace(&mut seen[node as usize][usize::from(between)], true) {
            return Ok(());
        }
        let inside = match self.sum(node) {
            Sum::Between(_) if between => return Err(Unknown("cells within cells")),
            Sum::Between(_) => true,
            Sum::Once(a) if !between && !self.level(a) => {
                return Err(Unknown("a value that is kept within a cell"));
            }
            Sum::Column(a) if !self.level(a) => {
                return Err(Unknown("a column that changes with the height"));
            }
            Sum::Flat(_, low) if !self.level(low) => {
                return Err(Unknown("flat land that changes with the height"));
            }
            Sum::Ground if between => return Err(Unknown("what structures add at a single place")),
            _ => between,
        };
        let mut done = Ok(());
        self.each(node, &mut |inner| {
            if done.is_ok() {
                done = self.check_in(inner, inside, seen);
            }
        });
        done
    }
}

fn once<T: PartialEq>(all: &mut Vec<T>, one: T) -> u32 {
    let at = all.iter().position(|old| *old == one);
    at.unwrap_or_else(|| {
        all.push(one);
        all.len() - 1
    }) as u32
}

pub(crate) fn slope(y: i32, heights: [i32; 2], values: [f64; 2]) -> f64 {
    let [from, to] = heights.map(f64::from);
    let part = (f64::from(y) - from) / (to - from);
    if part < 0.0 {
        values[0]
    } else if part > 1.0 {
        values[1]
    } else {
        crate::noise::lerp(part, values[0], values[1])
    }
}

pub(crate) fn change(change: Change, x: f64) -> f64 {
    match change {
        Change::Abs => x.abs(),
        Change::Square => x * x,
        Change::Cube => x * x * x,
        Change::HalfNegative if x > 0.0 => x,
        Change::HalfNegative => x * 0.5,
        Change::QuarterNegative if x > 0.0 => x,
        Change::QuarterNegative => x * 0.25,
        Change::Squeeze => {
            let x = clamp(x, -1.0, 1.0);
            x / 2.0 - x * x * x / 24.0
        }
    }
}

pub(crate) fn clamp(x: f64, least: f64, most: f64) -> f64 {
    if x < least { least } else { x.min(most) }
}

pub(crate) fn rarity(rarity: Rarity, x: f64) -> f64 {
    match rarity {
        Rarity::Caves if x < -0.5 => 0.75,
        Rarity::Caves if x < 0.0 => 1.0,
        Rarity::Caves if x < 0.5 => 1.5,
        Rarity::Caves => 2.0,
        Rarity::Tunnels if x < -0.75 => 0.5,
        Rarity::Tunnels if x < -0.5 => 0.75,
        Rarity::Tunnels if x < 0.5 => 1.0,
        Rarity::Tunnels if x < 0.75 => 2.0,
        Rarity::Tunnels => 3.0,
    }
}
