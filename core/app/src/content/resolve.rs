//! Finds the versions that fit together for what the player chose, with
//! everything they need.

use super::catalog::{ContentError, ContentService, MAX_BULK_IDS};
use super::install::{PlannedFile, validate_planned_artifact};
use super::model::{
    CanonicalId, ContentDependency, ContentKind, ContentVersion, DependencyKind, FileRef,
    LoaderGameFilter, ProjectMetadata, ProviderId, ReleaseChannel, VersionIdentity,
};
use super::provenance::{ContentManifest, LiveManagedContent, ManifestEntry, listed};
use serde::{Deserialize, Serialize};
use ts_rs::TS;

/// An exact version that turns up late starts the search again with it.
const MAX_PASSES: usize = 34;
use futures_util::{StreamExt, TryStreamExt, future::join_all, stream};
use std::cmp::Ordering;
use std::collections::{BTreeSet, HashMap, HashSet, VecDeque};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, TS)]
#[serde(rename_all = "snake_case")]
pub enum ResolutionReason {
    Selected,
    Dependency,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, TS)]
#[serde(rename_all = "snake_case")]
pub enum ResolutionConflictKind {
    Unavailable,
    Incompatible,
    /// A file that Axial did not install is in the way.
    ExistingFile,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ResolutionConflictReason {
    NoCompatibleVersion,
    RequiredDependencyUnidentified,
    StabilizationFailed,
    ExactVersionConflict {
        needed_by: Vec<String>,
    },
    SelectedIncompatibility {
        other_project_id: String,
    },
    InstalledIncompatibility {
        installed_project_id: String,
        installed_title: Option<String>,
    },
}

impl ResolutionConflictReason {
    pub fn kind(&self) -> ResolutionConflictKind {
        match self {
            Self::SelectedIncompatibility { .. } | Self::InstalledIncompatibility { .. } => {
                ResolutionConflictKind::Incompatible
            }
            Self::NoCompatibleVersion
            | Self::RequiredDependencyUnidentified
            | Self::StabilizationFailed
            | Self::ExactVersionConflict { .. } => ResolutionConflictKind::Unavailable,
        }
    }

    /// What the player reads beside the title of the content.
    pub fn detail(&self) -> String {
        match self {
            Self::NoCompatibleVersion => {
                "There is no version for this loader and Minecraft version.".into()
            }
            Self::RequiredDependencyUnidentified => {
                "It needs something that could not be identified.".into()
            }
            Self::StabilizationFailed => "What it needs contradicts itself.".into(),
            Self::ExactVersionConflict { needed_by } => match needed_by.as_slice() {
                [] => "Different versions of it are needed.".into(),
                [one] => format!("{one} needs another version of it."),
                many => {
                    let many = listed(&many.iter().map(String::as_str).collect::<Vec<_>>());
                    format!("{many} need different versions of it.")
                }
            },
            Self::SelectedIncompatibility { .. } => {
                "It can't be used with other content you chose.".into()
            }
            Self::InstalledIncompatibility {
                installed_title, ..
            } => format!(
                "It can't be used with {}, which is in this instance.",
                installed_title.as_deref().unwrap_or("other content")
            ),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ResolutionConflict {
    pub canonical_id: Option<CanonicalId>,
    /// The title as the provider gives it, unchecked.
    pub subject_title: Option<String>,
    pub reason: ResolutionConflictReason,
}

impl ResolutionConflict {
    pub fn kind(&self) -> ResolutionConflictKind {
        self.reason.kind()
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ResolutionTarget {
    pub loader: String,
    pub game_version: String,
    pub supports_mods: bool,
}

impl ResolutionTarget {
    /// The provider's filter for this kind. Resource packs and shaders are not
    /// tagged with the mod loader.
    pub fn filter_for(&self, kind: ContentKind) -> LoaderGameFilter {
        LoaderGameFilter {
            loader: (kind.filters_by_loader() && self.supports_mods).then(|| self.loader.clone()),
            game_version: Some(self.game_version.clone()).filter(|value| !value.is_empty()),
        }
    }

    /// Whether the files themselves say what mods need from each other, and an
    /// install checks it. Without that, only what a provider names is known.
    pub(super) fn checks_mods(&self) -> bool {
        self.loader == "fabric"
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(deny_unknown_fields)]
pub struct ResolutionSelection {
    pub canonical_id: String,
    pub kind: ContentKind,
    #[ts(optional = nullable)]
    pub version_id: Option<String>,
}

#[derive(Debug, thiserror::Error)]
pub enum ResolutionError {
    #[error("no content selected")]
    NoSelection,
    #[error("the selected content type changed")]
    SelectedKindChanged,
    #[error("the same content was selected more than once")]
    DuplicateSelection,
    #[error("a modpack cannot be added to an instance")]
    ModpackRequiresInstance,
    #[error("the target does not support mods")]
    ModLoaderRequired,
    #[error("an installed exact dependency could not be identified")]
    InstalledDependencyUnidentified,
    #[error(transparent)]
    Provider(#[from] ContentError),
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ResolvedContentItem {
    pub canonical_id: CanonicalId,
    pub provider: ProviderId,
    pub project_id: String,
    pub kind: ContentKind,
    pub version_id: String,
    pub version_number: String,
    pub title: String,
    pub file: FileRef,
    pub dependencies: Vec<ContentDependency>,
    pub reason: ResolutionReason,
    pub already_installed: bool,
    pub update: bool,
}

impl ResolvedContentItem {
    pub fn to_planned(&self) -> Result<PlannedFile, ContentError> {
        PlannedFile::new(
            self.canonical_id.clone(),
            self.provider,
            self.project_id.clone(),
            self.version_id.clone(),
            self.kind,
            self.file.clone(),
            self.dependencies.clone(),
            Some(self.title.clone()),
        )
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ContentResolution {
    pub items: Vec<ResolvedContentItem>,
    pub conflicts: Vec<ResolutionConflict>,
}

impl ContentResolution {
    /// The files to download: not the ones that are installed in this version.
    pub fn to_install(&self) -> Result<Vec<PlannedFile>, ContentError> {
        self.items
            .iter()
            .filter(|item| !item.already_installed || item.update)
            .map(ResolvedContentItem::to_planned)
            .collect()
    }
}

/// Why new content cannot come, and which content that is.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Refused {
    pub reason: String,
    pub content: Vec<CanonicalId>,
}

impl ContentResolution {
    /// What the provider's records already rule out.
    pub(super) fn refused(&self, allow_incompatible: bool) -> Vec<Refused> {
        self.conflicts
            .iter()
            .filter(|conflict| {
                !allow_incompatible || conflict.kind() == ResolutionConflictKind::Unavailable
            })
            .map(|conflict| {
                let detail = conflict.reason.detail();
                Refused {
                    reason: match &conflict.subject_title {
                        Some(title) => format!("{title}: {detail}"),
                        None => detail,
                    },
                    content: conflict.canonical_id.iter().cloned().collect(),
                }
            })
            .collect()
    }

    /// The refused content together with everything that needs it. `is_missed`
    /// tells whether the version that stays in its place is not enough.
    pub(super) fn left_out(
        &self,
        refused: &[Refused],
        is_missed: impl Fn(&CanonicalId) -> bool,
    ) -> HashSet<CanonicalId> {
        let mut out: HashSet<CanonicalId> = refused
            .iter()
            .flat_map(|refused| refused.content.iter().cloned())
            .collect();
        loop {
            let needs = |dependency: &ContentDependency| {
                dependency.kind == DependencyKind::Required
                    && dependency.project_id.as_deref().is_some_and(|project| {
                        let needed = CanonicalId::for_project(ProviderId::Modrinth, project);
                        out.contains(&needed) && is_missed(&needed)
                    })
            };
            let more: Vec<_> = self
                .items
                .iter()
                .filter(|item| !out.contains(&item.canonical_id))
                .filter(|item| item.dependencies.iter().any(needs))
                .map(|item| item.canonical_id.clone())
                .collect();
            if more.is_empty() {
                return out;
            }
            out.extend(more);
        }
    }
}

/// What is installed, as it was when the plan was made.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ContentPlanState {
    instance_id: crate::instances::model::InstanceId,
    instance_revision: u64,
    target: ResolutionTarget,
    fingerprint: [u8; 32],
}

#[derive(Debug, thiserror::Error)]
pub enum PlanValidationError {
    #[error("the instance content target is incomplete or unavailable")]
    InvalidTarget,
    #[error("the content plan expired; review a fresh plan")]
    Expired,
    #[error("the instance or its content changed; review a fresh plan")]
    TargetChanged,
    #[error("the content plan has unavailable dependencies")]
    Unavailable,
    #[error("the content plan requires an explicit incompatibility decision")]
    IncompatibilityDecisionRequired,
    #[error(transparent)]
    Content(#[from] ContentError),
}

impl ContentPlanState {
    pub fn from_instance(
        record: &crate::instances::model::InstanceRecord,
        game: &crate::instances::game::Game,
        manifest: &ContentManifest,
        live: &LiveManagedContent,
    ) -> Result<Self, PlanValidationError> {
        use sha2::{Digest, Sha256};
        let instance = &record.instance;
        let target = validated_target(&game.loader_key, &game.minecraft_version)?;
        let live_entries: Vec<bool> = manifest
            .entries()
            .iter()
            .map(|entry| live.contains(entry))
            .collect();
        let encoded =
            serde_json::to_vec(&(manifest, live_entries, &instance.id)).map_err(|_| {
                ContentError::Invalid("content preconditions could not be represented".into())
            })?;
        Ok(Self {
            instance_id: instance.id.clone(),
            instance_revision: instance.revision,
            target,
            fingerprint: Sha256::digest(encoded).into(),
        })
    }

    pub fn target(&self) -> &ResolutionTarget {
        &self.target
    }
    pub fn instance_id(&self) -> &crate::instances::model::InstanceId {
        &self.instance_id
    }
}

/// A file of the player at a planned destination. It is looked for again before
/// anything is written.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ExistingFile {
    pub canonical_id: CanonicalId,
    /// From the instance folder, for example `mods/sodium.jar`.
    pub path: String,
    /// It has the planned bytes, so it can be kept.
    pub identical: bool,
}

/// A finished plan. It has no deserializer, so a client can't hand in one of
/// its own.
pub struct TargetedPlan {
    state: ContentPlanState,
    resolution: ContentResolution,
    expires_at: std::time::Instant,
    existing_files: Vec<ExistingFile>,
}

impl TargetedPlan {
    pub async fn resolve(
        service: &ContentService,
        state: ContentPlanState,
        selections: &[ResolutionSelection],
        staying: &HashSet<CanonicalId>,
        manifest: &ContentManifest,
        live: &LiveManagedContent,
    ) -> Result<Self, ResolutionError> {
        // Counts from before the requests, so a slow provider can't extend it.
        let expires_at = std::time::Instant::now() + std::time::Duration::from_secs(300);
        let target = state.target();
        let resolution =
            resolve_beside(service, target, selections, staying, manifest, live).await?;
        Ok(Self {
            state,
            resolution,
            expires_at,
            existing_files: Vec::new(),
        })
    }

    pub fn resolution(&self) -> &ContentResolution {
        &self.resolution
    }
    pub fn existing_files(&self) -> &[ExistingFile] {
        &self.existing_files
    }
    pub(crate) fn set_existing_files(&mut self, files: Vec<ExistingFile>) {
        self.existing_files = files;
    }
    pub fn state(&self) -> &ContentPlanState {
        &self.state
    }

    /// `current` is read again right before the files are written.
    pub fn validate_current(&self, current: &ContentPlanState) -> Result<(), PlanValidationError> {
        self.validate_at(current, std::time::Instant::now())
    }

    fn validate_at(
        &self,
        current: &ContentPlanState,
        now: std::time::Instant,
    ) -> Result<(), PlanValidationError> {
        if now >= self.expires_at {
            return Err(PlanValidationError::Expired);
        }
        if &self.state != current {
            return Err(PlanValidationError::TargetChanged);
        }
        Ok(())
    }

    pub fn authorized_files(
        &self,
        current: &ContentPlanState,
        allow_incompatible: bool,
    ) -> Result<Vec<PlannedFile>, PlanValidationError> {
        self.validate_current(current)?;
        if self
            .resolution
            .conflicts
            .iter()
            .any(|conflict| conflict.kind() == ResolutionConflictKind::Unavailable)
        {
            return Err(PlanValidationError::Unavailable);
        }
        if !allow_incompatible
            && self
                .resolution
                .conflicts
                .iter()
                .any(|conflict| conflict.kind() == ResolutionConflictKind::Incompatible)
        {
            return Err(PlanValidationError::IncompatibilityDecisionRequired);
        }
        Ok(self.resolution.to_install()?)
    }
}

pub fn validated_target(
    loader: &str,
    game_version: &str,
) -> Result<ResolutionTarget, PlanValidationError> {
    let loader = loader.trim();
    let game_version = game_version.trim();
    if game_version.is_empty()
        || game_version.len() > 128
        || game_version.chars().any(char::is_control)
        || !matches!(
            loader,
            "" | "vanilla" | "fabric" | "quilt" | "forge" | "neoforge"
        )
    {
        return Err(PlanValidationError::InvalidTarget);
    }
    Ok(ResolutionTarget {
        loader: if loader == "vanilla" {
            String::new()
        } else {
            loader.into()
        },
        game_version: game_version.into(),
        supports_mods: !matches!(loader, "" | "vanilla"),
    })
}

/// Refuses a type that the target can't use.
fn require_installable_kind(
    kind: ContentKind,
    target: &ResolutionTarget,
) -> Result<(), ResolutionError> {
    if kind == ContentKind::Modpack {
        return Err(ResolutionError::ModpackRequiresInstance);
    }
    if !target.supports_mods && kind.requires_mod_loader() {
        return Err(ResolutionError::ModLoaderRequired);
    }
    Ok(())
}

fn validate_selected_kinds(
    selections: &[ResolutionSelection],
    metadata: &HashMap<CanonicalId, ProjectMetadata>,
    target: &ResolutionTarget,
) -> Result<(), ResolutionError> {
    if selections.is_empty() {
        return Err(ResolutionError::NoSelection);
    }
    for selection in selections {
        let canonical_id = CanonicalId(selection.canonical_id.clone());
        let Some(authoritative) = metadata.get(&canonical_id) else {
            continue;
        };
        if selection.kind != authoritative.kind {
            return Err(ResolutionError::SelectedKindChanged);
        }
        require_installable_kind(authoritative.kind, target)?;
    }
    Ok(())
}

/// The versions of a project that something needs by name, each with the title
/// of the first that does.
type Named = HashMap<CanonicalId, HashMap<String, Option<String>>>;

struct ExactNeed {
    project: CanonicalId,
    version_id: String,
    needed_by: Option<String>,
}

impl ExactNeed {
    /// Whether this version was not named before.
    fn add_to(self, named: &mut Named) -> bool {
        let versions = named.entry(self.project).or_default();
        let is_new = !versions.contains_key(&self.version_id);
        versions.entry(self.version_id).or_insert(self.needed_by);
        is_new
    }
}

struct ResolvePass {
    resolution: ContentResolution,
    /// Named after their project was settled, so the next pass starts with them.
    late: Vec<ExactNeed>,
}

pub async fn resolve_content(
    service: &ContentService,
    target: &ResolutionTarget,
    selections: &[ResolutionSelection],
    manifest: &ContentManifest,
    live_content: &LiveManagedContent,
) -> Result<ContentResolution, ResolutionError> {
    let staying = HashSet::new();
    resolve_beside(
        service,
        target,
        selections,
        &staying,
        manifest,
        live_content,
    )
    .await
}

/// `staying` is installed and keeps its version, whatever else needs it.
async fn resolve_beside(
    service: &ContentService,
    target: &ResolutionTarget,
    selections: &[ResolutionSelection],
    staying: &HashSet<CanonicalId>,
    manifest: &ContentManifest,
    live_content: &LiveManagedContent,
) -> Result<ContentResolution, ResolutionError> {
    if selections.is_empty() {
        return Err(ResolutionError::NoSelection);
    }
    let replacing: HashSet<CanonicalId> = selections
        .iter()
        .map(|selection| CanonicalId(selection.canonical_id.clone()))
        .collect();
    if replacing.len() < selections.len() {
        return Err(ResolutionError::DuplicateSelection);
    }
    let mut named = Named::new();
    for need in installed_exact_requirements(service, manifest, live_content, &replacing).await? {
        need.add_to(&mut named);
    }

    for _ in 0..MAX_PASSES {
        // A pass is a large future. Boxing it keeps it out of every caller.
        let pass = Box::pin(resolve_pass(
            service,
            target,
            selections,
            staying,
            manifest,
            live_content,
            &named,
        ))
        .await?;
        if pass.late.is_empty() {
            return Ok(pass.resolution);
        }
        for need in pass.late {
            need.add_to(&mut named);
        }
    }

    let resolution = ContentResolution {
        items: Vec::new(),
        conflicts: vec![ResolutionConflict {
            canonical_id: None,
            subject_title: None,
            reason: ResolutionConflictReason::StabilizationFailed,
        }],
    };
    Ok(resolution)
}

async fn installed_exact_requirements(
    service: &ContentService,
    manifest: &ContentManifest,
    live_content: &LiveManagedContent,
    replacing: &HashSet<CanonicalId>,
) -> Result<Vec<ExactNeed>, ResolutionError> {
    let live_entries: Vec<&ManifestEntry> = manifest
        .entries()
        .iter()
        .filter(|entry| !replacing.contains(entry.canonical_id()))
        .filter(|entry| live_content.contains(entry))
        .collect();
    let installed_versions: HashMap<&str, &ManifestEntry> = live_entries
        .iter()
        .map(|entry| (entry.version_id(), *entry))
        .collect();
    let unresolved_version_ids: Vec<String> = live_entries
        .iter()
        .flat_map(|entry| entry.dependencies().iter())
        .filter(|dependency| dependency.kind == DependencyKind::Required)
        .filter(|dependency| dependency.project_id.is_none())
        .filter_map(|dependency| dependency.version_id.as_deref())
        .filter(|version_id| !installed_versions.contains_key(version_id))
        .map(str::to_string)
        .collect::<HashSet<_>>()
        .into_iter()
        .collect();
    let version_identities = service.version_identities(&unresolved_version_ids).await?;

    let mut requirements = Vec::new();
    for entry in live_entries {
        for dependency in entry
            .dependencies()
            .iter()
            .filter(|dependency| dependency.kind == DependencyKind::Required)
        {
            let Some(version_id) = dependency.version_id.clone() else {
                continue;
            };
            let canonical_id = match dependency.project_id.as_deref() {
                Some(project_id) => CanonicalId::for_project(ProviderId::Modrinth, project_id),
                None => installed_versions
                    .get(version_id.as_str())
                    .map(|installed| installed.canonical_id().clone())
                    .or_else(|| {
                        version_identities.get(&version_id).map(|identity| {
                            CanonicalId::for_project(identity.provider, &identity.project_id)
                        })
                    })
                    .ok_or(ResolutionError::InstalledDependencyUnidentified)?,
            };
            requirements.push(ExactNeed {
                project: canonical_id,
                version_id,
                needed_by: entry.title().map(str::to_owned),
            });
        }
    }
    Ok(requirements)
}

async fn resolve_pass(
    service: &ContentService,
    target: &ResolutionTarget,
    selections: &[ResolutionSelection],
    staying: &HashSet<CanonicalId>,
    manifest: &ContentManifest,
    live_content: &LiveManagedContent,
    known: &Named,
) -> Result<ResolvePass, ResolutionError> {
    let selected_ids: Vec<CanonicalId> = selections
        .iter()
        .map(|selection| CanonicalId(selection.canonical_id.clone()))
        .collect();
    let mut metadata = service.metadata(&selected_ids).await?;
    validate_selected_kinds(selections, &metadata, target)?;
    let mut metadata_requested: HashSet<CanonicalId> = selected_ids.into_iter().collect();
    let mut visited: HashSet<CanonicalId> = HashSet::new();
    let mut items: Vec<ResolvedContentItem> = Vec::new();
    let mut conflicts: Vec<ResolutionConflict> = Vec::new();
    let mut incompatibilities: HashSet<(CanonicalId, CanonicalId)> = HashSet::new();
    let mut dependency_versions: HashMap<String, VersionIdentity> = HashMap::new();
    let mut dependency_versions_requested: HashSet<String> = HashSet::new();
    let chosen: HashMap<CanonicalId, &str> = selections
        .iter()
        .filter_map(|selection| {
            let version_id = selection.version_id.as_deref()?;
            Some((CanonicalId(selection.canonical_id.clone()), version_id))
        })
        .collect();
    let mut named = known.clone();
    let mut late = Vec::new();

    let mut queue: VecDeque<(CanonicalId, ResolutionReason)> = selections
        .iter()
        .map(|selection| CanonicalId(selection.canonical_id.clone()))
        .map(|canonical_id| (canonical_id, ResolutionReason::Selected))
        .collect();

    while let Some((canonical_id, reason)) = queue.pop_front() {
        if staying.contains(&canonical_id) || !visited.insert(canonical_id.clone()) {
            continue;
        }

        if !metadata_requested.contains(&canonical_id) {
            let mut missing_ids = HashSet::new();
            missing_ids.insert(canonical_id.clone());
            missing_ids.extend(
                queue
                    .iter()
                    .filter(|(queued_id, _)| !metadata_requested.contains(queued_id))
                    .map(|(queued_id, _)| queued_id.clone()),
            );
            let missing_ids: Vec<CanonicalId> = missing_ids.into_iter().collect();
            let fetched = service.metadata(&missing_ids).await?;
            metadata.extend(fetched);
            metadata_requested.extend(missing_ids);
        }
        let Some(project) = metadata.get(&canonical_id).cloned() else {
            conflicts.push(unavailable_conflict(&canonical_id));
            continue;
        };
        let kind = project.kind;
        require_installable_kind(kind, target)?;

        let filter = target.filter_for(kind);
        let versions = match service.versions(&canonical_id, &filter).await {
            Ok(versions) => versions,
            Err(error) if error.is_not_found() => {
                conflicts.push(unavailable_conflict(&canonical_id));
                continue;
            }
            Err(error) => return Err(ResolutionError::Provider(error)),
        };

        let existing = manifest.find(&canonical_id);
        let wanted: Vec<&str> = match (chosen.get(&canonical_id), named.get(&canonical_id)) {
            (Some(chosen), _) => vec![chosen],
            // Authors name the version they had at hand. Where the files are
            // checked, a newer one that the player has may stay.
            (None, Some(named)) => named
                .keys()
                .map(String::as_str)
                .chain(
                    existing
                        .filter(|entry| target.checks_mods() && live_content.contains(entry))
                        .map(ManifestEntry::version_id),
                )
                .collect(),
            (None, None) => Vec::new(),
        };
        let Some(version) = pick_compatible_version(&versions, &wanted) else {
            conflicts.push(unavailable_conflict(&canonical_id));
            continue;
        };
        let file = unambiguous_install_artifact(version)?.clone();
        validate_planned_artifact(kind, &file)?;

        let missing_dependency_versions: Vec<String> = version
            .dependencies
            .iter()
            .filter(|dependency| dependency.project_id.is_none())
            .filter_map(|dependency| dependency.version_id.clone())
            .filter(|version_id| dependency_versions_requested.insert(version_id.clone()))
            .collect();
        dependency_versions.extend(
            service
                .version_identities(&missing_dependency_versions)
                .await?,
        );
        let mut dependencies =
            canonicalize_version_only_dependencies(&version.dependencies, &dependency_versions);
        dependencies.sort_by(compare_dependencies);
        let title = if project.title.trim().is_empty() {
            version.name.clone()
        } else {
            project.title
        };

        for dependency in &dependencies {
            match dependency.kind {
                DependencyKind::Required => {
                    if let Some(project_id) = &dependency.project_id {
                        let needed = CanonicalId::for_project(ProviderId::Modrinth, project_id);
                        if let Some(version_id) = &dependency.version_id {
                            let need = || ExactNeed {
                                project: needed.clone(),
                                version_id: version_id.clone(),
                                needed_by: Some(title.clone()),
                            };
                            if need().add_to(&mut named)
                                && visited.contains(&needed)
                                && !chosen.contains_key(&needed)
                            {
                                late.push(need());
                            }
                        }
                        queue.push_back((needed, ResolutionReason::Dependency));
                    } else {
                        conflicts.push(ResolutionConflict {
                            canonical_id: Some(canonical_id.clone()),
                            subject_title: None,
                            reason: ResolutionConflictReason::RequiredDependencyUnidentified,
                        });
                    }
                }
                DependencyKind::Incompatible => {
                    if let Some(project_id) = &dependency.project_id {
                        let incompatible =
                            CanonicalId::for_project(ProviderId::Modrinth, project_id);
                        if let Some(entry) = manifest.find(&incompatible)
                            && live_content.contains(entry)
                            && incompatible_dependency_matches(
                                dependency,
                                entry.project_id(),
                                entry.version_id(),
                            )
                            && incompatibilities
                                .insert((canonical_id.clone(), entry.canonical_id().clone()))
                        {
                            conflicts.push(incompatible_conflict(&canonical_id, entry));
                        }
                    }
                }
                DependencyKind::Optional | DependencyKind::Embedded => {}
            }
        }

        for entry in
            installed_entries_incompatible_with(manifest, &canonical_id, &version.id, live_content)
        {
            if incompatibilities.insert((canonical_id.clone(), entry.canonical_id().clone())) {
                conflicts.push(incompatible_conflict(&canonical_id, entry));
            }
        }

        let (already_installed, update) =
            resolved_install_state(existing, live_content, &version.id);
        let project_id = canonical_id.project_id().to_string();

        items.push(ResolvedContentItem {
            canonical_id,
            provider: ProviderId::Modrinth,
            project_id,
            kind,
            version_id: version.id.clone(),
            version_number: version.version_number.clone(),
            title,
            file,
            dependencies,
            reason,
            already_installed,
            update,
        });
    }

    append_selected_incompatibility_conflicts(&items, &mut conflicts);
    if !target.checks_mods() {
        conflicts.extend(items.iter().filter_map(|item| {
            let named = named.get(&item.canonical_id)?;
            named.keys().find(|named| **named != item.version_id)?;
            let needed_by: BTreeSet<_> = named.values().flatten().cloned().collect();
            Some(ResolutionConflict {
                canonical_id: Some(item.canonical_id.clone()),
                subject_title: None,
                reason: ResolutionConflictReason::ExactVersionConflict {
                    needed_by: needed_by.into_iter().collect(),
                },
            })
        }));
    }

    apply_metadata_titles(&metadata, &mut conflicts);
    Ok(ResolvePass {
        resolution: ContentResolution { items, conflicts },
        late,
    })
}

pub fn canonicalize_version_only_dependencies(
    dependencies: &[ContentDependency],
    versions: &HashMap<String, VersionIdentity>,
) -> Vec<ContentDependency> {
    dependencies
        .iter()
        .cloned()
        .map(|mut dependency| {
            if dependency.project_id.is_none()
                && let Some(identity) = dependency
                    .version_id
                    .as_ref()
                    .and_then(|version_id| versions.get(version_id))
            {
                dependency.project_id = Some(identity.project_id.clone());
            }
            dependency
        })
        .collect()
}

fn compare_dependencies(left: &ContentDependency, right: &ContentDependency) -> Ordering {
    dependency_kind_rank(left.kind)
        .cmp(&dependency_kind_rank(right.kind))
        .then_with(|| left.project_id.cmp(&right.project_id))
        .then_with(|| left.version_id.cmp(&right.version_id))
}

fn dependency_kind_rank(kind: DependencyKind) -> u8 {
    match kind {
        DependencyKind::Required => 0,
        DependencyKind::Incompatible => 1,
        DependencyKind::Optional => 2,
        DependencyKind::Embedded => 3,
    }
}

pub fn has_unresolved_version_only_incompatibility(dependencies: &[ContentDependency]) -> bool {
    dependencies.iter().any(|dependency| {
        dependency.kind == DependencyKind::Incompatible
            && dependency.project_id.is_none()
            && dependency.version_id.is_some()
    })
}

pub(super) fn incompatible_dependency_matches(
    dependency: &ContentDependency,
    project_id: &str,
    version_id: &str,
) -> bool {
    if dependency.kind != DependencyKind::Incompatible {
        return false;
    }
    match dependency.project_id.as_deref() {
        Some(exact_project) => {
            exact_project == project_id
                && dependency
                    .version_id
                    .as_deref()
                    .is_none_or(|exact_version| exact_version == version_id)
        }
        None => dependency.version_id.as_deref() == Some(version_id),
    }
}

fn resolved_install_state(
    existing: Option<&ManifestEntry>,
    live_content: &LiveManagedContent,
    resolved_version_id: &str,
) -> (bool, bool) {
    let already_installed = existing.is_some_and(|entry| live_content.contains(entry));
    let update = already_installed
        && existing.is_some_and(|entry| entry.version_id() != resolved_version_id);
    (already_installed, update)
}

fn append_selected_incompatibility_conflicts(
    items: &[ResolvedContentItem],
    conflicts: &mut Vec<ResolutionConflict>,
) {
    let resolved_projects: HashMap<&str, &ResolvedContentItem> = items
        .iter()
        .map(|item| (item.project_id.as_str(), item))
        .collect();
    let mut selected_incompatibilities = HashSet::new();
    for item in items {
        for dependency in &item.dependencies {
            let Some(project_id) = dependency.project_id.as_deref() else {
                continue;
            };
            let Some(candidate) = resolved_projects.get(project_id) else {
                continue;
            };
            if !incompatible_dependency_matches(
                dependency,
                &candidate.project_id,
                &candidate.version_id,
            ) {
                continue;
            }
            let key = (item.project_id.clone(), project_id.to_string());
            if selected_incompatibilities.insert(key) {
                conflicts.push(ResolutionConflict {
                    canonical_id: Some(item.canonical_id.clone()),
                    subject_title: None,
                    reason: ResolutionConflictReason::SelectedIncompatibility {
                        other_project_id: project_id.to_string(),
                    },
                });
            }
        }
    }
}

fn apply_metadata_titles(
    metadata: &HashMap<CanonicalId, ProjectMetadata>,
    conflicts: &mut [ResolutionConflict],
) {
    for conflict in conflicts {
        if let Some(project) = conflict
            .canonical_id
            .as_ref()
            .and_then(|id| metadata.get(id))
        {
            conflict.subject_title = Some(project.title.clone());
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, TS)]
pub struct AvailableUpdate {
    pub canonical_id: CanonicalId,
    pub kind: ContentKind,
    pub current_version_id: String,
    pub latest_version_id: String,
    pub latest_version_number: String,
    pub latest_channel: ReleaseChannel,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub title: Option<String>,
    /// The modpack that installed this exact file. Updates leave it alone,
    /// because it belongs to the pack.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub pack: Option<UpdatePack>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, TS)]
pub struct UpdatePack {
    pub canonical_id: CanonicalId,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub title: Option<String>,
}

/// A project that can't be read is left out.
pub async fn available_updates(
    service: &ContentService,
    target: &ResolutionTarget,
    manifest: &ContentManifest,
    live: &LiveManagedContent,
) -> Result<super::view::UpdatesResponse, ContentError> {
    let installed: Vec<_> = manifest
        .entries()
        .iter()
        .filter(|entry| live.contains(entry))
        .cloned()
        .collect();
    let files = installed.iter();
    let files: Vec<_> = files
        .filter(|entry| entry.kind() != ContentKind::Modpack)
        .collect();
    let mut complete = true;
    let mut known = HashMap::new();
    let chunks = files.chunks(MAX_BULK_IDS);
    let answers = join_all(
        chunks
            .clone()
            .map(|files| newer_together(service, target, files)),
    )
    .await;
    for (files, answer) in chunks.zip(answers) {
        match answer {
            Ok(newer) => known.extend(newer),
            Err(error) if error.is_transient() => {
                complete = false;
                known.extend(files.iter().map(|entry| (entry.canonical_id(), None)));
            }
            Err(ContentError::Provider(_) | ContentError::ProviderMetadataInvalid(_)) => {}
            Err(error) => return Err(error),
        }
    }
    let alone = files
        .iter()
        .filter(|entry| !known.contains_key(entry.canonical_id()));
    let lists: Vec<_> = alone
        .map(|entry| async {
            let filter = target.filter_for(entry.kind());
            service.versions(entry.canonical_id(), &filter).await
        })
        .collect();
    let mut lists = stream::iter(lists).buffered(8);
    let mut candidates = Vec::new();
    for entry in files {
        if let Some(newer) = known.remove(entry.canonical_id()) {
            candidates.extend(newer.map(|version| (entry, version)));
            continue;
        }
        let versions = match lists.try_next().await {
            Ok(versions) => versions.unwrap_or_default(),
            Err(error @ (ContentError::Provider(_) | ContentError::ProviderMetadataInvalid(_))) => {
                complete &= !error.is_transient();
                continue;
            }
            Err(error) => return Err(error),
        };
        if let Some(version) = newer_version(&versions, entry.version_id()) {
            candidates.push((entry, version.clone()));
        }
    }
    let mut dependency_ids = candidates
        .iter()
        .flat_map(|(_, version)| &version.dependencies)
        .filter(|dependency| dependency.project_id.is_none())
        .filter_map(|dependency| dependency.version_id.clone())
        .collect::<HashSet<_>>()
        .into_iter()
        .collect::<Vec<_>>();
    dependency_ids.sort_unstable();
    let dependency_versions = match service.version_identities(&dependency_ids).await {
        Ok(identities) => identities,
        Err(error @ (ContentError::Provider(_) | ContentError::ProviderMetadataInvalid(_))) => {
            complete &= !error.is_transient();
            HashMap::new()
        }
        Err(error) => return Err(error),
    };
    let mut updates = Vec::new();
    for (entry, mut version) in candidates {
        version.dependencies =
            canonicalize_version_only_dependencies(&version.dependencies, &dependency_versions);
        if !has_unresolved_version_only_incompatibility(&version.dependencies)
            && !version_conflicts_with_installed(
                &version,
                entry.canonical_id(),
                &installed,
                !target.checks_mods(),
            )
        {
            updates.push(AvailableUpdate {
                canonical_id: entry.canonical_id().clone(),
                kind: entry.kind(),
                current_version_id: entry.version_id().to_string(),
                latest_version_id: version.id.clone(),
                latest_version_number: version.version_number.clone(),
                latest_channel: version.channel,
                title: entry.title().map(str::to_string),
                pack: manifest.installing_pack(entry).map(|pack| UpdatePack {
                    canonical_id: pack.canonical_id().clone(),
                    title: pack.title().map(str::to_string),
                }),
            });
        }
    }
    Ok(super::view::UpdatesResponse { updates, complete })
}

/// What [`newer_version`] finds for these files, without reading all versions of their projects.
/// An entry is missing if that can't tell: the provider no longer lists its version for this
/// game, or the newest version has no single file to install.
async fn newer_together<'a>(
    service: &ContentService,
    target: &ResolutionTarget,
    entries: &[&'a ManifestEntry],
) -> Result<HashMap<&'a CanonicalId, Option<ContentVersion>>, ContentError> {
    use ReleaseChannel::{Alpha, Beta, Release};
    let hashes: Vec<_> = entries.iter().filter_map(|entry| entry.sha512()).collect();
    let own = service.versions_of_files(&hashes, None).await?;
    let mut groups: HashMap<_, Vec<_>> = HashMap::new();
    for entry in entries {
        let Some((hash, (project, current))) =
            entry.sha512().and_then(|hash| own.get_key_value(hash))
        else {
            continue;
        };
        if project == entry.canonical_id()
            && current.id == entry.version_id()
            && target.filter_for(entry.kind()).matches(current)
        {
            let group = groups.entry((entry.kind(), current.channel)).or_default();
            group.push((entry.canonical_id(), hash.as_str(), current));
        }
    }
    let mut newer = HashMap::new();
    for ((kind, channel), group) in groups {
        let channels: &[_] = match channel {
            Release => &[Release],
            Beta => &[Release, Beta],
            Alpha => &[Release, Beta, Alpha],
        };
        let filter = target.filter_for(kind);
        let hashes: Vec<_> = group.iter().map(|(_, hash, _)| *hash).collect();
        let newest = Some((&filter, channels));
        let mut newest = service.versions_of_files(&hashes, newest).await?;
        for (id, hash, current) in group {
            let Some((project, version)) = newest.remove(hash) else {
                continue;
            };
            if &project == id && filter.matches(&version) && version.primary_file().is_some() {
                let is_newer = compare_version_age(&version, current) == Ordering::Greater;
                newer.insert(id, is_newer.then_some(version));
            }
        }
    }
    Ok(newer)
}

/// The version to update to: the newest one that is at least as stable as the
/// installed one. So a stable version is never offered a prerelease, and a
/// prerelease no older stable version. If the provider doesn't list the
/// installed version any more, the best listed one is offered. The order of the
/// provider's answer doesn't count.
pub fn newer_version<'a>(
    versions: &'a [ContentVersion],
    current_version_id: &str,
) -> Option<&'a ContentVersion> {
    let Some(current) = versions
        .iter()
        .find(|version| version.id == current_version_id)
    else {
        return newest(versions.iter());
    };
    versions
        .iter()
        .filter(|version| version.primary_file().is_some())
        .filter(|version| {
            release_channel_rank(version.channel) >= release_channel_rank(current.channel)
        })
        .filter(|version| compare_version_age(version, current) == Ordering::Greater)
        .max_by(|left, right| compare_version_age(left, right))
}

/// Whether this version would contradict something installed or, if
/// `names_bind`, replace a version that an installed dependent names. What the
/// updated entry itself says doesn't count, because it is replaced.
pub fn version_conflicts_with_installed(
    version: &ContentVersion,
    own_id: &CanonicalId,
    installed: &[ManifestEntry],
    names_bind: bool,
) -> bool {
    let current_version_id = installed
        .iter()
        .find(|entry| entry.canonical_id() == own_id)
        .map(ManifestEntry::version_id)
        .unwrap_or("");
    let candidate_declares_conflict = version.dependencies.iter().any(|dependency| {
        installed.iter().any(|entry| {
            entry.canonical_id() != own_id
                && incompatible_dependency_matches(
                    dependency,
                    entry.project_id(),
                    entry.version_id(),
                )
        })
    });
    if candidate_declares_conflict {
        return true;
    }

    installed.iter().any(|entry| {
        entry.canonical_id() != own_id
            && entry.dependencies().iter().any(|dependency| {
                incompatible_dependency_matches(dependency, own_id.project_id(), &version.id)
                    || names_bind
                        && dependency.rejects_required_version(
                            own_id.project_id(),
                            current_version_id,
                            &version.id,
                        )
            })
    })
}

/// The best version with a file to install.
fn newest<'a>(versions: impl Iterator<Item = &'a ContentVersion>) -> Option<&'a ContentVersion> {
    versions
        .filter(|version| version.primary_file().is_some())
        .max_by(|left, right| compare_version_rank(left, right))
}

pub fn pick_filtered_version<'a>(
    versions: &'a [ContentVersion],
    filter: &LoaderGameFilter,
) -> Option<&'a ContentVersion> {
    newest(versions.iter().filter(|version| filter.matches(version)))
}

/// The newest of the `wanted` versions, or the best one if nothing is wanted.
fn pick_compatible_version<'a>(
    versions: &'a [ContentVersion],
    wanted: &[&str],
) -> Option<&'a ContentVersion> {
    let versions = versions.iter();
    if wanted.is_empty() {
        return newest(versions);
    }
    versions
        .filter(|version| wanted.contains(&version.id.as_str()))
        .max_by(|left, right| compare_version_age(left, right))
}

/// Stable releases outrank prereleases, then the newer version wins.
fn compare_version_rank(left: &ContentVersion, right: &ContentVersion) -> Ordering {
    release_channel_rank(left.channel)
        .cmp(&release_channel_rank(right.channel))
        .then_with(|| compare_version_age(left, right))
}

/// Publication time, then provider version id.
fn compare_version_age(left: &ContentVersion, right: &ContentVersion) -> Ordering {
    left.published
        .cmp(&right.published)
        .then_with(|| left.id.cmp(&right.id))
}

fn release_channel_rank(channel: ReleaseChannel) -> u8 {
    match channel {
        ReleaseChannel::Release => 2,
        ReleaseChannel::Beta => 1,
        ReleaseChannel::Alpha => 0,
    }
}

fn unambiguous_install_artifact(version: &ContentVersion) -> Result<&FileRef, ResolutionError> {
    version.primary_file().ok_or_else(|| {
        ResolutionError::Provider(ContentError::ProviderMetadataInvalid(
            "content version does not identify one unambiguous artifact".to_string(),
        ))
    })
}

fn unavailable_conflict(canonical_id: &CanonicalId) -> ResolutionConflict {
    ResolutionConflict {
        canonical_id: Some(canonical_id.clone()),
        subject_title: None,
        reason: ResolutionConflictReason::NoCompatibleVersion,
    }
}

fn installed_entries_incompatible_with<'a>(
    manifest: &'a ContentManifest,
    candidate: &CanonicalId,
    candidate_version_id: &str,
    live_content: &LiveManagedContent,
) -> Vec<&'a ManifestEntry> {
    manifest
        .entries()
        .iter()
        .filter(|entry| entry.canonical_id() != candidate)
        .filter(|entry| live_content.contains(entry))
        .filter(|entry| {
            entry.dependencies().iter().any(|dependency| {
                incompatible_dependency_matches(
                    dependency,
                    candidate.project_id(),
                    candidate_version_id,
                )
            })
        })
        .collect()
}

fn incompatible_conflict(
    canonical_id: &CanonicalId,
    installed: &ManifestEntry,
) -> ResolutionConflict {
    ResolutionConflict {
        canonical_id: Some(canonical_id.clone()),
        subject_title: None,
        reason: ResolutionConflictReason::InstalledIncompatibility {
            installed_project_id: installed.project_id().to_string(),
            installed_title: installed.title().map(str::to_string),
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{Value, json};

    fn installed_entry(
        project: &str,
        version_id: &str,
        dependencies: Vec<ContentDependency>,
    ) -> ManifestEntry {
        ManifestEntry::managed(
            CanonicalId::for_project(ProviderId::Modrinth, project),
            ProviderId::Modrinth,
            project.to_string(),
            version_id.to_string(),
            ContentKind::Mod,
            &file(&format!("{project}.jar"), None),
            dependencies,
            None,
        )
        .unwrap()
    }

    fn incompatible(project: &str, version: Option<&str>) -> ContentDependency {
        ContentDependency {
            project_id: (!project.is_empty()).then(|| project.to_string()),
            version_id: version.map(str::to_string),
            kind: DependencyKind::Incompatible,
        }
    }
    use std::sync::{Arc, Mutex};
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::TcpListener;

    #[derive(Clone)]
    enum ProviderResponse {
        Json(Value),
        Status(u16),
        Cancel(crate::tasks::CancellationToken),
    }

    struct ProviderFixture {
        service: ContentService,
        requests: Arc<Mutex<Vec<String>>>,
        task: tokio::task::JoinHandle<()>,
    }

    impl ProviderFixture {
        async fn new(projects: Vec<Value>, versions: HashMap<String, ProviderResponse>) -> Self {
            Self::with_version_identities(projects, versions, ProviderResponse::Status(404)).await
        }

        async fn with_version_identities(
            projects: Vec<Value>,
            versions: HashMap<String, ProviderResponse>,
            identities: ProviderResponse,
        ) -> Self {
            let listener = TcpListener::bind("127.0.0.1:0")
                .await
                .expect("bind content provider fixture");
            let address = listener
                .local_addr()
                .expect("content provider fixture address");
            let requests = Arc::new(Mutex::new(Vec::new()));
            let recorded_requests = Arc::clone(&requests);
            let task = tokio::spawn(async move {
                loop {
                    let Ok((mut socket, _)) = listener.accept().await else {
                        break;
                    };
                    let projects = projects.clone();
                    let versions = versions.clone();
                    let identities = identities.clone();
                    let recorded_requests = Arc::clone(&recorded_requests);
                    tokio::spawn(async move {
                        let mut request = Vec::with_capacity(2048);
                        let mut chunk = [0_u8; 1024];
                        while request.len() < 16 * 1024 {
                            let Ok(read) = socket.read(&mut chunk).await else {
                                return;
                            };
                            if read == 0 {
                                break;
                            }
                            request.extend_from_slice(&chunk[..read]);
                            if request.windows(4).any(|window| window == b"\r\n\r\n") {
                                break;
                            }
                        }
                        let request = String::from_utf8_lossy(&request);
                        let target = request
                            .lines()
                            .next()
                            .and_then(|line| line.split_whitespace().nth(1))
                            .unwrap_or("/")
                            .to_string();
                        recorded_requests
                            .lock()
                            .expect("record provider request")
                            .push(target.clone());

                        let path = target.split('?').next().unwrap_or(&target);
                        let response = if path == "/v2/versions" {
                            identities
                        } else if path == "/v2/projects" {
                            let requested_projects = projects
                                .into_iter()
                                .filter(|project| {
                                    project.get("id").and_then(Value::as_str).is_some_and(|id| {
                                        target.contains(&format!("%22{id}%22"))
                                            || target.contains(&format!("\"{id}\""))
                                    })
                                })
                                .collect();
                            ProviderResponse::Json(Value::Array(requested_projects))
                        } else if let Some(project_id) = path
                            .strip_prefix("/v2/project/")
                            .and_then(|path| path.strip_suffix("/version"))
                        {
                            versions
                                .get(project_id)
                                .cloned()
                                .unwrap_or(ProviderResponse::Status(404))
                        } else {
                            ProviderResponse::Status(404)
                        };
                        let (status, reason, body) = match response {
                            ProviderResponse::Cancel(cancellation) => {
                                cancellation.cancel();
                                return;
                            }
                            ProviderResponse::Json(value) => (
                                200,
                                "OK",
                                serde_json::to_vec(&value).expect("encode provider fixture"),
                            ),
                            ProviderResponse::Status(404) => {
                                (404, "Not Found", b"not found".to_vec())
                            }
                            ProviderResponse::Status(503) => {
                                (503, "Service Unavailable", b"unavailable".to_vec())
                            }
                            ProviderResponse::Status(status) => {
                                (status, "Error", b"provider error".to_vec())
                            }
                        };
                        let headers = format!(
                            "HTTP/1.1 {status} {reason}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                            body.len()
                        );
                        if socket.write_all(headers.as_bytes()).await.is_ok() {
                            let _ = socket.write_all(&body).await;
                        }
                    });
                }
            });
            let service = ContentService::at(&format!("http://{address}/v2/"));
            Self {
                service,
                requests,
                task,
            }
        }

        fn request_count(&self, path: &str) -> usize {
            self.requests
                .lock()
                .expect("read provider requests")
                .iter()
                .filter(|request| request.split('?').next() == Some(path))
                .count()
        }
    }

    impl Drop for ProviderFixture {
        fn drop(&mut self) {
            self.task.abort();
        }
    }

    fn provider_project(id: &str, title: &str) -> Value {
        json!({
            "id": id,
            "title": title,
            "project_type": "mod"
        })
    }

    fn provider_dependency(
        project_id: &str,
        version_id: Option<&str>,
        dependency_type: &str,
    ) -> Value {
        json!({
            "project_id": project_id,
            "version_id": version_id,
            "dependency_type": dependency_type
        })
    }

    fn provider_version(id: &str, project_id: &str, dependencies: Vec<Value>) -> Value {
        json!({
            "id": id,
            "project_id": project_id,
            "name": format!("{project_id} {id}"),
            "version_number": id,
            "version_type": "release",
            "game_versions": ["1.21.11"],
            "loaders": ["fabric", "forge"],
            "dependencies": dependencies,
            "files": [{
                "hashes": {
                    "sha512": "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa"
                },
                "url": format!("https://example.invalid/{project_id}.jar"),
                "filename": format!("{project_id}.jar"),
                "primary": true,
                "size": 1
            }]
        })
    }

    fn provider_versions(versions: Vec<Value>) -> ProviderResponse {
        ProviderResponse::Json(Value::Array(versions))
    }

    fn resolver_target() -> ResolutionTarget {
        ResolutionTarget {
            loader: "fabric".to_string(),
            game_version: "1.21.11".to_string(),
            supports_mods: true,
        }
    }

    fn update_entry(project: &str, kind: ContentKind, title: Option<&str>) -> ManifestEntry {
        update_entry_at(project, "v1", kind, title)
    }

    fn update_entry_at(
        project: &str,
        version_id: &str,
        kind: ContentKind,
        title: Option<&str>,
    ) -> ManifestEntry {
        ManifestEntry::managed(
            CanonicalId::for_project(ProviderId::Modrinth, project),
            ProviderId::Modrinth,
            project.to_string(),
            version_id.to_string(),
            kind,
            &file(&format!("{project}.jar"), Some(1)),
            Vec::new(),
            title.map(str::to_string),
        )
        .unwrap()
    }

    #[tokio::test]
    async fn unidentified_required_file_dependencies_cannot_be_overridden() {
        let fixture = ProviderFixture::new(
            vec![provider_project("root", "Root")],
            HashMap::from([(
                "root".to_string(),
                provider_versions(vec![provider_version(
                    "root-v1",
                    "root",
                    vec![json!({"project_id":null,"version_id":null,
                    "dependency_type":"required","file_name":"held-item-info-1.3.0.jar"})],
                )]),
            )]),
        )
        .await;
        let state = ContentPlanState {
            target: resolver_target(),
            ..plan_state()
        };
        let plan = TargetedPlan::resolve(
            &fixture.service,
            state.clone(),
            &[selection("modrinth:root", ContentKind::Mod)],
            &HashSet::new(),
            &ContentManifest::default(),
            &LiveManagedContent::default(),
        )
        .await
        .unwrap();
        let resolution = plan.resolution();
        assert_eq!(resolution.items.len(), 1);
        assert_eq!(resolution.conflicts.len(), 1);
        assert_eq!(
            resolution.conflicts[0].reason,
            ResolutionConflictReason::RequiredDependencyUnidentified
        );
        assert_eq!(
            resolution.conflicts[0].kind(),
            ResolutionConflictKind::Unavailable
        );
        for allow_incompatible in [false, true] {
            assert!(matches!(
                plan.authorized_files(&state, allow_incompatible),
                Err(PlanValidationError::Unavailable)
            ));
        }
        assert!(resolution.to_install().is_err());
        assert_eq!(fixture.request_count("/v2/versions"), 0);
    }

    #[tokio::test]
    async fn available_updates_preserve_live_kind_filters_ranking_and_wire_fields() {
        let mut wrong_loader = provider_version("v3", "root", Vec::new());
        wrong_loader["loaders"] = json!(["forge"]);
        let mut wrong_game = provider_version("v4", "root", Vec::new());
        wrong_game["game_versions"] = json!(["1.20.1"]);
        let mut beta = provider_version("v5", "root", Vec::new());
        beta["version_type"] = json!("beta");
        let mut textures = provider_version("v2", "textures", Vec::new());
        textures["loaders"] = json!(["minecraft"]);
        let mut shaders = provider_version("v2", "shaders", Vec::new());
        shaders["loaders"] = json!(["iris"]);
        let fixture = ProviderFixture::new(
            Vec::new(),
            HashMap::from([
                (
                    "root".into(),
                    provider_versions(vec![
                        wrong_loader,
                        provider_version("v2", "root", Vec::new()),
                        wrong_game,
                        beta,
                        provider_version("v1", "root", Vec::new()),
                    ]),
                ),
                ("textures".into(), provider_versions(vec![textures])),
                ("shaders".into(), provider_versions(vec![shaders])),
            ]),
        )
        .await;
        let mut manifest = ContentManifest::default();
        manifest
            .try_upsert_batch(vec![
                update_entry("root", ContentKind::Mod, Some("Installed title")),
                update_entry("textures", ContentKind::ResourcePack, None),
                update_entry("shaders", ContentKind::ShaderPack, None),
                ManifestEntry::provenance(
                    CanonicalId::for_project(ProviderId::Modrinth, "pack"),
                    ProviderId::Modrinth,
                    "pack".into(),
                    "v1".into(),
                    None,
                )
                .unwrap(),
            ])
            .unwrap();
        let live = LiveManagedContent::from_entries(manifest.entries());
        manifest
            .try_upsert(update_entry("missing", ContentKind::Mod, None))
            .unwrap();

        let updates = available_updates(&fixture.service, &resolver_target(), &manifest, &live)
            .await
            .unwrap()
            .updates;

        assert_eq!(
            serde_json::to_value(updates).unwrap(),
            json!([
                {
                    "canonical_id": "modrinth:root", "kind": "mod",
                    "current_version_id": "v1", "latest_version_id": "v2",
                    "latest_version_number": "v2", "latest_channel": "release", "title": "Installed title"
                },
                {
                    "canonical_id": "modrinth:textures", "kind": "resource_pack",
                    "current_version_id": "v1", "latest_version_id": "v2",
                    "latest_version_number": "v2", "latest_channel": "release"
                },
                {
                    "canonical_id": "modrinth:shaders", "kind": "shader_pack",
                    "current_version_id": "v1", "latest_version_id": "v2",
                    "latest_version_number": "v2", "latest_channel": "release"
                }
            ])
        );
        assert_eq!(fixture.request_count("/v2/project/missing/version"), 0);
        assert_eq!(fixture.request_count("/v2/project/pack/version"), 0);
    }

    #[tokio::test]
    async fn available_updates_refuse_the_latest_conflict_only_while_the_blocker_is_live() {
        let fixture = ProviderFixture::new(
            Vec::new(),
            HashMap::from([
                (
                    "root".into(),
                    provider_versions(vec![
                        provider_version("v1", "root", Vec::new()),
                        provider_version("v2", "root", Vec::new()),
                        provider_version(
                            "v3",
                            "root",
                            vec![provider_dependency("blocker", None, "incompatible")],
                        ),
                    ]),
                ),
                (
                    "blocker".into(),
                    provider_versions(vec![provider_version("v1", "blocker", Vec::new())]),
                ),
            ]),
        )
        .await;
        let root = update_entry("root", ContentKind::Mod, None);
        let mut manifest = ContentManifest::default();
        manifest
            .try_upsert_batch(vec![
                root.clone(),
                update_entry("blocker", ContentKind::Mod, None),
            ])
            .unwrap();

        assert!(
            available_updates(
                &fixture.service,
                &resolver_target(),
                &manifest,
                &LiveManagedContent::from_entries(manifest.entries()),
            )
            .await
            .unwrap()
            .updates
            .is_empty()
        );
        let updates = available_updates(
            &fixture.service,
            &resolver_target(),
            &manifest,
            &LiveManagedContent::from_entries([&root]),
        )
        .await
        .unwrap()
        .updates;
        assert_eq!(updates.len(), 1);
        assert_eq!(updates[0].latest_version_id, "v3");
    }

    #[tokio::test]
    async fn available_updates_isolate_provider_failures() {
        for (response, complete) in [
            (ProviderResponse::Status(404), true),
            (ProviderResponse::Status(503), false),
            (
                ProviderResponse::Json(json!({"invalid": "version list"})),
                true,
            ),
        ] {
            let fixture = ProviderFixture::new(
                Vec::new(),
                HashMap::from([
                    ("unavailable".into(), response),
                    (
                        "root".into(),
                        provider_versions(vec![provider_version("v2", "root", Vec::new())]),
                    ),
                ]),
            )
            .await;
            let mut manifest = ContentManifest::default();
            manifest
                .try_upsert(update_entry("unavailable", ContentKind::Mod, None))
                .unwrap();
            let answer = available_updates(
                &fixture.service,
                &resolver_target(),
                &manifest,
                &LiveManagedContent::from_entries(manifest.entries()),
            )
            .await
            .expect("an unavailable project contributes no update");
            assert!(answer.updates.is_empty());
            assert_eq!(answer.complete, complete);

            manifest
                .try_upsert(update_entry(
                    "root",
                    ContentKind::Mod,
                    Some("Installed title"),
                ))
                .unwrap();
            let updates = available_updates(
                &fixture.service,
                &resolver_target(),
                &manifest,
                &LiveManagedContent::from_entries(manifest.entries()),
            )
            .await
            .expect("an unavailable project must not hide another project's update")
            .updates;
            assert_eq!(
                serde_json::to_value(updates).unwrap(),
                json!([{
                    "canonical_id": "modrinth:root", "kind": "mod",
                    "current_version_id": "v1", "latest_version_id": "v2",
                    "latest_version_number": "v2", "latest_channel": "release", "title": "Installed title"
                }])
            );
            assert_eq!(fixture.request_count("/v2/project/root/version"), 1);
        }
    }

    #[tokio::test]
    async fn available_updates_preserve_invalid_targets_and_cancellation() {
        let fixture = ProviderFixture::new(Vec::new(), HashMap::new()).await;
        let mut manifest = ContentManifest::default();
        manifest
            .try_upsert(update_entry("root", ContentKind::Mod, None))
            .unwrap();
        let live = LiveManagedContent::from_entries(manifest.entries());
        let mut target = resolver_target();
        target.game_version = "invalid\nversion".into();
        assert!(matches!(
            available_updates(&fixture.service, &target, &manifest, &live).await,
            Err(ContentError::Invalid(_))
        ));
        let cancellation = crate::tasks::CancellationToken::new();
        cancellation.cancel();
        assert!(matches!(
            available_updates(
                &fixture.service.with_cancellation(cancellation),
                &resolver_target(),
                &manifest,
                &live,
            )
            .await,
            Err(ContentError::Cancelled)
        ));
        // Neither the invalid version nor anything after the end was sent.
        assert_eq!(*fixture.requests.lock().unwrap(), ["/v2/version_files"]);
    }

    #[tokio::test]
    async fn available_updates_ask_for_all_files_together_and_alone_only_for_the_rest() {
        use crate::testing::{Reply, Server};
        use sha2::{Digest, Sha512};
        let hash = |project: &str| hex::encode(Sha512::digest(project));
        let projects = ["behind", "newest", "unlisted"];
        let mut manifest = ContentManifest::default();
        for project in projects {
            let file = FileRef {
                sha512: Some(hash(project)),
                ..file(&format!("{project}.jar"), Some(1))
            };
            let entry = ManifestEntry::managed(
                CanonicalId::for_project(ProviderId::Modrinth, project),
                ProviderId::Modrinth,
                project.into(),
                format!("{project}-v1"),
                ContentKind::Mod,
                &file,
                Vec::new(),
                None,
            );
            manifest.try_upsert(entry.unwrap()).unwrap();
        }
        let live = LiveManagedContent::from_entries(manifest.entries());
        let version = |project: &str, number: u8| {
            let id = format!("{project}-v{number}");
            let mut version = provider_version(&id, project, Vec::new());
            version["date_published"] = json!(format!("2026-0{number}-01T00:00:00Z"));
            version
        };
        let mut unlisted = version("unlisted", 1);
        unlisted["game_versions"] = json!(["1.20.1"]);

        let server = Server::start(vec![
            Reply::json(json!({
                hash("behind"): version("behind", 1),
                hash("newest"): version("newest", 1),
                hash("unlisted"): unlisted,
            })),
            Reply::json(json!({
                hash("behind"): version("behind", 2),
                hash("newest"): version("newest", 1),
            })),
            Reply::json(json!([version("unlisted", 2)])),
        ]);
        let service = ContentService::at(&server.url("/v2/"));
        let answer = available_updates(&service, &resolver_target(), &manifest, &live)
            .await
            .unwrap();
        let found: Vec<_> = answer
            .updates
            .iter()
            .map(|it| &it.latest_version_id)
            .collect();
        assert_eq!(found, ["behind-v2", "unlisted-v2"]);
        assert!(answer.complete);
        let requests = server.finish().requests;
        assert!(
            requests[1]
                .line
                .starts_with("POST /v2/version_files/update ")
        );
        let body: Value = serde_json::from_slice(&requests[1].body).unwrap();
        assert_eq!(body["loaders"], json!(["fabric"]));
        assert_eq!(body["game_versions"], json!(["1.21.11"]));
        assert_eq!(body["version_types"], json!(["release"]));
        assert!(
            requests[2]
                .line
                .starts_with("GET /v2/project/unlisted/version?")
        );

        let server = Server::start(vec![Reply::status(503, "")]);
        let service = ContentService::at(&server.url("/v2/"));
        let answer = available_updates(&service, &resolver_target(), &manifest, &live)
            .await
            .unwrap();
        assert!(answer.updates.is_empty() && !answer.complete);
        server.finish();
    }

    #[tokio::test]
    async fn available_updates_resolve_version_only_incompatibilities_before_advertising() {
        let identity = provider_version("blocked-pin", "blocker", Vec::new());
        for (identities, resolved) in [
            (provider_versions(Vec::new()), false),
            (ProviderResponse::Status(503), false),
            (
                provider_versions(vec![provider_version("foreign-pin", "blocker", Vec::new())]),
                false,
            ),
            (
                provider_versions(vec![identity.clone(), identity.clone()]),
                false,
            ),
            (provider_versions(vec![identity]), true),
        ] {
            let fixture = ProviderFixture::with_version_identities(
                Vec::new(),
                HashMap::from([
                    (
                        "dependent".into(),
                        provider_versions(vec![provider_version(
                            "v2",
                            "dependent",
                            vec![json!({
                                "project_id":null, "version_id":"blocked-pin",
                                "dependency_type":"incompatible"
                            })],
                        )]),
                    ),
                    (
                        "also-dependent".into(),
                        provider_versions(vec![provider_version(
                            "v2",
                            "also-dependent",
                            vec![json!({
                                "project_id":null, "version_id":"blocked-pin",
                                "dependency_type":"incompatible"
                            })],
                        )]),
                    ),
                    (
                        "healthy".into(),
                        provider_versions(vec![provider_version("v2", "healthy", Vec::new())]),
                    ),
                ]),
                identities,
            )
            .await;
            let mut manifest = ContentManifest::default();
            for project in ["dependent", "also-dependent", "healthy"] {
                manifest
                    .try_upsert(update_entry(project, ContentKind::Mod, None))
                    .unwrap();
            }
            let updates = available_updates(
                &fixture.service,
                &resolver_target(),
                &manifest,
                &LiveManagedContent::from_entries(manifest.entries()),
            )
            .await
            .unwrap()
            .updates;
            let expected_projects = if resolved {
                vec![
                    "modrinth:dependent",
                    "modrinth:also-dependent",
                    "modrinth:healthy",
                ]
            } else {
                vec!["modrinth:healthy"]
            };
            assert_eq!(
                updates
                    .iter()
                    .map(|update| update.canonical_id.as_str())
                    .collect::<Vec<_>>(),
                expected_projects,
            );
            assert_eq!(fixture.request_count("/v2/versions"), 1);
            let requests = fixture.requests.lock().unwrap();
            let request = requests
                .iter()
                .find(|path| path.starts_with("/v2/versions?"))
                .unwrap();
            let url = reqwest::Url::parse(&format!("http://localhost{request}")).unwrap();
            let ids = url.query_pairs().find(|(key, _)| key == "ids").unwrap().1;
            assert_eq!(
                serde_json::from_str::<Vec<String>>(&ids).unwrap(),
                ["blocked-pin"]
            );
        }
    }

    #[tokio::test]
    async fn available_updates_keep_resolved_incompatibilities_exact_and_live() {
        for (installed_version, blocker_live, blocked) in [
            ("blocked-pin", true, true),
            ("another-pin", true, false),
            ("blocked-pin", false, false),
        ] {
            let fixture = ProviderFixture::with_version_identities(
                Vec::new(),
                HashMap::from([(
                    "dependent".into(),
                    provider_versions(vec![provider_version(
                        "v2",
                        "dependent",
                        vec![json!({
                            "project_id":null, "version_id":"blocked-pin",
                            "dependency_type":"incompatible"
                        })],
                    )]),
                )]),
                provider_versions(vec![provider_version("blocked-pin", "blocker", Vec::new())]),
            )
            .await;
            let mut manifest = ContentManifest::default();
            let dependent = update_entry("dependent", ContentKind::Mod, None);
            manifest.try_upsert(dependent.clone()).unwrap();
            manifest
                .try_upsert(update_entry_at(
                    "blocker",
                    installed_version,
                    ContentKind::Mod,
                    None,
                ))
                .unwrap();
            let live = if blocker_live {
                LiveManagedContent::from_entries(manifest.entries())
            } else {
                LiveManagedContent::from_entries([&dependent])
            };
            let updates = available_updates(&fixture.service, &resolver_target(), &manifest, &live)
                .await
                .unwrap()
                .updates;
            assert_eq!(updates.is_empty(), blocked);
            if !blocked {
                assert_eq!(updates[0].canonical_id.as_str(), "modrinth:dependent");
                assert_eq!(updates[0].latest_version_id, "v2");
            }
            assert_eq!(fixture.request_count("/v2/versions"), 1);
        }
    }

    #[tokio::test]
    async fn available_updates_preserve_cancellation_during_identity_lookup() {
        let cancellation = crate::tasks::CancellationToken::new();
        let fixture = ProviderFixture::with_version_identities(
            Vec::new(),
            HashMap::from([(
                "dependent".into(),
                provider_versions(vec![provider_version(
                    "v2",
                    "dependent",
                    vec![json!({
                        "project_id":null, "version_id":"blocked-pin",
                        "dependency_type":"incompatible"
                    })],
                )]),
            )]),
            ProviderResponse::Cancel(cancellation.clone()),
        )
        .await;
        let mut manifest = ContentManifest::default();
        manifest
            .try_upsert(update_entry("dependent", ContentKind::Mod, None))
            .unwrap();
        assert!(matches!(
            available_updates(
                &fixture.service.with_cancellation(cancellation),
                &resolver_target(),
                &manifest,
                &LiveManagedContent::from_entries(manifest.entries()),
            )
            .await,
            Err(ContentError::Cancelled)
        ));
        assert_eq!(fixture.request_count("/v2/project/dependent/version"), 1);
        assert_eq!(fixture.request_count("/v2/versions"), 1);
    }

    #[tokio::test]
    async fn resolve_content_expands_the_required_dependency_closure() {
        let fixture = ProviderFixture::new(
            vec![
                provider_project("root", "Root"),
                provider_project("dependency", "Dependency"),
            ],
            HashMap::from([
                (
                    "root".to_string(),
                    provider_versions(vec![provider_version(
                        "root-v1",
                        "root",
                        vec![provider_dependency("dependency", None, "required")],
                    )]),
                ),
                (
                    "dependency".to_string(),
                    provider_versions(vec![provider_version(
                        "dependency-v1",
                        "dependency",
                        Vec::new(),
                    )]),
                ),
            ]),
        )
        .await;

        let resolution = resolve_content(
            &fixture.service,
            &resolver_target(),
            &[selection("modrinth:root", ContentKind::Mod)],
            &ContentManifest::default(),
            &LiveManagedContent::default(),
        )
        .await
        .expect("resolve dependency closure");

        assert!(resolution.conflicts.is_empty());
        assert_eq!(resolution.items.len(), 2);
        assert_eq!(resolution.items[0].project_id, "root");
        assert_eq!(resolution.items[0].reason, ResolutionReason::Selected);
        assert_eq!(resolution.items[1].project_id, "dependency");
        assert_eq!(resolution.items[1].reason, ResolutionReason::Dependency);
    }

    #[tokio::test]
    async fn resolve_content_terminates_required_dependency_cycles_once() {
        let fixture = ProviderFixture::new(
            vec![
                provider_project("first", "First"),
                provider_project("second", "Second"),
            ],
            HashMap::from([
                (
                    "first".to_string(),
                    provider_versions(vec![provider_version(
                        "first-v1",
                        "first",
                        vec![provider_dependency("second", None, "required")],
                    )]),
                ),
                (
                    "second".to_string(),
                    provider_versions(vec![provider_version(
                        "second-v1",
                        "second",
                        vec![provider_dependency("first", None, "required")],
                    )]),
                ),
            ]),
        )
        .await;

        let resolution = resolve_content(
            &fixture.service,
            &resolver_target(),
            &[selection("modrinth:first", ContentKind::Mod)],
            &ContentManifest::default(),
            &LiveManagedContent::default(),
        )
        .await
        .expect("resolve dependency cycle");

        assert!(resolution.conflicts.is_empty());
        assert_eq!(
            resolution
                .items
                .iter()
                .map(|item| item.project_id.as_str())
                .collect::<Vec<_>>(),
            ["first", "second"]
        );
        assert_eq!(fixture.request_count("/v2/project/first/version"), 1);
        assert_eq!(fixture.request_count("/v2/project/second/version"), 1);
    }

    #[tokio::test]
    async fn duplicate_selections_fail_before_provider_work() {
        let service = ContentService::default();
        let duplicate = selection("modrinth:duplicate", ContentKind::Mod);
        let error = resolve_content(
            &service,
            &resolver_target(),
            &[duplicate.clone(), duplicate],
            &ContentManifest::default(),
            &LiveManagedContent::default(),
        )
        .await
        .expect_err("duplicate selections must fail locally");

        assert!(matches!(error, ResolutionError::DuplicateSelection));
    }

    #[tokio::test]
    async fn cascading_exact_pins_stabilize_under_one_operation_budget() {
        let fixture = ProviderFixture::new(
            vec![
                provider_project("root", "Root"),
                provider_project("pin-a", "Pin A"),
                provider_project("a", "A"),
                provider_project("b", "B"),
                provider_project("z-pin-b", "Pin B"),
            ],
            HashMap::from([
                (
                    "root".to_string(),
                    provider_versions(vec![provider_version(
                        "root-v1",
                        "root",
                        vec![provider_dependency("a", None, "required")],
                    )]),
                ),
                (
                    "pin-a".to_string(),
                    provider_versions(vec![provider_version(
                        "pin-a-v1",
                        "pin-a",
                        vec![provider_dependency("a", Some("a-v1"), "required")],
                    )]),
                ),
                (
                    "a".to_string(),
                    provider_versions(vec![
                        provider_version("a-v2", "a", Vec::new()),
                        provider_version(
                            "a-v1",
                            "a",
                            vec![
                                provider_dependency("b", None, "required"),
                                provider_dependency("z-pin-b", None, "required"),
                            ],
                        ),
                    ]),
                ),
                (
                    "b".to_string(),
                    provider_versions(vec![
                        provider_version("b-v2", "b", Vec::new()),
                        provider_version("b-v1", "b", Vec::new()),
                    ]),
                ),
                (
                    "z-pin-b".to_string(),
                    provider_versions(vec![provider_version(
                        "pin-b-v1",
                        "z-pin-b",
                        vec![provider_dependency("b", Some("b-v1"), "required")],
                    )]),
                ),
            ]),
        )
        .await;

        let resolution = resolve_content(
            &fixture.service,
            &resolver_target(),
            &[
                selection("modrinth:root", ContentKind::Mod),
                selection("modrinth:pin-a", ContentKind::Mod),
            ],
            &ContentManifest::default(),
            &LiveManagedContent::default(),
        )
        .await
        .expect("stabilize cascading exact pins");

        assert!(resolution.conflicts.is_empty());
        assert_eq!(
            resolution
                .items
                .iter()
                .find(|item| item.project_id == "a")
                .map(|item| item.version_id.as_str()),
            Some("a-v1")
        );
        assert_eq!(
            resolution
                .items
                .iter()
                .find(|item| item.project_id == "b")
                .map(|item| item.version_id.as_str()),
            Some("b-v1")
        );
        assert_eq!(fixture.request_count("/v2/project/a/version"), 2);
        assert_eq!(fixture.request_count("/v2/project/b/version"), 2);
    }

    #[tokio::test]
    async fn a_named_version_is_the_least_one_only_where_the_files_are_checked() {
        let names = |project: &str, version: &str| {
            let needed = provider_dependency("dependency", Some(version), "required");
            provider_versions(vec![provider_version(
                &format!("{project}-v1"),
                project,
                vec![needed],
            )])
        };
        let fixture = ProviderFixture::new(
            vec![
                provider_project("older", "Older"),
                provider_project("newer", "Newer"),
                provider_project("dependency", "Dependency"),
            ],
            HashMap::from([
                ("older".to_string(), names("older", "dependency-v1")),
                ("newer".to_string(), names("newer", "dependency-v2")),
                (
                    "dependency".to_string(),
                    provider_versions(vec![
                        provider_version("dependency-v3", "dependency", Vec::new()),
                        provider_version("dependency-v2", "dependency", Vec::new()),
                        provider_version("dependency-v1", "dependency", Vec::new()),
                    ]),
                ),
            ]),
        )
        .await;
        let (older, newer) = (
            selection("modrinth:older", ContentKind::Mod),
            selection("modrinth:newer", ContentKind::Mod),
        );
        let chosen = ResolutionSelection {
            version_id: Some("dependency-v3".into()),
            ..selection("modrinth:dependency", ContentKind::Mod)
        };
        let (v1, v2, v3) = ("dependency-v1", "dependency-v2", "dependency-v3");
        // Elsewhere only the version that is named will do.
        for (selections, installed, checked, unchecked) in [
            (vec![older.clone(), newer.clone()], None, v2, None),
            (vec![older.clone(), chosen], None, v3, None),
            (vec![older], Some(v2), v2, Some(v1)),
            (vec![newer], Some(v1), v2, Some(v2)),
        ] {
            let mut manifest = ContentManifest::default();
            if let Some(version) = installed {
                manifest
                    .try_upsert(installed_entry("dependency", version, Vec::new()))
                    .unwrap();
            }
            for loader in ["fabric", "forge"] {
                let target = ResolutionTarget {
                    loader: loader.into(),
                    ..resolver_target()
                };
                let live = LiveManagedContent::from_entries(manifest.entries());
                let resolution =
                    resolve_content(&fixture.service, &target, &selections, &manifest, &live)
                        .await
                        .unwrap();
                let version = resolution
                    .items
                    .iter()
                    .find(|item| item.project_id == "dependency")
                    .map(|item| item.version_id.as_str());
                let expected = if loader == "fabric" {
                    Some(checked)
                } else {
                    unchecked
                };
                if expected.is_some() {
                    assert_eq!(version, expected, "{loader}");
                }
                let conflicts: Vec<_> = resolution
                    .conflicts
                    .iter()
                    .map(|conflict| (conflict.subject_title.as_deref(), conflict.kind()))
                    .collect();
                let conflict = (Some("Dependency"), ResolutionConflictKind::Unavailable);
                let expected = if expected.is_some() {
                    vec![]
                } else {
                    vec![conflict]
                };
                assert_eq!(conflicts, expected, "{loader}");
            }
        }
    }

    #[tokio::test]
    async fn resolve_content_preserves_provider_status_errors() {
        let fixture = ProviderFixture::new(
            vec![provider_project("root", "Root")],
            HashMap::from([("root".to_string(), ProviderResponse::Status(503))]),
        )
        .await;

        let error = resolve_content(
            &fixture.service,
            &resolver_target(),
            &[selection("modrinth:root", ContentKind::Mod)],
            &ContentManifest::default(),
            &LiveManagedContent::default(),
        )
        .await
        .expect_err("provider status must remain an error");

        assert!(matches!(
            error,
            ResolutionError::Provider(ContentError::Provider(error)) if error.status() == Some(503)
        ));
    }

    #[tokio::test]
    async fn resolve_content_preserves_selected_incompatibility_order() {
        let fixture = ProviderFixture::new(
            vec![
                provider_project("first", "First"),
                provider_project("second", "Second"),
            ],
            HashMap::from([
                (
                    "first".to_string(),
                    provider_versions(vec![provider_version(
                        "first-v1",
                        "first",
                        vec![provider_dependency("second", None, "incompatible")],
                    )]),
                ),
                (
                    "second".to_string(),
                    provider_versions(vec![provider_version(
                        "second-v1",
                        "second",
                        vec![provider_dependency("first", None, "incompatible")],
                    )]),
                ),
            ]),
        )
        .await;

        let resolution = resolve_content(
            &fixture.service,
            &resolver_target(),
            &[
                selection("modrinth:first", ContentKind::Mod),
                selection("modrinth:second", ContentKind::Mod),
            ],
            &ContentManifest::default(),
            &LiveManagedContent::default(),
        )
        .await
        .expect("resolve selected incompatibilities");

        assert_eq!(resolution.conflicts.len(), 2);
        assert_eq!(
            resolution.conflicts[0].reason,
            ResolutionConflictReason::SelectedIncompatibility {
                other_project_id: "second".to_string(),
            }
        );
        assert_eq!(
            resolution.conflicts[0].subject_title.as_deref(),
            Some("First")
        );
        assert_eq!(
            resolution.conflicts[1].reason,
            ResolutionConflictReason::SelectedIncompatibility {
                other_project_id: "first".to_string(),
            }
        );
        assert_eq!(
            resolution.conflicts[1].subject_title.as_deref(),
            Some("Second")
        );
    }

    fn file(name: &str, size: Option<u64>) -> FileRef {
        FileRef {
            url: format!("https://example.invalid/{name}"),
            filename: name.to_string(),
            sha1: Some("a".repeat(40)),
            sha512: Some("a".repeat(128)),
            size: size.or(Some(1)),
            primary: true,
        }
    }

    fn version(id: &str, channel: ReleaseChannel, files: Vec<FileRef>) -> ContentVersion {
        ContentVersion {
            id: id.to_string(),
            name: format!("Mod {id}"),
            version_number: id.to_string(),
            game_versions: vec!["1.21.6".to_string()],
            loaders: vec!["fabric".to_string()],
            channel,
            published: None,
            downloads: 0,
            files,
            dependencies: Vec::new(),
        }
    }

    fn selection(id: &str, kind: ContentKind) -> ResolutionSelection {
        ResolutionSelection {
            canonical_id: id.to_string(),
            kind,
            version_id: None,
        }
    }

    fn resolved_item(project_id: &str, incompatible_with: Option<&str>) -> ResolvedContentItem {
        ResolvedContentItem {
            canonical_id: CanonicalId::for_project(ProviderId::Modrinth, project_id),
            provider: ProviderId::Modrinth,
            project_id: project_id.to_string(),
            kind: ContentKind::Mod,
            version_id: "v1".to_string(),
            version_number: "1".to_string(),
            title: project_id.to_string(),
            file: file(&format!("{project_id}.jar"), None),
            dependencies: incompatible_with
                .map(|other| {
                    vec![ContentDependency {
                        project_id: Some(other.to_string()),
                        version_id: None,
                        kind: DependencyKind::Incompatible,
                    }]
                })
                .unwrap_or_default(),
            reason: ResolutionReason::Selected,
            already_installed: false,
            update: false,
        }
    }

    fn selected_conflicts(items: &[ResolvedContentItem]) -> Vec<ResolutionConflict> {
        let mut conflicts = Vec::new();
        append_selected_incompatibility_conflicts(items, &mut conflicts);
        conflicts
    }

    fn target(supports_mods: bool) -> ResolutionTarget {
        ResolutionTarget {
            loader: if supports_mods { "fabric" } else { "vanilla" }.to_string(),
            game_version: "1.21.6".to_string(),
            supports_mods,
        }
    }

    fn plan_state() -> ContentPlanState {
        ContentPlanState {
            instance_id: crate::instances::model::InstanceId::new(),
            instance_revision: 4,
            target: target(true),
            fingerprint: [7; 32],
        }
    }

    #[test]
    fn plan_freshness_rejects_each_changed_precondition_and_expiry() {
        let state = plan_state();
        let now = std::time::Instant::now();
        let plan = TargetedPlan {
            state: state.clone(),
            resolution: ContentResolution {
                items: Vec::new(),
                conflicts: Vec::new(),
            },
            expires_at: now + std::time::Duration::from_secs(60),
            existing_files: Vec::new(),
        };
        assert!(plan.validate_at(&state, now).is_ok());
        let mut replacements = vec![state.clone(); 5];
        replacements[0].instance_id = crate::instances::model::InstanceId::new();
        replacements[1].instance_revision += 1;
        replacements[2].target.loader = "quilt".into();
        replacements[3].target.game_version = "1.20.1".into();
        replacements[4].fingerprint = [8; 32];
        for replacement in replacements {
            assert!(matches!(
                plan.validate_at(&replacement, now),
                Err(PlanValidationError::TargetChanged)
            ));
        }
        assert!(matches!(
            plan.validate_at(&state, plan.expires_at),
            Err(PlanValidationError::Expired)
        ));
    }

    #[test]
    fn explicit_conflict_decision_never_overrides_a_missing_dependency() {
        let state = plan_state();
        let mut plan = TargetedPlan {
            state: state.clone(),
            resolution: ContentResolution {
                items: Vec::new(),
                conflicts: vec![ResolutionConflict {
                    canonical_id: None,
                    subject_title: None,
                    reason: ResolutionConflictReason::SelectedIncompatibility {
                        other_project_id: "other".into(),
                    },
                }],
            },
            expires_at: std::time::Instant::now() + std::time::Duration::from_secs(60),
            existing_files: Vec::new(),
        };
        assert!(matches!(
            plan.authorized_files(&state, false),
            Err(PlanValidationError::IncompatibilityDecisionRequired)
        ));
        assert!(plan.authorized_files(&state, true).is_ok());
        plan.resolution
            .conflicts
            .push(unavailable_conflict(&CanonicalId(
                "modrinth:missing".into(),
            )));
        assert!(matches!(
            plan.authorized_files(&state, true),
            Err(PlanValidationError::Unavailable)
        ));
    }

    #[test]
    fn draft_targets_validate_loader_identity_without_inventing_support() {
        assert!(!validated_target("vanilla", "1.21.6").unwrap().supports_mods);
        assert!(
            validated_target("neoforge", "1.21.6")
                .unwrap()
                .supports_mods
        );
        assert!(validated_target("unknown-loader", "1.21.6").is_err());
        assert!(validated_target("fabric", "").is_err());
        assert!(validated_target("fabric", "1.21.6\nother").is_err());
    }

    fn versions(specs: &[(&str, ReleaseChannel, bool)]) -> Vec<ContentVersion> {
        specs
            .iter()
            .map(|(id, channel, has_file)| {
                let files = if *has_file {
                    vec![file(&format!("{id}.jar"), None)]
                } else {
                    Vec::new()
                };
                version(id, *channel, files)
            })
            .collect()
    }

    #[test]
    fn picks_prefer_the_newest_release_with_a_file_in_any_provider_order() {
        use ReleaseChannel::{Beta, Release};
        let mixed = versions(&[("beta-1", Beta, true), ("rel-1", Release, true)]);
        assert_eq!(newest(mixed.iter()).unwrap().id, "rel-1");
        let fileless = versions(&[("rel-1", Release, false), ("beta-1", Beta, true)]);
        assert_eq!(newest(fileless.iter()).unwrap().id, "beta-1");
        let mut dated = versions(&[("release-a", Release, true), ("release-b", Release, true)]);
        dated[0].published = Some("2026-01-01T00:00:00Z".to_string());
        dated[1].published = Some("2026-02-01T00:00:00Z".to_string());
        assert_eq!(newest(dated.iter()).unwrap().id, "release-b");
        dated.reverse();
        assert_eq!(newest(dated.iter()).unwrap().id, "release-b");

        let releases = versions(&[("rel-2", Release, true), ("rel-1", Release, true)]);
        assert_eq!(newer_version(&releases, "rel-1").unwrap().id, "rel-2");
        assert!(newer_version(&releases, "rel-2").is_none());
        assert_eq!(newer_version(&releases, "old-gone").unwrap().id, "rel-2");
        assert!(newer_version(&[], "old-gone").is_none());
        let beta_current = versions(&[("beta-2", Beta, true), ("rel-1", Release, true)]);
        assert_eq!(newer_version(&beta_current, "beta-2").unwrap().id, "rel-1");

        let mut channels = versions(&[
            ("rel-1", Release, true),
            ("beta-2", Beta, true),
            ("beta-3", Beta, true),
        ]);
        for (version, day) in channels.iter_mut().zip(1..) {
            version.published = Some(format!("2026-01-0{day}T00:00:00Z"));
        }
        assert!(newer_version(&channels, "rel-1").is_none());
        assert_eq!(newer_version(&channels, "beta-2").unwrap().id, "beta-3");
        assert!(newer_version(&channels, "beta-3").is_none());
    }

    #[test]
    fn pick_filtered_version_ranks_only_matching_versions() {
        let mut forge = version(
            "forge-rel",
            ReleaseChannel::Release,
            vec![file("forge.jar", None)],
        );
        forge.loaders = vec!["forge".to_string()];
        forge.game_versions = vec!["1.20.1".to_string()];
        let versions = vec![
            forge,
            version(
                "fabric-beta",
                ReleaseChannel::Beta,
                vec![file("beta.jar", None)],
            ),
        ];
        let fabric = LoaderGameFilter {
            loader: Some("fabric".to_string()),
            game_version: None,
        };
        let forge_1_20_1 = LoaderGameFilter {
            loader: Some("forge".to_string()),
            game_version: Some("1.20.1".to_string()),
        };
        let unmatched = LoaderGameFilter {
            loader: Some("fabric".to_string()),
            game_version: Some("1.20.1".to_string()),
        };
        assert_eq!(
            pick_filtered_version(&versions, &LoaderGameFilter::default())
                .unwrap()
                .id,
            "forge-rel"
        );
        assert_eq!(
            pick_filtered_version(&versions, &fabric).unwrap().id,
            "fabric-beta"
        );
        assert_eq!(
            pick_filtered_version(&versions, &forge_1_20_1).unwrap().id,
            "forge-rel"
        );
        assert!(pick_filtered_version(&versions, &unmatched).is_none());
    }

    #[test]
    fn the_filter_of_a_target_refuses_other_games_and_loaders() {
        let target = target(true);
        let mut wrong_game = version(
            "wrong-game",
            ReleaseChannel::Release,
            vec![file("wrong.jar", None)],
        );
        wrong_game.game_versions = vec!["1.20.1".to_string()];
        let mut wrong_loader = version(
            "wrong-loader",
            ReleaseChannel::Release,
            vec![file("wrong-loader.jar", None)],
        );
        wrong_loader.loaders = vec!["forge".to_string()];

        for version in [wrong_game, wrong_loader] {
            assert!(!target.filter_for(ContentKind::Mod).matches(&version));
        }
    }

    #[test]
    fn artifact_selection_requires_one_unambiguous_file() {
        let none = version("none", ReleaseChannel::Release, Vec::new());
        assert!(unambiguous_install_artifact(&none).is_err());

        let mut first = file("first.jar", Some(1));
        first.primary = false;
        let mut second = file("second.jar", Some(1));
        second.primary = false;
        let ambiguous = version("ambiguous", ReleaseChannel::Release, vec![first, second]);
        assert!(unambiguous_install_artifact(&ambiguous).is_err());

        let single = version(
            "single",
            ReleaseChannel::Release,
            vec![file("single.jar", Some(1))],
        );
        assert_eq!(
            unambiguous_install_artifact(&single)
                .expect("single primary")
                .filename,
            "single.jar"
        );
    }

    #[test]
    fn installed_conflicts_follow_both_edge_directions_and_exact_versions() {
        let candidate = CanonicalId::for_project(ProviderId::Modrinth, "candidate");
        let release = |id: &str| version(id, ReleaseChannel::Release, vec![file("c.jar", None)]);
        let conflicts =
            |update: &ContentVersion, own: &CanonicalId, installed: &[ManifestEntry]| {
                version_conflicts_with_installed(update, own, installed, true)
            };

        // The candidate declares another installed project incompatible.
        let mut update = release("v1");
        update.dependencies.push(incompatible("other", None));
        let other = installed_entry("other", "v1", Vec::new());
        assert!(conflicts(&update, &candidate, std::slice::from_ref(&other)));
        let replaced = CanonicalId::for_project(ProviderId::Modrinth, "other");
        assert!(!conflicts(&update, &replaced, std::slice::from_ref(&other)));
        assert!(!conflicts(&update, &candidate, &[]));

        // Installed content declares the candidate incompatible, optionally
        // only one exact version of it.
        for (project, pin, blocked_v1, blocked_v2) in [
            ("candidate", None, true, true),
            ("candidate", Some("candidate-v1"), true, false),
            ("", Some("candidate-v1"), true, false),
        ] {
            let installed = installed_entry(
                "installed",
                "installed-v1",
                vec![incompatible(project, pin)],
            );
            let mut manifest = ContentManifest::default();
            manifest.try_upsert(installed.clone()).unwrap();
            let live = LiveManagedContent::from_entries(manifest.entries());
            for (id, blocked) in [("candidate-v1", blocked_v1), ("candidate-v2", blocked_v2)] {
                let installed = std::slice::from_ref(&installed);
                assert_eq!(
                    conflicts(&release(id), &candidate, installed),
                    blocked,
                    "{project} {pin:?} {id}"
                );
                assert_eq!(
                    installed_entries_incompatible_with(&manifest, &candidate, id, &live).len(),
                    usize::from(blocked),
                    "{project} {pin:?} {id}"
                );
            }
        }

        // An installed exact requirement blocks replacing its dependency version.
        for project in [Some("candidate"), None] {
            let dependent = installed_entry(
                "dependent",
                "dependent-v1",
                vec![ContentDependency {
                    project_id: project.map(str::to_string),
                    version_id: Some("candidate-v1".to_string()),
                    kind: DependencyKind::Required,
                }],
            );
            let installed = [
                installed_entry("candidate", "candidate-v1", Vec::new()),
                dependent,
            ];
            assert!(!conflicts(&release("candidate-v1"), &candidate, &installed));
            assert!(conflicts(&release("candidate-v2"), &candidate, &installed));
        }
    }

    #[test]
    fn only_live_installed_entries_create_reverse_conflicts() {
        let candidate = CanonicalId::for_project(ProviderId::Modrinth, "candidate");
        let entry = installed_entry("installed", "v1", vec![incompatible("candidate", None)]);
        let mut manifest = ContentManifest::default();
        manifest.try_upsert(entry).unwrap();
        let conflicts = |live: &LiveManagedContent| {
            installed_entries_incompatible_with(&manifest, &candidate, "candidate-v1", live).len()
        };
        assert_eq!(
            conflicts(&LiveManagedContent::from_entries(manifest.entries())),
            1
        );
        assert_eq!(conflicts(&LiveManagedContent::default()), 0);
    }

    #[test]
    fn version_only_dependencies_are_canonicalized_to_their_projects() {
        let dependencies = vec![
            ContentDependency {
                project_id: None,
                version_id: Some("required-version".to_string()),
                kind: DependencyKind::Required,
            },
            ContentDependency {
                project_id: None,
                version_id: Some("incompatible-version".to_string()),
                kind: DependencyKind::Incompatible,
            },
        ];
        let identity = |project_id: &str, version_id: &str| VersionIdentity {
            provider: ProviderId::Modrinth,
            project_id: project_id.to_string(),
            version_id: version_id.to_string(),
            game_versions: Vec::new(),
            loaders: Vec::new(),
            dependencies: Vec::new(),
            title: None,
            size: None,
        };
        let versions = HashMap::from([
            (
                "required-version".to_string(),
                identity("required-project", "required-version"),
            ),
            (
                "incompatible-version".to_string(),
                identity("incompatible-project", "incompatible-version"),
            ),
        ]);

        let canonical = canonicalize_version_only_dependencies(&dependencies, &versions);

        assert_eq!(canonical[0].project_id.as_deref(), Some("required-project"));
        assert_eq!(
            canonical[1].project_id.as_deref(),
            Some("incompatible-project")
        );
        assert_eq!(canonical[0].version_id.as_deref(), Some("required-version"));
    }

    #[test]
    fn version_only_update_incompatibilities_are_canonicalized_and_exact() {
        let dependency = ContentDependency {
            project_id: None,
            version_id: Some("installed-v1".to_string()),
            kind: DependencyKind::Incompatible,
        };
        assert!(has_unresolved_version_only_incompatibility(
            std::slice::from_ref(&dependency)
        ));
        let identity = VersionIdentity {
            provider: ProviderId::Modrinth,
            project_id: "installed".to_string(),
            version_id: "installed-v1".to_string(),
            game_versions: Vec::new(),
            loaders: Vec::new(),
            dependencies: Vec::new(),
            title: None,
            size: None,
        };
        let dependencies = canonicalize_version_only_dependencies(
            &[dependency],
            &HashMap::from([("installed-v1".to_string(), identity)]),
        );
        assert!(!has_unresolved_version_only_incompatibility(&dependencies));

        let own = CanonicalId::for_project(ProviderId::Modrinth, "candidate");
        let installed = |version_id: &str| installed_entry("installed", version_id, Vec::new());
        let mut update = version(
            "candidate-v2",
            ReleaseChannel::Release,
            vec![file("candidate.jar", None)],
        );
        update.dependencies = dependencies;

        assert!(version_conflicts_with_installed(
            &update,
            &own,
            &[installed("installed-v1")],
            true,
        ));
        assert!(!version_conflicts_with_installed(
            &update,
            &own,
            &[installed("installed-v2")],
            true,
        ));
    }

    #[test]
    fn selected_incompatibilities_honor_exact_version_ids() {
        let with_pin = |pin: &str| {
            let mut first = resolved_item("first", Some("second"));
            first.dependencies[0].version_id = Some(pin.to_string());
            selected_conflicts(&[first, resolved_item("second", None)])
        };
        assert!(with_pin("different-version").is_empty());
        let conflicts = with_pin("v1");
        assert_eq!(conflicts.len(), 1);
        assert_eq!(conflicts[0].kind(), ResolutionConflictKind::Incompatible);
    }

    #[test]
    fn installable_kinds_follow_the_target_and_modpacks_are_never_added() {
        use ContentKind::{Mod, Modpack, ResourcePack, ShaderPack};
        for (kind, vanilla, modded) in [
            (ResourcePack, true, true),
            (ShaderPack, true, true),
            (Mod, false, true),
            (Modpack, false, false),
        ] {
            assert_eq!(
                require_installable_kind(kind, &target(false)).is_ok(),
                vanilla
            );
            assert_eq!(
                require_installable_kind(kind, &target(true)).is_ok(),
                modded
            );
        }
    }

    #[test]
    fn selected_kind_must_match_provider_metadata() {
        let id = CanonicalId::for_project(ProviderId::Modrinth, "project");
        let metadata = HashMap::from([(
            id,
            ProjectMetadata {
                kind: ContentKind::Mod,
                title: "Project".to_string(),
                icon_url: None,
            },
        )]);
        let forged = selection("modrinth:project", ContentKind::ResourcePack);

        assert!(validate_selected_kinds(&[forged], &metadata, &target(true)).is_err());
        assert!(validate_selected_kinds(&[], &metadata, &target(true)).is_err());
    }

    #[test]
    fn manifest_metadata_alone_is_not_installed_content() {
        let entry = installed_entry("project", "v1", Vec::new());
        assert_eq!(
            resolved_install_state(Some(&entry), &LiveManagedContent::default(), "v1"),
            (false, false)
        );
        assert_eq!(
            resolved_install_state(
                Some(&entry),
                &LiveManagedContent::from_entries(std::iter::once(&entry)),
                "v1",
            ),
            (true, false)
        );
    }

    #[test]
    fn resolution_to_install_includes_only_fresh_and_updated_items() {
        let resolved = |id: &str, size: u64, already: bool, update: bool| ResolvedContentItem {
            canonical_id: CanonicalId(format!("modrinth:{id}")),
            provider: ProviderId::Modrinth,
            project_id: id.to_string(),
            kind: ContentKind::Mod,
            version_id: format!("{id}-v"),
            version_number: "1".to_string(),
            title: id.to_string(),
            file: file(&format!("{id}.jar"), Some(size)),
            dependencies: Vec::new(),
            reason: ResolutionReason::Selected,
            already_installed: already,
            update,
        };
        let resolution = ContentResolution {
            items: vec![
                resolved("fresh", 100, false, false),
                resolved("update", 200, true, true),
                resolved("skip", 400, true, false),
            ],
            conflicts: Vec::new(),
        };

        let planned = resolution.to_install().expect("valid install plan");

        assert_eq!(planned.len(), 2);
        assert_eq!(planned[0].project_id, "fresh");
        assert_eq!(planned[1].project_id, "update");
    }
}
