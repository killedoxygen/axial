//! Starts a new instance with the shader pack it was set up with. Iris leaves
//! an installed pack off until its own settings name one.

use super::{
    create::InstanceService,
    model::{InstanceError, InstanceResult},
};
use crate::{
    content::{install::PlannedFile, model::ContentKind},
    files::{PortableName, ScopedDirectory},
};

const IRIS: &str = "modrinth:YL57xq9U";

/// Settings the player already has win, and a pack that stays off is still
/// installed, so only an unresolved file effect can stop the setup.
pub(super) fn start_with_pack(
    service: &InstanceService,
    instance: &ScopedDirectory,
    artifacts: &[PlannedFile],
) -> InstanceResult<()> {
    let Some(settings) = settings(artifacts) else {
        return Ok(());
    };
    let name = |name| PortableName::new_exact(name).expect("fixed portable name");
    let file = name("iris.properties");
    let Ok(config) = instance.open_directory(&name("config")) else {
        return Ok(());
    };
    match config.open_file(&file) {
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
        _ => return Ok(()),
    }
    match super::copy::write_file(service, &config, &file, settings.as_bytes()) {
        Err(InstanceError::SettlementRequired) => Err(InstanceError::SettlementRequired),
        _ => Ok(()),
    }
}

/// Nothing to say without Iris, or when several packs leave the choice open.
fn settings(artifacts: &[PlannedFile]) -> Option<String> {
    let mut packs = artifacts
        .iter()
        .filter(|file| file.kind == ContentKind::ShaderPack);
    let (Some(pack), None) = (packs.next(), packs.next()) else {
        return None;
    };
    artifacts
        .iter()
        .any(|file| file.canonical_id.as_str() == IRIS)
        .then(|| {
            format!(
                "enableShaders=true\nshaderPack={}\n",
                properties_value(&pack.file.filename)
            )
        })
}

/// Java properties are Latin-1, with a backslash as the escape character.
fn properties_value(value: &str) -> String {
    let mut escaped = String::with_capacity(value.len());
    for unit in value.encode_utf16() {
        match unit {
            0x5c => escaped.push_str("\\\\"),
            0x20..=0x7e => escaped.push(char::from(unit as u8)),
            _ => escaped.push_str(&format!("\\u{unit:04x}")),
        }
    }
    escaped
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::content::model::{CanonicalId, FileRef, ProviderId};

    fn artifact(project: &str, kind: ContentKind, filename: &str) -> PlannedFile {
        PlannedFile::new(
            CanonicalId::for_project(ProviderId::Modrinth, project),
            ProviderId::Modrinth,
            project.into(),
            "version".into(),
            kind,
            FileRef {
                url: format!("https://cdn.modrinth.com/{project}"),
                filename: filename.into(),
                sha1: None,
                sha512: Some("a".repeat(128)),
                size: Some(1),
                primary: true,
            },
            Vec::new(),
            None,
        )
        .unwrap()
    }

    #[test]
    fn only_iris_with_one_pack_has_settings() {
        let iris = artifact("YL57xq9U", ContentKind::Mod, "iris.jar");
        let pack = |name| artifact(name, ContentKind::ShaderPack, &format!("{name}.zip"));
        assert_eq!(
            settings(&[iris.clone(), pack("light")]).as_deref(),
            Some("enableShaders=true\nshaderPack=light.zip\n")
        );
        assert_eq!(settings(&[pack("light")]), None);
        assert_eq!(settings(std::slice::from_ref(&iris)), None);
        assert_eq!(settings(&[iris, pack("light"), pack("dark")]), None);
        assert_eq!(
            properties_value("Lumière 光.zip"),
            "Lumi\\u00e8re \\u5149.zip"
        );
    }

    #[tokio::test]
    async fn a_new_instance_starts_with_its_pack_but_keeps_settings_it_already_has() {
        use super::super::create::tests::{create, fixture, payload_path};
        let (_root, service) = fixture();
        let id = create(&service, "Shaders").await.id;
        let admitted = service.directories().admit(&id).unwrap();
        let written = payload_path(&service, &id).join("config/iris.properties");
        let artifacts = [
            artifact("YL57xq9U", ContentKind::Mod, "iris.jar"),
            artifact("light", ContentKind::ShaderPack, "light.zip"),
        ];
        start_with_pack(&service, admitted.game_directory(), &artifacts).unwrap();
        assert_eq!(
            std::fs::read_to_string(&written).unwrap(),
            "enableShaders=true\nshaderPack=light.zip\n"
        );
        std::fs::write(&written, "enableShaders=false\n").unwrap();
        start_with_pack(&service, admitted.game_directory(), &artifacts).unwrap();
        assert_eq!(
            std::fs::read_to_string(&written).unwrap(),
            "enableShaders=false\n"
        );
        assert!(!service.has_unsettled_effects());
    }
}
