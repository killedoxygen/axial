//! Newer versions of the mods at fault, to be tried in the private copy before
//! anybody recommends them.

use super::{
    finder::Finder,
    model::FixStep,
    pack::{Pack, Set},
};
use crate::{
    content::{
        model::ContentKind,
        resolve::{ResolutionSelection, newer_version},
    },
    instances::model::InstanceId,
    launch::tool::blocking,
    network::{
        Checksum, DownloadRequest, HashAlgorithm, IntegrityPolicy, OriginPolicy, ResponseLimits,
    },
    tasks::CancellationToken,
};
use std::{collections::BTreeSet, io, sync::Arc};

/// Trying an update must stay cheap.
const MAX_BYTES: u64 = 96 << 20;

pub(super) struct Plan {
    pub(super) steps: Vec<FixStep>,
    /// Files that the new versions take the place of.
    pub(super) replaced: BTreeSet<String>,
    pub(super) files: Vec<(String, Arc<Vec<u8>>)>,
}

/// Nothing unless every fault has a mod with a newer version.
pub(super) async fn plan(
    finder: &Finder,
    id: &InstanceId,
    pack: &Pack,
    groups: &[Set],
    cancel: &CancellationToken,
) -> Option<Plan> {
    let (mutations, instance) = (finder.mutations.clone(), id.clone());
    let context = move || {
        let context = mutations.instance_context(&instance);
        context.map_err(io::Error::other)
    };
    let (target, manifest, _) = blocking(context).await.ok()?;
    let filter = target.filter_for(ContentKind::Mod);
    let mut selections = Vec::new();
    for group in groups {
        let before = selections.len();
        for who in group {
            let file = pack.mods[*who].file.as_str();
            let mut entries = manifest.entries().iter();
            let entry = entries.find(|entry| {
                entry.kind() == ContentKind::Mod
                    && entry
                        .managed_filename()
                        .is_some_and(|name| name.as_str() == file)
            });
            let Some(entry) = entry else { continue };
            let versions = finder
                .content
                .versions(entry.canonical_id(), &filter)
                .await
                .ok()?;
            if let Some(newer) = newer_version(&versions, entry.version_id()) {
                selections.push(ResolutionSelection {
                    canonical_id: entry.canonical_id().0.clone(),
                    kind: ContentKind::Mod,
                    version_id: Some(newer.id.clone()),
                });
            }
        }
        if selections.len() == before {
            return None;
        }
    }
    let plan = finder
        .mutations
        .plan(&finder.content, id, &selections)
        .await
        .ok()?;
    let wanted = plan.authorized_files(plan.state(), false).ok()?;
    if wanted.iter().filter_map(|file| file.file.size).sum::<u64>() > MAX_BYTES {
        return None;
    }
    let items = &plan.resolution().items;
    let mut out = Plan {
        steps: Vec::new(),
        replaced: BTreeSet::new(),
        files: Vec::new(),
    };
    for file in wanted {
        let hash = Checksum::from_hex(HashAlgorithm::Sha512, file.file.sha512.as_deref()?).ok()?;
        let origin = url::Url::parse(&file.file.url).ok()?.origin();
        let request = DownloadRequest::get(
            &file.file.url,
            OriginPolicy::https([origin.ascii_serialization()], 0).ok()?,
            ResponseLimits::new(MAX_BYTES, MAX_BYTES),
            IntegrityPolicy::Checksum {
                checksum: hash,
                expected_size: file.file.size,
            },
        );
        let bytes = finder.client.fetch_public(request, cancel).await.ok()?;
        let old = manifest.find(&file.canonical_id);
        let old_name = old.and_then(|entry| entry.managed_filename());
        out.replaced
            .extend(old_name.map(|name| name.as_str().to_owned()));
        let title = file.title.or_else(|| Some(old?.title()?.to_owned()));
        out.steps.push(FixStep {
            title: title.unwrap_or_else(|| file.file.filename.clone()),
            version: items
                .iter()
                .find(|item| item.version_id == file.version_id)
                .map_or(String::new(), |item| item.version_number.clone()),
            canonical_id: file.canonical_id,
            version_id: file.version_id,
            is_new: old.is_none(),
        });
        out.files
            .push((file.file.filename, Arc::new(bytes.into_bytes())));
    }
    Some(out)
}
