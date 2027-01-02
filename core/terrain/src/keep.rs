//! Writes a world down and reads it again, so that the lab can make land without a game. Only the
//! same build can read it.

use crate::graph::{Bend, Curve, Graph, Sum};
use crate::noise::{Islands, Layer, Noise, Old, Stack};
use crate::shape::{Veins, World};
use crate::{Cut, Pools, Sea};

pub trait Keep: Sized {
    fn put(&self, to: &mut Vec<u8>);
    fn take(from: &mut &[u8]) -> Self;
}

macro_rules! plain {
    ($($kind:ty),*) => { $(impl Keep for $kind {
        fn put(&self, to: &mut Vec<u8>) {
            // SAFETY: these kinds hold numbers only.
            to.extend_from_slice(unsafe {
                std::slice::from_raw_parts((&raw const *self).cast(), size_of::<Self>())
            });
        }
        fn take(from: &mut &[u8]) -> Self {
            let (own, rest) = from.split_at(size_of::<Self>());
            *from = rest;
            // SAFETY: the same build wrote these bytes.
            unsafe { own.as_ptr().cast::<Self>().read_unaligned() }
        }
    })* };
}
plain!(
    f64,
    usize,
    u8,
    u32,
    f32,
    bool,
    Sum,
    Bend,
    Cut,
    Sea,
    Option<Pools>,
    Option<Veins>,
    [f64; 3],
    [f64; 2],
    [u8; 256],
    (f64, f64)
);

impl<T: Keep> Keep for Vec<T> {
    fn put(&self, to: &mut Vec<u8>) {
        self.len().put(to);
        self.iter().for_each(|one| one.put(to));
    }
    fn take(from: &mut &[u8]) -> Self {
        (0..usize::take(from)).map(|_| T::take(from)).collect()
    }
}
impl<T: Keep> Keep for Option<T>
where
    T: Parts,
{
    fn put(&self, to: &mut Vec<u8>) {
        self.is_some().put(to);
        self.iter().for_each(|one| one.put(to));
    }
    fn take(from: &mut &[u8]) -> Self {
        bool::take(from).then(|| T::take(from))
    }
}
impl<T: Keep> Keep for Box<T> {
    fn put(&self, to: &mut Vec<u8>) {
        (**self).put(to);
    }
    fn take(from: &mut &[u8]) -> Self {
        Box::new(T::take(from))
    }
}
pub trait Parts {}
impl Parts for Layer {}
impl Parts for (Layer, f64) {}
impl Keep for (Layer, f64) {
    fn put(&self, to: &mut Vec<u8>) {
        self.0.put(to);
        self.1.put(to);
    }
    fn take(from: &mut &[u8]) -> Self {
        (Layer::take(from), f64::take(from))
    }
}

macro_rules! parts {
    ($($kind:ident { $($part:ident),* })*) => { $(impl Keep for $kind {
        fn put(&self, to: &mut Vec<u8>) {
            $(self.$part.put(to);)*
        }
        fn take(from: &mut &[u8]) -> Self {
            $(let $part = Keep::take(from);)*
            Self { $($part),* }
        }
    })* };
}
parts! {
    Layer { spots, at }
    Stack { layers, first }
    Noise { first, second, strength }
    Old { low, high, choice, scale, factor, smear }
    Curve { along, places, values, slopes }
}
impl Keep for Graph {
    fn put(&self, to: &mut Vec<u8>) {
        self.noises.put(to);
        self.old.put(to);
        self.islands.put(to);
        self.curves.put(to);
        self.sums.put(to);
    }
    fn take(from: &mut &[u8]) -> Self {
        let mut graph = Self {
            noises: Keep::take(from),
            old: Keep::take(from),
            islands: Keep::take(from),
            curves: Keep::take(from),
            ..Self::default()
        };
        for sum in Vec::take(from) {
            graph.add(sum);
        }
        graph
    }
}
impl Keep for Islands {
    fn put(&self, to: &mut Vec<u8>) {
        self.0.put(to);
    }
    fn take(from: &mut &[u8]) -> Self {
        Self(Keep::take(from))
    }
}

impl World {
    /// The sums of the land, for a look at them.
    pub fn show(&self) -> String {
        let mut seen = std::collections::HashSet::new();
        let mut left = vec![self.solid];
        let mut all = String::new();
        while let Some(node) = left.pop() {
            if seen.insert(node) {
                all += &format!("{node} {:?}\n", self.graph.sum(node));
                self.graph.each(node, &mut |inner| left.push(inner));
            }
        }
        all
    }

    pub fn put(&self) -> Vec<u8> {
        let mut to = Vec::new();
        self.graph.put(&mut to);
        self.cut.put(&mut to);
        self.solid.put(&mut to);
        self.surface.node.put(&mut to);
        self.sea.put(&mut to);
        self.pools.put(&mut to);
        self.veins.put(&mut to);
        to
    }

    pub fn take(mut from: &[u8]) -> Self {
        let from = &mut from;
        Self::new(
            Keep::take(from),
            Keep::take(from),
            Keep::take(from),
            Keep::take(from),
            Keep::take(from),
            Keep::take(from),
            Keep::take(from),
        )
        .expect("it was made before")
    }
}
