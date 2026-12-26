//! Forge for Minecraft 1.3 to 1.5 downloads some libraries at its first start, from servers
//! that are gone or slow. Axial installs them, and Play puts them where Forge looks first.

use super::forge_installer::{Jar, invalid};
use super::types::LoaderError;
use crate::files::Wanted;
use sha2::{Digest as _, Sha256};

const DECLARATION: &str = "cpw/mods/fml/relauncher/CoreFMLLibraries.class";
/// Below the library. The name of a file there is its hash and the name that Forge has for it.
const FOLDER: &str = "libraries/fml/";

struct Requirement {
    name: &'static str,
    sha1: &'static str,
    size: u64,
    url: &'static str,
}

const ARGO: Requirement = Requirement {
    name: "argo-2.25.jar",
    sha1: "bb672829fde76cb163004752b86b0484bd0a7f4b",
    size: 123_642,
    url: "https://maven.minecraftforge.net/net/sourceforge/argo/argo/2.25/argo-2.25.jar",
};
const GUAVA: Requirement = Requirement {
    name: "guava-12.0.1.jar",
    sha1: "b8e78b9af7bf45900e14c6f958486b6ca682195f",
    size: 1_795_932,
    url: "https://maven.minecraftforge.net/com/google/guava/guava/12.0.1/guava-12.0.1.jar",
};
const ASM: Requirement = Requirement {
    name: "asm-all-4.0.jar",
    sha1: "98308890597acb64047f7e896638e0d98753ae82",
    size: 212_767,
    url: "https://netbeans.osuosl.org/binaries/98308890597ACB64047F7E896638E0D98753AE82-asm-all-4.0.jar",
};
const BOUNCY_CASTLE: Requirement = Requirement {
    name: "bcprov-jdk15on-147.jar",
    sha1: "b6f5d9926b0afbde9f4dbe3db88c5247be7794bb",
    size: 1_997_327,
    url: "https://maven.minecraftforge.net/org/bouncycastle/bcprov-jdk15on/1.47/bcprov-jdk15on-1.47.jar",
};
const ARGO_3: Requirement = Requirement {
    name: "argo-small-3.2.jar",
    sha1: "58912ea2858d168c50781f956fa5b59f0f7c6b51",
    size: 91_333,
    url: "https://maven.minecraftforge.net/net/sourceforge/argo/argo/3.2-small/argo-3.2-small.jar",
};
const GUAVA_14: Requirement = Requirement {
    name: "guava-14.0-rc3.jar",
    sha1: "931ae21fa8014c3ce686aaa621eae565fefb1a6a",
    size: 2_189_140,
    url: "https://maven.minecraftforge.net/com/google/guava/guava/14.0-rc3/guava-14.0-rc3.jar",
};
const ASM_4_1: Requirement = Requirement {
    name: "asm-all-4.1.jar",
    sha1: "054986e962b88d8660ae4566475658469595ef58",
    size: 214_592,
    url: "https://maven.minecraftforge.net/org/ow2/asm/asm-all/4.1/asm-all-4.1.jar",
};
const BOUNCY_CASTLE_148: Requirement = Requirement {
    name: "bcprov-jdk15on-148.jar",
    sha1: "960dea7c9181ba0b17e8bab0c06a43f0a5f04e65",
    size: 2_318_161,
    url: "https://maven.minecraftforge.net/org/bouncycastle/bcprov-jdk15on/1.48/bcprov-jdk15on-1.48.jar",
};
const SCALA: Requirement = Requirement {
    name: "scala-library.jar",
    sha1: "458d046151ad179c85429ed7420ffb1eaf6ddf85",
    size: 7_114_640,
    url: "https://maven.minecraftforge.net/org/scala-lang/scala-library/2.10.0-custom/scala-library-2.10.0-custom.jar",
};
const NAMES_1_5: Requirement = Requirement {
    name: "deobfuscation_data_1.5.zip",
    sha1: "5f7c142d53776f16304c0bbe10542014abad6af8",
    size: 200_547,
    url: "https://web.archive.org/web/20200830040255if_/http://files.minecraftforge.net/fmllibs/deobfuscation_data_1.5.zip",
};
const NAMES_1_5_1: Requirement = Requirement {
    name: "deobfuscation_data_1.5.1.zip",
    sha1: "22e221a0d89516c1f721d6cab056a7e37471d0a6",
    size: 200_886,
    url: "https://web.archive.org/web/20200830040255if_/http://files.minecraftforge.net/fmllibs/deobfuscation_data_1.5.1.zip",
};

const NAMES_1_5_2: Requirement = Requirement {
    name: "deobfuscation_data_1.5.2.zip",
    sha1: "446e55cd986582c70fcf12cb27bc00114c5adfd9",
    size: 201_404,
    url: "https://web.archive.org/web/20200830040255if_/http://files.minecraftforge.net/fmllibs/deobfuscation_data_1.5.2.zip",
};

impl Requirement {
    fn wanted(&self) -> Wanted {
        Wanted {
            path: format!("{FOLDER}{}-{}", self.sha1, self.name),
            url: self.url.to_owned(),
            sha1: Some(self.sha1.to_owned()),
            size: Some(self.size),
            ..Wanted::default()
        }
    }
}

/// The installer for 1.5.2 brings every library except for the names.
pub(super) fn not_in_installer(minecraft_version: &str) -> Option<Wanted> {
    (minecraft_version == "1.5.2").then(|| NAMES_1_5_2.wanted())
}

/// What a class of Forge asks for. The class of 1.5 completes one name with the version.
fn declared(sha256: &str, minecraft_version: &str) -> Option<&'static [Requirement]> {
    match (sha256, minecraft_version) {
        // 1.3.2 to 1.4.4
        ("2f78252955f37f94119358b18898511975873355f2e549de3ad3fe6fb0020404", _) => {
            Some(&[ARGO, GUAVA, ASM])
        }
        // 1.4.5 to 1.4.7
        ("dbccc9ce173f5db2f24cbb566d39fd9b784be8710d6bc791087efe22bf967b4a", _) => {
            Some(&[ARGO, GUAVA, ASM, BOUNCY_CASTLE])
        }
        ("7d004dc38a785ed477f3c60c9f4538867d799bbba35f41c806ae5138b7a7c0c0", "1.5") => Some(&[
            ARGO_3,
            GUAVA_14,
            ASM_4_1,
            BOUNCY_CASTLE_148,
            NAMES_1_5,
            SCALA,
        ]),
        ("7d004dc38a785ed477f3c60c9f4538867d799bbba35f41c806ae5138b7a7c0c0", "1.5.1") => Some(&[
            ARGO_3,
            GUAVA_14,
            ASM_4_1,
            BOUNCY_CASTLE_148,
            NAMES_1_5_1,
            SCALA,
        ]),
        _ => None,
    }
}

/// The libraries that this archive of Forge wants to download.
pub(super) fn wanted(minecraft_version: &str, archive: &[u8]) -> Result<Vec<Wanted>, LoaderError> {
    let Some(class) = Jar::open(archive)?.read(DECLARATION)? else {
        return Ok(Vec::new());
    };
    let class = hex::encode(Sha256::digest(class));
    let libraries = declared(&class, minecraft_version);
    let libraries = libraries.ok_or_else(|| invalid("this Forge needs unknown libraries"))?;
    Ok(libraries.iter().map(Requirement::wanted).collect())
}

/// The name that Forge has for this file of the library, if it asks for it.
pub fn name_for_forge(path: &str) -> Option<&str> {
    let (_hash, name) = path.strip_prefix(FOLDER)?.split_once('-')?;
    Some(name)
}

#[cfg(test)]
mod tests {
    use super::*;
    use base64::Engine as _;
    use std::io::{Cursor, Write};

    fn jar(name: &str, bytes: &[u8]) -> Vec<u8> {
        let mut writer = zip::ZipWriter::new(Cursor::new(Vec::new()));
        let options = zip::write::SimpleFileOptions::default();
        writer.start_file(name, options).unwrap();
        writer.write_all(bytes).unwrap();
        writer.finish().unwrap().into_inner()
    }

    #[test]
    fn the_class_of_each_forge_names_its_libraries() {
        for (minecraft, class, names) in [
            (
                "1.3.2",
                include_str!("../../tests/fixtures/fml-libraries-1.3.base64"),
                &["argo-2.25.jar", "guava-12.0.1.jar", "asm-all-4.0.jar"][..],
            ),
            (
                "1.4.7",
                include_str!("../../tests/fixtures/fml-libraries.base64"),
                &[
                    "argo-2.25.jar",
                    "guava-12.0.1.jar",
                    "asm-all-4.0.jar",
                    "bcprov-jdk15on-147.jar",
                ],
            ),
            (
                "1.5.1",
                include_str!("../../tests/fixtures/fml-libraries-1.5.base64"),
                &[
                    "argo-small-3.2.jar",
                    "guava-14.0-rc3.jar",
                    "asm-all-4.1.jar",
                    "bcprov-jdk15on-148.jar",
                    "deobfuscation_data_1.5.1.zip",
                    "scala-library.jar",
                ],
            ),
        ] {
            let class = base64::engine::general_purpose::STANDARD
                .decode(class.trim())
                .unwrap();
            let found = wanted(minecraft, &jar(DECLARATION, &class)).unwrap();
            let found = found
                .iter()
                .map(|library| name_for_forge(&library.path).unwrap());
            assert_eq!(found.collect::<Vec<_>>(), names);
            // An unknown Forge would only fail when it starts.
            assert!(wanted(minecraft, &jar(DECLARATION, &class[1..])).is_err());
        }
        assert!(
            wanted("1.2.5", &jar("old/Forge.class", b""))
                .unwrap()
                .is_empty()
        );
    }
}
