//! Feature-owned application logic. The desktop and HTTP shells adapt this crate.

pub mod accounts;
pub mod catalog;
pub mod content;
pub mod faults;
pub(crate) mod files;
pub mod guard;
pub mod import;
pub mod install;
pub mod instances;
pub mod launch;
pub mod library;
pub mod live;
pub mod media;
pub mod music;
pub mod network;
pub mod profile;
pub mod public;
pub mod rescue;
pub mod resources;
pub mod runtime;
pub mod settings;
pub mod skins;
pub mod storage;
pub mod system;
pub mod tasks;
pub mod telemetry;
#[cfg(test)]
pub(crate) mod testing;
mod timestamp;
pub mod update;
