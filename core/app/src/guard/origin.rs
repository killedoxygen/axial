//! Where a file comes from. Browsers note it next to what they download, and copies keep it.

use regex::Regex;
use std::{path::Path, sync::LazyLock};

const NOTE: &str = if cfg!(windows) {
    r"HostUrl=https?://([\w.-]+)"
} else {
    r"https?://([\w.-]+)"
};

/// The site that this file was downloaded from.
pub(crate) fn site_of(file: &Path) -> Option<String> {
    static SITE: LazyLock<Regex> = LazyLock::new(|| Regex::new(NOTE).unwrap());
    let note = note(file)?;
    Some(SITE.captures(&String::from_utf8_lossy(&note))?[1].to_lowercase())
}

#[cfg(windows)]
fn note(file: &Path) -> Option<Vec<u8>> {
    let mut stream = file.as_os_str().to_owned();
    stream.push(":Zone.Identifier");
    std::fs::read(stream).ok()
}

#[cfg(unix)]
fn note(file: &Path) -> Option<Vec<u8>> {
    const NAME: &str = if cfg!(target_os = "macos") {
        "com.apple.metadata:kMDItemWhereFroms"
    } else {
        "user.xdg.origin.url"
    };
    let mut note = vec![0; 1 << 14];
    let size = rustix::fs::getxattr(file, NAME, &mut note).ok()?;
    note.truncate(size);
    Some(note)
}

#[cfg(all(test, any(windows, target_os = "macos")))]
mod tests {
    use super::*;

    #[test]
    fn a_download_names_its_site() {
        let temp = tempfile::tempdir().unwrap();
        let file = temp.path().join("a.jar");
        std::fs::write(&file, b"a").unwrap();
        assert_eq!(site_of(&file), None);
        #[cfg(windows)]
        std::fs::write(
            temp.path().join("a.jar:Zone.Identifier"),
            "[ZoneTransfer]\r\nZoneId=3\r\nReferrerUrl=https://discord.com/\r\nHostUrl=https://CDN.discordapp.com/a.jar\r\n",
        )
        .unwrap();
        #[cfg(unix)]
        rustix::fs::setxattr(
            &file,
            "com.apple.metadata:kMDItemWhereFroms",
            b"bplist00\xa2\x01\x02_\x10\x21https://CDN.discordapp.com/a.jar_\x10\x14https://discord.com/",
            rustix::fs::XattrFlags::empty(),
        )
        .unwrap();
        assert_eq!(site_of(&file).unwrap(), "cdn.discordapp.com");
    }
}
