use serde::{Deserialize, Serialize};
use ts_rs::TS;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
pub enum ContentKind {
    Mod,
    Modpack,
    ResourcePack,
    ShaderPack,
}

impl ContentKind {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Mod => "mod",
            Self::Modpack => "modpack",
            Self::ResourcePack => "resource_pack",
            Self::ShaderPack => "shader_pack",
        }
    }

    /// The folder of an instance that this kind goes into. A modpack has none,
    /// because it becomes an instance of its own.
    pub fn install_subdir(self) -> Option<&'static str> {
        match self {
            Self::Mod => Some("mods"),
            Self::ResourcePack => Some("resourcepacks"),
            Self::ShaderPack => Some("shaderpacks"),
            Self::Modpack => None,
        }
    }

    /// Whether Modrinth tags this kind with the mod loader. Resource packs are
    /// tagged `minecraft` and shaders `iris` or `optifine`, so filtering those
    /// by the loader would find nothing.
    pub fn filters_by_loader(self) -> bool {
        matches!(self, Self::Mod | Self::Modpack)
    }

    /// Whether this kind needs a mod loader. Resource packs and shaders work in
    /// vanilla.
    pub fn requires_mod_loader(self) -> bool {
        matches!(self, Self::Mod)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
pub enum ProviderId {
    Modrinth,
    /// A modpack archive imported from a file; its project ID is the archive's SHA-512.
    Local,
}

impl ProviderId {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Modrinth => "modrinth",
            Self::Local => "local",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SortOrder {
    #[default]
    Relevance,
    Downloads,
    Follows,
    Newest,
    Updated,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ContentQuery {
    pub kind: ContentKind,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub search: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub loader: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub game_version: Option<String>,
    #[serde(default)]
    pub categories: Vec<String>,
    #[serde(default)]
    pub sort: SortOrder,
    #[serde(default)]
    pub offset: u32,
    pub limit: u32,
}

impl ContentQuery {
    pub fn new(kind: ContentKind) -> Self {
        Self {
            kind,
            search: None,
            loader: None,
            game_version: None,
            categories: Vec::new(),
            sort: SortOrder::default(),
            offset: 0,
            limit: 40,
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct LoaderGameFilter {
    pub loader: Option<String>,
    pub game_version: Option<String>,
}

impl LoaderGameFilter {
    /// A value that is missing or empty allows everything.
    pub fn matches(&self, version: &ContentVersion) -> bool {
        let allows = |wanted: &Option<String>, listed: &[String]| {
            let wanted = wanted.as_ref().filter(|wanted| !wanted.is_empty());
            wanted.is_none_or(|wanted| listed.contains(wanted))
        };
        allows(&self.loader, &version.loaders) && allows(&self.game_version, &version.game_versions)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
pub struct Page<T> {
    pub items: Vec<T>,
    pub offset: u32,
    pub limit: u32,
    pub total: u64,
}

/// The ID of a project, with its provider in front (`modrinth:AABBCC`).
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize, TS)]
pub struct CanonicalId(pub String);

impl CanonicalId {
    pub fn for_project(provider: ProviderId, project_id: &str) -> Self {
        Self(format!("{}:{}", provider.as_str(), project_id))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }

    pub fn provider(&self) -> Option<ProviderId> {
        match self.0.split_once(':')?.0 {
            "modrinth" => Some(ProviderId::Modrinth),
            "local" => Some(ProviderId::Local),
            _ => None,
        }
    }

    pub fn project_id(&self) -> &str {
        self.0.split_once(':').map(|(_, id)| id).unwrap_or(&self.0)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
pub struct FileRef {
    pub url: String,
    pub filename: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub sha1: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub sha512: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub size: Option<u64>,
    #[serde(default)]
    pub primary: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
pub enum DependencyKind {
    Required,
    Optional,
    Incompatible,
    Embedded,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(deny_unknown_fields)]
pub struct ContentDependency {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub project_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub version_id: Option<String>,
    pub kind: DependencyKind,
}

impl ContentDependency {
    /// Whether this needs the given project. A record that only names a version
    /// finds the project through the version installed for it.
    pub fn requires_project(&self, project_id: &str, current_version_id: &str) -> bool {
        if self.kind != DependencyKind::Required {
            return false;
        }
        match self.project_id.as_deref() {
            Some(required_project) => required_project == project_id,
            None => self.version_id.as_deref() == Some(current_version_id),
        }
    }

    /// Whether `candidate_version_id` in place of the current version would
    /// break an exact version requirement.
    pub fn rejects_required_version(
        &self,
        project_id: &str,
        current_version_id: &str,
        candidate_version_id: &str,
    ) -> bool {
        self.requires_project(project_id, current_version_id)
            && self
                .version_id
                .as_deref()
                .is_some_and(|required| required != candidate_version_id)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
pub enum ReleaseChannel {
    Release,
    Beta,
    Alpha,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
pub struct ContentVersion {
    pub id: String,
    pub name: String,
    pub version_number: String,
    #[serde(default)]
    pub game_versions: Vec<String>,
    #[serde(default)]
    pub loaders: Vec<String>,
    pub channel: ReleaseChannel,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub published: Option<String>,
    #[serde(default)]
    pub downloads: u64,
    #[serde(default)]
    pub files: Vec<FileRef>,
    /// Not for the page: a large modpack names hundreds in each of its versions.
    #[serde(skip)]
    pub dependencies: Vec<ContentDependency>,
}

impl ContentVersion {
    /// The file to install for this version. Several primary files, or several
    /// files without one, are ambiguous and give nothing.
    pub fn primary_file(&self) -> Option<&FileRef> {
        let mut primaries = self.files.iter().filter(|file| file.primary);
        let first_primary = primaries.next();
        match (first_primary, primaries.next(), self.files.as_slice()) {
            (Some(file), None, _) => Some(file),
            (None, None, [file]) => Some(file),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
pub struct CanonicalContent {
    pub canonical_id: CanonicalId,
    pub kind: ContentKind,
    pub provider: ProviderId,
    pub project_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub slug: Option<String>,
    pub title: String,
    #[serde(default)]
    pub author: String,
    #[serde(default)]
    pub summary: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub icon_url: Option<String>,
    /// The screenshot its author chose to represent it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub cover_url: Option<String>,
    #[serde(default)]
    pub downloads: u64,
    #[serde(default)]
    pub follows: u64,
    #[serde(default)]
    pub categories: Vec<String>,
    #[serde(default)]
    pub game_versions: Vec<String>,
    /// The one that Axial chooses first leads.
    #[serde(default)]
    pub loaders: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub updated: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProjectMetadata {
    pub kind: ContentKind,
    pub title: String,
    pub icon_url: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
pub struct GalleryImage {
    pub url: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub title: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
pub struct ContentDetail {
    #[serde(flatten)]
    pub content: CanonicalContent,
    #[serde(default)]
    pub body: String,
    #[serde(default)]
    pub gallery: Vec<GalleryImage>,
    #[serde(default)]
    pub versions: Vec<ContentVersion>,
}

/// The project and version that published a file. The caller supplies the kind
/// of content, because the lookup by hash doesn't report one.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct VersionIdentity {
    pub provider: ProviderId,
    pub project_id: String,
    pub version_id: String,
    #[serde(default)]
    pub game_versions: Vec<String>,
    #[serde(default)]
    pub loaders: Vec<String>,
    #[serde(default)]
    pub dependencies: Vec<ContentDependency>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    /// The size of the file that this was looked up for.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub size: Option<u64>,
}
