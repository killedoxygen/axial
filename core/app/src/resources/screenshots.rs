//! The screenshots of an instance.

use super::ResourceError;
use crate::files::PortableName;
use serde::{Deserialize, Serialize};
use std::path::Path;
use ts_rs::TS;

pub(super) const FOLDER: &str = "screenshots";
/// Original screenshot bytes are served without decoding or recompression.
pub const SCREENSHOT_FILE_MAX_BYTES: u64 = 32 * 1024 * 1024;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, TS)]
pub struct InstanceScreenshotInfo {
    pub name: String,
    pub size: u64,
    /// RFC 3339 UTC, or an empty string when the filesystem has no timestamp.
    pub modified_at: String,
}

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

pub(crate) fn list_screenshots(game: &Path) -> Result<Vec<InstanceScreenshotInfo>, ResourceError> {
    let files = super::files(game, FOLDER, screenshot_name)?;
    let files = files.into_iter().map(|file| InstanceScreenshotInfo {
        name: file.name,
        size: file.size,
        modified_at: file.modified_at,
    });
    Ok(files.collect())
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

    #[test]
    fn inventory_preserves_existing_wire_fields_and_timestamp_format() {
        let row = InstanceScreenshotInfo {
            name: "castle.png".into(),
            size: 124,
            modified_at: "2026-05-31T12:00:00+00:00".into(),
        };
        assert_eq!(
            serde_json::to_value(row).unwrap(),
            serde_json::json!({
                "name": "castle.png", "size": 124,
                "modified_at": "2026-05-31T12:00:00+00:00"
            })
        );
    }
}
