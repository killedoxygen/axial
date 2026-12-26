//! The system's keyring keeps one secret for each profile: the key that seals
//! the sign-ins of its accounts.

#[cfg(target_os = "linux")]
use std::collections::HashMap;
use std::sync::Arc;

const SERVICE: &str = "com.killedoxygen.axial.credentials";

/// The keyring is locked, refuses or doesn't answer. That never means that an
/// entry is missing.
#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
#[error("Secure credential storage is unavailable.")]
pub struct KeyringUnavailable;

pub(super) trait Keyring: Send + Sync {
    fn get(&self, name: &str) -> Result<Option<Vec<u8>>, KeyringUnavailable>;
    fn set(&self, name: &str, secret: &[u8]) -> Result<(), KeyringUnavailable>;
}

pub(super) fn system() -> Arc<dyn Keyring> {
    #[cfg(target_os = "macos")]
    if let Some(requirement) = option_env!("AXIAL_KEYCHAIN_REQUIREMENT") {
        return Arc::new(ReleaseKeychain(requirement));
    }
    Arc::new(OsKeyring)
}

struct OsKeyring;

// Local development uses the calling executable's own keychain namespace.
// Releases pin the same owner across builds and never fall back on refusal.
#[cfg(target_os = "macos")]
struct ReleaseKeychain(&'static str);

#[cfg(target_os = "macos")]
impl ReleaseKeychain {
    // A translated parent defaults to the Intel slice, which has a different
    // Keychain identity. Keep the hardware-native owner across launcher builds.
    #[cfg(target_arch = "x86_64")]
    fn translated() -> Result<bool, KeyringUnavailable> {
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
            _ => Err(KeyringUnavailable),
        }
    }

    fn request(
        &self,
        action: &str,
        name: &str,
        bytes: &[u8],
    ) -> Result<Option<Vec<u8>>, KeyringUnavailable> {
        use core_foundation::url::CFURL;
        use security_framework::os::macos::code_signing::{
            Flags, GuestAttributes, SecCode, SecStaticCode,
        };
        use std::{
            io::Write,
            process::{Command, Stdio},
        };

        let unavailable = KeyringUnavailable;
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
            writeln!(pipe, "{proof}\n{action}\n{name}")
                .and_then(|_| pipe.write_all(bytes))
                .is_ok()
        });
        let output = child.wait_with_output().map_err(|_| unavailable)?;
        match (sent, output.status.code(), action) {
            (true, Some(0), "get") => Ok(Some(output.stdout)),
            (true, Some(2), "get") | (true, Some(0), "set") => Ok(None),
            _ => Err(unavailable),
        }
    }
}

#[cfg(target_os = "macos")]
impl Keyring for ReleaseKeychain {
    fn get(&self, name: &str) -> Result<Option<Vec<u8>>, KeyringUnavailable> {
        self.request("get", name, &[])
    }

    fn set(&self, name: &str, secret: &[u8]) -> Result<(), KeyringUnavailable> {
        self.request("set", name, secret).map(drop)
    }
}

#[cfg(windows)]
impl OsKeyring {
    fn entry(name: &str) -> Result<keyring::Entry, KeyringUnavailable> {
        keyring::Entry::new(SERVICE, name).map_err(|_| KeyringUnavailable)
    }
}

#[cfg(windows)]
impl Keyring for OsKeyring {
    fn get(&self, name: &str) -> Result<Option<Vec<u8>>, KeyringUnavailable> {
        match Self::entry(name)?.get_secret() {
            Ok(secret) => Ok(Some(secret)),
            Err(keyring::Error::NoEntry) => Ok(None),
            Err(_) => Err(KeyringUnavailable),
        }
    }

    fn set(&self, name: &str, secret: &[u8]) -> Result<(), KeyringUnavailable> {
        Self::entry(name)?
            .set_secret(secret)
            .map_err(|_| KeyringUnavailable)
    }
}

#[cfg(target_os = "linux")]
impl OsKeyring {
    // Read back the persistent Secret Service entry itself. The keyutils cache
    // can outlive a locked, removed or failed persistent entry.
    fn with_item<T>(
        name: &str,
        apply: impl FnOnce(
            &dbus_secret_service::Collection<'_>,
            Option<&dbus_secret_service::Item<'_>>,
            HashMap<&str, &str>,
        ) -> Result<T, dbus_secret_service::Error>,
    ) -> Result<T, KeyringUnavailable> {
        use dbus_secret_service::{EncryptionType, SecretService};
        let unavailable = |_| KeyringUnavailable;
        let service = SecretService::connect_with_max_prompt_timeout(EncryptionType::Dh, 0)
            .map_err(unavailable)?;
        let attributes = HashMap::from([
            ("service", SERVICE),
            ("username", name),
            ("target", "default"),
        ]);
        let collection = service.get_default_collection().map_err(unavailable)?;
        if collection.is_locked().map_err(unavailable)? {
            return Err(KeyringUnavailable);
        }
        let items = service
            .search_items(attributes.clone())
            .map_err(unavailable)?;
        match (&items.locked[..], &items.unlocked[..]) {
            ([], [] | [_]) => {
                apply(&collection, items.unlocked.first(), attributes).map_err(unavailable)
            }
            _ => Err(KeyringUnavailable),
        }
    }
}

#[cfg(target_os = "linux")]
impl Keyring for OsKeyring {
    fn get(&self, name: &str) -> Result<Option<Vec<u8>>, KeyringUnavailable> {
        Self::with_item(name, |_, item, _| {
            item.map(|item| item.get_secret()).transpose()
        })
    }

    fn set(&self, name: &str, secret: &[u8]) -> Result<(), KeyringUnavailable> {
        Self::with_item(name, |collection, item, attributes| {
            let mime = "application/octet-stream";
            if let Some(item) = item {
                return item.set_secret(secret, mime);
            }
            collection.create_item("Axial Microsoft sign-in", attributes, secret, false, mime)?;
            Ok(())
        })
    }
}

#[cfg(target_os = "macos")]
impl OsKeyring {
    fn noninteractive() -> Result<(), KeyringUnavailable> {
        // SecItem's file-based shim shares the process-wide interaction policy.
        // Never restore it between concurrent operations.
        use std::sync::OnceLock;
        static POLICY: OnceLock<Result<(), KeyringUnavailable>> = OnceLock::new();
        *POLICY.get_or_init(|| {
            let status = unsafe {
                security_framework_sys::keychain::SecKeychainSetUserInteractionAllowed(0)
            };
            if status == 0 {
                Ok(())
            } else {
                Err(KeyringUnavailable)
            }
        })
    }

    fn entry(
        name: &str,
    ) -> Result<
        (
            security_framework::item::ItemSearchOptions,
            security_framework::os::macos::keychain::SecKeychain,
        ),
        KeyringUnavailable,
    > {
        use security_framework::{
            item::{ItemClass, ItemSearchOptions},
            os::macos::keychain::{SecKeychain, SecPreferencesDomain},
        };

        Self::noninteractive()?;
        let keychain = SecKeychain::default_for_domain(SecPreferencesDomain::User)
            .map_err(|_| KeyringUnavailable)?;
        let mut query = ItemSearchOptions::new();
        query
            .class(ItemClass::generic_password())
            .service(SERVICE)
            .account(name)
            .keychains(std::slice::from_ref(&keychain));
        Ok((query, keychain))
    }
}

#[cfg(target_os = "macos")]
impl Keyring for OsKeyring {
    fn get(&self, name: &str) -> Result<Option<Vec<u8>>, KeyringUnavailable> {
        use security_framework::item::SearchResult;
        use security_framework_sys::base::errSecItemNotFound;

        let (mut query, _) = Self::entry(name)?;
        match query.load_data(true).limit(1).search() {
            Ok(mut results) if results.len() == 1 => match results.pop() {
                Some(SearchResult::Data(bytes)) => Ok(Some(bytes)),
                _ => Err(KeyringUnavailable),
            },
            Err(error) if error.code() == errSecItemNotFound => Ok(None),
            _ => Err(KeyringUnavailable),
        }
    }

    fn set(&self, name: &str, bytes: &[u8]) -> Result<(), KeyringUnavailable> {
        use core_foundation::data::CFData;
        use security_framework::item::{
            ItemAddOptions, ItemAddValue, ItemClass, ItemUpdateOptions, ItemUpdateValue, Location,
            update_item,
        };
        use security_framework_sys::base::errSecDuplicateItem;

        let (query, keychain) = Self::entry(name)?;
        let data = CFData::from_buffer(bytes);
        let mut item = ItemAddOptions::new(ItemAddValue::Data {
            class: ItemClass::generic_password(),
            data: data.clone(),
        });
        item.set_service(SERVICE)
            .set_account_name(name)
            .set_location(Location::FileKeychain(keychain));
        match item.add() {
            Ok(()) => Ok(()),
            Err(error) if error.code() == errSecDuplicateItem => {
                let mut update = ItemUpdateOptions::new();
                update.set_value(ItemUpdateValue::Data(data));
                update_item(&query, &update).map_err(|_| KeyringUnavailable)
            }
            Err(_) => Err(KeyringUnavailable),
        }
    }
}

#[cfg(any(test, feature = "test-support"))]
#[derive(Default)]
pub(super) struct MemoryKeyring(pub(super) std::sync::Mutex<Memory>);

#[cfg(any(test, feature = "test-support"))]
#[derive(Default)]
pub(super) struct Memory {
    pub(super) entries: std::collections::HashMap<String, Vec<u8>>,
    pub(super) locked: bool,
    /// Answers like a keyring that took the secret, and has not.
    pub(super) forgetful: bool,
}

#[cfg(any(test, feature = "test-support"))]
impl Keyring for MemoryKeyring {
    fn get(&self, name: &str) -> Result<Option<Vec<u8>>, KeyringUnavailable> {
        let memory = self.0.lock().unwrap();
        if memory.locked {
            return Err(KeyringUnavailable);
        }
        Ok(memory.entries.get(name).cloned())
    }

    fn set(&self, name: &str, secret: &[u8]) -> Result<(), KeyringUnavailable> {
        let mut memory = self.0.lock().unwrap();
        if memory.locked {
            return Err(KeyringUnavailable);
        }
        if !memory.forgetful {
            memory.entries.insert(name.into(), secret.into());
        }
        Ok(())
    }
}

#[cfg(all(test, target_os = "macos"))]
mod tests {
    use super::*;

    #[test]
    fn the_macos_keychain_never_opens_a_dialog() {
        // Look at the policy of the process without opening a keychain.
        OsKeyring::noninteractive().unwrap();
        let mut allowed = 1;
        let status = unsafe {
            security_framework_sys::keychain::SecKeychainGetUserInteractionAllowed(&mut allowed)
        };
        assert_eq!((status, allowed), (0, 0));
    }
}
