//! Turns the blocks of a section into its finished shapes.
//!
//! The engine knows no version of Minecraft. [`Rules`] says how a game does its sums, a
//! [`Catalog`] holds what its blocks look like, and a [`Section`] is the land itself. The bytes
//! that come out are the ones that the game would have made, in the same order.

mod biomes;
mod build;
mod catalog;
mod fluid;
mod light;
mod mass;
mod order;
mod packed;
mod rules;
mod sight;
mod space;
mod store;

pub use biomes::{AROUND, Biomes, Blend as BiomeBlend, LAYERS, Palette, QUARTERS, ROW, WIDE};
pub use build::{Builder, Land, Mesh, Section};
pub use catalog::{
    Catalog, Covers, Fluid, FluidState, Model, Offset, Part, Pass, Quad, Sprite, State,
};
pub use order::Middle;
pub use packed::{FACE, FACINGS, Loose, PASSES};
pub use rules::{
    Blend, Colour, Corners, Directions, FluidRules, Glow, Layout, Lighting, Packing, Pick, Rules,
    Shore, Slopes,
};
pub use space::NO_DIRECTION;
pub use store::{Around, BLOCKS, Store, Stored};

/// A section is read with two blocks of its surroundings on every side.
pub const SIDE: usize = 20;
pub const CELLS: usize = SIDE * SIDE * SIDE;

/// Down, up, north, south, west, east: the order of the game.
pub const DOWN: usize = 0;
pub const UP: usize = 1;
pub const NORTH: usize = 2;
pub const SOUTH: usize = 3;
pub const WEST: usize = 4;
pub const EAST: usize = 5;

/// How far apart two neighbours lie in the list of cells.
pub(crate) const STEP: [isize; 6] = [-400, 400, -20, 20, -1, 1];

/// Where a place of the section lies in the list of cells.
pub const fn cell(x: usize, y: usize, z: usize) -> usize {
    ((y + 2) * SIDE + z + 2) * SIDE + x + 2
}

pub(crate) const fn step(at: usize, side: usize) -> usize {
    at.wrapping_add_signed(STEP[side])
}
