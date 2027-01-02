//! Makes the shape of new land: stone, caves, water and veins of ore.
//!
//! The engine knows no version of Minecraft. What a world looks like is a [`Graph`] of sums that
//! the game read from its data, changed by packs and mods. The blocks that come out are the ones
//! that the game would have made.
//!
//! The game computes every block. This engine first asks what a whole cell can be at all, and
//! looks at single blocks only where the land really changes.

mod bits;
mod cells;
mod column;
mod fluid;
mod graph;
mod ground;
#[cfg(feature = "check")]
mod keep;
mod noise;
mod random;
mod shape;

pub use cells::{Cut, Ground};
pub use fluid::{Level, Pools, Sea};
pub use graph::{Bend, Change, Curve, Graph, Node, Rarity, Shift, Sum, Unknown};
pub use ground::{Blend, Piece, Structures};
pub use noise::{Islands, Layer, Noise, Old, Stack};
pub use random::Chances;
pub use shape::{AIR, KINDS, LAVA, OTHER, STONE, Surface, VEINS, Veins, WATER, Workshop, World};
