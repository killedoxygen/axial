//! The name and the icon of a game in the Dock of macOS and the docks of Linux.
//!
//! Java has none of its own there, so a game showed up as "java" or with a blank icon. Windows
//! takes both from the window. A game that can't have them starts all the same.

use super::model::ValidatedLaunchCommand;
use std::{fs, io, path::PathBuf};
use tokio::process::Command;

#[cfg_attr(target_os = "linux", path = "dock/linux.rs")]
#[cfg_attr(target_os = "macos", path = "dock/macos.rs")]
mod system;

/// Comes before the arguments of the game, so the player's own win.
pub(super) fn introduce(game: &ValidatedLaunchCommand, command: &mut Command) {
    if let Err(error) = system::introduce(game, command) {
        tracing::warn!(kind = ?error.kind(), "A game starts without its icon");
    }
}

/// Where the icon of this Minecraft is prepared, once for each asset index.
fn folder(game: &ValidatedLaunchCommand) -> PathBuf {
    let index = &game.installed.version().asset_index.id;
    game.library_dir.join("cache/dock").join(index)
}

/// Mojang's icon for macOS. Every version has it, and old ones have no other large one.
fn icon(game: &ValidatedLaunchCommand) -> io::Result<PathBuf> {
    let assets = game.library_dir.join("assets");
    let index = &game.installed.version().asset_index.id;
    let names = fs::read(assets.join(format!("indexes/{index}.json")))?;
    let icon = axial_minecraft::asset_object(&names, "icons/minecraft.icns");
    Ok(assets.join(icon.ok_or(io::ErrorKind::NotFound)?))
}
