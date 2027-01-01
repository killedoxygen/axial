//! macOS takes the name and the icon from the bundle around a program. Java has none, so a
//! folder with both stands in for it. Nothing in it runs.

use super::{ValidatedLaunchCommand, folder, icon};
use objc2::AllocAnyThread;
use objc2_app_kit::{NSImage, NSWorkspace, NSWorkspaceIconCreationOptions};
use objc2_foundation::NSString;
use std::{
    fs, io,
    path::{Path, PathBuf},
};
use tokio::process::Command;

/// Java's own windows would put its logo over the icon of the folder if this named none.
const INFO: &[u8] = br#"<?xml version="1.0" encoding="UTF-8"?>
<plist version="1.0">
<dict>
    <key>CFBundleIdentifier</key>
    <string>com.killedoxygen.axial.game</string>
    <key>CFBundleName</key>
    <string>Minecraft</string>
    <key>CFBundleIconFile</key>
    <string>Icon</string>
</dict>
</plist>
"#;

pub(super) fn introduce(game: &ValidatedLaunchCommand, command: &mut Command) -> io::Result<()> {
    // Java's own windows, up to 1.12.2, would use the name of the main class.
    command.arg("-Xdock:name=Minecraft");
    let bundle = bundle(&game.library_dir, &game.installed.version().asset_index.id)?;
    // macOS looks for the bundle around this path instead of the program's own.
    command.env("CFProcessPath", bundle.join("Contents/MacOS/java"));
    Ok(())
}

fn bundle(library: &Path, index: &str) -> io::Result<PathBuf> {
    let bundle = folder(library, index).join("Minecraft");
    let info = bundle.join("Contents/Info.plist");
    if !info.exists() {
        let icon = icon(library, index)?;
        fs::create_dir_all(bundle.join("Contents"))?;
        set_icon(&bundle, &icon)?;
        // Comes last, because it says that the rest is there.
        axial_fs::write(&info, INFO)?;
    }
    Ok(bundle)
}

/// As Finder's Get Info does. macOS shows an app without a program in it as broken, but not a
/// folder with an icon.
fn set_icon(folder: &Path, icon: &Path) -> io::Result<()> {
    let text = |path: &Path| NSString::from_str(&path.to_string_lossy());
    let icon = NSImage::initWithContentsOfFile(NSImage::alloc(), &text(icon));
    let is_set = NSWorkspace::sharedWorkspace().setIcon_forFile_options(
        icon.as_deref(),
        &text(folder),
        NSWorkspaceIconCreationOptions::empty(),
    );
    if icon.is_some() && is_set {
        Ok(())
    } else {
        Err(io::ErrorKind::InvalidData.into())
    }
}
