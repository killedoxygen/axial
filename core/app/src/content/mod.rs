//! Content discovery, exact dependency plans, provenance, and admitted mutations.

pub mod catalog;
mod change;
pub mod compatibility;
pub mod install;
pub mod model;
pub mod packs;
pub mod provenance;
mod provider;
mod queue;
pub(crate) mod recognise;
mod requirements;
pub mod resolve;
pub mod view;
