//! The screenshots of an instance.

use super::{InstanceFileInfo, ResourceError};
use crate::files::PortableName;
use serde::Deserialize;
use std::path::Path;

pub(super) const FOLDER: &str = "screenshots";
/// Screenshots are served as they are.
pub const SCREENSHOT_FILE_MAX_BYTES: u64 = 32 * 1024 * 1024;

#[derive(Debug, Deserialize)]
pub struct RenameScreenshotRequest {
    pub name: String,
}

/// An adapter must send `content_type` and `X-Content-Type-Options: nosniff`.
#[derive(Debug)]
pub struct ScreenshotMedia {
    pub bytes: Vec<u8>,
    pub content_type: &'static str,
}

fn content_type_for_valid_name(name: &str) -> Option<&'static str> {
    let extension = name.rsplit_once('.')?.1;
    if extension.eq_ignore_ascii_case("png") {
        Some("image/png")
    } else if extension.eq_ignore_ascii_case("jpg") || extension.eq_ignore_ascii_case("jpeg") {
        Some("image/jpeg")
    } else if extension.eq_ignore_ascii_case("webp") {
        Some("image/webp")
    } else {
        None
    }
}

pub(crate) fn screenshot_name(name: &str) -> Result<PortableName, ResourceError> {
    let name = PortableName::new_exact(name).map_err(|_| ResourceError::InvalidName)?;
    content_type_for_valid_name(name.as_str()).ok_or(ResourceError::InvalidName)?;
    Ok(name)
}

pub(crate) fn list_screenshots(game: &Path) -> Result<Vec<InstanceFileInfo>, ResourceError> {
    super::files(game, FOLDER, screenshot_name)
}

pub(crate) fn screenshot_media(game: &Path, name: &str) -> Result<ScreenshotMedia, ResourceError> {
    let name = screenshot_name(name)?;
    let file = axial_fs::inside(game, &format!("{FOLDER}/{}", name.as_str()))?;
    Ok(ScreenshotMedia {
        bytes: axial_fs::read(&file, SCREENSHOT_FILE_MAX_BYTES)?,
        content_type: content_type_for_valid_name(name.as_str()).expect("validated suffix"),
    })
}

pub(crate) fn validate_rename(
    from: &str,
    to: &str,
) -> Result<(PortableName, PortableName), ResourceError> {
    let from = screenshot_name(from)?;
    let to = screenshot_name(to)?;
    if content_type_for_valid_name(from.as_str()) != content_type_for_valid_name(to.as_str()) {
        return Err(ResourceError::InvalidName);
    }
    Ok((from, to))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn supported_extensions_keep_the_existing_image_content_types() {
        for (name, mime) in [
            ("shot.png", "image/png"),
            ("shot.PNG", "image/png"),
            ("shot.JPG", "image/jpeg"),
            ("shot.jpeg", "image/jpeg"),
            ("shot.webp", "image/webp"),
        ] {
            assert_eq!(content_type_for_valid_name(name), Some(mime));
        }
        for name in ["shot.gif", "notes.txt", "png", "shot.png.exe"] {
            assert_eq!(content_type_for_valid_name(name), None);
        }
    }
}
