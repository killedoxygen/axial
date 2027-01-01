//! The game of an instance is one installed version: a version of Minecraft, alone or with one
//! build of a loader. A change to another game leaves everything else of the instance alone.

use super::{
    directory,
    model::{Instance, InstanceError, InstanceId, InstanceResult},
    setup::SetupService,
};
use crate::{
    content::{
        compatibility,
        install::MutationError,
        model::CanonicalId,
        packs::ModpackFilesPlan,
        resolve::{ResolutionSelection, TargetedPlan, validated_target},
        shaders::{self, ShaderLoader, ShaderSupport},
    },
    install::model::{InstallItem, InstallLoaderItem, InstallQueueRequest},
    storage::rusqlite::Transaction,
    tasks::CancellationToken,
};
use axial_minecraft::loaders::{self, LoaderComponentId};
use serde::{Deserialize, Serialize};
use ts_rs::TS;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, TS)]
pub struct Game {
    pub version_id: String,
    pub loader_key: String,
    pub minecraft_version: String,
}

impl Game {
    pub fn of(instance: &Instance) -> Self {
        Self {
            version_id: instance.version_id.clone(),
            loader_key: instance.loader_key.clone(),
            minecraft_version: instance.minecraft_version.clone(),
        }
    }

    /// The id of an installed version says everything about it.
    pub fn named(version_id: &str) -> Self {
        let found = loaders::api::decode_installed_version_id(version_id).ok();
        Self {
            version_id: version_id.to_owned(),
            loader_key: found
                .as_ref()
                .map_or("vanilla", |found| found.component_id().short_key())
                .to_owned(),
            minecraft_version: found
                .as_ref()
                .map_or(version_id, |found| found.minecraft_version())
                .to_owned(),
        }
    }

    pub(crate) fn with_loader(
        component: LoaderComponentId,
        minecraft: &str,
        loader_version: &str,
    ) -> Option<Self> {
        let version = loaders::installed_version_id_for(component, minecraft, loader_version);
        Some(Self::named(&version.ok()?))
    }

    pub fn has_loader(&self) -> bool {
        self.loader_key != "vanilla"
    }

    /// What Axial offers so far: a plain game gets a loader.
    pub(crate) fn can_become(&self, next: &Self) -> bool {
        self == next
            || (!self.has_loader()
                && next.has_loader()
                && self.minecraft_version == next.minecraft_version)
    }

    /// What installs this game.
    pub(crate) fn install_item(&self) -> InstallItem {
        let loader = loaders::api::decode_installed_version_id(&self.version_id)
            .ok()
            .map(|found| InstallLoaderItem {
                component_id: found.component_id(),
                build_id: loaders::build_id_for(
                    found.component_id(),
                    found.minecraft_version(),
                    found.loader_version(),
                ),
                minecraft_version: found.minecraft_version().to_owned(),
                loader_version: found.loader_version().to_owned(),
            });
        InstallItem {
            version_id: self.version_id.clone(),
            loader,
            content: None,
        }
    }

    pub(crate) fn install_request(&self) -> InstallQueueRequest {
        match self.install_item().loader {
            Some(loader) => InstallQueueRequest::Loader {
                component_id: loader.component_id,
                build_id: loader.build_id,
            },
            None => InstallQueueRequest::Vanilla {
                version_id: self.version_id.clone(),
            },
        }
    }
}

/// Is written down with the files that need the new game, and carried out with the last of
/// them. So after an exit the instance has either both or neither.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub(crate) struct GameChange {
    from: String,
    to: String,
}

impl GameChange {
    /// `None` if the instance has this game already.
    pub(crate) fn of(instance: &Instance, game: &Game) -> Option<Self> {
        (instance.version_id != game.version_id).then(|| Self {
            from: instance.version_id.clone(),
            to: game.version_id.clone(),
        })
    }

    /// The caller holds the instance, and its transaction ends the change of the files.
    pub(crate) fn carry_out(&self, tx: &Transaction<'_>, id: &InstanceId) -> InstanceResult<()> {
        let mut record = directory::get_in(tx, id)?;
        if record.instance.version_id != self.from {
            return Err(InstanceError::Conflict);
        }
        let game = Game::named(&self.to);
        record.instance.version_id = game.version_id;
        record.instance.loader_key = game.loader_key;
        record.instance.minecraft_version = game.minecraft_version;
        directory::advance(&mut record)?;
        directory::write(tx, &record)
    }
}

impl SetupService {
    /// What these selections bring into an instance, and the game that it gets with them if
    /// its own can't run them.
    pub async fn plan_content(
        &self,
        id: &InstanceId,
        selections: &[ResolutionSelection],
    ) -> Result<(TargetedPlan, Option<Game>), MutationError> {
        let (content, mutations) = self.content.as_ref().ok_or(MutationError::Unavailable)?;
        match mutations.plan(content, id, selections).await {
            Err(MutationError::NeedsLoader(_)) => {}
            planned => return Ok((planned?, None)),
        }
        // What is on its way already decides for everything that the player adds meanwhile.
        let game = match self.installs.coming_game(id) {
            Some(game) => game,
            None => self.loader_for(id, selections).await?,
        };
        let mutations = mutations.as_ref().clone().with_game(game.clone());
        Ok((mutations.plan(content, id, selections).await?, Some(game)))
    }

    pub async fn pack_files(
        &self,
        id: &InstanceId,
        pack: &CanonicalId,
        version_id: Option<&str>,
    ) -> Result<ModpackFilesPlan, MutationError> {
        let (content, mutations) = self.content.as_ref().ok_or(MutationError::Unavailable)?;
        let mut mutations = mutations.as_ref().clone();
        if let Some(game) = self.installs.coming_game(id) {
            mutations = mutations.with_game(game);
        }
        mutations.pack_files(content, id, pack, version_id).await
    }

    /// What the shader packs of an instance need to show.
    pub async fn shaders(&self, id: &InstanceId) -> Result<ShaderSupport, MutationError> {
        let (content, mutations) = self.content.as_ref().ok_or(MutationError::Unavailable)?;
        if let Some(support) = mutations.shaders(id)? {
            return Ok(support);
        }
        let record = self.instances.registry().get_live(id);
        let record = record.map_err(|_| MutationError::Unavailable)?;
        let game = Game::of(&record.instance);
        let game = self.installs.coming_game(id).unwrap_or(game);
        let needs = |loader: &ShaderLoader, loader_key| ShaderSupport::Needs {
            canonical_id: loader.selection().canonical_id,
            title: loader.title.into(),
            loader_key,
        };
        if game.has_loader() {
            let target = validated_target(&game.loader_key, &game.minecraft_version)
                .map_err(|_| MutationError::Changed)?;
            let loader = shaders::for_game(content, &target).await?;
            return Ok(loader.map_or(ShaderSupport::Missing, |loader| needs(loader, None)));
        }
        for loader in &shaders::OFFERED {
            match self.loader_for(id, &[loader.selection()]).await {
                Ok(game) => return Ok(needs(loader, Some(game.loader_key))),
                Err(MutationError::NeedsLoader(_)) => {}
                Err(error) => return Err(error),
            }
        }
        Ok(ShaderSupport::Missing)
    }

    /// The loader for content in a plain instance: the one with which most of it works, and
    /// among equals the usual one. New instances for the same content get the same one.
    async fn loader_for(
        &self,
        id: &InstanceId,
        selections: &[ResolutionSelection],
    ) -> Result<Game, MutationError> {
        let (content, _) = self.content.as_ref().ok_or(MutationError::Unavailable)?;
        let record = self.instances.registry().get_live(id);
        let record = record.map_err(|_| MutationError::Unavailable)?;
        let minecraft = &record.instance.minecraft_version;
        let loaders = compatibility::loaders_for(content, selections, minecraft).await?;
        let pin = self.instances.directories().library().admit();
        let pin = pin.map_err(|_| MutationError::Unavailable)?;
        let library = pin
            .read_projection()
            .map_err(|_| MutationError::Unavailable)?;
        let cancel = CancellationToken::new();
        for loader in loaders {
            let build = self
                .offered_build(&library, loader, minecraft, |_| true, &cancel)
                .await
                .map_err(|_| MutationError::Download)?;
            if let Some(build) = build {
                return Ok(Game::named(&build.version_id));
            }
        }
        Err(MutationError::NeedsLoader(minecraft.clone()))
    }
}
