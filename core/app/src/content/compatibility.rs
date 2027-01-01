//! Which instance fits the content a player picked before having one? Scores
//! every pair of loader and Minecraft version that the picks support, and ranks
//! the ones that lose the least first.

use super::catalog::ContentService;
use super::model::LoaderGameFilter;
use super::model::{CanonicalId, ContentKind, ContentVersion};
use super::resolve::{ResolutionError, ResolutionSelection};
use super::shaders;
use axial_minecraft::LoaderComponentId;
use serde::Serialize;
use ts_rs::TS;

/// Breaks ties. Fabric comes first because most of Modrinth is made for it.
const LOADER_RANK: [LoaderComponentId; 4] = [
    LoaderComponentId::Fabric,
    LoaderComponentId::NeoForge,
    LoaderComponentId::Forge,
    LoaderComponentId::Quilt,
];

/// What fits the picks of the create page. A pinned version only counts with
/// its own loaders and Minecraft versions.
pub async fn compatibility(
    service: &ContentService,
    selections: &[ResolutionSelection],
) -> Result<Vec<CompatCandidate>, ResolutionError> {
    let items = supported(service, selections).await?;
    Ok(rank_candidates(&items))
}

/// The loaders with which any of these run in this version of Minecraft, the best first.
pub async fn loaders_for(
    service: &ContentService,
    selections: &[ResolutionSelection],
    game_version: &str,
) -> Result<Vec<LoaderComponentId>, ResolutionError> {
    let items = supported(service, selections).await?;
    if items.iter().all(|item| !item.kind.requires_mod_loader()) {
        // Something that they need is a mod, and they don't say for which loader.
        return Ok(LOADER_RANK.to_vec());
    }
    let candidates = rank_among(&items, vec![game_version.to_owned()]);
    let loaders = candidates.iter().filter_map(CompatCandidate::component_id);
    Ok(loaders.collect())
}

/// What the provider says about where these run.
async fn supported(
    service: &ContentService,
    selections: &[ResolutionSelection],
) -> Result<Vec<CompatItem>, ResolutionError> {
    if selections.is_empty() {
        return Ok(Vec::new());
    }
    let mut seen = std::collections::HashSet::new();
    if selections
        .iter()
        .any(|selection| !seen.insert(selection.canonical_id.as_str()))
    {
        return Err(ResolutionError::DuplicateSelection);
    }
    let ids: Vec<CanonicalId> = selections
        .iter()
        .map(|selection| CanonicalId(selection.canonical_id.clone()))
        .collect();
    let metadata = service.metadata(&ids).await?;
    let mut items = Vec::with_capacity(selections.len());
    let mut shader_loaders = None;
    for selection in selections {
        let id = CanonicalId(selection.canonical_id.clone());
        let project = metadata.get(&id);
        if project.is_some_and(|project| project.kind != selection.kind) {
            return Err(ResolutionError::SelectedKindChanged);
        }
        if selection.kind == ContentKind::Modpack {
            return Err(ResolutionError::ModpackRequiresInstance);
        }
        let versions = if project.is_some() {
            match service.versions(&id, &LoaderGameFilter::default()).await {
                Ok(versions) => versions,
                Err(error) if error.is_not_found() => Vec::new(),
                Err(error) => return Err(error.into()),
            }
        } else {
            Vec::new()
        };
        let versions = versions.into_iter().filter(|version| {
            let chosen = selection.version_id.as_ref();
            chosen.is_none_or(|id| &version.id == id)
        });
        let versions: Vec<_> = versions.map(compat_version).collect();
        let versions = if selection.kind == ContentKind::ShaderPack {
            let loaders = match &shader_loaders {
                Some(loaders) => loaders,
                None => shader_loaders.insert(shader_loader_versions(service).await?),
            };
            run_by(loaders, &versions)
        } else {
            versions
        };
        items.push(CompatItem {
            canonical_id: id,
            title: project
                .map(|project| project.title.clone())
                .unwrap_or_else(|| "Unavailable content".into()),
            kind: selection.kind,
            versions,
        });
    }
    Ok(items)
}

fn compat_version(version: ContentVersion) -> CompatVersion {
    let installable = version.primary_file().is_some();
    CompatVersion::from_provider(version.loaders, version.game_versions, installable)
}

async fn shader_loader_versions(
    service: &ContentService,
) -> Result<Vec<CompatVersion>, ResolutionError> {
    let mut versions = Vec::new();
    for loader in &shaders::OFFERED {
        let id = CanonicalId(loader.selection().canonical_id);
        let found = service.versions(&id, &LoaderGameFilter::default()).await?;
        versions.extend(found.into_iter().map(compat_version));
    }
    Ok(versions)
}

/// A shader pack runs where the mod for it runs, on the versions of Minecraft that it is for.
fn run_by(loaders: &[CompatVersion], pack: &[CompatVersion]) -> Vec<CompatVersion> {
    let is_for = |game: &&String| {
        let mut versions = pack.iter().filter(|version| version.installable);
        versions.any(|version| version.game_versions.contains(game))
    };
    let loaders = loaders.iter().map(|loader| CompatVersion {
        loaders: loader.loaders.clone(),
        game_versions: loader
            .game_versions
            .iter()
            .filter(is_for)
            .cloned()
            .collect(),
        installable: loader.installable,
    });
    loaders.collect()
}

pub struct CompatItem {
    pub canonical_id: CanonicalId,
    pub title: String,
    pub kind: ContentKind,
    pub versions: Vec<CompatVersion>,
}

pub struct CompatVersion {
    pub loaders: Vec<LoaderComponentId>,
    pub game_versions: Vec<String>,
    pub installable: bool,
}

impl CompatVersion {
    pub fn from_provider(
        loaders: Vec<String>,
        game_versions: Vec<String>,
        installable: bool,
    ) -> Self {
        Self {
            loaders: loaders
                .into_iter()
                .filter_map(|loader| loader_component_from_short_key(&loader))
                .collect(),
            game_versions,
            installable,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, TS)]
pub struct CompatDrop {
    pub canonical_id: CanonicalId,
    pub title: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, TS)]
pub struct CompatCandidate {
    /// Empty for vanilla.
    pub loader: String,
    pub loader_label: String,
    pub game_version: String,
    /// What to POST to `/instances` to create this instance.
    pub selection_id: String,
    pub summary: String,
    pub supported_count: usize,
    pub total_count: usize,
    pub complete: bool,
    pub drops: Vec<CompatDrop>,
}

impl CompatCandidate {
    pub fn component_id(&self) -> Option<LoaderComponentId> {
        loader_component_from_short_key(&self.loader)
    }
}

pub fn rank_candidates(items: &[CompatItem]) -> Vec<CompatCandidate> {
    rank_among(items, candidate_game_versions(items))
}

fn rank_among(items: &[CompatItem], game_versions: Vec<String>) -> Vec<CompatCandidate> {
    let mut candidates: Vec<CompatCandidate> = Vec::new();
    for loader in candidate_loaders(items) {
        for game_version in &game_versions {
            let drops: Vec<CompatDrop> = items
                .iter()
                .filter(|item| !item_supports(item, loader, game_version))
                .map(|item| CompatDrop {
                    canonical_id: item.canonical_id.clone(),
                    title: item.title.clone(),
                })
                .collect();
            let supported_count = items.len() - drops.len();
            if supported_count == 0 {
                continue;
            }
            candidates.push(build_candidate(
                loader,
                game_version.clone(),
                supported_count,
                items.len(),
                drops,
            ));
        }
    }

    candidates.sort_by(|a, b| {
        b.supported_count
            .cmp(&a.supported_count)
            .then_with(|| version_key(&b.game_version).cmp(&version_key(&a.game_version)))
            .then_with(|| loader_rank(&a.loader).cmp(&loader_rank(&b.loader)))
    });
    candidates
}

fn build_candidate(
    loader: Option<LoaderComponentId>,
    game_version: String,
    supported_count: usize,
    total_count: usize,
    drops: Vec<CompatDrop>,
) -> CompatCandidate {
    let complete = supported_count == total_count;
    let summary = if complete && total_count == 1 {
        "Works here".to_string()
    } else if complete {
        format!("All {total_count} work here")
    } else {
        format!("{supported_count} of {total_count} work here")
    };
    CompatCandidate {
        loader: loader
            .map(|id| id.short_key().to_string())
            .unwrap_or_default(),
        loader_label: loader
            .map(|id| id.display_name().to_string())
            .unwrap_or_else(|| "Vanilla".to_string()),
        selection_id: match loader {
            Some(id) => format!("loader_version|{}|{}", id.as_str(), game_version),
            None => format!("vanilla|{game_version}"),
        },
        game_version,
        summary,
        supported_count,
        total_count,
        complete,
        drops,
    }
}

fn item_supports(item: &CompatItem, loader: Option<LoaderComponentId>, game_version: &str) -> bool {
    item.versions.iter().any(|version| {
        if !version.installable {
            return false;
        }
        if !version
            .game_versions
            .iter()
            .any(|value| value == game_version)
        {
            return false;
        }
        if !item.kind.requires_mod_loader() {
            return true;
        }
        match loader {
            Some(loader) => version.loaders.contains(&loader),
            None => false,
        }
    })
}

/// The loaders that the picks ship for. When nothing needs a loader, vanilla is
/// the only candidate.
fn candidate_loaders(items: &[CompatItem]) -> Vec<Option<LoaderComponentId>> {
    let needs_loader = items.iter().any(|item| item.kind.requires_mod_loader());
    if !needs_loader {
        return vec![None];
    }
    let mut loaders: Vec<Option<LoaderComponentId>> = LOADER_RANK
        .iter()
        .copied()
        .filter(|loader| {
            items.iter().any(|item| {
                item.kind.requires_mod_loader()
                    && item
                        .versions
                        .iter()
                        .filter(|version| version.installable)
                        .flat_map(|version| version.loaders.iter().copied())
                        .any(|value| value == *loader)
            })
        })
        .map(Some)
        .collect();
    if loaders.is_empty() {
        loaders.push(None);
    }
    loaders
}

fn candidate_game_versions(items: &[CompatItem]) -> Vec<String> {
    let mut versions: Vec<String> = items
        .iter()
        .flat_map(|item| item.versions.iter())
        .filter(|version| version.installable)
        .flat_map(|version| version.game_versions.iter())
        .filter(|value| is_release_version(value))
        .cloned()
        .collect();
    versions.sort_by_key(|value| std::cmp::Reverse(version_key(value)));
    versions.dedup();
    versions
}

/// `1.21.6` yes, `24w14a` or `1.21.6-rc1` no. Who just wants their mods to work
/// shouldn't be sent to a snapshot.
fn is_release_version(value: &str) -> bool {
    !value.is_empty()
        && value
            .split('.')
            .all(|part| !part.is_empty() && part.chars().all(|c| c.is_ascii_digit()))
}

fn version_key(value: &str) -> Vec<u32> {
    value
        .split('.')
        .map(|part| part.parse::<u32>().unwrap_or(0))
        .collect()
}

fn loader_rank(loader: &str) -> usize {
    loader_component_from_short_key(loader)
        .and_then(|loader| LOADER_RANK.iter().position(|entry| *entry == loader))
        .unwrap_or(LOADER_RANK.len())
}

/// Loaders in the order in which Axial chooses among them.
pub(super) fn usual_first(mut loaders: Vec<String>) -> Vec<String> {
    loaders.sort_by_key(|loader| loader_rank(loader));
    loaders
}

fn loader_component_from_short_key(value: &str) -> Option<LoaderComponentId> {
    LOADER_RANK
        .iter()
        .copied()
        .find(|component| component.short_key() == value)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn item(id: &str, kind: ContentKind, loaders: &[&str], game_versions: &[&str]) -> CompatItem {
        CompatItem {
            canonical_id: CanonicalId(format!("modrinth:{id}")),
            title: id.to_string(),
            kind,
            versions: game_versions
                .iter()
                .map(|game_version| {
                    CompatVersion::from_provider(
                        loaders.iter().map(|value| value.to_string()).collect(),
                        vec![game_version.to_string()],
                        true,
                    )
                })
                .collect(),
        }
    }

    #[test]
    fn the_version_every_pick_supports_ranks_first() {
        let items = vec![
            item(
                "sodium",
                ContentKind::Mod,
                &["fabric"],
                &["1.21.4", "1.21.6"],
            ),
            item(
                "lithium",
                ContentKind::Mod,
                &["fabric"],
                &["1.21.4", "1.21.6"],
            ),
            item("iris", ContentKind::Mod, &["fabric"], &["1.21.4"]),
        ];

        let ranked = rank_candidates(&items);
        let top = &ranked[0];

        assert_eq!(top.game_version, "1.21.4");
        assert_eq!(top.loader, "fabric");
        assert!(top.complete);
        assert_eq!(top.supported_count, 3);
        assert_eq!(top.summary, "All 3 work here");
        assert_eq!(
            top.selection_id,
            "loader_version|net.fabricmc.fabric-loader|1.21.4"
        );
        assert!(top.drops.is_empty());
    }

    #[test]
    fn a_partial_candidate_names_what_it_drops() {
        let items = vec![
            item("sodium", ContentKind::Mod, &["fabric"], &["1.21.6"]),
            item("iris", ContentKind::Mod, &["fabric"], &["1.21.4"]),
        ];

        let ranked = rank_candidates(&items);

        assert!(ranked.iter().all(|candidate| !candidate.complete));
        let newest = &ranked[0];
        assert_eq!(newest.game_version, "1.21.6");
        assert_eq!(newest.summary, "1 of 2 work here");
        assert_eq!(newest.drops.len(), 1);
        assert_eq!(newest.drops[0].title, "iris");
    }

    #[test]
    fn a_plain_instance_gets_the_loader_that_runs_the_most_and_among_equals_the_usual_one() {
        let both = item(
            "both",
            ContentKind::Mod,
            &["neoforge", "fabric"],
            &["1.21.1"],
        );
        let one = item("one", ContentKind::Mod, &["neoforge"], &["1.21.1"]);
        let newer = item("newer", ContentKind::Mod, &["fabric"], &["1.21.6"]);
        let loaders = |items: &[CompatItem]| -> Vec<_> {
            let ranked = rank_among(items, vec!["1.21.1".into()]);
            ranked
                .into_iter()
                .map(|candidate| candidate.loader)
                .collect()
        };
        assert_eq!(loaders(&[newer]), [""; 0]);
        let items = [both];
        assert_eq!(loaders(&items), ["fabric", "neoforge"]);
        let [both] = items;
        assert_eq!(loaders(&[both, one]), ["neoforge", "fabric"]);
    }

    #[test]
    fn resource_packs_never_choose_a_loader_and_shaders_follow_the_mod_that_runs_them() {
        let pack = || {
            item(
                "faithful",
                ContentKind::ResourcePack,
                &["minecraft"],
                &["1.21.6"],
            )
        };
        // As a version of the pack and the versions of Iris and Oculus give it.
        let shader = || {
            let pack = [CompatVersion::from_provider(
                vec!["iris".into()],
                vec!["1.20.1".into(), "1.21.6".into()],
                true,
            )];
            let loader = |loader: &str, games: &[&str]| {
                let games = games.iter().map(|game| game.to_string()).collect();
                CompatVersion::from_provider(vec![loader.into()], games, true)
            };
            let loaders = [
                loader("fabric", &["1.20.1", "1.21.6", "26.4.1"]),
                loader("forge", &["1.20.1"]),
            ];
            CompatItem {
                versions: run_by(&loaders, &pack),
                ..item("complementary", ContentKind::ShaderPack, &[], &[])
            }
        };
        let forge_mod = item("forge-only", ContentKind::Mod, &["forge"], &["1.20.1"]);
        let sodium = item("sodium", ContentKind::Mod, &["fabric"], &["1.21.6"]);
        for (items, selection) in [
            (vec![pack()], "vanilla|1.21.6"),
            (
                vec![shader(), pack()],
                "loader_version|net.fabricmc.fabric-loader|1.21.6",
            ),
            (
                vec![shader(), forge_mod],
                "loader_version|net.minecraftforge|1.20.1",
            ),
            (
                vec![sodium, pack()],
                "loader_version|net.fabricmc.fabric-loader|1.21.6",
            ),
        ] {
            let top = &rank_candidates(&items)[0];
            assert_eq!((top.selection_id.as_str(), top.complete), (selection, true));
        }
        let vanilla = &rank_candidates(&[pack()])[0];
        assert_eq!(
            (vanilla.loader_label.as_str(), vanilla.summary.as_str()),
            ("Vanilla", "Works here")
        );
    }

    #[test]
    fn every_compatible_release_is_offered_and_snapshots_never_are() {
        let releases = [
            "26.1", "1.21.11", "1.21.10", "1.21.9", "1.21.8", "1.21.7", "1.21.6", "1.21.5",
            "1.21.4", "1.20.1", "1.19.4", "1.16.5",
        ];
        let mut versions = releases.to_vec();
        versions.extend(["24w14a", "1.21.6-rc1"]);
        let ranked = rank_candidates(&[item("wide", ContentKind::Mod, &["fabric"], &versions)]);
        let mut offered = ranked
            .iter()
            .map(|candidate| candidate.game_version.as_str())
            .collect::<Vec<_>>();
        offered.sort_unstable();
        let mut expected = releases.to_vec();
        expected.sort_unstable();
        assert_eq!(offered, expected);
    }

    #[test]
    fn a_candidate_needs_one_installable_version_with_both_loader_and_game_version() {
        let version = |loader, game: &str, installable| CompatVersion {
            loaders: vec![loader],
            game_versions: vec![game.to_string()],
            installable,
        };
        let items = [CompatItem {
            canonical_id: CanonicalId("modrinth:split".to_string()),
            title: "split".to_string(),
            kind: ContentKind::Mod,
            versions: vec![
                version(LoaderComponentId::Fabric, "26.2", true),
                version(LoaderComponentId::Forge, "1.20.1", true),
                version(LoaderComponentId::NeoForge, "26.2", false),
            ],
        }];
        let mut pairs = rank_candidates(&items)
            .into_iter()
            .map(|candidate| (candidate.loader, candidate.game_version))
            .collect::<Vec<_>>();
        pairs.sort();
        assert_eq!(
            pairs,
            [
                ("fabric".to_string(), "26.2".to_string()),
                ("forge".to_string(), "1.20.1".to_string()),
            ]
        );
    }

    #[test]
    fn mods_that_share_no_loader_still_offer_the_best_partial() {
        let items = vec![
            item("fabric-only", ContentKind::Mod, &["fabric"], &["1.21.6"]),
            item("forge-only", ContentKind::Mod, &["forge"], &["1.21.6"]),
        ];

        let ranked = rank_candidates(&items);

        assert!(!ranked.is_empty());
        assert!(
            ranked
                .iter()
                .all(|candidate| candidate.supported_count == 1)
        );
        assert_eq!(ranked[0].loader, "fabric", "fabric outranks forge on a tie");
    }
}
