//! Finds the mod that broke a game: reads what the failed game left, and on
//! request starts a private copy with some of the mods at a time.

mod evidence;
pub mod finder;
mod fix;
mod folder;
pub mod model;
pub(crate) mod pack;
mod runner;
mod search;
