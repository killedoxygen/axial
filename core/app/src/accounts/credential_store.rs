//! Revisioned keyring publication. The application owns one isolated profile.
//!
//! A save replaces credentials with its last write. Whatever stops it earlier
//! leaves the previous ones in use.
//! Publish account metadata only after `save` or `delete` returns its receipt.

use std::collections::HashMap;
use std::sync::{Arc, Mutex, OnceLock};

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use uuid::Uuid;

use crate::tasks::TaskOwner;

use super::credentials::{Credentials, MAX_CREDENTIAL_BYTES};

pub const KEYRING_SERVICE: &str = "com.killedoxygen.axial.credentials";
/// What one keyring entry holds. Windows refuses larger ones.
const CHUNK_BYTES: usize = if cfg!(any(target_os = "macos", target_os = "linux")) {
    MAX_CREDENTIAL_BYTES
} else {
    900
};
const MAX_CHUNKS: usize = MAX_CREDENTIAL_BYTES.div_ceil(CHUNK_BYTES);
const MAX_HEAD_BYTES: usize = 900;

#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum CredentialError {
    #[error("Secure credential storage is unavailable.")]
    Unavailable,
    #[error("The secure credential record is malformed.")]
    Malformed,
    #[error("The secure credential write could not be confirmed.")]
    Ambiguous,
    #[error("The account credentials changed before this operation completed.")]
    Stale,
    #[error("Secure credential cleanup remains pending.")]
    CleanupPending,
    #[error("The credential revision limit was reached.")]
    RevisionExhausted,
    #[error("The account identity is invalid.")]
    InvalidAccount,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CredentialState {
    Absent,
    Ready,
    Deleted,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CredentialStatus {
    pub revision: u64,
    pub state: CredentialState,
    pub cleanup_pending: bool,
}

/// This is an in-process fence, not a deserializable caller-authored capability.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CredentialFence {
    profile: Uuid,
    account: Uuid,
    replaces: u64,
    revision: u64,
}

impl CredentialFence {
    /// The stored revision this change was made for.
    pub fn replaces(&self) -> u64 {
        self.replaces
    }
}

/// The head was read back from the secure store before issuing this receipt.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CredentialReceipt {
    account_id: String,
    revision: u64,
    cleanup_pending: bool,
}

impl CredentialReceipt {
    pub fn account_id(&self) -> &str {
        &self.account_id
    }

    pub fn revision(&self) -> u64 {
        self.revision
    }

    pub fn cleanup_pending(&self) -> bool {
        self.cleanup_pending
    }
}

#[derive(Clone, Debug)]
pub struct StoredCredentials {
    revision: u64,
    pub(super) credentials: Credentials,
}

impl StoredCredentials {
    pub fn revision(&self) -> u64 {
        self.revision
    }

    pub fn credentials(&self) -> &Credentials {
        &self.credentials
    }
}

#[derive(Clone)]
pub struct CredentialStore {
    profile: Uuid,
    keyring: Arc<dyn SecureEntries>,
    gate: Arc<Mutex<()>>,
    tasks: TaskOwner,
}

// An accepted auth command already owns and joins all of its OS I/O. It
// must be able to finish a rotation even after shutdown seals admission.
tokio::task_local! {
    pub(super) static RETAINED_STORE: Arc<CredentialStore>;
}

impl std::fmt::Debug for CredentialStore {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("CredentialStore")
            .field("profile", &self.profile)
            .finish()
    }
}

impl CredentialStore {
    /// Construction performs no keyring I/O. All instances for a profile share
    /// their process gate; composition must additionally own that profile across
    /// processes, just as it owns the profile's metadata and mutable files.
    pub fn open(profile: Uuid) -> Self {
        Self::with_task_owner(
            profile,
            TaskOwner::new(64).expect("Nonzero credential capacity"),
        )
    }

    /// Production composition supplies its authoritative shutdown owner here.
    pub fn with_task_owner(profile: Uuid, tasks: TaskOwner) -> Self {
        static GATES: OnceLock<Mutex<HashMap<Uuid, Arc<Mutex<()>>>>> = OnceLock::new();
        let mut gates = GATES
            .get_or_init(Mutex::default)
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        Self {
            profile,
            keyring: system_entries(),
            gate: gates.entry(profile).or_default().clone(),
            tasks,
        }
    }

    pub fn task_owner(&self) -> &TaskOwner {
        &self.tasks
    }

    #[cfg(any(test, feature = "test-support"))]
    pub fn isolated_for_tests() -> Self {
        Self::isolated_with_task_owner(TaskOwner::new(64).unwrap())
    }

    /// In-memory entries under the composition's own shutdown owner.
    #[cfg(any(test, feature = "test-support"))]
    pub fn isolated_with_task_owner(tasks: TaskOwner) -> Self {
        Self {
            profile: Uuid::new_v4(),
            keyring: Arc::new(memory::MemoryEntries::default()),
            gate: Arc::default(),
            tasks,
        }
    }

    #[cfg(test)]
    pub(super) fn fault_fixture(tasks: TaskOwner) -> (Self, impl Fn(), impl Fn()) {
        let keyring = Arc::new(memory::MemoryEntries::default());
        let denied = keyring.clone();
        let ambiguous = keyring.clone();
        (
            Self {
                profile: Uuid::new_v4(),
                keyring,
                gate: Arc::default(),
                tasks,
            },
            move || denied.faults.lock().unwrap().unavailable = true,
            move || ambiguous.faults.lock().unwrap().lose_live_ack = true,
        )
    }

    pub async fn status(&self, account_id: &str) -> Result<CredentialStatus, CredentialError> {
        let account = parse_account(account_id)?;
        self.run(move |store| {
            Ok(match store.head(account)? {
                None => CredentialStatus {
                    revision: 0,
                    state: CredentialState::Absent,
                    cleanup_pending: false,
                },
                Some(head) => CredentialStatus {
                    revision: head.revision,
                    state: match head.state {
                        HeadState::Live { .. } => CredentialState::Ready,
                        HeadState::Deleted => CredentialState::Deleted,
                    },
                    cleanup_pending: !head.retired.is_empty(),
                },
            })
        })
        .await
    }

    pub async fn load(
        &self,
        account_id: &str,
    ) -> Result<Option<StoredCredentials>, CredentialError> {
        let account = parse_account(account_id)?;
        self.run(move |store| {
            let Some(head) = store.head(account)? else {
                return Ok(None);
            };
            match head.state {
                HeadState::Live { blob } => Ok(Some(StoredCredentials {
                    revision: head.revision,
                    credentials: store.read_blob(account, &blob)?,
                })),
                HeadState::Deleted => Ok(None),
            }
        })
        .await
    }

    /// Names the stored credentials that a later `save` replaces, and writes
    /// nothing. The next revision also passes the one the directory recorded:
    /// a user can clear the OS keyring independently of the profile database.
    pub async fn begin_change(
        &self,
        account_id: &str,
        recorded_revision: u64,
    ) -> Result<CredentialFence, CredentialError> {
        let account = parse_account(account_id)?;
        self.run(move |store| {
            let replaces = store.head(account)?.map_or(0, |head| head.revision);
            let revision = replaces
                .max(recorded_revision)
                .checked_add(1)
                .filter(|value| *value <= super::directory::MAX_SAFE_REVISION)
                .ok_or(CredentialError::RevisionExhausted)?;
            Ok(CredentialFence {
                profile: store.profile,
                account,
                replaces,
                revision,
            })
        })
        .await
    }

    /// Saving uses fresh keyring entries. No committed record is overwritten.
    pub async fn save(
        &self,
        fence: &CredentialFence,
        credentials: Credentials,
    ) -> Result<CredentialReceipt, CredentialError> {
        if fence.profile != self.profile {
            return Err(CredentialError::Stale);
        }
        let CredentialFence {
            account,
            replaces,
            revision,
            ..
        } = *fence;
        self.run(move |store| {
            let bytes = credentials.encode_for_keyring()?;
            let mut head = store.head(account)?.unwrap_or(Head {
                schema: 1,
                revision: 0,
                state: HeadState::Deleted,
                retired: Vec::new(),
            });
            if head.revision != replaces {
                return Err(CredentialError::Stale);
            }
            store.clean_retired(account, &mut head)?;
            let blob = Blob {
                id: Uuid::new_v4(),
                chunks: bytes.len().div_ceil(CHUNK_BYTES),
                digest: hex::encode(Sha256::digest(&bytes)),
            };
            // List every new entry for deletion before writing it. If the save
            // stops here, the next change or logout removes exactly those.
            head.retired.push(blob.clone());
            store.write_head(account, &head)?;
            for (index, chunk) in bytes.chunks(CHUNK_BYTES).enumerate() {
                store.write_entry(&store.chunk_key(account, blob.id, index), chunk)?;
            }
            if store.read_blob(account, &blob)? != credentials {
                return Err(CredentialError::Malformed);
            }
            head.revision = revision;
            head.retired = match std::mem::replace(&mut head.state, HeadState::Live { blob }) {
                HeadState::Live { blob } => vec![blob],
                HeadState::Deleted => Vec::new(),
            };
            store.write_head(account, &head)?;
            let cleanup_pending = store.clean_retired(account, &mut head).is_err();
            Ok(receipt(account, revision, cleanup_pending))
        })
        .await
    }

    /// The tombstone is acknowledged before secret cleanup. It remains in the
    /// keyring so logout/relogin cannot recreate an earlier revision.
    pub async fn delete(
        &self,
        account_id: &str,
        expected_revision: Option<u64>,
    ) -> Result<CredentialReceipt, CredentialError> {
        let account = parse_account(account_id)?;
        self.run(move |store| {
            let current = store.head(account)?;
            let revision = current.as_ref().map_or(0, |head| head.revision);
            if expected_revision.is_some_and(|expected| expected != revision) {
                return Err(CredentialError::Stale);
            }
            if let Some(mut head) = current.clone() {
                if matches!(head.state, HeadState::Deleted) {
                    let pending = store.clean_retired(account, &mut head).is_err();
                    return Ok(receipt(account, head.revision, pending));
                }
            }
            let mut retired = Vec::new();
            if let Some(head) = current {
                retired.extend(head.retired);
                if let HeadState::Live { blob } = head.state {
                    retired.push(blob);
                }
            }
            let mut deleted = Head {
                schema: 1,
                revision: revision
                    .checked_add(1)
                    .ok_or(CredentialError::RevisionExhausted)?,
                state: HeadState::Deleted,
                retired,
            };
            store.write_head(account, &deleted)?;
            let pending = store.clean_retired(account, &mut deleted).is_err();
            Ok(receipt(account, deleted.revision, pending))
        })
        .await
    }

    async fn run<T: Send + 'static>(
        &self,
        operation: impl FnOnce(&Self) -> Result<T, CredentialError> + Send + 'static,
    ) -> Result<T, CredentialError> {
        let store = self.clone();
        let work = async move {
            match tokio::task::spawn_blocking(move || {
                let _guard = store
                    .gate
                    .lock()
                    .map_err(|_| CredentialError::Unavailable)?;
                operation(&store)
            })
            .await
            {
                Ok(result) => result,
                Err(error) if error.is_panic() => std::panic::resume_unwind(error.into_panic()),
                Err(_) => Err(CredentialError::Unavailable),
            }
        };
        if RETAINED_STORE
            .try_with(|owner| std::ptr::eq(owner.as_ref(), self))
            .unwrap_or(false)
        {
            return work.await;
        }
        self.tasks
            .try_spawn((), move |_| work)
            .map_err(|_| CredentialError::Unavailable)?
            .join()
            .await
            .map_err(|_| CredentialError::Unavailable)?
    }

    fn head_key(&self, account: Uuid) -> String {
        format!("{}:{account}:head-v1", self.profile)
    }

    fn chunk_key(&self, account: Uuid, blob: Uuid, index: usize) -> String {
        format!("{}:{account}:{blob}:{index}", self.profile)
    }

    fn head(&self, account: Uuid) -> Result<Option<Head>, CredentialError> {
        let Some(bytes) = self.keyring.get(&self.head_key(account))? else {
            return Ok(None);
        };
        if bytes.len() > MAX_HEAD_BYTES {
            return Err(CredentialError::Malformed);
        }
        let head: Head = serde_json::from_slice(&bytes).map_err(|_| CredentialError::Malformed)?;
        head.validate()?;
        Ok(Some(head))
    }

    fn write_head(&self, account: Uuid, head: &Head) -> Result<(), CredentialError> {
        head.validate()?;
        let bytes = serde_json::to_vec(head).map_err(|_| CredentialError::Malformed)?;
        if bytes.len() > MAX_HEAD_BYTES {
            return Err(CredentialError::Malformed);
        }
        self.write_entry(&self.head_key(account), &bytes)
    }

    fn write_entry(&self, key: &str, bytes: &[u8]) -> Result<(), CredentialError> {
        // Some OS APIs may commit and still report failure. Exact readback is
        // the only acknowledgment; an error is never treated as "not written".
        let _write_result = self.keyring.set(key, bytes);
        match self.keyring.get(key).or_else(|_| self.keyring.get(key)) {
            Ok(Some(actual)) if actual == bytes => Ok(()),
            _ => Err(CredentialError::Ambiguous),
        }
    }

    fn read_blob(&self, account: Uuid, blob: &Blob) -> Result<Credentials, CredentialError> {
        blob.validate()?;
        let mut bytes = Vec::with_capacity(blob.chunks * CHUNK_BYTES);
        for index in 0..blob.chunks {
            let chunk = self
                .keyring
                .get(&self.chunk_key(account, blob.id, index))?
                .ok_or(CredentialError::Malformed)?;
            if chunk.is_empty()
                || chunk.len() > CHUNK_BYTES
                || (index + 1 < blob.chunks && chunk.len() != CHUNK_BYTES)
            {
                return Err(CredentialError::Malformed);
            }
            bytes.extend_from_slice(&chunk);
        }
        if hex::encode(Sha256::digest(&bytes)) != blob.digest {
            return Err(CredentialError::Malformed);
        }
        Credentials::decode_from_keyring(&bytes)
    }

    fn clean_retired(&self, account: Uuid, head: &mut Head) -> Result<(), CredentialError> {
        if head.retired.is_empty() {
            return Ok(());
        }
        for blob in &head.retired {
            for index in 0..blob.chunks {
                let key = self.chunk_key(account, blob.id, index);
                let _delete_result = self.keyring.delete(&key);
                if !matches!(self.keyring.get(&key), Ok(None)) {
                    return Err(CredentialError::CleanupPending);
                }
            }
        }
        let mut cleaned = head.clone();
        cleaned.retired.clear();
        self.write_head(account, &cleaned)
            .map_err(|_| CredentialError::CleanupPending)?;
        *head = cleaned;
        Ok(())
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
struct Head {
    schema: u8,
    revision: u64,
    state: HeadState,
    /// Entries to delete: replaced ones, and those of a save that is not done.
    retired: Vec<Blob>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
enum HeadState {
    Live { blob: Blob },
    Deleted,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Blob {
    id: Uuid,
    chunks: usize,
    digest: String,
}

impl Head {
    fn validate(&self) -> Result<(), CredentialError> {
        if self.schema != 1 || self.retired.len() > 2 {
            return Err(CredentialError::Malformed);
        }
        let live = match &self.state {
            HeadState::Live { blob } => {
                if self.retired.len() > 1 {
                    return Err(CredentialError::Malformed);
                }
                blob.validate()?;
                Some(blob.id)
            }
            HeadState::Deleted => None,
        };
        let mut ids = Vec::new();
        for blob in &self.retired {
            blob.validate()?;
            if live == Some(blob.id) || ids.contains(&blob.id) {
                return Err(CredentialError::Malformed);
            }
            ids.push(blob.id);
        }
        Ok(())
    }
}

impl Blob {
    fn validate(&self) -> Result<(), CredentialError> {
        if self.id.is_nil()
            || self.chunks == 0
            || self.chunks > MAX_CHUNKS
            || self.digest.len() != 64
            || !self.digest.bytes().all(|byte| byte.is_ascii_hexdigit())
        {
            return Err(CredentialError::Malformed);
        }
        Ok(())
    }
}

fn parse_account(account_id: &str) -> Result<Uuid, CredentialError> {
    Uuid::parse_str(account_id)
        .ok()
        .filter(|id| !id.is_nil())
        .ok_or(CredentialError::InvalidAccount)
}

fn receipt(account: Uuid, revision: u64, cleanup_pending: bool) -> CredentialReceipt {
    CredentialReceipt {
        account_id: account.to_string(),
        revision,
        cleanup_pending,
    }
}

trait SecureEntries: Send + Sync {
    fn get(&self, key: &str) -> Result<Option<Vec<u8>>, CredentialError>;
    fn set(&self, key: &str, bytes: &[u8]) -> Result<(), CredentialError>;
    fn delete(&self, key: &str) -> Result<(), CredentialError>;
}

struct OsKeyring;

fn system_entries() -> Arc<dyn SecureEntries> {
    #[cfg(target_os = "macos")]
    if let Some(requirement) = option_env!("AXIAL_KEYCHAIN_REQUIREMENT") {
        return Arc::new(ReleaseKeychain(requirement));
    }
    Arc::new(OsKeyring)
}

// Local development uses the calling executable's own keychain namespace.
// Releases pin the same owner across builds and never fall back on refusal.
#[cfg(target_os = "macos")]
struct ReleaseKeychain(&'static str);

#[cfg(target_os = "macos")]
impl ReleaseKeychain {
    // A translated parent defaults to the Intel slice, which has a different
    // Keychain identity. Keep the hardware-native owner across launcher builds.
    #[cfg(target_arch = "x86_64")]
    fn translated() -> Result<bool, CredentialError> {
        let mut flag = 0i32;
        let mut size = std::mem::size_of_val(&flag);
        // SAFETY: the kernel receives a writable int and its actual capacity.
        let result = unsafe {
            libc::sysctlbyname(
                c"sysctl.proc_translated".as_ptr(),
                std::ptr::addr_of_mut!(flag).cast(),
                &mut size,
                std::ptr::null_mut(),
                0,
            )
        };
        match result {
            0 if size == std::mem::size_of_val(&flag) && matches!(flag, 0 | 1) => Ok(flag == 1),
            -1 if std::io::Error::last_os_error().raw_os_error() == Some(libc::ENOENT) => Ok(false),
            _ => Err(CredentialError::Unavailable),
        }
    }

    fn request(
        &self,
        action: &str,
        key: &str,
        bytes: &[u8],
    ) -> Result<Option<Vec<u8>>, CredentialError> {
        use core_foundation::url::CFURL;
        use security_framework::os::macos::code_signing::{
            Flags, GuestAttributes, SecCode, SecStaticCode,
        };
        use std::{
            io::Write,
            process::{Command, Stdio},
        };

        let unavailable = CredentialError::Unavailable;
        let executable = std::env::current_exe().map_err(|_| unavailable)?;
        let helper = "axial-keychain";
        #[cfg(target_arch = "x86_64")]
        let helper = if Self::translated()? {
            "axial-keychain-arm64"
        } else {
            helper
        };
        let path = executable.with_file_name(helper);
        let proof = option_env!("AXIAL_KEYCHAIN_TICKET").ok_or(unavailable)?;
        let requirement = self.0.parse().map_err(|_| unavailable)?;
        let url = CFURL::from_path(&path, false).ok_or(unavailable)?;
        let flags = Flags::NO_NETWORK_ACCESS;
        SecStaticCode::from_path(&url, Flags::NONE)
            .and_then(|code| code.check_validity(flags, &requirement))
            .map_err(|_| unavailable)?;
        let mut child = Command::new(path)
            .env_clear()
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .map_err(|_| unavailable)?;
        // Validate the actual child before sending any secret, even if the
        // installation changed between checking the file and spawning it.
        let mut attrs = GuestAttributes::new();
        attrs.set_pid(child.id() as i32);
        if SecCode::copy_guest_with_attribues(None, &attrs, Flags::NONE)
            .and_then(|code| code.check_validity(Flags::NONE, &requirement))
            .is_err()
        {
            let _ = child.kill();
            let _ = child.wait();
            return Err(unavailable);
        }
        let sent = child.stdin.take().is_some_and(|mut pipe| {
            writeln!(pipe, "{proof}\n{action}\n{key}")
                .and_then(|_| pipe.write_all(bytes))
                .is_ok()
        });
        let output = child.wait_with_output().map_err(|_| unavailable)?;
        match (sent, output.status.code(), action) {
            (true, Some(0), "get") if output.stdout.len() <= MAX_CREDENTIAL_BYTES => {
                Ok(Some(output.stdout))
            }
            (true, Some(2), "get") | (true, Some(0), "set" | "delete") => Ok(None),
            _ => Err(unavailable),
        }
    }
}

#[cfg(target_os = "macos")]
impl SecureEntries for ReleaseKeychain {
    fn get(&self, key: &str) -> Result<Option<Vec<u8>>, CredentialError> {
        self.request("get", key, &[])
    }
    fn set(&self, key: &str, bytes: &[u8]) -> Result<(), CredentialError> {
        self.request("set", key, bytes).map(drop)
    }
    fn delete(&self, key: &str) -> Result<(), CredentialError> {
        self.request("delete", key, &[]).map(drop)
    }
}

#[cfg(not(any(target_os = "macos", target_os = "linux")))]
impl OsKeyring {
    fn entry(key: &str) -> Result<keyring::Entry, CredentialError> {
        keyring::Entry::new(KEYRING_SERVICE, key).map_err(|_| CredentialError::Unavailable)
    }
}

#[cfg(not(any(target_os = "macos", target_os = "linux")))]
impl SecureEntries for OsKeyring {
    fn get(&self, key: &str) -> Result<Option<Vec<u8>>, CredentialError> {
        let entry = Self::entry(key)?;
        match entry.get_secret() {
            Ok(bytes) => Ok(Some(bytes)),
            Err(keyring::Error::NoEntry) => Ok(None),
            Err(_) => Err(CredentialError::Unavailable),
        }
    }

    fn set(&self, key: &str, bytes: &[u8]) -> Result<(), CredentialError> {
        Self::entry(key)?
            .set_secret(bytes)
            .map_err(|_| CredentialError::Unavailable)
    }

    fn delete(&self, key: &str) -> Result<(), CredentialError> {
        let entry = Self::entry(key)?;
        match entry.delete_credential() {
            Ok(()) | Err(keyring::Error::NoEntry) => Ok(()),
            Err(_) => Err(CredentialError::Unavailable),
        }
    }
}

#[cfg(target_os = "linux")]
impl OsKeyring {
    // Read back the persistent Secret Service entry itself. The keyutils cache
    // can outlive a locked, removed or failed persistent entry.
    fn with_item<T>(
        key: &str,
        apply: impl FnOnce(
            &dbus_secret_service::Collection<'_>,
            Option<&dbus_secret_service::Item<'_>>,
            HashMap<&str, &str>,
        ) -> Result<T, dbus_secret_service::Error>,
    ) -> Result<T, CredentialError> {
        use dbus_secret_service::{EncryptionType, SecretService};
        let unavailable = |_| CredentialError::Unavailable;
        let service = SecretService::connect_with_max_prompt_timeout(EncryptionType::Dh, 0)
            .map_err(unavailable)?;
        let attributes = HashMap::from([
            ("service", KEYRING_SERVICE),
            ("username", key),
            ("target", "default"),
        ]);
        let collection = service.get_default_collection().map_err(unavailable)?;
        if collection.is_locked().map_err(unavailable)? {
            return Err(CredentialError::Unavailable);
        }
        let items = service
            .search_items(attributes.clone())
            .map_err(unavailable)?;
        match (&items.locked[..], &items.unlocked[..]) {
            ([], [] | [_]) => {
                apply(&collection, items.unlocked.first(), attributes).map_err(unavailable)
            }
            _ => Err(CredentialError::Unavailable),
        }
    }
}

#[cfg(target_os = "linux")]
impl SecureEntries for OsKeyring {
    fn get(&self, key: &str) -> Result<Option<Vec<u8>>, CredentialError> {
        Self::with_item(key, |_, item, _| {
            item.map(|item| item.get_secret()).transpose()
        })
    }

    fn set(&self, key: &str, bytes: &[u8]) -> Result<(), CredentialError> {
        Self::with_item(key, |collection, item, attributes| {
            let mime = "application/octet-stream";
            if let Some(item) = item {
                return item.set_secret(bytes, mime);
            }
            collection.create_item("Axial Microsoft sign-in", attributes, bytes, false, mime)?;
            Ok(())
        })
    }

    fn delete(&self, key: &str) -> Result<(), CredentialError> {
        Self::with_item(key, |_, item, _| item.map_or(Ok(()), |item| item.delete()))
    }
}

#[cfg(target_os = "macos")]
impl OsKeyring {
    fn noninteractive() -> Result<(), CredentialError> {
        // SecItem's file-based shim shares the process-wide interaction policy.
        // Never restore it between concurrent credential operations.
        static POLICY: OnceLock<Result<(), CredentialError>> = OnceLock::new();
        *POLICY.get_or_init(|| {
            let status = unsafe {
                security_framework_sys::keychain::SecKeychainSetUserInteractionAllowed(0)
            };
            if status == 0 {
                Ok(())
            } else {
                Err(CredentialError::Unavailable)
            }
        })
    }

    fn entry(
        key: &str,
    ) -> Result<
        (
            security_framework::item::ItemSearchOptions,
            security_framework::os::macos::keychain::SecKeychain,
        ),
        CredentialError,
    > {
        use security_framework::{
            item::{ItemClass, ItemSearchOptions},
            os::macos::keychain::{SecKeychain, SecPreferencesDomain},
        };

        Self::noninteractive()?;
        let keychain = SecKeychain::default_for_domain(SecPreferencesDomain::User)
            .map_err(|_| CredentialError::Unavailable)?;
        let mut query = ItemSearchOptions::new();
        query
            .class(ItemClass::generic_password())
            .service(KEYRING_SERVICE)
            .account(key)
            .keychains(std::slice::from_ref(&keychain));
        Ok((query, keychain))
    }
}

#[cfg(target_os = "macos")]
impl SecureEntries for OsKeyring {
    fn get(&self, key: &str) -> Result<Option<Vec<u8>>, CredentialError> {
        use security_framework::item::SearchResult;
        use security_framework_sys::base::errSecItemNotFound;

        let (mut query, _) = Self::entry(key)?;
        match query.load_data(true).limit(1).search() {
            Ok(mut results) if results.len() == 1 => match results.pop() {
                Some(SearchResult::Data(bytes)) => Ok(Some(bytes)),
                _ => Err(CredentialError::Unavailable),
            },
            Err(error) if error.code() == errSecItemNotFound => Ok(None),
            _ => Err(CredentialError::Unavailable),
        }
    }

    fn set(&self, key: &str, bytes: &[u8]) -> Result<(), CredentialError> {
        use core_foundation::data::CFData;
        use security_framework::item::{
            ItemAddOptions, ItemAddValue, ItemClass, ItemUpdateOptions, ItemUpdateValue, Location,
            update_item,
        };
        use security_framework_sys::base::errSecDuplicateItem;

        let (query, keychain) = Self::entry(key)?;
        let data = CFData::from_buffer(bytes);
        let mut item = ItemAddOptions::new(ItemAddValue::Data {
            class: ItemClass::generic_password(),
            data: data.clone(),
        });
        item.set_service(KEYRING_SERVICE)
            .set_account_name(key)
            .set_location(Location::FileKeychain(keychain));
        match item.add() {
            Ok(()) => Ok(()),
            Err(error) if error.code() == errSecDuplicateItem => {
                let mut update = ItemUpdateOptions::new();
                update.set_value(ItemUpdateValue::Data(data));
                update_item(&query, &update).map_err(|_| CredentialError::Unavailable)
            }
            Err(_) => Err(CredentialError::Unavailable),
        }
    }

    fn delete(&self, key: &str) -> Result<(), CredentialError> {
        use security_framework_sys::base::errSecItemNotFound;

        let (query, _) = Self::entry(key)?;
        match query.delete() {
            Ok(()) => Ok(()),
            Err(error) if error.code() == errSecItemNotFound => Ok(()),
            Err(_) => Err(CredentialError::Unavailable),
        }
    }
}

#[cfg(any(test, feature = "test-support"))]
mod memory {
    use super::*;
    use std::sync::Condvar;
    use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

    #[derive(Default)]
    pub(super) struct Faults {
        pub(super) unavailable: bool,
        pub(super) reject_chunks: bool,
        pub(super) reject_deletes: bool,
        pub(super) write_then_error: bool,
        pub(super) lose_live_ack: bool,
        pub(super) fail_next_get: bool,
    }

    #[derive(Default)]
    pub(super) struct MemoryEntries {
        pub(super) values: Mutex<HashMap<String, Vec<u8>>>,
        pub(super) faults: Mutex<Faults>,
        pub(super) block_next_write: Mutex<Option<Arc<WriteBlock>>>,
        pub(super) reads: AtomicUsize,
    }

    #[derive(Default)]
    pub(super) struct WriteBlock {
        pub(super) entered: AtomicBool,
        pub(super) proceed: Mutex<bool>,
        pub(super) released: Condvar,
    }

    impl SecureEntries for MemoryEntries {
        fn get(&self, key: &str) -> Result<Option<Vec<u8>>, CredentialError> {
            self.reads.fetch_add(1, Ordering::SeqCst);
            let mut faults = self.faults.lock().unwrap();
            if faults.unavailable || std::mem::take(&mut faults.fail_next_get) {
                return Err(CredentialError::Unavailable);
            }
            Ok(self.values.lock().unwrap().get(key).cloned())
        }

        fn set(&self, key: &str, bytes: &[u8]) -> Result<(), CredentialError> {
            if let Some(block) = self.block_next_write.lock().unwrap().take() {
                block.entered.store(true, Ordering::SeqCst);
                let mut proceed = block.proceed.lock().unwrap();
                while !*proceed {
                    proceed = block.released.wait(proceed).unwrap();
                }
            }
            let mut faults = self.faults.lock().unwrap();
            if faults.unavailable || (faults.reject_chunks && !key.ends_with(":head-v1")) {
                return Err(CredentialError::Unavailable);
            }
            self.values.lock().unwrap().insert(key.into(), bytes.into());
            if faults.lose_live_ack
                && serde_json::from_slice::<Head>(bytes)
                    .ok()
                    .is_some_and(|head| matches!(head.state, HeadState::Live { .. }))
            {
                faults.lose_live_ack = false;
                faults.fail_next_get = true;
            }
            if faults.write_then_error {
                Err(CredentialError::Unavailable)
            } else {
                Ok(())
            }
        }

        fn delete(&self, key: &str) -> Result<(), CredentialError> {
            let faults = self.faults.lock().unwrap();
            if faults.unavailable || faults.reject_deletes {
                return Err(CredentialError::Unavailable);
            }
            self.values.lock().unwrap().remove(key);
            Ok(())
        }
    }
}

#[cfg(test)]
mod tests {
    use super::memory::{MemoryEntries, WriteBlock};
    use super::*;
    use std::sync::atomic::Ordering;

    const ACCOUNT: &str = "4f7d5a11-d427-48e8-8953-d0d2f3829e9c";
    const OTHER_ACCOUNT: &str = "f92369e6-9c0a-48e7-a238-8ad1e11cc2e4";

    #[cfg(target_os = "macos")]
    #[test]
    fn macos_credential_access_cannot_request_authentication_ui() {
        // Observe the process policy without opening a keychain.
        OsKeyring::noninteractive().unwrap();
        let mut allowed = 1;
        let status = unsafe {
            security_framework_sys::keychain::SecKeychainGetUserInteractionAllowed(&mut allowed)
        };
        assert_eq!(status, 0);
        assert_eq!(
            allowed, 0,
            "Credential access must never open a system dialog"
        );
    }

    fn fixture() -> (CredentialStore, Arc<MemoryEntries>) {
        let keyring = Arc::new(MemoryEntries::default());
        let store = CredentialStore {
            profile: Uuid::parse_str("d0507f34-686a-411b-852e-1151a9656e67").unwrap(),
            keyring: keyring.clone(),
            gate: Arc::default(),
            tasks: TaskOwner::new(64).unwrap(),
        };
        (store, keyring)
    }

    fn restart(store: &CredentialStore) -> CredentialStore {
        CredentialStore {
            profile: store.profile,
            keyring: store.keyring.clone(),
            gate: Arc::default(),
            tasks: TaskOwner::new(64).unwrap(),
        }
    }

    fn credentials(label: &str) -> Credentials {
        Credentials::new(
            format!("msa-{label}"),
            Some(format!("refresh-{label}")),
            100,
            format!("game-{label}"),
            200,
        )
        .unwrap()
    }

    async fn save_first(store: &CredentialStore, label: &str) -> CredentialReceipt {
        let fence = store.begin_change(ACCOUNT, 0).await.unwrap();
        store.save(&fence, credentials(label)).await.unwrap()
    }

    #[tokio::test]
    async fn secure_save_load_and_delete_acknowledge_revision_across_restart() {
        let (store, keyring) = fixture();
        assert_eq!(
            store.status(ACCOUNT).await.unwrap().state,
            CredentialState::Absent
        );
        assert_eq!(store.status(ACCOUNT).await.unwrap().revision, 0);
        let saved = save_first(&store, "first").await;
        assert_eq!(saved.account_id(), ACCOUNT);
        assert_eq!(saved.revision(), 1);
        assert!(!saved.cleanup_pending());
        let restarted = restart(&store);
        let loaded = restarted.load(ACCOUNT).await.unwrap().unwrap();
        assert_eq!(loaded.revision(), 1);
        assert_eq!(loaded.credentials(), &credentials("first"));
        let deleted = restarted.delete(ACCOUNT, Some(1)).await.unwrap();
        assert_eq!(deleted.revision(), 2);
        assert!(!deleted.cleanup_pending());
        assert!(restart(&store).load(ACCOUNT).await.unwrap().is_none());
        assert_eq!(
            store.status(ACCOUNT).await.unwrap().state,
            CredentialState::Deleted
        );
        assert_eq!(store.status(ACCOUNT).await.unwrap().revision, 2);
        assert_eq!(
            keyring.values.lock().unwrap().len(),
            1,
            "Only the nonsecret tombstone remains"
        );
    }

    #[tokio::test]
    async fn logout_and_relogin_fence_old_provider_completions_and_cleanup() {
        let (store, _) = fixture();
        save_first(&store, "first").await;
        let refresh = store.begin_change(ACCOUNT, 1).await.unwrap();
        let deleted = store.delete(ACCOUNT, None).await.unwrap();
        assert_eq!(deleted.revision(), 2);
        let login = store
            .begin_change(ACCOUNT, deleted.revision())
            .await
            .unwrap();
        let saved = store.save(&login, credentials("new-login")).await.unwrap();
        assert_eq!(saved.revision(), 3);
        assert_eq!(
            store
                .save(&refresh, credentials("stale-refresh"))
                .await
                .unwrap_err(),
            CredentialError::Stale
        );
        assert_eq!(
            store
                .delete(ACCOUNT, Some(refresh.replaces()))
                .await
                .unwrap_err(),
            CredentialError::Stale
        );
        assert_eq!(
            store.load(ACCOUNT).await.unwrap().unwrap().credentials(),
            &credentials("new-login")
        );
    }

    #[tokio::test]
    async fn failed_write_acknowledged_only_when_exact_secret_can_be_read_back() {
        let (store, keyring) = fixture();
        keyring.faults.lock().unwrap().write_then_error = true;
        let saved = save_first(&store, "committed-despite-error").await;
        assert_eq!(saved.revision(), 1);
        assert_eq!(
            store.load(ACCOUNT).await.unwrap().unwrap().credentials(),
            &credentials("committed-despite-error")
        );
    }

    #[tokio::test]
    async fn unavailable_keyring_has_no_volatile_or_plaintext_success_path() {
        let (store, keyring) = fixture();
        keyring.faults.lock().unwrap().unavailable = true;
        assert_eq!(
            store.status(ACCOUNT).await.unwrap_err(),
            CredentialError::Unavailable
        );
        assert_eq!(
            store.begin_change(ACCOUNT, 0).await.unwrap_err(),
            CredentialError::Unavailable
        );
        assert_eq!(
            store.delete(ACCOUNT, None).await.unwrap_err(),
            CredentialError::Unavailable
        );
        assert!(keyring.values.lock().unwrap().is_empty());
    }

    #[tokio::test]
    async fn lost_acknowledgement_of_a_save_is_read_back() {
        let (store, keyring) = fixture();
        let fence = store.begin_change(ACCOUNT, 0).await.unwrap();
        keyring.faults.lock().unwrap().lose_live_ack = true;
        let receipt = store.save(&fence, credentials("rotated")).await.unwrap();
        assert_eq!(receipt.revision(), 1);
        assert_eq!(
            store
                .save(&fence, credentials("concurrent"))
                .await
                .unwrap_err(),
            CredentialError::Stale
        );
        assert_eq!(
            restart(&store)
                .load(ACCOUNT)
                .await
                .unwrap()
                .unwrap()
                .credentials(),
            &credentials("rotated")
        );
    }

    #[tokio::test]
    async fn interrupted_save_keeps_the_previous_credentials_and_leaves_no_secrets() {
        let (store, keyring) = fixture();
        for previous in [None, Some(credentials("old"))] {
            keyring.faults.lock().unwrap().reject_chunks = true;
            let fence = store.begin_change(ACCOUNT, 0).await.unwrap();
            assert_eq!(
                store
                    .save(&fence, credentials("interrupted"))
                    .await
                    .unwrap_err(),
                CredentialError::Ambiguous
            );
            let restarted = restart(&store);
            let loaded = restarted.load(ACCOUNT).await.unwrap();
            assert_eq!(loaded.map(|stored| stored.credentials), previous);
            keyring.faults.lock().unwrap().reject_chunks = false;
            let retry = restarted.begin_change(ACCOUNT, 0).await.unwrap();
            restarted.save(&retry, credentials("old")).await.unwrap();
            assert_eq!(keyring.values.lock().unwrap().len(), 2);
        }
    }

    #[tokio::test]
    async fn acknowledged_logout_retains_retryable_cleanup_after_failure() {
        let (store, keyring) = fixture();
        save_first(&store, "first").await;
        keyring.faults.lock().unwrap().reject_deletes = true;
        let deleted = store.delete(ACCOUNT, Some(1)).await.unwrap();
        assert_eq!(deleted.revision(), 2);
        assert!(deleted.cleanup_pending());
        assert!(restart(&store).load(ACCOUNT).await.unwrap().is_none());
        assert!(
            restart(&store)
                .status(ACCOUNT)
                .await
                .unwrap()
                .cleanup_pending
        );
        let login = store.begin_change(ACCOUNT, 2).await.unwrap();
        assert_eq!(
            store.save(&login, credentials("new")).await.unwrap_err(),
            CredentialError::CleanupPending
        );
        keyring.faults.lock().unwrap().reject_deletes = false;
        let retried = restart(&store).delete(ACCOUNT, Some(2)).await.unwrap();
        assert!(!retried.cleanup_pending());
        assert!(!store.status(ACCOUNT).await.unwrap().cleanup_pending);
        assert_eq!(keyring.values.lock().unwrap().len(), 1);
    }

    #[tokio::test]
    async fn rotation_cleanup_and_logout_preserve_other_accounts_and_profiles() {
        let (store, keyring) = fixture();
        save_first(&store, "first").await;
        let second = store.begin_change(OTHER_ACCOUNT, 0).await.unwrap();
        store
            .save(&second, credentials("other-account"))
            .await
            .unwrap();
        let other_profile = CredentialStore {
            profile: Uuid::new_v4(),
            keyring: keyring.clone(),
            gate: Arc::default(),
            tasks: TaskOwner::new(64).unwrap(),
        };
        save_first(&other_profile, "other-profile").await;
        keyring
            .values
            .lock()
            .unwrap()
            .insert("unrelated-entry".into(), b"unchanged".to_vec());
        let refresh = store.begin_change(ACCOUNT, 1).await.unwrap();
        assert_eq!(
            other_profile
                .save(&refresh, credentials("wrong-profile"))
                .await
                .unwrap_err(),
            CredentialError::Stale
        );
        store.save(&refresh, credentials("rotated")).await.unwrap();
        store.delete(ACCOUNT, None).await.unwrap();
        assert_eq!(
            store
                .load(OTHER_ACCOUNT)
                .await
                .unwrap()
                .unwrap()
                .credentials(),
            &credentials("other-account")
        );
        assert_eq!(
            other_profile
                .load(ACCOUNT)
                .await
                .unwrap()
                .unwrap()
                .credentials(),
            &credentials("other-profile")
        );
        assert_eq!(
            keyring
                .values
                .lock()
                .unwrap()
                .get("unrelated-entry")
                .unwrap(),
            b"unchanged"
        );
    }

    #[tokio::test]
    async fn malformed_secret_is_preserved_without_falling_back_to_previous_tokens() {
        let (store, keyring) = fixture();
        save_first(&store, "first").await;
        let account = parse_account(ACCOUNT).unwrap();
        let head = store.head(account).unwrap().unwrap();
        let HeadState::Live { blob } = head.state else {
            panic!("Expected live record")
        };
        let key = store.chunk_key(account, blob.id, 0);
        keyring
            .values
            .lock()
            .unwrap()
            .insert(key.clone(), b"invalid".to_vec());
        assert_eq!(
            store.load(ACCOUNT).await.unwrap_err(),
            CredentialError::Malformed
        );
        assert_eq!(
            keyring.values.lock().unwrap().get(&key).unwrap(),
            b"invalid"
        );
        assert_eq!(
            store.status("../../unrelated").await.unwrap_err(),
            CredentialError::InvalidAccount
        );
        assert_eq!(
            store.status(&Uuid::nil().to_string()).await.unwrap_err(),
            CredentialError::InvalidAccount
        );
    }

    #[tokio::test]
    async fn large_tokens_use_bounded_chunks_and_cleanup_every_owned_entry() {
        let (store, keyring) = fixture();
        let secrets = Credentials::new(
            "a".repeat(16_000),
            Some("b".repeat(16_000)),
            1,
            "c".repeat(16_000),
            2,
        )
        .unwrap();
        let fence = store.begin_change(ACCOUNT, 0).await.unwrap();
        store.save(&fence, secrets.clone()).await.unwrap();
        assert!(
            keyring
                .values
                .lock()
                .unwrap()
                .values()
                .all(|value| value.len() <= CHUNK_BYTES)
        );
        assert_eq!(
            store.load(ACCOUNT).await.unwrap().unwrap().credentials(),
            &secrets
        );
        store.delete(ACCOUNT, Some(1)).await.unwrap();
        assert_eq!(keyring.values.lock().unwrap().len(), 1);
    }

    #[cfg(target_os = "macos")]
    #[tokio::test]
    async fn macos_large_credentials_reopen_with_two_secure_reads() {
        let (store, keyring) = fixture();
        let secrets = credentials(&"a".repeat(16_000));
        let fence = store.begin_change(ACCOUNT, 0).await.unwrap();
        store.save(&fence, secrets.clone()).await.unwrap();
        let before = keyring.reads.load(Ordering::SeqCst);
        let loaded = restart(&store).load(ACCOUNT).await.unwrap().unwrap();
        assert_eq!(loaded.revision(), 1);
        assert_eq!(loaded.credentials(), &secrets);
        assert_eq!(keyring.reads.load(Ordering::SeqCst) - before, 2);
    }

    #[tokio::test]
    async fn invalid_chunk_counts_refuse_before_reading_any_payload() {
        let (store, keyring) = fixture();
        save_first(&store, "first").await;
        let key = store.head_key(parse_account(ACCOUNT).unwrap());
        let original: serde_json::Value =
            serde_json::from_slice(keyring.values.lock().unwrap().get(&key).unwrap()).unwrap();
        for chunks in [0, MAX_CHUNKS + 1] {
            let mut value = original.clone();
            value["state"]["blob"]["chunks"] = chunks.into();
            let bytes = serde_json::to_vec(&value).unwrap();
            keyring
                .values
                .lock()
                .unwrap()
                .insert(key.clone(), bytes.clone());
            let before = keyring.reads.load(Ordering::SeqCst);
            assert_eq!(
                store.load(ACCOUNT).await.unwrap_err(),
                CredentialError::Malformed
            );
            assert_eq!(keyring.reads.load(Ordering::SeqCst) - before, 1);
            assert_eq!(keyring.values.lock().unwrap().get(&key).unwrap(), &bytes);
        }
    }

    #[cfg(target_os = "macos")]
    #[test]
    #[ignore = "Requires a locally signed executable and an unlocked macOS test keychain"]
    fn macos_keyring_accepts_a_complete_bounded_payload() {
        let key = format!("native-capacity-test:{}", Uuid::new_v4());
        let bytes = vec![0xa5; MAX_CREDENTIAL_BYTES];
        let entries = system_entries();
        let replacement = vec![0x5a; MAX_CREDENTIAL_BYTES];
        let written = entries.set(&key, &bytes);
        let observed = entries.get(&key);
        let updated = entries.set(&key, &replacement);
        let reopened = system_entries().get(&key);
        let removed = entries.delete(&key);
        let absent = entries.get(&key);
        let repeated_cleanup = entries.delete(&key);
        assert!(written.is_ok() && updated.is_ok(), "Synthetic write failed");
        assert!(matches!(observed, Ok(Some(value)) if value == bytes));
        assert!(matches!(reopened, Ok(Some(value)) if value == replacement));
        assert!(
            removed.is_ok() && repeated_cleanup.is_ok(),
            "Cleanup failed"
        );
        assert!(matches!(absent, Ok(None)), "Synthetic item remains");
    }

    #[cfg(any(target_os = "macos", windows))]
    #[tokio::test]
    #[ignore = "Requires an interactive Windows test user or an unlocked macOS test keychain and signed build"]
    async fn native_credentials_reopen_in_another_process() {
        const CHILD_PROFILE: &str = "AXIAL_TEST_KEYCHAIN_REOPEN_PROFILE";
        const CHILD_EXECUTABLE: &str = "AXIAL_TEST_KEYCHAIN_REOPEN_EXECUTABLE";
        const TEST: &str =
            "accounts::credential_store::tests::native_credentials_reopen_in_another_process";

        async fn verify_inventory(executable: &std::path::Path) -> Result<(), &'static str> {
            use tokio::io::AsyncReadExt;

            let mut child = tokio::process::Command::new(executable)
                .args(["--list", "--exact", TEST])
                .env_remove(CHILD_PROFILE)
                .env_remove(CHILD_EXECUTABLE)
                .stdin(std::process::Stdio::null())
                .stdout(std::process::Stdio::piped())
                .stderr(std::process::Stdio::null())
                .kill_on_drop(true)
                .spawn()
                .map_err(|_| "Inventory spawn")?;
            let stdout = child.stdout.take().expect("Piped inventory output");
            let mut output = Vec::new();
            let status = match tokio::time::timeout(std::time::Duration::from_secs(10), async {
                stdout.take(4097).read_to_end(&mut output).await?;
                child.wait().await
            })
            .await
            {
                Ok(Ok(status)) => status,
                _ => {
                    if !matches!(
                        tokio::time::timeout(std::time::Duration::from_secs(3), child.kill()).await,
                        Ok(Ok(()))
                    ) {
                        return Err("Unsettled inventory child");
                    }
                    return Err("Inventory");
                }
            };
            let expected = format!("{TEST}: test\n\n1 test, 0 benchmarks");
            if status.success()
                && output.len() <= 4096
                && std::str::from_utf8(&output).is_ok_and(|value| value.trim() == expected)
            {
                Ok(())
            } else {
                Err("Inventory")
            }
        }

        let child_profile = std::env::var(CHILD_PROFILE).ok();
        let profile = child_profile
            .as_deref()
            .map(|value| Uuid::parse_str(value).unwrap())
            .unwrap_or_else(Uuid::new_v4);
        let store = CredentialStore::open(profile);
        let secrets = credentials(&"a".repeat(16_000));
        if child_profile.is_some() {
            let loaded = store.load(ACCOUNT).await.unwrap().unwrap();
            assert_eq!(loaded.revision(), 1);
            assert_eq!(loaded.credentials(), &secrets);
            return;
        }
        let writer = std::env::current_exe().expect("Writer executable");
        let reader = std::env::var_os(CHILD_EXECUTABLE)
            .map(std::path::PathBuf::from)
            .unwrap_or_else(|| writer.clone());
        assert!(reader.is_absolute(), "Reader executable must be absolute");
        // Refuse missing or zero-test readers before publishing any synthetic item.
        verify_inventory(&writer).await.expect("Writer inventory");
        verify_inventory(&reader).await.expect("Reader inventory");
        let outcome = async {
            let fence = store
                .begin_change(ACCOUNT, 0)
                .await
                .map_err(|_| "Publication")?;
            store
                .save(&fence, secrets)
                .await
                .map_err(|_| "Publication")?;
            let mut child = tokio::process::Command::new(reader)
                .args([
                    "--ignored",
                    "--exact",
                    TEST,
                    "--test-threads=1",
                    "--nocapture",
                ])
                .env(CHILD_PROFILE, profile.to_string())
                .env_remove(CHILD_EXECUTABLE)
                .stdin(std::process::Stdio::null())
                .stdout(std::process::Stdio::null())
                .kill_on_drop(true)
                .spawn()
                .map_err(|_| "Spawn")?;
            match tokio::time::timeout(std::time::Duration::from_secs(10), child.wait()).await {
                Ok(Ok(status)) if status.success() => Ok(()),
                Ok(Ok(_)) => Err("Reopen"),
                _ => {
                    if !matches!(
                        tokio::time::timeout(std::time::Duration::from_secs(3), child.kill()).await,
                        Ok(Ok(()))
                    ) {
                        return Err("Unsettled child");
                    }
                    Err("Reopen")
                }
            }
        }
        .await;
        assert_ne!(
            outcome,
            Err("Unsettled child"),
            "Retained synthetic profile {profile}"
        );
        let cleanup = async {
            let deleted = store.delete(ACCOUNT, None).await?;
            if deleted.cleanup_pending() {
                return Err(CredentialError::CleanupPending);
            }
            let key = store.head_key(parse_account(ACCOUNT)?);
            store.keyring.delete(&key)?;
            match store.keyring.get(&key)? {
                None => Ok(()),
                Some(_) => Err(CredentialError::CleanupPending),
            }
        }
        .await;
        assert!(cleanup.is_ok(), "Retained synthetic profile {profile}");
        assert!(outcome.is_ok(), "Credential reopen failed: {outcome:?}");
    }

    #[tokio::test]
    async fn dropped_waiter_cannot_cancel_accepted_keyring_change() {
        let (store, keyring) = fixture();
        let fence = store.begin_change(ACCOUNT, 0).await.unwrap();
        let block = Arc::new(WriteBlock::default());
        *keyring.block_next_write.lock().unwrap() = Some(block.clone());
        let requester = {
            let store = store.clone();
            tokio::spawn(async move { store.save(&fence, credentials("accepted")).await })
        };
        tokio::time::timeout(std::time::Duration::from_secs(3), async {
            while !block.entered.load(Ordering::SeqCst) {
                tokio::task::yield_now().await;
            }
        })
        .await
        .unwrap();
        requester.abort();
        *block.proceed.lock().unwrap() = true;
        block.released.notify_all();
        let status = store.status(ACCOUNT).await.unwrap();
        assert_eq!(status.revision, 1);
        assert_eq!(status.state, CredentialState::Ready);
    }
}
