use super::*;

#[derive(Debug, thiserror::Error)]
pub enum RootSessionError {
    #[error("application root could not be opened")]
    Open(#[source] io::Error),
    #[error("application root is already leased by another process")]
    Busy,
    #[error("application root lease could not be acquired")]
    Lease(#[source] io::Error),
}

#[must_use = "a root session must be explicitly revoked"]
pub struct RootSession {
    pub(crate) root_identity: DirectoryIdentity,
    pub(crate) authority: Arc<CapabilityAuthority>,
}

pub(crate) struct SessionDrainRecoveryState {
    pub(crate) files: Vec<ParkedFile>,
    pub(crate) directories: Vec<ParkedDirectory>,
    pub(crate) directory_create_preservations: Vec<DirectoryCreatePreservation>,
}

impl_redacted_debug!(SessionDrainRecoveryState);

impl SessionDrainRecoveryState {
    pub(crate) fn file_count(&self) -> usize {
        self.files.len()
    }
}

impl_redacted_debug!(RootSession);

impl RootSession {
    pub fn acquire(path: &Path) -> Result<Self, RootSessionError> {
        let root = platform::open_or_create_root(path).map_err(RootSessionError::Open)?;
        let lease =
            platform::try_acquire_lease(&root, OsStr::new(ROOT_LEASE_NAME)).map_err(|error| {
                if error.kind() == io::ErrorKind::WouldBlock {
                    RootSessionError::Busy
                } else {
                    RootSessionError::Lease(error)
                }
            })?;
        let session_nonce = nonce();
        Ok(Self {
            root_identity: DirectoryIdentity {
                session: session_nonce,
                physical: root.identity,
            },
            authority: Arc::new(CapabilityAuthority {
                operations: Mutex::new(OperationState {
                    phase: AUTHORITY_LIVE,
                    root_identity: root.identity,
                    active: 0,
                    outstanding_effects: 0,
                    next_id: 1,
                    moves: HashMap::new(),
                    effect_owner_handles: HashMap::new(),
                    active_effect_owners: HashMap::new(),
                    stages: HashMap::new(),
                    stage_creations: HashMap::new(),
                    directory_creations: HashMap::new(),
                    file_parks: HashMap::new(),
                    directory_parks: HashMap::new(),
                }),
                #[cfg(test)]
                directory_open_pause: Mutex::new(None),
                #[cfg(test)]
                file_observation_pause: Mutex::new(None),
                #[cfg(test)]
                revision_pause: Mutex::new(None),
                session_nonce,
                root,
                lease,
            }),
        })
    }

    pub fn root(&self) -> io::Result<Directory> {
        let operation = self.authority.enter()?;
        let root = Directory::from_handle(
            platform::clone_root(&self.authority.root)?,
            self.root_identity,
            Arc::downgrade(&self.authority),
            None,
        );
        root.validate(&operation)?;
        Ok(root)
    }

    pub fn admit_absolute_directory(&self, path: &Path) -> io::Result<Directory> {
        self.admit_absolute_directory_capability(path)
    }

    pub(crate) fn admit_absolute_directory_capability(&self, path: &Path) -> io::Result<Directory> {
        if !path.is_absolute() {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "external directory is not absolute",
            ));
        }
        let operation = self.authority.enter()?;
        let ancestry: platform::AbsoluteDirectoryGuard =
            platform::open_absolute_directory_guard(path)?;
        let directory = Directory::from_absolute_guard(ancestry, &self.authority);
        directory.validate(&operation)?;
        Ok(directory)
    }

    /// Whether the folder is still the one that was opened.
    pub fn validate(&self) -> io::Result<()> {
        platform::validate_lease(&self.authority.lease)?;
        platform::validate_root(&self.authority.root)
    }

    /// Gives the folder back. What cannot be settled now, such as a file that
    /// cannot be deleted, is left to the end of this process.
    pub fn release(self) {
        let outcome = self.revoke();
        if !matches!(outcome, RootRevokeOutcome::Revoked) {
            std::mem::forget(outcome);
        }
    }

    pub fn revoke(self) -> RootRevokeOutcome {
        let start = self.authority.begin_terminal_drain();
        match start {
            Ok(()) => RootRevokeDrain {
                session: Some(self),
            }
            .try_settle(),
            Err(error) => RootRevokeOutcome::Refused(RootRevokeStartFailure::new(self, error)),
        }
    }
}

impl Drop for RootSession {
    fn drop(&mut self) {
        let phase = match self.authority.operations.lock() {
            Ok(state) => state,
            Err(_) => std::process::abort(),
        }
        .phase;
        if phase == AUTHORITY_LIVE && self.authority.begin_terminal_drain().is_err() {
            std::process::abort();
        }
        let state = match self.authority.operations.lock() {
            Ok(state) => state,
            Err(_) => std::process::abort(),
        };
        if state.active != 0
            || state.outstanding_effects != 0
            || !state.moves.is_empty()
            || !state.stages.is_empty()
            || !state.stage_creations.is_empty()
            || !state.directory_creations.is_empty()
            || !state.file_parks.is_empty()
            || !state.directory_parks.is_empty()
            || !state.active_effect_owners.is_empty()
            || matches!(state.phase, AUTHORITY_LIVE | AUTHORITY_QUIESCING)
        {
            std::process::abort();
        }
    }
}

#[must_use = "revocation outcome retains linear session authority until it is terminal"]
#[derive(Debug)]
pub enum RootRevokeOutcome {
    Revoked,
    Pending(RootRevokeDrain),
    Recovery { recovery: RootRevokeRecovery },
    Refused(RootRevokeStartFailure),
    Failed(RootRevokeDrainFailure),
}

#[must_use = "revocation drain must be settled or transferred with recovery authority"]
pub struct RootRevokeDrain {
    pub(crate) session: Option<RootSession>,
}

impl_redacted_debug!(RootRevokeDrain);

impl RootRevokeDrain {
    pub(crate) fn try_settle(mut self) -> RootRevokeOutcome {
        let session = self.session.take().expect("revoke drain retains session");
        let authority = session.authority.clone();
        let settlement = authority.try_finish_drain();
        match settlement {
            Ok(SessionDrainSettlement::Ready) => RootRevokeOutcome::Revoked,
            Ok(SessionDrainSettlement::Pending) => {
                self.session = Some(session);
                RootRevokeOutcome::Pending(self)
            }
            Ok(SessionDrainSettlement::Recovery { recovery, permits }) => {
                self.session = Some(session);
                RootRevokeOutcome::Recovery {
                    recovery: RootRevokeRecovery {
                        drain: self,
                        recovery,
                        permits,
                    },
                }
            }
            Err(error) => {
                self.session = Some(session);
                RootRevokeOutcome::Failed(RootRevokeDrainFailure::new(self, error))
            }
        }
    }
}

#[must_use = "revocation recovery must settle every abandoned effect before the drain can finish"]
pub struct RootRevokeRecovery {
    pub(crate) drain: RootRevokeDrain,
    pub(crate) recovery: SessionDrainRecoveryState,
    pub(crate) permits: Vec<DrainRecoveryPermit>,
}

impl_redacted_debug!(RootRevokeRecovery);

impl RootRevokeRecovery {
    pub fn file_count(&self) -> usize {
        self.recovery.file_count()
    }
}

#[must_use = "revocation start refusal retains the live session and must be retried"]
pub struct RootRevokeStartFailure {
    pub(crate) error: io::Error,
    pub(crate) session: Option<RootSession>,
}

impl_redacted_debug!(RootRevokeStartFailure);

impl RootRevokeStartFailure {
    pub(crate) fn new(session: RootSession, error: io::Error) -> Self {
        Self {
            error,
            session: Some(session),
        }
    }

    pub fn retry(mut self) -> RootRevokeOutcome {
        self.session
            .take()
            .expect("revocation start refusal retains session")
            .revoke()
    }
}

impl_error_accessor!(RootRevokeStartFailure);

#[must_use = "revocation drain failure retains the draining authority and must be retried"]
pub struct RootRevokeDrainFailure {
    pub(crate) error: io::Error,
    pub(crate) drain: Option<RootRevokeDrain>,
}

impl_redacted_debug!(RootRevokeDrainFailure);

impl RootRevokeDrainFailure {
    pub(crate) fn new(drain: RootRevokeDrain, error: io::Error) -> Self {
        Self {
            error,
            drain: Some(drain),
        }
    }

    pub fn retry(mut self) -> RootRevokeOutcome {
        self.drain
            .take()
            .expect("revocation failure retains drain")
            .try_settle()
    }
}

impl_error_accessor!(RootRevokeDrainFailure);
