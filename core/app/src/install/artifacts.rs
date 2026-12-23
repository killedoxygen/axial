//! Publication settlement shared by Vanilla and loader installations.
//!
//! Materialization receipts are deliberately not readiness. The queue activates
//! verified evidence in its metadata transaction, then acknowledges publication.
//! Every noncommitted classification keeps the original authority available.

use crate::library::GenerationPin;
use axial_minecraft::known_good::{KnownGoodActivationSource, KnownGoodIntegrity, KnownGoodRoot};
use axial_minecraft::loaders::{LoaderInstallBaseCommit, VerifiedLoaderInstallBaseCommit};
use axial_minecraft::managed_path::{
    FileAbsence, FileHashSample, FileObservation, ManagedLibraryFile, ManagedLibraryFileBatch,
    ManagedLibraryOperation,
};
use axial_minecraft::portable_path::{PortableFileName, PortableRelativePath};
use axial_minecraft::{
    KnownGoodInstallReceipt, ManagedInstallDurableOutcome, VerifiedManagedInstallReceipt,
};
use axial_minecraft::{VersionJson, rules::Environment};
use axial_resource::PhysicalWorkParallelism;
use serde::{Deserialize, Serialize};
use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
    sync::{Arc, OnceLock},
    time::{Duration, Instant},
};

pub(crate) const MAX_INVENTORY_ENTRIES: usize = 1_000_000;

pub(crate) fn inspection_capacity(
    work: &axial_resource::PhysicalWorkOwner,
    error: axial_resource::PhysicalWorkError,
    stage: &'static str,
) -> super::queue::InstallError {
    let observed = work.snapshot(axial_resource::PhysicalWorkClass::Foreground);
    tracing::debug!(
        stage,
        cause = ?error,
        active_admissions = observed.active_admissions,
        running_workers = observed.running_workers,
        available_workers = observed.available_workers,
        available_scratch_bytes = observed.available_scratch_bytes,
        "Installed inventory admission refused."
    );
    super::queue::InstallError::AtCapacity
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Inspection {
    /// Observes display inputs; the projection revalidates them before publication.
    Summary,
    /// Hashes every file in full.
    Integrity,
    /// Integrity that reuses this process's full hashes of unchanged file revisions.
    Reverified,
    /// Same evidence as Reverified, but yields to a foreground launch.
    Warm,
}

impl Inspection {
    pub(crate) fn reuses_hashes(self) -> bool {
        matches!(self, Self::Reverified | Self::Warm)
    }

    fn hashes(self) -> bool {
        self != Self::Summary
    }

    fn observed_entries(self, files: &[ActivatedFile]) -> usize {
        if self.hashes() {
            files.len()
        } else {
            files
                .iter()
                .filter(|file| self.observes(&file.path))
                .count()
        }
    }

    fn observes(self, path: &str) -> bool {
        self.hashes() || !path.starts_with("assets/") || is_asset_index(path) || is_log_config(path)
    }
}

fn is_log_config(path: &str) -> bool {
    path.strip_prefix("assets/log_configs/")
        .is_some_and(|id| PortableFileName::new_exact(id).is_ok())
}

fn is_asset_index(path: &str) -> bool {
    path.strip_prefix("assets/indexes/")
        .and_then(|path| path.strip_suffix(".json"))
        .is_some_and(|id| PortableFileName::new_exact(id).is_ok())
}

/// One grouped projection's cumulative dependency checks and declared read bytes.
pub(crate) struct InventoryBudget {
    remaining_checks: u64,
    remaining_bytes: u64,
}

impl InventoryBudget {
    pub(crate) fn projection() -> Self {
        Self {
            remaining_checks: MAX_INVENTORY_ENTRIES as u64,
            remaining_bytes: axial_minecraft::known_good::MAX_TIER2_AGGREGATE_BYTES,
        }
    }

    pub(crate) fn reserve_record(&mut self, bytes: u64) -> Result<(), super::queue::InstallError> {
        self.reserve(0, bytes)
    }

    pub(crate) fn reserve_checks(
        &mut self,
        entries: u64,
    ) -> Result<(), super::queue::InstallError> {
        self.reserve(entries, 0)
    }

    pub(crate) fn reserve_inventory(
        &mut self,
        inventory: &ActivatedVersion,
        inspection: Inspection,
    ) -> Result<(), super::queue::InstallError> {
        use super::queue::InstallError;
        let checks = (inventory.files.len() as u64)
            .checked_add(inspection.observed_entries(&inventory.files) as u64)
            .ok_or(InstallError::AtCapacity)?;
        if checks > self.remaining_checks {
            tracing::debug!(
                stage = "inventory_projection_checks",
                requested_checks = checks,
                remaining_checks = self.remaining_checks,
                "Installed inventory projection budget refused."
            );
            return Err(InstallError::AtCapacity);
        }
        let metadata = format!("versions/{0}/{0}.json", inventory.version_id);
        let mut bytes = 0_u64;
        for file in &inventory.files {
            if inspection.hashes() || file.path == metadata {
                bytes = bytes
                    .checked_add(file.size)
                    .and_then(|bytes| bytes.checked_add(2))
                    .ok_or(InstallError::AtCapacity)?;
            }
            if file.path == metadata {
                // Bounded JSON reads also perform EOF and completion probes.
                bytes = bytes
                    .checked_add(file.size)
                    .and_then(|bytes| bytes.checked_add(2))
                    .ok_or(InstallError::AtCapacity)?;
            }
        }
        self.reserve(checks, bytes)
    }

    fn reserve(&mut self, checks: u64, bytes: u64) -> Result<(), super::queue::InstallError> {
        use super::queue::InstallError;
        let (Some(remaining_checks), Some(remaining_bytes)) = (
            self.remaining_checks.checked_sub(checks),
            self.remaining_bytes.checked_sub(bytes),
        ) else {
            tracing::debug!(
                stage = "inventory_projection_budget",
                requested_checks = checks,
                requested_bytes = bytes,
                remaining_checks = self.remaining_checks,
                remaining_bytes = self.remaining_bytes,
                "Installed inventory projection budget refused."
            );
            return Err(InstallError::AtCapacity);
        };
        self.remaining_checks = remaining_checks;
        self.remaining_bytes = remaining_bytes;
        Ok(())
    }
}

/// Private durable projection, produced exclusively by verified activation. A
/// serialized record is never itself filesystem authority. Summary observations
/// are distinct from the complete verified receipts required for launch.
#[derive(Clone, Debug, Serialize)]
pub(crate) struct ActivatedVersion {
    /// Optional result of parsing an exact, object-store-only index during installation.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub object_index: Option<[u8; 32]>,
    pub version_id: String,
    pub contract_id: String,
    pub files: Vec<ActivatedFile>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct ActivatedFile {
    pub path: String,
    pub sha1: String,
    pub size: u64,
}

pub(crate) struct DecodedVersion {
    activated: ActivatedVersion,
    slots: Option<axial_resource::PhysicalScratchPermit>,
}

impl DecodedVersion {
    pub(crate) fn decode(record: &str) -> Result<Self, super::queue::InstallError> {
        use serde::de::DeserializeSeed;
        let mut decoder = InventoryDecoder {
            slots: None,
            at_capacity: false,
        };
        let mut deserializer = serde_json::Deserializer::from_str(record);
        let activated = (&mut decoder)
            .deserialize(&mut deserializer)
            .and_then(|activated| {
                deserializer.end()?;
                Ok(activated)
            })
            .map_err(|_| {
                if decoder.at_capacity {
                    super::queue::InstallError::AtCapacity
                } else {
                    super::queue::InstallError::NotReady
                }
            })?;
        Ok(Self {
            activated,
            slots: decoder.slots,
        })
    }

    pub(crate) fn inspect(
        self,
        pin: GenerationPin,
        version_id: &str,
        inspection: Inspection,
        diagnostics: bool,
        budget: Option<Arc<std::sync::Mutex<InventoryBudget>>>,
        workers: &PhysicalWorkParallelism,
    ) -> Result<VersionInspection, super::queue::InstallError> {
        if self.activated.version_id != version_id {
            return Err(super::queue::InstallError::NotReady);
        }
        if let Some(budget) = budget {
            budget
                .lock()
                .unwrap()
                .reserve_inventory(&self.activated, inspection)?;
        }
        let result = self
            .activated
            .inspect(pin, inspection, diagnostics, workers);
        drop(self.slots);
        result
    }

    pub(crate) fn metadata(
        self,
        version_id: &str,
        contract_id: &str,
    ) -> Result<ActivatedFile, super::queue::InstallError> {
        use super::queue::InstallError;
        if self.activated.version_id != version_id
            || self.activated.contract_id != contract_id
            || self.activated.files.is_empty()
        {
            return Err(InstallError::SettlementRequired);
        }
        let path = format!("versions/{version_id}/{version_id}.json");
        let mut matching = self
            .activated
            .files
            .into_iter()
            .filter(|file| file.path == path);
        let metadata = matching.next().ok_or(InstallError::SettlementRequired)?;
        if matching.next().is_some() {
            return Err(InstallError::SettlementRequired);
        }
        drop(matching);
        drop(self.slots);
        Ok(metadata)
    }
}

struct InventoryDecoder {
    slots: Option<axial_resource::PhysicalScratchPermit>,
    at_capacity: bool,
}

impl<'de> serde::de::DeserializeSeed<'de> for &mut InventoryDecoder {
    type Value = ActivatedVersion;

    fn deserialize<D>(self, deserializer: D) -> Result<Self::Value, D::Error>
    where
        D: serde::Deserializer<'de>,
    {
        #[derive(Deserialize)]
        #[serde(field_identifier, rename_all = "snake_case")]
        enum Field {
            ObjectIndex,
            VersionId,
            ContractId,
            Files,
        }
        struct Version<'a>(&'a mut InventoryDecoder);
        impl<'de> serde::de::Visitor<'de> for Version<'_> {
            type Value = ActivatedVersion;
            fn expecting(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                formatter.write_str("an installed-version inventory")
            }
            fn visit_map<A>(self, mut map: A) -> Result<Self::Value, A::Error>
            where
                A: serde::de::MapAccess<'de>,
            {
                use serde::de::Error;
                let mut object_index = None;
                let (mut version_id, mut contract_id, mut files) = (None, None, None);
                while let Some(field) = map.next_key()? {
                    match field {
                        Field::ObjectIndex => {
                            if object_index.is_some() {
                                return Err(A::Error::duplicate_field("object_index"));
                            }
                            object_index = Some(map.next_value()?);
                        }
                        Field::VersionId => {
                            if version_id.is_some() {
                                return Err(A::Error::duplicate_field("version_id"));
                            }
                            version_id = Some(map.next_value()?);
                        }
                        Field::ContractId => {
                            if contract_id.is_some() {
                                return Err(A::Error::duplicate_field("contract_id"));
                            }
                            contract_id = Some(map.next_value()?);
                        }
                        Field::Files => {
                            if files.is_some() {
                                return Err(A::Error::duplicate_field("files"));
                            }
                            files = Some(map.next_value_seed(Files(self.0))?);
                        }
                    }
                }
                Ok(ActivatedVersion {
                    object_index,
                    version_id: version_id.ok_or_else(|| A::Error::missing_field("version_id"))?,
                    contract_id: contract_id
                        .ok_or_else(|| A::Error::missing_field("contract_id"))?,
                    files: files.ok_or_else(|| A::Error::missing_field("files"))?,
                })
            }
            fn visit_seq<A>(self, mut sequence: A) -> Result<Self::Value, A::Error>
            where
                A: serde::de::SeqAccess<'de>,
            {
                use serde::de::Error;
                Ok(ActivatedVersion {
                    object_index: None,
                    version_id: sequence
                        .next_element()?
                        .ok_or_else(|| A::Error::invalid_length(0, &self))?,
                    contract_id: sequence
                        .next_element()?
                        .ok_or_else(|| A::Error::invalid_length(1, &self))?,
                    files: sequence
                        .next_element_seed(Files(self.0))?
                        .ok_or_else(|| A::Error::custom("missing installed files"))?,
                })
            }
        }
        deserializer.deserialize_struct(
            "ActivatedVersion",
            &["object_index", "version_id", "contract_id", "files"],
            Version(self),
        )
    }
}

struct Files<'a>(&'a mut InventoryDecoder);

impl<'de> serde::de::DeserializeSeed<'de> for Files<'_> {
    type Value = Vec<ActivatedFile>;

    fn deserialize<D>(self, deserializer: D) -> Result<Self::Value, D::Error>
    where
        D: serde::Deserializer<'de>,
    {
        deserializer.deserialize_seq(self)
    }
}

impl<'de> serde::de::Visitor<'de> for Files<'_> {
    type Value = Vec<ActivatedFile>;

    fn expecting(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str("a bounded installed-file inventory")
    }

    fn visit_seq<A>(self, mut sequence: A) -> Result<Self::Value, A::Error>
    where
        A: serde::de::SeqAccess<'de>,
    {
        use serde::de::Error;

        let mut files = Vec::new();
        while files.len() < MAX_INVENTORY_ENTRIES {
            let Some(file) = sequence.next_element()? else {
                return Ok(files);
            };
            if files.len() == files.capacity() {
                let additional = files
                    .capacity()
                    .max(1)
                    .min(MAX_INVENTORY_ENTRIES - files.len());
                let bytes = files
                    .len()
                    .checked_add(additional)
                    .and_then(|capacity| capacity.checked_mul(std::mem::size_of::<ActivatedFile>()))
                    .and_then(|bytes| u64::try_from(bytes).ok())
                    .ok_or_else(|| {
                        self.0.at_capacity = true;
                        A::Error::custom("installed inventory capacity exceeded")
                    })?;
                let work = axial_resource::process_physical_work();
                let slots = work.try_reserve_scratch(bytes).map_err(|error| {
                    inspection_capacity(&work, error, "inventory_decode_slots");
                    self.0.at_capacity = true;
                    A::Error::custom("installed inventory capacity exceeded")
                })?;
                files.try_reserve_exact(additional).map_err(|_| {
                    self.0.at_capacity = true;
                    A::Error::custom("installed inventory allocation failed")
                })?;
                self.0.slots = slots;
            }
            files.push(file);
        }
        if sequence.next_element::<serde::de::IgnoredAny>()?.is_some() {
            return Err(A::Error::custom("installed inventory exceeds entry limit"));
        }
        Ok(files)
    }
}

impl ActivatedVersion {
    pub(crate) fn from_source(source: &KnownGoodActivationSource) -> Self {
        let files = source
            .inventory()
            .entries()
            .iter()
            .filter_map(|entry| {
                let root = match entry.root() {
                    KnownGoodRoot::Versions => "versions",
                    KnownGoodRoot::Libraries => "libraries",
                    KnownGoodRoot::Assets => "assets",
                    // Java's own receipt verifies its tree and executable at launch.
                    KnownGoodRoot::ManagedRuntime { .. } => return None,
                };
                let (digest, size) = match entry.integrity() {
                    KnownGoodIntegrity::Sha1 { digest, size }
                    | KnownGoodIntegrity::ExactBytes { digest, size } => (digest, size),
                    _ => return None,
                };
                Some(ActivatedFile {
                    path: format!("{root}/{}", entry.path().as_str()),
                    sha1: digest.as_str().to_owned(),
                    size: *size,
                })
            })
            .collect();
        Self {
            object_index: source.inventory().object_index(),
            version_id: source.version_id().into(),
            contract_id: source.activation_contract_id().as_str().into(),
            files,
        }
    }

    pub(crate) fn verify(
        self,
        pin: GenerationPin,
        workers: &PhysicalWorkParallelism,
    ) -> Result<InstalledVersionReceipt, super::queue::InstallError> {
        self.inspect(pin, Inspection::Integrity, false, workers)?
            .into_ready()
    }

    pub(crate) fn inspect(
        mut self,
        pin: GenerationPin,
        inspection: Inspection,
        diagnostics: bool,
        workers: &PhysicalWorkParallelism,
    ) -> Result<VersionInspection, super::queue::InstallError> {
        use super::queue::InstallError;
        let measured = tracing::enabled!(tracing::Level::DEBUG);
        let started = measured.then(Instant::now);
        axial_minecraft::ManagedInstallActivationContractId::parse(&self.contract_id)
            .map_err(|_| InstallError::NotReady)?;
        if self.files.is_empty() || self.files.len() > MAX_INVENTORY_ENTRIES {
            return Err(InstallError::NotReady);
        }
        let operation = pin
            .managed_library()
            .map_err(|_| InstallError::LibraryUnavailable)?;
        self.files
            .sort_unstable_by(|left, right| left.path.cmp(&right.path));
        let metadata_path = format!("versions/{0}/{0}.json", self.version_id);
        let client = format!("versions/{0}/{0}.jar", self.version_id);
        let client_path =
            PortableRelativePath::new_exact(&client).map_err(|_| InstallError::NotReady)?;
        #[derive(Default)]
        struct InspectedRange {
            guards: Vec<FileGuard>,
            // The first damage of each reason, with its absence when missing.
            damage: Vec<(InstallError, Option<FileAbsence>)>,
            version: Option<VersionJson>,
        }
        let files = &self.files;
        let active = workers.activity_check();
        let inspect_range = |range: std::ops::Range<usize>| {
            let range_started = measured.then(Instant::now);
            let (first, end) = (range.start, range.end);
            let mut observations = 0_u64;
            let mut observation_time = Duration::ZERO;
            let mut read_time = Duration::ZERO;
            let mut hash_time = Duration::ZERO;
            let mut bytes_hashed = 0_u64;
            let mut digest_hits = 0_u64;
            let mut inspected = InspectedRange {
                guards: Vec::with_capacity(inspection.observed_entries(&files[range.clone()])),
                ..InspectedRange::default()
            };
            let mut batch = operation.file_batch();
            observe_inventory(&operation, || {
                for index in range {
                    if inspection == Inspection::Warm && index % 32 == 0 && active() {
                        return Err(InstallError::AtCapacity);
                    }
                    let expected = &files[index];
                    if expected.size > 2 * 1024 * 1024 * 1024 {
                        return Err(InstallError::NotReady);
                    }
                    let mut expected_digest = [0; 20];
                    hex::decode_to_slice(&expected.sha1, &mut expected_digest)
                        .map_err(|_| InstallError::NotReady)?;
                    if expected.sha1.bytes().any(|byte| byte.is_ascii_uppercase()) {
                        return Err(InstallError::NotReady);
                    }
                    let path = PortableRelativePath::new_exact(&expected.path)
                        .map_err(|_| InstallError::NotReady)?;
                    let root = expected.path.split('/').next();
                    if !matches!(root, Some("versions" | "libraries" | "assets"))
                        || (index > 0 && files[index - 1].path == expected.path)
                    {
                        return Err(InstallError::NotReady);
                    }
                    if !inspection.observes(&expected.path) {
                        continue;
                    }
                    let hash = inspection.hashes() || expected.path == metadata_path;
                    let mut sample = (measured || index % 32 == 0).then(FileHashSample::default);
                    let observing = measured.then(Instant::now);
                    let (observation, digest) = batch
                        .observe_file_sha1(
                            &path,
                            hash.then_some(expected.size),
                            inspection.reuses_hashes(),
                            sample.as_mut(),
                        )
                        .map_err(|_| InstallError::NotReady)?;
                    if let Some(observing) = observing {
                        observation_time += observing.elapsed();
                        observations += 1;
                    }
                    if let Some(sample) = sample.filter(|_| digest.is_some()) {
                        if !sample.cache_hit {
                            axial_resource::process_physical_work()
                                .observe_io(sample.bytes_hashed, sample.read_time);
                        }
                        read_time += sample.read_time;
                        hash_time += sample.hash_time;
                        bytes_hashed += sample.bytes_hashed;
                        digest_hits += u64::from(sample.cache_hit);
                    }
                    let missing = match observation {
                        FileObservation::Missing(absence) => Some(absence),
                        FileObservation::Present(file) => {
                            inspected.guards.push((path, file.revision_observation()));
                            if file.size() == expected.size
                                && digest == hash.then_some(expected_digest)
                            {
                                if expected.path == metadata_path {
                                    let bytes = file
                                        .read_bounded(16 << 20)
                                        .map_err(|_| InstallError::NotReady)?;
                                    inspected.version = Some(
                                        serde_json::from_slice::<VersionJson>(&bytes)
                                            .map_err(|_| InstallError::NotReady)?,
                                    );
                                }
                                continue;
                            }
                            None
                        }
                    };
                    let damage = |absent, corrupt| if missing.is_some() { absent } else { corrupt };
                    let reason = if expected.path == client {
                        damage(
                            InstallError::ClientJarMissing,
                            InstallError::ClientJarCorrupt,
                        )
                    } else if expected.path == metadata_path {
                        damage(InstallError::VersionJsonMissing, InstallError::NotReady)
                    } else if root == Some("libraries") || is_log_config(&expected.path) {
                        damage(
                            InstallError::LibrariesMissing,
                            InstallError::LibrariesCorrupt,
                        )
                    } else if is_asset_index(&expected.path) {
                        damage(
                            InstallError::AssetIndexMissing,
                            InstallError::AssetIndexCorrupt,
                        )
                    } else {
                        InstallError::NotReady
                    };
                    if !diagnostics || reason == InstallError::NotReady {
                        return Err(reason);
                    }
                    if !inspected.damage.iter().any(|(seen, _)| *seen == reason) {
                        inspected.damage.push((reason, missing));
                    }
                }
                Ok(())
            })?;
            if let Some(started) = range_started {
                tracing::debug!(
                    stage = "inventory_inspection_range",
                    ?inspection, first, end, observations, bytes_hashed, digest_hits,
                    elapsed_us = %started.elapsed().as_micros(),
                    observation_us = %observation_time.as_micros(),
                    reader_us = %read_time.as_micros(),
                    hasher_us = %hash_time.as_micros(),
                    "Inventory range observation completed."
                );
            }
            Ok(inspected)
        };
        let observed_entries = inspection.observed_entries(files);
        let ranges = if inspection.reuses_hashes() {
            // Sorted inventories end with the largest libraries and client.
            // Charge one read buffer per file for opening and checking its name.
            workers
                .run_weighted_ranges(
                    files.len(),
                    verification_workers(observed_entries),
                    |i| files[i].size.saturating_add(64 << 10),
                    inspect_range,
                )
                .into_iter()
                .collect::<Result<Vec<_>, _>>()?
        } else {
            inventory_ranges(
                workers,
                files.len(),
                inventory_workers(observed_entries),
                inspect_range,
            )?
        };
        let completed_ranges = ranges.len();
        let entries = files.len();
        let mut guards = Vec::with_capacity(ranges.iter().map(|range| range.guards.len()).sum());
        let mut missing = Vec::new();
        let mut reasons = Vec::new();
        let mut version = None;
        for range in ranges {
            guards.extend(range.guards);
            for (reason, absence) in range.damage {
                if !reasons.contains(&reason) {
                    reasons.push(reason);
                    missing.extend(absence);
                }
            }
            version = version.or(range.version);
        }
        let lookup = |path: &str| {
            self.files
                .binary_search_by(|file| file.path.as_str().cmp(path))
                .ok()
                .map(|i| &self.files[i])
        };
        if lookup(&client).is_none() || lookup(&metadata_path).is_none() {
            return Err(InstallError::NotReady);
        }
        if let Some(version) = version.as_mut() {
            if version.id != self.version_id
                || (!version.inherits_from.is_empty() && !version.materialized)
            {
                return Err(InstallError::NotReady);
            }
            let replaced =
                version.apply_launch_defaults(&axial_minecraft::rules::default_environment());
            if replaced.iter().any(|jar| {
                lookup(&format!("libraries/{}", jar.path))
                    .is_none_or(|file| file.sha1 != jar.sha1 || file.size != jar.size as u64)
            }) {
                if !diagnostics {
                    return Err(InstallError::LibrariesCorrupt);
                }
                if !reasons.contains(&InstallError::LibrariesCorrupt) {
                    reasons.push(InstallError::LibrariesCorrupt);
                }
            }
            if !version.asset_index.id.is_empty() {
                PortableFileName::new_exact(&version.asset_index.id)
                    .map_err(|_| InstallError::NotReady)?;
                if lookup(&format!("assets/indexes/{}.json", version.asset_index.id)).is_none() {
                    return Err(InstallError::NotReady);
                }
            }
        }
        let evidence = InventoryEvidence {
            pin,
            operation,
            guards: Arc::new(guards),
            missing,
            scratch: None,
        };
        let inspected = if !reasons.is_empty() {
            evidence.revalidate(workers)?;
            VersionInspection::Damaged(ObservedDamage { evidence, reasons })
        } else if inspection == Inspection::Summary {
            let version = version.ok_or(InstallError::NotReady)?;
            VersionInspection::Summary(VersionSummary {
                evidence: Arc::new(evidence),
                version,
            })
        } else {
            let version = version.ok_or(InstallError::NotReady)?;
            let client_jar = client_path.join_under(
                &evidence
                    .pin
                    .read_projection()
                    .map_err(|_| InstallError::LibraryUnavailable)?,
            );
            let receipt = InstalledVersionReceipt {
                evidence: Arc::new(evidence),
                version: Arc::new(version),
                objects_only: Arc::default(),
                launch: None,
                exact: Arc::new(
                    self.files
                        .into_iter()
                        .map(|file| (file.path, (file.sha1, file.size)))
                        .collect(),
                ),
                client_jar,
            };
            receipt.revalidate(workers)?;
            // Only a fully verified receipt can consume a prepared layout.
            if let Some(key) = self.object_index
                && let Some((sha1, size)) = receipt.exact.get(&format!(
                    "assets/indexes/{}.json",
                    receipt.version.asset_index.id
                ))
                && key == axial_minecraft::known_good::object_index_key(sha1, *size)
            {
                let _ = receipt.objects_only.set(());
            }
            VersionInspection::Ready(receipt)
        };
        if let Some(started) = started {
            let outcome = match &inspected {
                VersionInspection::Ready(_) => "ready",
                VersionInspection::Summary(_) => "summary",
                VersionInspection::Damaged(_) => "damaged",
            };
            tracing::debug!(
                stage = "inventory_inspection", ?inspection, outcome, entries, observed_entries,
                completed_ranges, elapsed_us = %started.elapsed().as_micros(),
                "Inventory inspection completed."
            );
        }
        Ok(inspected)
    }
}

type FileGuard = (PortableRelativePath, axial_fs::FileRevisionObservation);

fn guard_bytes(guards: &Vec<FileGuard>) -> Option<u64> {
    let paths = (guards.len() as u64)
        .checked_mul(axial_minecraft::portable_path::MAX_PORTABLE_RELATIVE_PATH_BYTES as u64)?;
    (guards.capacity() as u64)
        .checked_mul(std::mem::size_of::<FileGuard>() as u64)?
        .checked_add(paths)
}

/// Ready inventories a library keeps between launches, and their total
/// accounted size. Retention has its own ceiling rather than holding process
/// scratch, which governs transient work and must be whole whenever it is idle.
const MAX_RETAINED_INVENTORIES: usize = 2;
const MAX_RETAINED_INVENTORY_BYTES: u64 = 32 << 20;

/// Verified results of ready inspections, kept between launches. An entry holds
/// no generation pin, library operation or descriptor, so it never delays
/// retirement; reuse rebinds it to the caller's pin and rechecks every
/// inventoried revision, the same evidence `Reverified` digest reuse accepts.
#[derive(Clone, Default)]
pub(crate) struct InventoryRetention {
    entries: Arc<std::sync::Mutex<Vec<Arc<RetainedInventory>>>>,
}

struct RetainedInventory {
    library: crate::library::LibraryId,
    generation: crate::library::GenerationId,
    /// SHA-256 of the exact `inventory_json` record this inspection verified.
    record: [u8; 32],
    guards: Arc<Vec<FileGuard>>,
    version: Arc<VersionJson>,
    objects_only: Arc<OnceLock<()>>,
    launch: Option<Arc<super::vanilla::LaunchInputs>>,
    exact: Arc<BTreeMap<String, (String, u64)>>,
    client: PortableRelativePath,
    bytes: u64,
}

impl RetainedInventory {
    fn matches(&self, pin: &GenerationPin, version_id: &str, record: &[u8; 32]) -> bool {
        self.library == pin.library_id()
            && self.generation == pin.generation()
            && self.version.id == version_id
            && self.record == *record
    }
}

impl InventoryRetention {
    pub(crate) fn release_idle(&self) {
        // Evicting a live command's entry cannot free its shared evidence.
        // Another launch still has to recheck the record and every revision.
        self.entries
            .lock()
            .unwrap()
            .retain(|entry| Arc::strong_count(&entry.guards) > 1);
    }

    /// Only a hint for skipping speculative work. Launch always rechecks the record and files.
    pub(crate) fn launch_hint(
        &self,
        pin: &GenerationPin,
        version_id: &str,
        base: &str,
    ) -> Option<(
        axial_minecraft::JavaVersion,
        Option<Arc<super::vanilla::LaunchInputs>>,
    )> {
        self.entries
            .lock()
            .unwrap()
            .iter()
            .find(|entry| {
                entry.library == pin.library_id()
                    && entry.generation == pin.generation()
                    && entry.version.id == version_id
            })
            .map(|entry| (entry.version.java_for(base), entry.launch.clone()))
    }

    /// A ready receipt for this exact record under `pin`, when every retained
    /// revision still holds. A failed recheck forgets the entry.
    pub(crate) fn reuse(
        &self,
        pin: &GenerationPin,
        version_id: &str,
        record: &[u8; 32],
        budget: Option<&std::sync::Mutex<InventoryBudget>>,
        workers: &PhysicalWorkParallelism,
    ) -> Result<Option<InstalledVersionReceipt>, super::queue::InstallError> {
        let Some(retained) = self
            .entries
            .lock()
            .unwrap()
            .iter()
            .find(|entry| entry.matches(pin, version_id, record))
            .cloned()
        else {
            return Ok(None);
        };
        if let Some(budget) = budget {
            budget
                .lock()
                .unwrap()
                .reserve_checks(retained.guards.len() as u64)?;
        }
        let receipt = (|| {
            let projection = pin.read_projection().ok()?;
            let receipt = InstalledVersionReceipt {
                evidence: Arc::new(InventoryEvidence {
                    pin: pin.clone(),
                    operation: pin.managed_library().ok()?,
                    guards: retained.guards.clone(),
                    missing: Vec::new(),
                    scratch: None,
                }),
                version: retained.version.clone(),
                objects_only: retained.objects_only.clone(),
                launch: retained.launch.clone(),
                exact: retained.exact.clone(),
                client_jar: retained.client.join_under(&projection),
            };
            receipt.revalidate(workers).ok()?;
            Some(receipt)
        })();
        if receipt.is_none() {
            self.entries
                .lock()
                .unwrap()
                .retain(|entry| !Arc::ptr_eq(entry, &retained));
        }
        Ok(receipt)
    }

    /// Retains a fresh ready inspection of `record`, charging its revision
    /// table, path names, exact map and parsed metadata to the retention
    /// ceiling. An inventory that cannot fit is not retained.
    pub(crate) fn insert(
        &self,
        record: &[u8; 32],
        record_bytes: u64,
        receipt: &mut InstalledVersionReceipt,
    ) {
        let pin = &receipt.evidence.pin;
        let version_id = &receipt.version.id;
        let Ok(client) =
            PortableRelativePath::new_exact(&format!("versions/{version_id}/{version_id}.jar"))
        else {
            return;
        };
        let metadata_bytes = receipt
            .exact
            .get(&format!("versions/{version_id}/{version_id}.json"))
            .map_or(16 << 20, |(_, size)| *size);
        let Some(mut bytes) = guard_bytes(&receipt.evidence.guards)
            // The exact map's strings come from the record; its nodes are charged per entry.
            .and_then(|bytes| bytes.checked_add(record_bytes))
            .and_then(|bytes| bytes.checked_add((receipt.exact.len() as u64).checked_mul(128)?))
            // Parsed metadata is charged at twice its verified file size.
            .and_then(|bytes| bytes.checked_add(metadata_bytes.checked_mul(2)?))
            .and_then(|bytes| bytes.checked_add(std::mem::size_of::<VersionJson>() as u64 + 16))
            .and_then(|bytes| bytes.checked_add(std::mem::size_of::<OnceLock<()>>() as u64))
            .and_then(|bytes| bytes.checked_add(std::mem::size_of::<RetainedInventory>() as u64))
        else {
            return;
        };
        if bytes > MAX_RETAINED_INVENTORY_BYTES {
            return;
        }
        receipt.launch = pin.read_projection().ok().and_then(|root| {
            let inputs = super::vanilla::LaunchInputs::prepare(
                root,
                &receipt.version,
                &receipt.client_jar,
                &receipt.exact,
            )?;
            let size = inputs.retained_bytes();
            if size > MAX_RETAINED_INVENTORY_BYTES - bytes {
                return None;
            }
            bytes += size;
            Some(Arc::new(inputs))
        });
        let retained = Arc::new(RetainedInventory {
            launch: receipt.launch.clone(),
            library: pin.library_id(),
            generation: pin.generation(),
            record: *record,
            guards: receipt.evidence.guards.clone(),
            version: receipt.version.clone(),
            objects_only: receipt.objects_only.clone(),
            exact: receipt.exact.clone(),
            client,
            bytes,
        });
        let mut entries = self.entries.lock().unwrap();
        entries.retain(|entry| {
            !(entry.library == retained.library && entry.version.id == retained.version.id)
        });
        while entries.len() >= MAX_RETAINED_INVENTORIES
            || entries.iter().map(|entry| entry.bytes).sum::<u64>() + bytes
                > MAX_RETAINED_INVENTORY_BYTES
        {
            entries.remove(0);
        }
        entries.push(retained);
    }

    #[cfg(test)]
    pub(crate) fn len(&self) -> usize {
        self.entries.lock().unwrap().len()
    }
}

pub(crate) enum VersionInspection {
    Ready(InstalledVersionReceipt),
    Summary(VersionSummary),
    Damaged(ObservedDamage),
}

impl VersionInspection {
    pub(crate) fn into_ready(self) -> Result<InstalledVersionReceipt, super::queue::InstallError> {
        match self {
            Self::Ready(receipt) => Ok(receipt),
            Self::Summary(_) => Err(super::queue::InstallError::NotReady),
            Self::Damaged(damage) => Err(damage
                .reasons
                .first()
                .copied()
                .unwrap_or(super::queue::InstallError::NotReady)),
        }
    }
}

/// Observed display inputs awaiting the projection's final evidence check.
/// This is not launch authority.
pub(crate) struct VersionSummary {
    pub(crate) version: VersionJson,
    pub(crate) evidence: Arc<InventoryEvidence>,
}

pub(crate) struct ObservedDamage {
    evidence: InventoryEvidence,
    // Distinct supported reasons, not an enumeration of every damaged file.
    reasons: Vec<super::queue::InstallError>,
}

impl ObservedDamage {
    pub(crate) fn retain_inventory(
        self,
    ) -> Result<Arc<InventoryEvidence>, super::queue::InstallError> {
        InventoryEvidence::retain(&mut Arc::new(self.evidence))
    }

    pub(crate) fn reasons(&self) -> &[super::queue::InstallError] {
        &self.reasons
    }

    pub(crate) fn entry_count(&self) -> u64 {
        self.evidence.entry_count()
    }

    pub(crate) fn revalidate(
        &self,
        workers: &PhysicalWorkParallelism,
    ) -> Result<(), super::queue::InstallError> {
        self.evidence.revalidate(workers)
    }
}

pub(crate) struct InventoryEvidence {
    pin: GenerationPin,
    operation: ManagedLibraryOperation,
    guards: Arc<Vec<FileGuard>>,
    missing: Vec<FileAbsence>,
    scratch: Option<axial_resource::PhysicalScratchPermit>,
}

impl InventoryEvidence {
    pub(crate) fn retain(
        evidence: &mut Arc<Self>,
    ) -> Result<Arc<Self>, super::queue::InstallError> {
        use super::queue::InstallError;
        if evidence.scratch.is_some() {
            return Ok(evidence.clone());
        }
        let retained = Arc::get_mut(evidence).ok_or(InstallError::NotReady)?;
        // Shared holders only, not transient decoding or shared native authority.
        let missing_bytes = retained.missing.iter().try_fold(0_u64, |bytes, absence| {
            bytes
                .checked_add(
                    absence
                        .retained_storage_bytes()
                        .map_err(|_| InstallError::AtCapacity)?,
                )
                .ok_or(InstallError::AtCapacity)
        })?;
        let missing_spare = ((retained.missing.capacity() - retained.missing.len()) as u64)
            .checked_mul(std::mem::size_of::<FileAbsence>() as u64)
            .ok_or(InstallError::AtCapacity)?;
        let bytes = guard_bytes(&retained.guards)
            .and_then(|bytes| bytes.checked_add(missing_bytes))
            .and_then(|bytes| bytes.checked_add(missing_spare))
            .and_then(|bytes| bytes.checked_add(std::mem::size_of::<InventoryEvidence>() as u64))
            .and_then(|bytes| bytes.checked_add(1024))
            .ok_or(InstallError::AtCapacity)?;
        let work = axial_resource::process_physical_work();
        retained.scratch = work
            .try_reserve_scratch(bytes)
            .map_err(|error| inspection_capacity(&work, error, "inventory_retention"))?;
        Ok(evidence.clone())
    }

    pub(crate) fn entry_count(&self) -> u64 {
        self.guards.len() as u64 + self.missing.len() as u64
    }

    fn guard(&self, path: &str) -> Option<&FileGuard> {
        let index = self
            .guards
            .binary_search_by(|(p, _)| p.as_str().cmp(path))
            .ok()?;
        self.guards.get(index)
    }

    /// Opens an inventoried file only while it keeps its verified revision.
    fn exact_file(&self, path: &str) -> Result<ManagedLibraryFile, super::queue::InstallError> {
        self.exact_file_in(path, &mut self.operation.file_batch())
    }

    fn exact_file_in(
        &self,
        path: &str,
        batch: &mut ManagedLibraryFileBatch,
    ) -> Result<ManagedLibraryFile, super::queue::InstallError> {
        use super::queue::InstallError;
        let (path, revision) = self.guard(path).ok_or(InstallError::NotReady)?;
        let file = batch
            .observe_file(path)
            .map_err(|_| InstallError::NotReady)?
            .ok_or(InstallError::NotReady)?;
        if file.revision_observation() != *revision {
            return Err(InstallError::NotReady);
        }
        Ok(file)
    }

    pub(crate) fn revalidate(
        &self,
        workers: &PhysicalWorkParallelism,
    ) -> Result<(), super::queue::InstallError> {
        self.revalidate_files(workers, |_| true)
    }

    /// Adjacent versions often share libraries. Only reuse a check within this
    /// pass and for the same binding, path and observed file revision.
    pub(crate) fn revalidate_group<'a>(
        inventories: impl Iterator<Item = &'a Self>,
        workers: &PhysicalWorkParallelism,
    ) -> Result<(), super::queue::InstallError> {
        let mut previous = None;
        for inventory in inventories {
            let prior = previous.filter(|other: &&Self| {
                other.pin.generation() == inventory.pin.generation()
                    && other.pin.library_id() == inventory.pin.library_id()
            });
            inventory.revalidate_files(workers, |guard| {
                prior.and_then(|prior| prior.guard(guard.0.as_str())) != Some(guard)
            })?;
            previous = Some(inventory);
        }
        Ok(())
    }

    fn revalidate_files(
        &self,
        workers: &PhysicalWorkParallelism,
        checks: impl Fn(&FileGuard) -> bool,
    ) -> Result<(), super::queue::InstallError> {
        use super::queue::InstallError;
        let measured = tracing::enabled!(tracing::Level::DEBUG);
        let started = measured.then(Instant::now);
        observe_inventory(&self.operation, || {
            self.pin.revalidate().map_err(|_| InstallError::NotReady)?;
            for absence in &self.missing {
                absence.revalidate().map_err(|_| InstallError::NotReady)?;
            }
            Ok(())
        })?;
        let guards: Vec<_> = self.guards.iter().filter(|guard| checks(guard)).collect();
        let parallelism = verification_workers(guards.len());
        let completed = inventory_ranges(workers, guards.len(), parallelism, |range| {
            let started = measured.then(Instant::now);
            let (first, end) = (range.start, range.end);
            observe_inventory(&self.operation, || {
                let files = guards[range]
                    .iter()
                    .map(|(path, revision)| (path, revision));
                self.operation
                    .file_batch()
                    .validate_revisions(files)
                    .map_err(|_| InstallError::NotReady)
            })?;
            if let Some(started) = started {
                tracing::debug!(
                    stage = "inventory_revalidation_range", first, end,
                    elapsed_us = %started.elapsed().as_micros(),
                    "Inventory range revalidation completed."
                );
            }
            Ok(())
        })?;
        if let Some(started) = started {
            tracing::debug!(
                stage = "inventory_revalidation", entries = guards.len(),
                completed_ranges = completed.len(), elapsed_us = %started.elapsed().as_micros(),
                "Inventory revalidation completed."
            );
        }
        Ok(())
    }
}

/// Passes observing at least this many files can use parallel workers.
const PARALLEL_INVENTORY_ENTRIES: usize = 512;

fn inventory_workers(observed_entries: usize) -> usize {
    if observed_entries < PARALLEL_INVENTORY_ENTRIES {
        1
    } else {
        observed_entries.div_ceil(PARALLEL_INVENTORY_ENTRIES / 2)
    }
}

// On Apple Silicon more concurrent opens slowed both cold and warm verification.
fn verification_workers(entries: usize) -> usize {
    let workers = inventory_workers(entries);
    if cfg!(all(target_os = "macos", target_arch = "aarch64")) {
        workers.min(4)
    } else {
        workers
    }
}

/// Runs read-only `job` over contiguous ranges of `len` sorted inventory
/// entries on the caller's admitted workers. The earliest range's refusal is
/// returned, as a single pass would.
fn inventory_ranges<T: Send>(
    workers: &PhysicalWorkParallelism,
    len: usize,
    max_workers: usize,
    job: impl Fn(std::ops::Range<usize>) -> Result<T, super::queue::InstallError> + Sync,
) -> Result<Vec<T>, super::queue::InstallError> {
    workers
        .run_ranges(len, max_workers, job)
        .into_iter()
        .collect()
}

/// Runs one inventory pass in the library's observation window. The pass's own
/// refusal takes precedence; a failed closing validation refuses the pass.
fn observe_inventory<T>(
    operation: &ManagedLibraryOperation,
    observe: impl FnOnce() -> Result<T, super::queue::InstallError>,
) -> Result<T, super::queue::InstallError> {
    let mut observed = None;
    let closing = operation.observe_validated(|| observed = Some(observe()));
    match (observed, closing) {
        (Some(Err(error)), _) => Err(error),
        (Some(Ok(value)), Ok(())) => Ok(value),
        _ => Err(super::queue::InstallError::NotReady),
    }
}

/// Verified installation inputs kept alive until the game and output streams settle.
pub struct InstalledVersionReceipt {
    evidence: Arc<InventoryEvidence>,
    version: Arc<VersionJson>,
    /// Only a successfully parsed index can rule out both legacy layouts.
    objects_only: Arc<OnceLock<()>>,
    launch: Option<Arc<super::vanilla::LaunchInputs>>,
    exact: Arc<BTreeMap<String, (String, u64)>>,
    client_jar: PathBuf,
}

/// A verified legacy index projection. Sources are opened one at a time so a
/// large tree never holds a descriptor per object.
pub(crate) struct LegacyAssetInputs {
    pub(crate) index_id: String,
    pub(crate) assets: axial_minecraft::LegacyAssets,
    evidence: Arc<InventoryEvidence>,
}

impl LegacyAssetInputs {
    pub(crate) fn source_batch(&self) -> ManagedLibraryFileBatch {
        self.evidence.operation.file_batch()
    }

    pub(crate) fn source(
        &self,
        file: &axial_minecraft::LegacyAssetFile,
        batch: &mut ManagedLibraryFileBatch,
    ) -> Result<ManagedLibraryFile, super::queue::InstallError> {
        self.evidence
            .exact_file_in(&format!("assets/{}", file.object_path()), batch)
    }
}

#[derive(Debug)]
pub(crate) enum GameLibrariesError {
    Install(super::queue::InstallError),
    Physical(axial_resource::PhysicalWorkError),
}

pub(crate) struct GameLibraries {
    pub requirements: axial_minecraft::loaders::game_libraries::Requirements,
    pub sources: Vec<axial_minecraft::managed_path::ManagedLibraryFile>,
}

impl std::fmt::Debug for InstalledVersionReceipt {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("InstalledVersionReceipt")
            .field("version", &self.version.id)
            .finish_non_exhaustive()
    }
}

impl InstalledVersionReceipt {
    pub(crate) fn library_paths(&self) -> impl Iterator<Item = &str> {
        self.exact
            .range("libraries/".to_owned()..)
            .map(|(path, _)| path.as_str())
            .take_while(|path| path.starts_with("libraries/"))
    }

    /// Identifies every installed file that can hold code or name it.
    pub(crate) fn code_digest(&self) -> [u8; 32] {
        use sha2::Digest;
        let mut digest = sha2::Sha256::new();
        for (path, (sha1, size)) in self.exact.iter() {
            if !path.starts_with("assets/") {
                digest.update(format!("{path}\0{sha1}\0{size}\n"));
            }
        }
        digest.finalize().into()
    }

    pub(crate) fn retain_inventory(
        &mut self,
    ) -> Result<Arc<InventoryEvidence>, super::queue::InstallError> {
        if !self.evidence.missing.is_empty() {
            return Err(super::queue::InstallError::NotReady);
        }
        InventoryEvidence::retain(&mut self.evidence)
    }

    pub(crate) fn into_version(self) -> Arc<VersionJson> {
        self.version
    }

    pub fn version(&self) -> &VersionJson {
        &self.version
    }
    pub fn client_jar(&self) -> &Path {
        &self.client_jar
    }

    pub fn revalidate(
        &self,
        workers: &PhysicalWorkParallelism,
    ) -> Result<(), super::queue::InstallError> {
        self.evidence.revalidate(workers)
    }

    /// Checks again what runs. The sounds and textures of the game only had to be
    /// whole when the launch began, and they are most of the files.
    pub(crate) fn revalidate_code(
        &self,
        workers: &PhysicalWorkParallelism,
    ) -> Result<(), super::queue::InstallError> {
        self.evidence.revalidate_files(workers, |(path, _)| {
            !path.as_str().starts_with("assets/objects/")
        })
    }

    pub(crate) async fn prepare_game_libraries(
        self,
        budget: Option<Arc<std::sync::Mutex<InventoryBudget>>>,
    ) -> Result<(Self, Option<GameLibraries>), GameLibrariesError> {
        use super::queue::InstallError;
        use axial_minecraft::loaders::game_libraries;
        use axial_resource::{PhysicalIoClass, PhysicalWorkRequest, process_physical_work};

        if !game_libraries::applies_to(&self.version.id) {
            return Ok((self, None));
        }
        let client_path = format!("versions/{0}/{0}.jar", self.version.id);
        let size = self
            .exact
            .get(&client_path)
            .map(|(_, size)| *size)
            .ok_or(GameLibrariesError::Install(InstallError::NotReady))?;
        let scratch = game_libraries::scratch_bytes(size)
            .map_err(|_| GameLibrariesError::Install(InstallError::NotReady))?;
        if let Some(budget) = &budget {
            let bytes = size
                .checked_add(2)
                .ok_or(GameLibrariesError::Install(InstallError::AtCapacity))?;
            budget
                .lock()
                .unwrap()
                .reserve(1, bytes)
                .map_err(GameLibrariesError::Install)?;
        }
        let work = process_physical_work();
        let retained_scratch = if budget.is_some() {
            work.try_reserve_scratch(scratch)
                .map_err(GameLibrariesError::Physical)?
        } else {
            None
        };
        work.admit(PhysicalWorkRequest::foreground(
            PhysicalIoClass::Read,
            if budget.is_some() { 0 } else { scratch },
        ))
        .await
        .map_err(GameLibrariesError::Physical)?
        .run_parallel(move |_, workers| {
            let _scratch = retained_scratch;
            let client = self.evidence.exact_file(&client_path)?;
            let bytes = client
                .read_bounded(size)
                .map_err(|_| InstallError::NotReady)?;
            let requirements = game_libraries::recognize(&self.version.id, &bytes)
                .map_err(|_| InstallError::NotReady)?;
            if let Some(budget) = &budget {
                let checks = requirements
                    .as_ref()
                    .map_or(0, |requirements| requirements.entries().len() as u64)
                    .checked_add(self.evidence.entry_count())
                    .ok_or(InstallError::AtCapacity)?;
                budget.lock().unwrap().reserve_checks(checks)?;
            }
            let mut sources = Vec::new();
            if let Some(requirements) = &requirements {
                for entry in requirements.entries() {
                    let path = format!("libraries/{}", entry.path());
                    if !self
                        .exact
                        .get(&path)
                        .is_some_and(|(sha1, size)| sha1 == entry.sha1() && *size == entry.size())
                    {
                        return Err(InstallError::NotReady);
                    }
                    sources.push(self.evidence.exact_file(&path)?);
                }
            }
            self.revalidate(&workers)?;
            Ok((
                self,
                requirements.map(|requirements| GameLibraries {
                    requirements,
                    sources,
                }),
            ))
        })
        .await
        .map_err(GameLibrariesError::Physical)?
        .map_err(GameLibrariesError::Install)
    }

    /// The named tree this version's verified asset index requires, if any.
    /// Every named object must belong to the verified inventory.
    pub(crate) async fn legacy_assets(
        &self,
    ) -> Result<Option<LegacyAssetInputs>, super::queue::InstallError> {
        use super::queue::InstallError;
        use axial_resource::{PhysicalIoClass, PhysicalWorkRequest, process_physical_work};

        // Reuse is scoped to the exact inventory revalidated at receipt creation,
        // command construction and spawn. Legacy destinations stay mutable.
        if self.version.asset_index.id.is_empty() || self.objects_only.get().is_some() {
            return Ok(None);
        }
        let index_id = self.version.asset_index.id.clone();
        let objects_only = self.objects_only.clone();
        let index_path = format!("assets/indexes/{index_id}.json");
        let size = self
            .exact
            .get(&index_path)
            .map(|(_, size)| *size)
            .ok_or(InstallError::NotReady)?;
        let evidence = self.evidence.clone();
        let exact = self.exact.clone();
        // The bounded read plus its parsed projection.
        let scratch = size.checked_mul(4).ok_or(InstallError::AtCapacity)?;
        process_physical_work()
            .admit(PhysicalWorkRequest::foreground(
                PhysicalIoClass::Read,
                scratch,
            ))
            .await
            .map_err(|_| InstallError::AtCapacity)?
            .run_parallel(move |_, workers| {
                let bytes = evidence
                    .exact_file(&index_path)?
                    .read_bounded(size)
                    .map_err(|_| InstallError::NotReady)?;
                let Some(assets) =
                    axial_minecraft::legacy_assets(&bytes).map_err(|_| InstallError::NotReady)?
                else {
                    let _ = objects_only.set(());
                    return Ok(None);
                };
                for file in &assets.files {
                    let path = format!("assets/{}", file.object_path());
                    if exact
                        .get(&path)
                        .is_none_or(|(sha1, size)| sha1 != &file.hash || *size != file.size)
                    {
                        return Err(InstallError::NotReady);
                    }
                }
                // The resource-copy owner checks each source it reads; the command
                // proves the full retained inventory at admission and spawn. Virtual
                // materialization writes the managed library and keeps this proof.
                if assets.layout == axial_minecraft::LegacyAssetLayout::Virtual {
                    evidence.revalidate(&workers)?;
                }
                Ok(Some(LegacyAssetInputs {
                    index_id,
                    assets,
                    evidence,
                }))
            })
            .await
            .map_err(|_| InstallError::AtCapacity)?
    }

    pub(crate) fn launch_inputs(
        &self,
        root: &Path,
        environment: &Environment,
    ) -> Option<&super::vanilla::LaunchInputs> {
        self.launch
            .as_deref()
            .filter(|inputs| inputs.matches(root, environment))
    }

    pub(crate) async fn prepare_natives(
        &self,
        library: &ManagedLibraryOperation,
        root: &Path,
        environment: &Environment,
        retention: Option<super::vanilla::NativeRetention>,
        purpose: super::vanilla::NativeUse,
    ) -> Result<Option<super::vanilla::PreparedNatives>, super::vanilla::NativePreparationError>
    {
        self.evidence
            .operation
            .validate_read_projection(root)
            .map_err(|_| super::vanilla::NativePreparationError::Changed)?;
        super::vanilla::prepare_natives(
            library,
            root,
            super::vanilla::NativeInputs::select(
                self.launch_inputs(root, environment),
                &self.version,
                environment,
                &self.exact,
            ),
            retention,
            purpose,
        )
        .await
    }
}

/// Verify a committed publication against its install receipt. Every other
/// outcome, including committed evidence for another receipt, stays unsettled.
pub async fn verify_install_receipt(
    library: ManagedLibraryOperation,
    receipt: KnownGoodInstallReceipt,
) -> Result<
    (
        VerifiedManagedInstallReceipt<KnownGoodInstallReceipt>,
        String,
    ),
    ManagedInstallDurableOutcome,
> {
    let outcome = axial_minecraft::classify_managed_install_publication(
        library,
        receipt.version_id().to_string(),
    )
    .await;
    let ManagedInstallDurableOutcome::Committed(evidence) = outcome else {
        return Err(outcome);
    };
    let id = evidence.id().as_str().to_owned();
    evidence
        .verify_install_receipt(receipt)
        .map(|verified| (verified, id))
        .map_err(|failure| ManagedInstallDurableOutcome::Committed(failure.into_parts().0))
}

/// The loader base is a checkpoint, not a completed loader installation.
pub async fn verify_loader_base(
    library: ManagedLibraryOperation,
    commit: LoaderInstallBaseCommit,
) -> Result<(VerifiedLoaderInstallBaseCommit, String), ManagedInstallDurableOutcome> {
    let outcome = axial_minecraft::classify_managed_install_publication(
        library,
        commit.base_version_id().to_string(),
    )
    .await;
    let ManagedInstallDurableOutcome::Committed(evidence) = outcome else {
        return Err(outcome);
    };
    let id = evidence.id().as_str().to_owned();
    evidence
        .verify_loader_base_commit(commit)
        .map(|verified| (verified, id))
        .map_err(|failure| ManagedInstallDurableOutcome::Committed(failure.into_parts().0))
}

#[cfg(test)]
pub(crate) mod tests {
    use super::super::queue::InstallError;
    use super::*;
    use crate::library::{LibraryLifecycle, LibraryOpenOutcome};
    use sha1::{Digest, Sha1};

    fn fixture() -> (tempfile::TempDir, LibraryLifecycle, ActivatedVersion) {
        let temporary =
            tempfile::tempdir_in(std::fs::canonicalize(std::env::temp_dir()).unwrap()).unwrap();
        let mut files = Vec::new();
        for (path, bytes) in [
            (
                "versions/1.21.4/1.21.4.json",
                &br#"{"id":"1.21.4","type":"release"}"#[..],
            ),
            ("assets/objects/aa/second", &b"second payload"[..]),
            ("versions/1.21.4/1.21.4.jar", &b"fixture client"[..]),
            ("assets/objects/aa/first", &b"first payload"[..]),
        ] {
            let target = temporary.path().join(path);
            std::fs::create_dir_all(target.parent().unwrap()).unwrap();
            std::fs::write(target, bytes).unwrap();
            files.push(ActivatedFile {
                path: path.into(),
                sha1: hex::encode(Sha1::digest(bytes)),
                size: bytes.len() as u64,
            });
        }
        let LibraryOpenOutcome::Ready(library) = LibraryLifecycle::open(temporary.path()) else {
            panic!("isolated library admission");
        };
        (
            temporary,
            library,
            ActivatedVersion {
                object_index: None,
                version_id: "1.21.4".into(),
                contract_id: format!("managed-install-activation-v1.{}", "A".repeat(43)),
                files,
            },
        )
    }

    const CHILD: &str = "AXIAL_INVENTORY_PREPARATION_CHILD";

    /// A test running alone in its `preparation_child` process composes the
    /// real process budget; tests sharing the harness process each get their
    /// own, so unrelated tests cannot refuse their non-waiting admissions.
    pub(crate) fn fixture_physical_work() -> axial_resource::PhysicalWorkOwner {
        if std::env::var_os(CHILD).is_some() {
            axial_resource::process_physical_work()
        } else {
            axial_resource::PhysicalWorkOwner::isolated_for_test()
        }
    }

    /// Runs `work` under one non-waiting foreground read admission of the
    /// fixture's physical work owner.
    pub(crate) fn admitted<T>(work: impl FnOnce(&PhysicalWorkParallelism) -> T) -> T {
        fixture_physical_work()
            .try_run_inline_parallel(
                axial_resource::PhysicalWorkRequest::foreground(
                    axial_resource::PhysicalIoClass::Read,
                    0,
                ),
                work,
            )
            .expect("fixture inventory worker")
    }

    pub(crate) async fn preparation_child(selector: &str) -> bool {
        use std::time::{Duration, Instant};

        if std::env::var(CHILD).ok().as_deref() == Some(selector) {
            return true;
        }
        let mut child = std::process::Command::new(std::env::current_exe().unwrap())
            .args(["--exact", selector, "--nocapture"])
            .env(CHILD, selector)
            .spawn()
            .unwrap();
        let deadline = Instant::now() + Duration::from_secs(15);
        let observed = loop {
            match child.try_wait() {
                Ok(None) if Instant::now() < deadline => {
                    tokio::time::sleep(Duration::from_millis(10)).await;
                }
                result => break result,
            }
        };
        if !matches!(&observed, Ok(Some(_))) {
            let _ = child.kill();
        }
        let joined = child.wait();
        assert!(
            matches!(&observed, Ok(Some(status)) if status.success())
                && joined.as_ref().is_ok_and(|status| status.success()),
            "isolated preparation control: observed={observed:?}, joined={joined:?}",
        );
        false
    }

    #[tokio::test]
    async fn recorded_inventory_preserves_entry_limit_during_decode() {
        if !preparation_child(
            "install::artifacts::tests::recorded_inventory_preserves_entry_limit_during_decode",
        )
        .await
        {
            return;
        }
        let entry = r#"{"path":"","sha1":"","size":0}"#;
        let mut record = String::with_capacity(1_000_000 * (entry.len() + 1) + 100);
        record.push_str(r#"{"version_id":"fixture","contract_id":"fixture","files":["#);
        for index in 0..1_000_000 {
            if index != 0 {
                record.push(',');
            }
            record.push_str(entry);
        }
        record.push_str("]}");
        let accepted = DecodedVersion::decode(&record).unwrap();
        assert_eq!(accepted.activated.files.len(), 1_000_000);
        drop(accepted);
        record.truncate(record.len() - 2);
        record.push(',');
        record.push_str(entry);
        record.push_str("]}");
        assert!(
            DecodedVersion::decode(&record).is_err(),
            "overflow must refuse during decoding, not after allocating every entry"
        );
    }

    #[tokio::test]
    async fn recorded_inventory_allocates_slots_only_for_present_files() {
        if !preparation_child(
            "install::artifacts::tests::recorded_inventory_allocates_slots_only_for_present_files",
        )
        .await
        {
            return;
        }
        let work = axial_resource::process_physical_work();
        let before = work.snapshot(axial_resource::PhysicalWorkClass::Foreground);
        for (entries, slots) in [(64, 64), (0, 0), (65, 128)] {
            let files = vec![r#"{"path":"assets/fixture","sha1":"","size":0}"#; entries].join(",");
            let record =
                format!(r#"{{"version_id":"fixture","contract_id":"fixture","files":[{files}]}}"#);
            let activated = DecodedVersion::decode(&record).unwrap();
            assert_eq!(activated.activated.files.len(), entries);
            assert_eq!(
                activated.activated.files.capacity(),
                slots,
                "{entries} entries"
            );
            let held = work.snapshot(axial_resource::PhysicalWorkClass::Foreground);
            assert_eq!(
                before.available_scratch_bytes - held.available_scratch_bytes,
                if entries == 0 { 0 } else { 1 << 20 }
            );
            drop(activated);
            assert_eq!(
                work.snapshot(axial_resource::PhysicalWorkClass::Foreground),
                before
            );
        }
        for record in [
            r#"{"version_id":"fixture","files":[]}"#,
            r#"{"version_id":"fixture","version_id":"duplicate","contract_id":"fixture","files":[]}"#,
            r#"{"version_id":"fixture","contract_id":"fixture","contract_id":"duplicate","files":[]}"#,
            r#"{"version_id":"fixture","contract_id":"fixture","files":[],"files":[]}"#,
            r#"{"version_id":"fixture","contract_id":"fixture","files":[{"path":"","sha1":"","size":0}],"extra":true}"#,
            r#"{"version_id":"fixture","contract_id":"fixture","files":[{"path":"","sha1":"","size":0},{}]}"#,
            r#"{"version_id":"fixture","contract_id":"fixture","files":[{"path":"","sha1":"","size":0}]} trailing"#,
        ] {
            assert!(matches!(
                DecodedVersion::decode(record),
                Err(super::super::queue::InstallError::NotReady)
            ));
            assert_eq!(
                work.snapshot(axial_resource::PhysicalWorkClass::Foreground),
                before
            );
        }
    }

    #[test]
    fn recorded_inventory_rejects_malformed_file_records() {
        for file in [
            r#"{"path":[],"sha1":"","size":0}"#,
            r#"{"path":"","path":"other","sha1":"","size":0}"#,
            r#"{"path":"","sha1":"","size":0,"extra":true}"#,
        ] {
            let record =
                format!(r#"{{"version_id":"fixture","contract_id":"fixture","files":[{file}]}}"#);
            assert!(DecodedVersion::decode(&record).is_err());
        }
    }

    #[tokio::test]
    async fn asset_layout_follows_the_verified_inventory() {
        let (temporary, library, mut activated) = fixture();
        let metadata = br#"{"id":"1.21.4","assetIndex":{"id":"30"}}"#;
        let index = br#"{"objects":{}}"#;
        let index_path = "assets/indexes/30.json";
        std::fs::create_dir_all(temporary.path().join("assets/indexes")).unwrap();
        for (path, bytes) in [
            ("versions/1.21.4/1.21.4.json", metadata.as_slice()),
            (index_path, index.as_slice()),
        ] {
            std::fs::write(temporary.path().join(path), bytes).unwrap();
            activated.files.retain(|file| file.path != path);
            activated.files.push(ActivatedFile {
                path: path.into(),
                sha1: hex::encode(Sha1::digest(bytes)),
                size: bytes.len() as u64,
            });
        }
        let pin = library.admit().unwrap();
        let reopen = |key| {
            let mut record = activated.clone();
            record.object_index = Some(key);
            let encoded = serde_json::to_string(&record).unwrap();
            let decoded = DecodedVersion::decode(&encoded).unwrap();
            admitted(|workers| {
                decoded.inspect(
                    pin.clone(),
                    "1.21.4",
                    Inspection::Reverified,
                    false,
                    None,
                    workers,
                )
            })
            .unwrap()
            .into_ready()
            .unwrap()
            .objects_only
            .get()
            .is_some()
        };
        let key = axial_minecraft::known_good::object_index_key(
            &hex::encode(Sha1::digest(index)),
            index.len() as u64,
        );
        let prepared = reopen(key);
        let stale_key = reopen([1; 32]);
        let inventory = InventoryRetention::default();
        let mut first = admitted(|workers| activated.verify(pin.clone(), workers)).unwrap();
        inventory.insert(&[1; 32], 1024, &mut first);
        inventory.release_idle();
        let first_result = first.legacy_assets().await;
        let reused = admitted(|workers| inventory.reuse(&pin, "1.21.4", &[1; 32], None, workers))
            .unwrap()
            .unwrap();
        let cached = reused.objects_only.get().is_some();
        let second_result = reused.legacy_assets().await;
        std::fs::write(temporary.path().join(index_path), b"{}").unwrap();
        let stale = admitted(|workers| inventory.reuse(&pin, "1.21.4", &[1; 32], None, workers));
        let changed = admitted(|workers| reused.revalidate(workers));
        drop((pin, first, reused));
        let settled = library.try_preserve();
        assert!(prepared && !stale_key);
        assert!(cached && matches!(first_result, Ok(None)) && matches!(second_result, Ok(None)));
        assert!(matches!(stale, Ok(None)) && matches!(changed, Err(InstallError::NotReady)));
        assert!(settled.is_ok());
    }

    #[test]
    fn pressure_evicts_only_unused_launch_evidence() {
        let (_temporary, library, activated) = fixture();
        let pin = library.admit().unwrap();
        let inventory = InventoryRetention::default();
        let mut receipt = admitted(|workers| activated.verify(pin.clone(), workers)).unwrap();
        inventory.insert(&[2; 32], 1024, &mut receipt);
        inventory.release_idle();
        let shared = inventory.len();
        drop(receipt);
        inventory.release_idle();
        let idle = inventory.len();
        drop(pin);
        let settled = library.try_preserve();
        assert_eq!((shared, idle), (1, 0));
        assert!(settled.is_ok());
    }

    fn historical_fixture() -> (tempfile::TempDir, LibraryLifecycle, ActivatedVersion) {
        let temporary =
            tempfile::tempdir_in(std::fs::canonicalize(std::env::temp_dir()).unwrap()).unwrap();
        let version_id = axial_minecraft::loaders::installed_version_id_for(
            axial_minecraft::LoaderComponentId::Forge,
            "1.4.7",
            "6.6.2.534",
        )
        .unwrap();
        let metadata = serde_json::to_vec(&serde_json::json!({
            "id": version_id, "type": "release",
        }))
        .unwrap();
        // A valid empty ZIP reaches historical preparation without an FML declaration.
        let client = b"PK\x05\x06\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0";
        let mut files = Vec::new();
        for (extension, bytes) in [("json", metadata.as_slice()), ("jar", client.as_slice())] {
            let path = format!("versions/{version_id}/{version_id}.{extension}");
            let target = temporary.path().join(&path);
            std::fs::create_dir_all(target.parent().unwrap()).unwrap();
            std::fs::write(target, bytes).unwrap();
            files.push(ActivatedFile {
                path,
                sha1: hex::encode(Sha1::digest(bytes)),
                size: bytes.len() as u64,
            });
        }
        let LibraryOpenOutcome::Ready(library) = LibraryLifecycle::open(temporary.path()) else {
            panic!("isolated library admission");
        };
        let activated = ActivatedVersion {
            object_index: None,
            version_id,
            contract_id: format!("managed-install-activation-v1.{}", "A".repeat(43)),
            files,
        };
        (temporary, library, activated)
    }

    #[test]
    fn inventory_budget_includes_checksum_and_json_growth_probes() {
        let (_temporary, library, activated) = fixture();
        let mut budget = InventoryBudget::projection();
        // Four payloads total 73 bytes; checksum probes add 8, metadata reread 34.
        budget.reserve_record((16_u64 << 30) - 115).unwrap();
        budget
            .reserve_inventory(&activated, Inspection::Integrity)
            .unwrap();
        let receipt =
            admitted(|workers| activated.verify(library.admit().unwrap(), workers)).unwrap();
        admitted(|workers| receipt.revalidate(workers)).unwrap();
        drop(receipt);
        assert!(matches!(
            budget.reserve_record(1),
            Err(InstallError::AtCapacity)
        ));
    }

    #[tokio::test]
    async fn summary_ranges_leave_workers_available_when_asset_objects_are_skipped() {
        use super::super::queue::InstallError;
        use axial_resource::{PhysicalIoClass, PhysicalWorkClass, PhysicalWorkRequest};
        if !preparation_child("install::artifacts::tests::summary_ranges_leave_workers_available_when_asset_objects_are_skipped").await {
            return;
        }
        let (temporary, library, mut activated) = fixture();
        for index in 0..PARALLEL_INVENTORY_ENTRIES {
            activated.files.push(ActivatedFile {
                path: format!("assets/objects/skipped-{index}"),
                sha1: hex::encode(Sha1::digest(b"skipped")),
                size: 7,
            });
        }
        let operation = library.admit().unwrap().managed_library().unwrap();
        let work = axial_resource::process_physical_work();
        let before = work.snapshot(PhysicalWorkClass::Foreground);
        let observed_work = work.clone();
        let result = work
            .admit(PhysicalWorkRequest::foreground(
                PhysicalIoClass::Read,
                64 << 10,
            ))
            .await
            .unwrap()
            .run_parallel(move |_, workers| {
                let observed = activated
                    .files
                    .iter()
                    .filter(|file| Inspection::Summary.observes(&file.path))
                    .count();
                inventory_ranges(
                    &workers,
                    activated.files.len(),
                    inventory_workers(observed),
                    |range| {
                        observe_inventory(&operation, || {
                            let mut batch = operation.file_batch();
                            for file in &activated.files[range] {
                                if Inspection::Summary.observes(&file.path) {
                                    let path = PortableRelativePath::new_exact(&file.path).unwrap();
                                    batch
                                        .observe_file(&path)
                                        .map_err(|_| InstallError::NotReady)?
                                        .ok_or(InstallError::NotReady)?;
                                }
                            }
                            Ok(observed_work.snapshot(PhysicalWorkClass::Foreground))
                        })
                    },
                )
            })
            .await;
        let after = work.snapshot(PhysicalWorkClass::Foreground);
        drop(library);
        drop(temporary);
        let snapshots = result.unwrap().unwrap();
        assert_eq!(snapshots.len(), 1);
        assert_eq!(snapshots[0].active_admissions, 1);
        assert_eq!(snapshots[0].running_workers, 1);
        assert_eq!(snapshots[0].available_workers, before.available_workers - 1);
        assert_eq!(before, after);
    }

    #[tokio::test]
    async fn grouped_historical_preparation_refuses_retained_scratch_pressure() {
        use axial_resource::{PhysicalWorkClass, PhysicalWorkError, process_physical_work};
        use std::time::Duration;

        if !preparation_child("install::artifacts::tests::grouped_historical_preparation_refuses_retained_scratch_pressure").await {
            return;
        }
        let (temporary, library, activated) = historical_fixture();
        let version_id = activated.version_id.clone();
        let metadata = std::fs::read(
            temporary
                .path()
                .join(format!("versions/{version_id}/{version_id}.json")),
        )
        .unwrap();
        let client = std::fs::read(
            temporary
                .path()
                .join(format!("versions/{version_id}/{version_id}.jar")),
        )
        .unwrap();
        let pin = library.admit().unwrap();
        let mut receipt =
            admitted(|workers| activated.clone().verify(pin.clone(), workers)).unwrap();
        let evidence = receipt.retain_inventory().unwrap();
        let original_valid = admitted(|workers| evidence.revalidate(workers)).is_ok();
        let work = process_physical_work();
        let remaining = work
            .snapshot(PhysicalWorkClass::Foreground)
            .available_scratch_bytes;
        let occupied = work.try_reserve_scratch(remaining);
        let pressure_admitted = matches!(&occupied, Ok(Some(_)));
        let result = tokio::time::timeout(
            Duration::from_millis(250),
            receipt.prepare_game_libraries(Some(Arc::new(std::sync::Mutex::new(
                InventoryBudget::projection(),
            )))),
        )
        .await;
        let refused = matches!(
            &result,
            Ok(Err(GameLibrariesError::Physical(
                PhysicalWorkError::Unavailable
            )))
        );
        drop(result);
        let before_release = work.snapshot(PhysicalWorkClass::Foreground);
        drop(occupied);
        let preserved = admitted(|workers| evidence.revalidate(workers)).is_ok();
        let positive = match admitted(|workers| activated.verify(pin.clone(), workers)) {
            Ok(receipt) => receipt.prepare_game_libraries(None).await,
            Err(error) => Err(GameLibrariesError::Install(error)),
        };
        let prepared = matches!(&positive, Ok((_, None)));
        drop(positive);
        let unchanged = std::fs::read(
            temporary
                .path()
                .join(format!("versions/{version_id}/{version_id}.json")),
        )
        .is_ok_and(|bytes| bytes == metadata)
            && std::fs::read(
                temporary
                    .path()
                    .join(format!("versions/{version_id}/{version_id}.jar")),
            )
            .is_ok_and(|bytes| bytes == client);
        drop((evidence, pin));
        let settled = library.try_preserve();
        drop(library);
        let idle = work.snapshot(PhysicalWorkClass::Foreground);
        if !original_valid
            || !pressure_admitted
            || !refused
            || !preserved
            || !prepared
            || !unchanged
            || settled.is_err()
            || before_release.active_admissions != 0
            || before_release.running_workers != 0
            || before_release.available_scratch_bytes != 0
            || idle.active_admissions != 0
            || idle.running_workers != 0
            || idle.available_scratch_bytes != work.scratch_limit_bytes()
        {
            eprintln!(
                "scratch control fixture retained at {}",
                temporary.keep().display()
            );
        }
        assert!(
            original_valid
                && pressure_admitted
                && preserved
                && prepared
                && unchanged
                && settled.is_ok()
        );
        assert_eq!(before_release.active_admissions, 0);
        assert_eq!(before_release.running_workers, 0);
        assert_eq!(before_release.available_scratch_bytes, 0);
        assert_eq!(idle.active_admissions, 0);
        assert_eq!(idle.running_workers, 0);
        assert_eq!(idle.available_scratch_bytes, work.scratch_limit_bytes());
        assert!(
            refused,
            "grouped preparation must refuse rather than await retained scratch"
        );
    }

    #[tokio::test]
    async fn grouped_historical_preparation_reserves_reads_and_revision_passes() {
        use axial_resource::{PhysicalWorkClass, process_physical_work};

        if !preparation_child("install::artifacts::tests::grouped_historical_preparation_reserves_reads_and_revision_passes").await {
            return;
        }
        let (temporary, library, activated) = historical_fixture();
        let version_id = &activated.version_id;
        let paths = [
            temporary
                .path()
                .join(format!("versions/{version_id}/{version_id}.json")),
            temporary
                .path()
                .join(format!("versions/{version_id}/{version_id}.jar")),
        ];
        let before = paths.each_ref().map(|path| std::fs::read(path).unwrap());
        let pin = library.admit().unwrap();
        let original = admitted(|workers| activated.clone().verify(pin.clone(), workers)).unwrap();
        let positive = match admitted(|workers| activated.clone().verify(pin.clone(), workers)) {
            Ok(receipt) => {
                receipt
                    .prepare_game_libraries(Some(Arc::new(std::sync::Mutex::new(
                        InventoryBudget::projection(),
                    ))))
                    .await
            }
            Err(error) => Err(GameLibrariesError::Install(error)),
        };
        let prepared = matches!(&positive, Ok((_, None)));
        drop(positive);

        let mut observations = Vec::new();
        for (name, checks, bytes) in [
            ("client observation", 0, 24),
            ("client read and probes", 3, 23),
            ("final original revisions", 2, 24),
            ("exact allowance", 3, 24),
        ] {
            let mut budget = InventoryBudget::projection();
            budget.reserve_checks(1_000_000 - checks).unwrap();
            budget.reserve_record((16_u64 << 30) - bytes).unwrap();
            let result = match admitted(|workers| activated.clone().verify(pin.clone(), workers)) {
                Ok(receipt) => {
                    receipt
                        .prepare_game_libraries(Some(Arc::new(std::sync::Mutex::new(budget))))
                        .await
                }
                Err(error) => Err(GameLibrariesError::Install(error)),
            };
            observations.push((
                name,
                matches!(
                    &result,
                    Err(GameLibrariesError::Install(InstallError::AtCapacity))
                ),
                matches!(&result, Ok((_, None))),
            ));
            drop(result);
        }
        let preserved = admitted(|workers| original.revalidate(workers)).is_ok();
        let unchanged = paths
            .iter()
            .zip(&before)
            .all(|(path, expected)| std::fs::read(path).is_ok_and(|bytes| bytes == *expected));
        drop((original, pin));
        let settled = library.try_preserve();
        drop(library);
        let work = process_physical_work();
        let idle = work.snapshot(PhysicalWorkClass::Foreground);
        let expected = [
            ("client observation", true, false),
            ("client read and probes", true, false),
            ("final original revisions", true, false),
            ("exact allowance", false, true),
        ];
        if !prepared
            || !preserved
            || !unchanged
            || settled.is_err()
            || idle.active_admissions != 0
            || idle.running_workers != 0
            || idle.available_scratch_bytes != work.scratch_limit_bytes()
            || observations != expected
        {
            eprintln!(
                "preparation budget fixture retained at {}",
                temporary.keep().display()
            );
        }
        assert!(prepared && preserved && unchanged && settled.is_ok());
        assert_eq!(idle.active_admissions, 0);
        assert_eq!(idle.running_workers, 0);
        assert_eq!(idle.available_scratch_bytes, work.scratch_limit_bytes());
        assert_eq!(observations, expected);
    }

    #[tokio::test]
    async fn repeated_inventory_retention_shares_charge_until_last_reader_drops() {
        use axial_resource::{PhysicalWorkClass, process_physical_work};

        if !preparation_child("install::artifacts::tests::repeated_inventory_retention_shares_charge_until_last_reader_drops").await {
            return;
        }
        let (temporary, library, activated) = historical_fixture();
        let client = temporary
            .path()
            .join(format!("versions/{0}/{0}.jar", activated.version_id,));
        let original_bytes = std::fs::read(&client).unwrap();
        let pin = library.admit().unwrap();
        let mut receipt =
            admitted(|workers| activated.clone().verify(pin.clone(), workers)).unwrap();
        let work = process_physical_work();
        let before = work
            .snapshot(PhysicalWorkClass::Foreground)
            .available_scratch_bytes;
        let first = receipt.retain_inventory().unwrap();
        let once = work
            .snapshot(PhysicalWorkClass::Foreground)
            .available_scratch_bytes;
        let second = receipt.retain_inventory().unwrap();
        let twice = work
            .snapshot(PhysicalWorkClass::Foreground)
            .available_scratch_bytes;
        let valid = admitted(|workers| first.revalidate(workers)).is_ok()
            && admitted(|workers| second.revalidate(workers)).is_ok();
        drop(receipt);
        let receipt_dropped = work
            .snapshot(PhysicalWorkClass::Foreground)
            .available_scratch_bytes;
        drop(first);
        let first_dropped = work
            .snapshot(PhysicalWorkClass::Foreground)
            .available_scratch_bytes;

        let previous = client.with_file_name("previous-client.jar");
        let replacement = std::fs::rename(&client, &previous)
            .and_then(|()| std::fs::write(&client, &original_bytes));
        let refused = matches!(
            admitted(|workers| second.revalidate(workers)),
            Err(InstallError::NotReady)
        );
        let fresh = admitted(|workers| activated.verify(pin.clone(), workers));
        let fresh_valid = fresh
            .as_ref()
            .is_ok_and(|receipt| admitted(|workers| receipt.revalidate(workers)).is_ok());
        drop(fresh);
        let restored = if replacement.is_ok() {
            std::fs::remove_file(&client).and_then(|()| std::fs::rename(&previous, &client))
        } else {
            Err(std::io::Error::other("fixture replacement failed"))
        };
        let unchanged = std::fs::read(&client).is_ok_and(|bytes| bytes == original_bytes);
        drop((second, pin));
        let settled = library.try_preserve();
        drop(library);
        let idle = work.snapshot(PhysicalWorkClass::Foreground);
        let charges = [twice, receipt_dropped, first_dropped];
        if !valid
            || replacement.is_err()
            || !refused
            || !fresh_valid
            || restored.is_err()
            || !unchanged
            || settled.is_err()
            || once >= before
            || charges != [once; 3]
            || idle.available_scratch_bytes != before
            || idle.active_admissions != 0
            || idle.running_workers != 0
        {
            eprintln!(
                "inventory retention fixture retained at {}",
                temporary.keep().display()
            );
        }
        assert!(
            valid
                && replacement.is_ok()
                && refused
                && fresh_valid
                && restored.is_ok()
                && unchanged
                && settled.is_ok()
        );
        assert_eq!(idle.active_admissions, 0);
        assert_eq!(idle.running_workers, 0);
        assert_eq!(idle.available_scratch_bytes, before);
        assert!(once < before);
        assert_eq!(
            charges, [once; 3],
            "one charge survives until the last reader"
        );
    }

    #[test]
    fn integrity_transfers_inventory_strings_without_cloning() {
        let (temporary, library, activated) = fixture();
        let observed = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let strings: Vec<_> = activated
                .files
                .iter()
                .map(|file| (file.path.clone(), file.path.as_ptr(), file.sha1.as_ptr()))
                .collect();
            let receipt =
                admitted(|workers| activated.verify(library.admit().unwrap(), workers)).unwrap();
            let transferred = strings.iter().all(|(path, path_ptr, sha1_ptr)| {
                receipt
                    .exact
                    .get_key_value(path)
                    .is_some_and(|(key, value)| {
                        key.as_ptr() == *path_ptr && value.0.as_ptr() == *sha1_ptr
                    })
            });
            (
                transferred,
                admitted(|workers| receipt.revalidate(workers)).is_ok(),
            )
        }));
        let settled = library.try_preserve();
        if settled.is_err() {
            std::mem::forget(library);
        } else {
            drop(library);
        }
        if !matches!(&observed, Ok((true, true))) || settled.is_err() {
            eprintln!(
                "inventory fixture retained at {}",
                temporary.keep().display()
            );
        }
        settled.unwrap();
        let (transferred, valid) =
            observed.unwrap_or_else(|panic| std::panic::resume_unwind(panic));
        assert!(valid);
        assert!(
            transferred,
            "verified inventory must move its owned strings"
        );
    }

    #[test]
    fn native_preparation_uses_verified_inventory_without_provider_checksum() {
        use futures_util::FutureExt;
        use std::io::Write;

        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        if !runtime.block_on(preparation_child("install::artifacts::tests::native_preparation_uses_verified_inventory_without_provider_checksum")) {
            return;
        }
        let (temporary, library, mut activated) = fixture();
        let mut receipt = None;
        let mut natives = None;
        let observed = runtime.block_on(
            std::panic::AssertUnwindSafe(async {
                let mut archive = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
                archive
                    .start_file(
                        "fixture-native.bin",
                        zip::write::SimpleFileOptions::default(),
                    )
                    .unwrap();
                archive.write_all(b"owned native fixture").unwrap();
                let archive = archive.finish().unwrap().into_inner();
                let version = serde_json::to_vec(&serde_json::json!({
                    "id": "1.21.4", "type": "release", "libraries": [{
                        "name": "fixture:native:1",
                        "natives": {
                            "osx": "fixture-native", "linux": "fixture-native",
                            "windows": "fixture-native"
                        },
                        "downloads": {"classifiers": {"fixture-native": {
                            "path": "fixture/native.jar", "size": archive.len(),
                            "url": "https://invalid.example/native.jar"
                        }}}
                    }]
                }))
                .unwrap();
                for (path, bytes) in [
                    ("versions/1.21.4/1.21.4.json", version),
                    ("libraries/fixture/native.jar", archive),
                ] {
                    let target = temporary.path().join(path);
                    std::fs::create_dir_all(target.parent().unwrap()).unwrap();
                    std::fs::write(&target, &bytes).unwrap();
                    activated.files.retain(|file| file.path != path);
                    activated.files.push(ActivatedFile {
                        path: path.into(),
                        sha1: hex::encode(Sha1::digest(&bytes)),
                        size: bytes.len() as u64,
                    });
                }
                let inputs = activated
                    .files
                    .iter()
                    .map(|file| {
                        let path = temporary.path().join(&file.path);
                        let bytes = std::fs::read(&path).unwrap();
                        (path, bytes)
                    })
                    .collect::<Vec<_>>();
                receipt = Some(
                    admitted(|workers| activated.verify(library.admit().unwrap(), workers))
                        .unwrap(),
                );
                let verified = receipt.as_ref().unwrap();
                let pin = library.admit().unwrap();
                natives = Some(
                    verified
                        .prepare_natives(
                            &pin.managed_library().unwrap(),
                            temporary.path(),
                            &axial_minecraft::default_environment(),
                            None,
                            crate::install::vanilla::NativeUse::Launch,
                        )
                        .await
                        .unwrap()
                        .unwrap(),
                );
                let prepared = natives.as_ref().unwrap();
                assert_eq!(
                    std::fs::read(prepared.path().join("fixture-native.bin")).unwrap(),
                    b"owned native fixture"
                );
                prepared.revalidate().unwrap();
                admitted(|workers| verified.revalidate(workers)).unwrap();
                for (path, bytes) in inputs {
                    assert_eq!(std::fs::read(path).unwrap(), bytes);
                }
                prepared.path().to_owned()
            })
            .catch_unwind(),
        );
        let settled = natives
            .as_ref()
            .is_none_or(|prepared| prepared.settle().is_ok());
        if !settled {
            let retained = temporary.keep();
            std::mem::forget((natives, receipt, library, runtime));
            let _ = writeln!(
                std::io::stderr(),
                "native preparation fixture retained at {}",
                retained.display()
            );
            if let Err(panic) = observed {
                std::panic::resume_unwind(panic);
            }
            panic!("native extraction did not settle");
        }
        drop((natives, receipt));
        let preserved = library.try_preserve();
        if preserved.is_err() {
            let retained = temporary.keep();
            std::mem::forget((library, runtime));
            let _ = writeln!(
                std::io::stderr(),
                "native preparation fixture retained at {}",
                retained.display()
            );
            if let Err(panic) = observed {
                std::panic::resume_unwind(panic);
            }
            panic!("native preparation library did not settle");
        }
        drop(library);
        if let Err(panic) = observed {
            let _ = writeln!(
                std::io::stderr(),
                "native preparation fixture retained at {}",
                temporary.keep().display()
            );
            std::panic::resume_unwind(panic);
        }
        let path = observed.unwrap();
        let remaining = path.try_exists();
        if !matches!(remaining, Ok(false)) {
            let _ = writeln!(
                std::io::stderr(),
                "native preparation fixture retained at {}",
                temporary.keep().display()
            );
        }
        assert!(!remaining.unwrap());
    }

    #[cfg(unix)]
    #[test]
    fn inventory_window_refuses_ancestry_replaced_during_the_pass() {
        let (temporary, library, _) = fixture();
        let pin = library.admit().unwrap();
        let operation = pin.managed_library().unwrap();
        let assets = temporary.path().join("assets");
        let relative = PortableRelativePath::new_exact("assets/objects/aa/first").unwrap();
        let mut observed = None;
        let result = observe_inventory(&operation, || {
            let mut batch = operation.file_batch();
            observed = Some(
                batch
                    .observe_file(&relative)
                    .is_ok_and(|file| file.is_some()),
            );
            std::fs::rename(assets.join("objects"), assets.join("displaced")).unwrap();
            std::fs::create_dir_all(assets.join("objects/aa")).unwrap();
            Ok(())
        });
        assert_eq!(observed, Some(true));
        assert!(matches!(result, Err(InstallError::NotReady)));
    }

    #[test]
    fn file_batch_inventory_keeps_hash_duplicate_and_final_revision_checks() {
        let (temporary, library, activated) = fixture();
        let pin = library.admit().unwrap();
        let receipt = admitted(|workers| activated.clone().verify(pin.clone(), workers)).unwrap();
        admitted(|workers| receipt.revalidate(workers)).unwrap();
        let mut duplicate = activated.clone();
        duplicate.files.push(duplicate.files[1].clone());
        assert!(matches!(
            admitted(|workers| duplicate.verify(pin.clone(), workers)),
            Err(super::super::queue::InstallError::NotReady)
        ));
        std::fs::write(
            temporary.path().join("assets/objects/aa/first"),
            b"other payload",
        )
        .unwrap();
        assert!(admitted(|workers| receipt.revalidate(workers)).is_err());
        assert!(admitted(|workers| activated.verify(pin, workers)).is_err());
    }

    fn inspect(
        version: &ActivatedVersion,
        pin: &GenerationPin,
        mode: Inspection,
    ) -> Result<VersionInspection, InstallError> {
        admitted(|workers| version.clone().inspect(pin.clone(), mode, true, workers))
    }

    #[test]
    fn summary_observes_metadata_but_never_confers_integrity() {
        let (temporary, library, mut activated) = fixture();
        for (path, bytes) in [
            ("libraries/fixture.jar", &b"library"[..]),
            ("assets/indexes/fixture.json", &br#"{"objects":{}}"#[..]),
        ] {
            let target = temporary.path().join(path);
            std::fs::create_dir_all(target.parent().unwrap()).unwrap();
            std::fs::write(target, bytes).unwrap();
            activated.files.push(ActivatedFile {
                path: path.into(),
                sha1: hex::encode(Sha1::digest(bytes)),
                size: bytes.len() as u64,
            });
        }
        let pin = library.admit().unwrap();
        admitted(|workers| activated.clone().verify(pin.clone(), workers)).unwrap();
        let summary = || inspect(&activated, &pin, Inspection::Summary).unwrap();
        assert!(summary().into_ready().is_err());
        for (path, missing, ready) in [
            ("versions/1.21.4/1.21.4.jar", false, true),
            ("libraries/fixture.jar", false, true),
            ("assets/indexes/fixture.json", false, true),
            ("assets/objects/aa/first", true, true),
            ("libraries/fixture.jar", true, false),
            ("assets/indexes/fixture.json", true, false),
        ] {
            let target = temporary.path().join(path);
            let original = std::fs::read(&target).unwrap();
            if missing {
                std::fs::remove_file(&target).unwrap();
            } else {
                std::fs::write(&target, vec![b'x'; original.len()]).unwrap();
            }
            let observed = summary();
            let strict_refused =
                admitted(|workers| activated.clone().verify(pin.clone(), workers)).is_err();
            let summary_ready = match &observed {
                VersionInspection::Summary(summary) => {
                    admitted(|workers| summary.evidence.revalidate(workers)).unwrap();
                    true
                }
                VersionInspection::Damaged(damage) => {
                    admitted(|workers| damage.revalidate(workers)).unwrap();
                    false
                }
                VersionInspection::Ready(_) => panic!("summary produced launch authority"),
            };
            std::fs::write(&target, original).unwrap();
            admitted(|workers| activated.clone().verify(pin.clone(), workers)).unwrap();
            assert_eq!(summary_ready, ready, "{path}, missing={missing}");
            assert!(strict_refused, "{path}, missing={missing}");
        }
    }

    #[test]
    fn summary_validates_skipped_records_and_reserves_only_observed_reads() {
        let (_temporary, library, activated) = fixture();
        let pin = library.admit().unwrap();
        let mut budget = InventoryBudget::projection();
        // Four record entries, two observations, and two 32-byte metadata reads plus probes.
        budget.reserve_checks(1_000_000 - 6).unwrap();
        budget.reserve_record((16_u64 << 30) - 68).unwrap();
        budget
            .reserve_inventory(&activated, Inspection::Summary)
            .unwrap();
        assert!(budget.reserve_checks(1).is_err());
        assert!(budget.reserve_record(1).is_err());
        for malformed in ["digest", "duplicate", "path"] {
            let mut changed = activated.clone();
            let asset = changed
                .files
                .iter_mut()
                .find(|file| file.path.ends_with("/second"))
                .unwrap();
            match malformed {
                "digest" => asset.sha1 = "X".repeat(40),
                "path" => asset.path = "assets/objects/../second".into(),
                _ => {
                    let duplicate = asset.clone();
                    changed.files.push(duplicate);
                }
            }
            assert!(
                inspect(&changed, &pin, Inspection::Summary).is_err(),
                "{malformed}"
            );
        }
    }

    #[tokio::test]
    async fn negative_inventory_retention_charges_unused_capacity() {
        if !preparation_child(
            "install::artifacts::tests::negative_inventory_retention_charges_unused_capacity",
        )
        .await
        {
            return;
        }
        let (temporary, library, mut activated) = fixture();
        for index in 0..64 {
            activated.files.push(ActivatedFile {
                path: format!("libraries/missing-{index}.jar"),
                sha1: "a".repeat(40),
                size: 1,
            });
        }
        let VersionInspection::Damaged(damage) = admitted(|workers| {
            activated.inspect(library.admit().unwrap(), Inspection::Summary, true, workers)
        })
        .unwrap() else {
            panic!("missing libraries must retain their observation");
        };
        let work = axial_resource::process_physical_work();
        let class = axial_resource::PhysicalWorkClass::Foreground;
        let before = work.snapshot(class).available_scratch_bytes;
        let evidence = damage.retain_inventory().unwrap();
        let charge = before - work.snapshot(class).available_scratch_bytes;
        let observed = admitted(|workers| evidence.revalidate(workers));
        let minimum = 66 * std::mem::size_of::<FileGuard>() as u64
            + 2 * axial_minecraft::portable_path::MAX_PORTABLE_RELATIVE_PATH_BYTES as u64
            + std::mem::size_of::<InventoryEvidence>() as u64
            + 1024;
        drop(evidence);
        let restored = work.snapshot(class).available_scratch_bytes == before;
        let settled = library.try_preserve();
        if settled.is_err() {
            std::mem::forget(library);
            eprintln!(
                "negative retention retained: {}",
                temporary.keep().display()
            );
        }
        settled.unwrap();
        observed.unwrap();
        assert!(charge >= minimum, "charge={charge}, minimum={minimum}");
        assert!(restored);
    }

    fn inspect_client(
        version: &ActivatedVersion,
        pin: &GenerationPin,
        reason: InstallError,
    ) -> ObservedDamage {
        let VersionInspection::Damaged(damage) =
            inspect(version, pin, Inspection::Integrity).unwrap()
        else {
            panic!("expected {reason:?}");
        };
        assert_eq!(damage.reasons(), &[reason]);
        admitted(|workers| damage.revalidate(workers)).unwrap();
        damage
    }

    #[test]
    fn missing_client_observation_refuses_restored_file() {
        let (temporary, library, activated) = fixture();
        let pin = library.admit().unwrap();
        admitted(|workers| activated.clone().verify(pin.clone(), workers)).unwrap();
        let client = temporary.path().join("versions/1.21.4/1.21.4.jar");
        let original = std::fs::read(&client).unwrap();
        std::fs::remove_file(&client).unwrap();
        let damage = inspect_client(&activated, &pin, InstallError::ClientJarMissing);
        std::fs::write(&client, &original).unwrap();
        assert!(matches!(
            admitted(|workers| damage.revalidate(workers)),
            Err(InstallError::NotReady)
        ));
        let receipt = inspect(&activated, &pin, Inspection::Integrity)
            .unwrap()
            .into_ready()
            .unwrap();
        admitted(|workers| receipt.revalidate(workers)).unwrap();
        assert_eq!(std::fs::read(client).unwrap(), original);
    }

    #[test]
    fn corrupt_client_observation_refuses_same_byte_replacement() {
        let (temporary, library, activated) = fixture();
        let pin = library.admit().unwrap();
        admitted(|workers| activated.clone().verify(pin.clone(), workers)).unwrap();
        let client = temporary.path().join("versions/1.21.4/1.21.4.jar");
        let corrupt = b"corrupt client";
        assert_eq!(std::fs::read(&client).unwrap().len(), corrupt.len());
        std::fs::write(&client, corrupt).unwrap();
        let observe = || inspect_client(&activated, &pin, InstallError::ClientJarCorrupt);
        let damage = observe();
        let previous = client.with_file_name("previous-client.jar");
        std::fs::rename(&client, &previous).unwrap();
        std::fs::write(&client, corrupt).unwrap();
        assert!(matches!(
            admitted(|workers| damage.revalidate(workers)),
            Err(InstallError::NotReady)
        ));
        let fresh = observe();
        let check = |other: &ObservedDamage| {
            let pair = [&fresh.evidence, &other.evidence];
            admitted(|workers| InventoryEvidence::revalidate_group(pair.into_iter(), workers))
        };
        check(&observe()).unwrap();
        assert!(matches!(check(&damage), Err(InstallError::NotReady)));
        assert_eq!(std::fs::read(previous).unwrap(), corrupt);
        assert_eq!(std::fs::read(client).unwrap(), corrupt);
    }

    #[test]
    fn diagnostic_inspection_refuses_later_malformed_inventory() {
        let (temporary, library, mut activated) = fixture();
        let pin = library.admit().unwrap();
        admitted(|workers| activated.clone().verify(pin.clone(), workers)).unwrap();
        std::fs::remove_file(temporary.path().join("versions/1.21.4/1.21.4.jar")).unwrap();
        activated.files.push(ActivatedFile {
            path: "versions/z/z.jar".into(),
            sha1: "x".repeat(40),
            size: 0,
        });
        assert!(matches!(
            admitted(|workers| activated.clone().inspect(
                pin.clone(),
                Inspection::Integrity,
                false,
                workers
            )),
            Err(InstallError::ClientJarMissing)
        ));
        assert!(matches!(
            inspect(&activated, &pin, Inspection::Integrity),
            Err(InstallError::NotReady)
        ));
    }
}
