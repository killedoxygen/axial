use crate::known_good::MAX_TIER2_AGGREGATE_BYTES;
use crate::managed::component::bytes::{ByteCursor, put_u16, put_u32, put_u64};
use crate::managed::component::table::{
    ComponentIntentManifest, ComponentTableError, ComponentTableParser, ComponentTableRow,
    MAX_COMPONENT_INTENT_BYTES, MAX_COMPONENT_TABLE_ROWS, MAX_COMPONENT_TABLE_SHARD_BYTES,
    ManagedComponentKind, decode_component_intent_manifest, expected_shard_count,
};
use sha2::{Digest as _, Sha256};

pub(crate) const COMPONENT_TABLE_DIRECTORY: &str = "table";
pub(crate) const COMPONENT_STAGING_DIRECTORY: &str = "staging";
pub(crate) const COMPONENT_QUARANTINE_DIRECTORY: &str = "quarantine";
pub(crate) const COMPONENT_INTENT_FILE: &str = "intent.bin";
pub(crate) const COMPONENT_OUTCOME_FILE: &str = "outcome.bin";
pub(crate) const COMPONENT_SETTLEMENT_FILE: &str = "settlement.bin";

const COMPONENT_OUTCOME_BODY_BYTES: usize = 152;
pub(crate) const COMPONENT_OUTCOME_BYTES: usize = COMPONENT_OUTCOME_BODY_BYTES + 32;
pub(crate) const COMPONENT_SETTLEMENT_HEADER_BYTES: usize = 112;
pub(crate) const MAX_COMPONENT_SETTLEMENT_BYTES: usize = COMPONENT_SETTLEMENT_HEADER_BYTES
    + COMPONENT_OUTCOME_BYTES
    + MAX_COMPONENT_INTENT_BYTES
    + MAX_COMPONENT_TABLE_SHARD_BYTES;

const OUTCOME_MAGIC: &[u8; 8] = b"AXCPOUT\0";
const SETTLEMENT_MAGIC: &[u8; 8] = b"AXCPSET\0";
const FORMAT_VERSION: u16 = 3;
const OUTCOME_CHECKSUM_DOMAIN: &[u8] = b"axial.component.outcome.v3\0";

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[repr(u8)]
pub(crate) enum ComponentTerminalOutcome {
    Committed = 1,
    RolledBack = 2,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[repr(u8)]
pub(crate) enum ComponentRollbackEffect {
    None = 0,
    Execution = 1,
    Reconciliation = 2,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct ComponentOutcomeRecord {
    pub(crate) component: ManagedComponentKind,
    pub(crate) terminal: ComponentTerminalOutcome,
    pub(crate) effect: ComponentRollbackEffect,
    pub(crate) total_rows: u32,
    pub(crate) shard_count: u32,
    pub(crate) final_bytes: u64,
    pub(crate) prior_bytes: u64,
    pub(crate) transaction_nonce: [u8; 16],
    pub(crate) intent_sha256: [u8; 32],
    pub(crate) logical_rows_sha256: [u8; 32],
    pub(crate) projection_sha256: [u8; 32],
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct ComponentSettlementRecord {
    pub(crate) outcome: ComponentOutcomeRecord,
    pub(crate) intent: ComponentIntentManifest,
    pub(crate) encoded_intent: Vec<u8>,
    /// Fresh for each written settlement, so retained evidence names one write.
    pub(crate) generation: [u8; 16],
    /// A retained settlement's copy of its single table shard; empty otherwise.
    pub(crate) encoded_table: Vec<u8>,
    /// The rows `encoded_table` authenticates.
    pub(crate) rows: Vec<ComponentTableRow>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, thiserror::Error)]
#[error("managed component publication record is invalid")]
pub(crate) struct ComponentPublicationRecordError;

impl From<ComponentTableError> for ComponentPublicationRecordError {
    fn from(_: ComponentTableError) -> Self {
        Self
    }
}

impl ComponentTerminalOutcome {
    fn from_byte(value: u8) -> Result<Self, ComponentPublicationRecordError> {
        match value {
            1 => Ok(Self::Committed),
            2 => Ok(Self::RolledBack),
            _ => Err(ComponentPublicationRecordError),
        }
    }
}

impl ComponentRollbackEffect {
    fn from_byte(value: u8) -> Result<Self, ComponentPublicationRecordError> {
        match value {
            0 => Ok(Self::None),
            1 => Ok(Self::Execution),
            2 => Ok(Self::Reconciliation),
            _ => Err(ComponentPublicationRecordError),
        }
    }
}

pub(crate) fn component_lane_name(component: ManagedComponentKind) -> &'static str {
    match component {
        ManagedComponentKind::Libraries => "libraries",
        ManagedComponentKind::Assets => "assets",
        ManagedComponentKind::VersionBundle => "version-bundle",
    }
}

/// The managed-root child a component's rows are relative to. Version bundle rows are
/// relative to the managed root itself and name their `versions/` or `assets/` root.
pub(crate) fn component_canonical_root(component: ManagedComponentKind) -> Option<&'static str> {
    match component {
        ManagedComponentKind::Libraries => Some("libraries"),
        ManagedComponentKind::Assets => Some("assets"),
        ManagedComponentKind::VersionBundle => None,
    }
}

/// A retained settlement stays durable after cleanup until its owner acknowledges it; the
/// install record depends on a version bundle's settlement.
pub(crate) fn component_retains_settlement(component: ManagedComponentKind) -> bool {
    component == ManagedComponentKind::VersionBundle
}

impl ComponentOutcomeRecord {
    pub(crate) fn for_intent(
        encoded_intent: &[u8],
        terminal: ComponentTerminalOutcome,
        effect: ComponentRollbackEffect,
    ) -> Result<Self, ComponentPublicationRecordError> {
        let intent = decode_component_intent_manifest(encoded_intent)?;
        let outcome = Self {
            component: intent.component,
            terminal,
            effect,
            total_rows: intent.total_rows,
            shard_count: u32::try_from(intent.shards.len())
                .map_err(|_| ComponentPublicationRecordError)?,
            final_bytes: intent.final_bytes,
            prior_bytes: intent.prior_bytes,
            transaction_nonce: intent.transaction_nonce,
            intent_sha256: Sha256::digest(encoded_intent).into(),
            logical_rows_sha256: intent.logical_rows_sha256,
            projection_sha256: intent.projection_sha256,
        };
        validate_outcome(&outcome)?;
        Ok(outcome)
    }

    pub(crate) fn binds_intent(
        &self,
        intent: &ComponentIntentManifest,
        encoded_intent: &[u8],
    ) -> Result<(), ComponentPublicationRecordError> {
        if self.component != intent.component
            || self.total_rows != intent.total_rows
            || usize::try_from(self.shard_count).map_err(|_| ComponentPublicationRecordError)?
                != intent.shards.len()
            || self.final_bytes != intent.final_bytes
            || self.prior_bytes != intent.prior_bytes
            || self.transaction_nonce != intent.transaction_nonce
            || self.intent_sha256 != <[u8; 32]>::from(Sha256::digest(encoded_intent))
            || self.logical_rows_sha256 != intent.logical_rows_sha256
            || self.projection_sha256 != intent.projection_sha256
        {
            return Err(ComponentPublicationRecordError);
        }
        Ok(())
    }
}

fn validate_outcome(
    outcome: &ComponentOutcomeRecord,
) -> Result<(), ComponentPublicationRecordError> {
    let effect_is_valid = matches!(
        (outcome.terminal, outcome.effect),
        (
            ComponentTerminalOutcome::Committed,
            ComponentRollbackEffect::None
        ) | (
            ComponentTerminalOutcome::RolledBack,
            ComponentRollbackEffect::Execution | ComponentRollbackEffect::Reconciliation
        )
    );
    if !effect_is_valid
        || usize::try_from(outcome.total_rows).map_err(|_| ComponentPublicationRecordError)?
            > MAX_COMPONENT_TABLE_ROWS
        || usize::try_from(outcome.shard_count).map_err(|_| ComponentPublicationRecordError)?
            != expected_shard_count(
                usize::try_from(outcome.total_rows).map_err(|_| ComponentPublicationRecordError)?,
            )?
        || outcome.final_bytes > MAX_TIER2_AGGREGATE_BYTES
        || outcome.prior_bytes > MAX_TIER2_AGGREGATE_BYTES
    {
        return Err(ComponentPublicationRecordError);
    }
    Ok(())
}

pub(crate) fn encode_component_outcome(
    outcome: &ComponentOutcomeRecord,
) -> Result<Vec<u8>, ComponentPublicationRecordError> {
    validate_outcome(outcome)?;
    let mut bytes = Vec::new();
    bytes
        .try_reserve_exact(COMPONENT_OUTCOME_BYTES)
        .map_err(|_| ComponentPublicationRecordError)?;
    bytes.extend_from_slice(OUTCOME_MAGIC);
    put_u16(&mut bytes, FORMAT_VERSION);
    bytes.push(outcome.component as u8);
    bytes.push(outcome.terminal as u8);
    bytes.push(outcome.effect as u8);
    bytes.push(0);
    put_u16(&mut bytes, 0);
    put_u32(&mut bytes, outcome.total_rows);
    put_u32(&mut bytes, outcome.shard_count);
    put_u64(&mut bytes, outcome.final_bytes);
    put_u64(&mut bytes, outcome.prior_bytes);
    bytes.extend_from_slice(&outcome.transaction_nonce);
    bytes.extend_from_slice(&outcome.intent_sha256);
    bytes.extend_from_slice(&outcome.logical_rows_sha256);
    bytes.extend_from_slice(&outcome.projection_sha256);
    if bytes.len() != COMPONENT_OUTCOME_BODY_BYTES {
        return Err(ComponentPublicationRecordError);
    }
    let checksum = outcome_checksum(&bytes);
    bytes.extend_from_slice(&checksum);
    Ok(bytes)
}

pub(crate) fn decode_component_outcome(
    bytes: &[u8],
) -> Result<ComponentOutcomeRecord, ComponentPublicationRecordError> {
    if bytes.len() != COMPONENT_OUTCOME_BYTES {
        return Err(ComponentPublicationRecordError);
    }
    let (body, encoded_checksum) = bytes.split_at(COMPONENT_OUTCOME_BODY_BYTES);
    let expected_checksum = outcome_checksum(body);
    if encoded_checksum != expected_checksum.as_slice() {
        return Err(ComponentPublicationRecordError);
    }
    let mut cursor = ByteCursor::new(body);
    cursor.expect(OUTCOME_MAGIC)?;
    if cursor.u16()? != FORMAT_VERSION {
        return Err(ComponentPublicationRecordError);
    }
    let component = ManagedComponentKind::from_byte(cursor.u8()?)?;
    let terminal = ComponentTerminalOutcome::from_byte(cursor.u8()?)?;
    let effect = ComponentRollbackEffect::from_byte(cursor.u8()?)?;
    if cursor.u8()? != 0 || cursor.u16()? != 0 {
        return Err(ComponentPublicationRecordError);
    }
    let outcome = ComponentOutcomeRecord {
        component,
        terminal,
        effect,
        total_rows: cursor.u32()?,
        shard_count: cursor.u32()?,
        final_bytes: cursor.u64()?,
        prior_bytes: cursor.u64()?,
        transaction_nonce: cursor.array()?,
        intent_sha256: cursor.array()?,
        logical_rows_sha256: cursor.array()?,
        projection_sha256: cursor.array()?,
    };
    if !cursor.finished() {
        return Err(ComponentPublicationRecordError);
    }
    validate_outcome(&outcome)?;
    if encode_component_outcome(&outcome)? != bytes {
        return Err(ComponentPublicationRecordError);
    }
    Ok(outcome)
}

pub(crate) fn encode_component_settlement(
    outcome: &ComponentOutcomeRecord,
    encoded_intent: &[u8],
    generation: [u8; 16],
    encoded_table: &[u8],
) -> Result<Vec<u8>, ComponentPublicationRecordError> {
    let intent = decode_component_intent_manifest(encoded_intent)?;
    outcome.binds_intent(&intent, encoded_intent)?;
    settlement_rows(&intent, encoded_table)?;
    let encoded_outcome = encode_component_outcome(outcome)?;
    let total_bytes = COMPONENT_SETTLEMENT_HEADER_BYTES
        .checked_add(encoded_outcome.len())
        .and_then(|length| length.checked_add(encoded_intent.len()))
        .and_then(|length| length.checked_add(encoded_table.len()))
        .filter(|length| *length <= MAX_COMPONENT_SETTLEMENT_BYTES)
        .ok_or(ComponentPublicationRecordError)?;
    let mut bytes = Vec::new();
    bytes
        .try_reserve_exact(total_bytes)
        .map_err(|_| ComponentPublicationRecordError)?;
    bytes.extend_from_slice(SETTLEMENT_MAGIC);
    put_u16(&mut bytes, FORMAT_VERSION);
    bytes.push(outcome.component as u8);
    bytes.push(0);
    for length in [
        encoded_outcome.len(),
        encoded_intent.len(),
        encoded_table.len(),
        total_bytes,
    ] {
        put_u32(
            &mut bytes,
            u32::try_from(length).map_err(|_| ComponentPublicationRecordError)?,
        );
    }
    bytes.extend_from_slice(&<[u8; 32]>::from(Sha256::digest(&encoded_outcome)));
    bytes.extend_from_slice(&<[u8; 32]>::from(Sha256::digest(encoded_intent)));
    bytes.extend_from_slice(&generation);
    put_u32(&mut bytes, 0);
    if bytes.len() != COMPONENT_SETTLEMENT_HEADER_BYTES {
        return Err(ComponentPublicationRecordError);
    }
    bytes.extend_from_slice(&encoded_outcome);
    bytes.extend_from_slice(encoded_intent);
    bytes.extend_from_slice(encoded_table);
    Ok(bytes)
}

/// A retained settlement carries its whole single-shard table, authenticated by the intent;
/// any other settlement carries none.
fn settlement_rows(
    intent: &ComponentIntentManifest,
    encoded_table: &[u8],
) -> Result<Vec<ComponentTableRow>, ComponentPublicationRecordError> {
    if !component_retains_settlement(intent.component) {
        return if encoded_table.is_empty() {
            Ok(Vec::new())
        } else {
            Err(ComponentPublicationRecordError)
        };
    }
    if intent.shards.len() != 1 || encoded_table.len() > MAX_COMPONENT_TABLE_SHARD_BYTES {
        return Err(ComponentPublicationRecordError);
    }
    let mut parser = ComponentTableParser::new(intent.clone())?;
    let shard = parser.parse_next(encoded_table)?;
    parser.finish()?;
    Ok(shard.rows)
}

pub(crate) fn decode_component_settlement(
    bytes: &[u8],
) -> Result<ComponentSettlementRecord, ComponentPublicationRecordError> {
    if bytes.len() < COMPONENT_SETTLEMENT_HEADER_BYTES + COMPONENT_OUTCOME_BYTES
        || bytes.len() > MAX_COMPONENT_SETTLEMENT_BYTES
    {
        return Err(ComponentPublicationRecordError);
    }
    let mut cursor = ByteCursor::new(bytes);
    cursor.expect(SETTLEMENT_MAGIC)?;
    if cursor.u16()? != FORMAT_VERSION {
        return Err(ComponentPublicationRecordError);
    }
    let component = ManagedComponentKind::from_byte(cursor.u8()?)?;
    if cursor.u8()? != 0 {
        return Err(ComponentPublicationRecordError);
    }
    let outcome_len =
        usize::try_from(cursor.u32()?).map_err(|_| ComponentPublicationRecordError)?;
    let intent_len = usize::try_from(cursor.u32()?).map_err(|_| ComponentPublicationRecordError)?;
    let table_len = usize::try_from(cursor.u32()?).map_err(|_| ComponentPublicationRecordError)?;
    let total_len = usize::try_from(cursor.u32()?).map_err(|_| ComponentPublicationRecordError)?;
    let outcome_sha256 = cursor.array::<32>()?;
    let intent_sha256 = cursor.array::<32>()?;
    let generation = cursor.array::<16>()?;
    if cursor.u32()? != 0
        || cursor.position() != COMPONENT_SETTLEMENT_HEADER_BYTES
        || outcome_len != COMPONENT_OUTCOME_BYTES
        || intent_len > MAX_COMPONENT_INTENT_BYTES
        || table_len > MAX_COMPONENT_TABLE_SHARD_BYTES
        || total_len != bytes.len()
        || COMPONENT_SETTLEMENT_HEADER_BYTES
            .checked_add(outcome_len)
            .and_then(|length| length.checked_add(intent_len))
            .and_then(|length| length.checked_add(table_len))
            != Some(bytes.len())
    {
        return Err(ComponentPublicationRecordError);
    }
    let encoded_outcome = cursor.take(outcome_len)?;
    let encoded_intent_slice = cursor.take(intent_len)?;
    let encoded_table_slice = cursor.take(table_len)?;
    if !cursor.finished()
        || outcome_sha256 != <[u8; 32]>::from(Sha256::digest(encoded_outcome))
        || intent_sha256 != <[u8; 32]>::from(Sha256::digest(encoded_intent_slice))
    {
        return Err(ComponentPublicationRecordError);
    }
    let outcome = decode_component_outcome(encoded_outcome)?;
    if outcome.component != component {
        return Err(ComponentPublicationRecordError);
    }
    let intent = decode_component_intent_manifest(encoded_intent_slice)?;
    outcome.binds_intent(&intent, encoded_intent_slice)?;
    let rows = settlement_rows(&intent, encoded_table_slice)?;
    let mut encoded_intent = Vec::new();
    encoded_intent
        .try_reserve_exact(intent_len)
        .map_err(|_| ComponentPublicationRecordError)?;
    encoded_intent.extend_from_slice(encoded_intent_slice);
    let mut encoded_table = Vec::new();
    encoded_table
        .try_reserve_exact(table_len)
        .map_err(|_| ComponentPublicationRecordError)?;
    encoded_table.extend_from_slice(encoded_table_slice);
    let record = ComponentSettlementRecord {
        outcome,
        intent,
        encoded_intent,
        generation,
        encoded_table,
        rows,
    };
    if encode_component_settlement(
        &record.outcome,
        &record.encoded_intent,
        record.generation,
        &record.encoded_table,
    )? != bytes
    {
        return Err(ComponentPublicationRecordError);
    }
    Ok(record)
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum ComponentObservedCanonical {
    Absent,
    Source,
    Prior,
    Other,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct ComponentRecoveryObservation {
    pub(crate) canonical: ComponentObservedCanonical,
    pub(crate) stage_present: bool,
    pub(crate) quarantine_present: bool,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
struct ComponentEntryRecoveryShape {
    commit_candidate: bool,
    rollback_reachable: bool,
    pristine: bool,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum ComponentRecoveryEntryState {
    Exact,
    StagedNew,
    CommittedNew,
    StagedReplacement,
    QuarantinedReplacement,
    CommittedReplacement,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum ComponentRecoveryDecision {
    Commit,
    Rollback,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct ComponentRecoveryPlan {
    pub(crate) decision: ComponentRecoveryDecision,
    pub(crate) rollback_reachable: bool,
    pub(crate) all_pristine: bool,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, thiserror::Error)]
#[error("managed component recovery state is ambiguous")]
pub(crate) struct ComponentRecoveryAmbiguous;

pub(crate) struct ComponentRecoveryPlanner {
    expected_rows: usize,
    observed_rows: usize,
    all_commit_candidates: bool,
    all_rollback_reachable: bool,
    all_pristine: bool,
}

impl ComponentRecoveryPlanner {
    pub(crate) fn new(expected_rows: usize) -> Result<Self, ComponentRecoveryAmbiguous> {
        if expected_rows > MAX_COMPONENT_TABLE_ROWS {
            return Err(ComponentRecoveryAmbiguous);
        }
        Ok(Self {
            expected_rows,
            observed_rows: 0,
            all_commit_candidates: true,
            all_rollback_reachable: true,
            all_pristine: true,
        })
    }

    pub(crate) fn observe(
        &mut self,
        row: &ComponentTableRow,
        observation: ComponentRecoveryObservation,
    ) -> Result<ComponentRecoveryEntryState, ComponentRecoveryAmbiguous> {
        if self.observed_rows >= self.expected_rows {
            return Err(ComponentRecoveryAmbiguous);
        }
        let (state, shape) = classify_component_recovery_shape(row, observation)?;
        self.all_commit_candidates &= shape.commit_candidate;
        self.all_rollback_reachable &= shape.rollback_reachable;
        self.all_pristine &= shape.pristine;
        self.observed_rows += 1;
        Ok(state)
    }

    pub(crate) fn finish(self) -> Result<ComponentRecoveryPlan, ComponentRecoveryAmbiguous> {
        if self.observed_rows != self.expected_rows {
            return Err(ComponentRecoveryAmbiguous);
        }
        let decision = if self.all_commit_candidates {
            ComponentRecoveryDecision::Commit
        } else if self.all_rollback_reachable {
            ComponentRecoveryDecision::Rollback
        } else {
            return Err(ComponentRecoveryAmbiguous);
        };
        Ok(ComponentRecoveryPlan {
            decision,
            rollback_reachable: self.all_rollback_reachable,
            all_pristine: self.all_pristine,
        })
    }
}

fn classify_component_recovery_shape(
    row: &ComponentTableRow,
    observation: ComponentRecoveryObservation,
) -> Result<(ComponentRecoveryEntryState, ComponentEntryRecoveryShape), ComponentRecoveryAmbiguous>
{
    use ComponentObservedCanonical::{Absent, Other, Prior, Source};

    if observation.canonical == Other {
        return Err(ComponentRecoveryAmbiguous);
    }
    if row.prior_is_final() {
        let exact = observation.canonical == Source
            && !observation.stage_present
            && !observation.quarantine_present;
        return exact
            .then_some((
                ComponentRecoveryEntryState::Exact,
                ComponentEntryRecoveryShape {
                    commit_candidate: true,
                    rollback_reachable: true,
                    pristine: true,
                },
            ))
            .ok_or(ComponentRecoveryAmbiguous);
    }
    match &row.prior {
        None => {
            if observation.quarantine_present {
                return Err(ComponentRecoveryAmbiguous);
            }
            match (observation.canonical, observation.stage_present) {
                (Source, false) => Ok((
                    ComponentRecoveryEntryState::CommittedNew,
                    ComponentEntryRecoveryShape {
                        commit_candidate: true,
                        rollback_reachable: true,
                        pristine: false,
                    },
                )),
                (Absent, true) => Ok((
                    ComponentRecoveryEntryState::StagedNew,
                    ComponentEntryRecoveryShape {
                        commit_candidate: false,
                        rollback_reachable: true,
                        pristine: true,
                    },
                )),
                _ => Err(ComponentRecoveryAmbiguous),
            }
        }
        Some(_) => match (
            observation.canonical,
            observation.stage_present,
            observation.quarantine_present,
        ) {
            (Source, false, true) => Ok((
                ComponentRecoveryEntryState::CommittedReplacement,
                ComponentEntryRecoveryShape {
                    commit_candidate: true,
                    rollback_reachable: true,
                    pristine: false,
                },
            )),
            (Absent, true, true) => Ok((
                ComponentRecoveryEntryState::QuarantinedReplacement,
                ComponentEntryRecoveryShape {
                    commit_candidate: false,
                    rollback_reachable: true,
                    pristine: false,
                },
            )),
            (Prior, true, false) => Ok((
                ComponentRecoveryEntryState::StagedReplacement,
                ComponentEntryRecoveryShape {
                    commit_candidate: false,
                    rollback_reachable: true,
                    pristine: true,
                },
            )),
            _ => Err(ComponentRecoveryAmbiguous),
        },
    }
}

fn outcome_checksum(body: &[u8]) -> [u8; 32] {
    let mut hasher = Sha256::new();
    hasher.update(OUTCOME_CHECKSUM_DOMAIN);
    hasher.update(body);
    hasher.finalize().into()
}
