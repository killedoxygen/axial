//! GNOME takes the name and the icon from the desktop entry that a window belongs to, and shows
//! a blank icon without one. Games share one entry, which no menu lists.

use super::{ValidatedLaunchCommand, folder, icon};
use axial_minecraft::VersionJson;
use std::{
    fs, io,
    path::{Path, PathBuf},
};
use tokio::process::Command;

const ENTRY: &str = "com.killedoxygen.axial.game";

pub(super) fn introduce(game: &ValidatedLaunchCommand, command: &mut Command) -> io::Result<()> {
    let version = game.installed.version();
    let picture = picture(&game.library_dir, &version.asset_index.id)?;
    let entry = format!(
        "[Desktop Entry]\nType=Application\nName=Minecraft\nIcon={}\nStartupWMClass={}\n\
         NoDisplay=true\nSingleMainWindow=true\n",
        picture.display(),
        window_class(version),
    );
    let entries = dirs::data_dir().ok_or(io::ErrorKind::NotFound)?;
    let entries = entries.join("applications");
    let file = entries.join(format!("{ENTRY}.desktop"));
    if !fs::read(&file).is_ok_and(|current| current == entry.as_bytes()) {
        fs::create_dir_all(&entries)?;
        axial_fs::write(&file, entry.as_bytes())?;
    }
    // GLFW, from 1.13 on, and SDL, from 26.3 on, let their windows belong to this entry.
    command.env("RESOURCE_NAME", ENTRY).env("SDL_APP_ID", ENTRY);
    Ok(())
}

/// What the windows that ask for no name say they belong to.
fn window_class(version: &VersionJson) -> String {
    let minecraft = match version.inherits_from.as_str() {
        "" => &version.id,
        minecraft => minecraft,
    };
    let mut names = version.libraries.iter().map(|library| &library.name);
    if version.asset_index.id == "pre-1.6" {
        // Java's own windows.
        version.main_class.replace('.', "-")
    } else if names.any(|name| name.starts_with("org.lwjgl.lwjgl:")) {
        format!("Minecraft {minecraft}")
    } else {
        // The early window of Forge and NeoForge.
        format!("Minecraft* {minecraft}")
    }
}

fn picture(library: &Path, index: &str) -> io::Result<PathBuf> {
    let picture = folder(library, index).join("icon.png");
    if !picture.exists() {
        let icon = fs::read(icon(library, index)?)?;
        let png = png(&icon).ok_or(io::ErrorKind::InvalidData)?;
        fs::create_dir_all(folder(library, index))?;
        axial_fs::write(&picture, png)?;
    }
    Ok(picture)
}

/// The picture of 256 pixels in an icon for macOS, which is a list of them: a name of four
/// bytes, the size with these eight bytes, and the content.
fn png(icon: &[u8]) -> Option<&[u8]> {
    let mut rest = icon.get(8..)?;
    loop {
        let size = u32::from_be_bytes(rest.get(4..8)?.try_into().ok()?) as usize;
        let content = rest.get(8..size)?;
        if rest.starts_with(b"ic08") {
            return Some(content);
        }
        rest = &rest[size..];
    }
}
