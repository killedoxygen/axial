//! What a Microsoft sign-in leaves behind. It lies sealed beside its account in
//! the profile's records. Only the key that opens it is in the system's keyring.

use std::{
    fmt,
    sync::{Arc, Mutex},
};

use ring::{
    aead::{AES_256_GCM, Aad, LessSafeKey, NONCE_LEN, Nonce, UnboundKey},
    rand::{SecureRandom, SystemRandom},
};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use super::{
    keyring::{self, Keyring, KeyringUnavailable},
    model::AccountId,
};

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SignIn {
    /// Renews the sign-in once the game token has run out.
    pub(super) refresh_token: Option<String>,
    pub(super) game_token: String,
    pub(super) game_expires_at: u64,
}

impl SignIn {
    pub(crate) fn game_token(&self) -> &str {
        &self.game_token
    }

    pub(crate) fn game_expires_at(&self) -> u64 {
        self.game_expires_at
    }

    /// A game that starts now still gets in with it.
    pub(super) fn playable(&self, now: u64) -> bool {
        self.game_expires_at.saturating_sub(now) > 30
    }
}

impl fmt::Debug for SignIn {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("SignIn([redacted])")
    }
}

type Key = [u8; 32];

/// Closes and opens the sign-ins of one profile.
#[derive(Clone)]
pub struct Seal {
    profile: Uuid,
    keyring: Arc<dyn Keyring>,
    /// The keyring gave or took this key since Axial started.
    known: Arc<Mutex<Option<Key>>>,
}

impl Seal {
    /// Does not touch the keyring yet.
    pub fn new(profile: Uuid) -> Self {
        Self::with(profile, keyring::system())
    }

    #[cfg(any(test, feature = "test-support"))]
    pub fn in_memory() -> Self {
        Self::with(Uuid::new_v4(), Arc::new(keyring::MemoryKeyring::default()))
    }

    pub(super) fn with(profile: Uuid, keyring: Arc<dyn Keyring>) -> Self {
        Self {
            profile,
            keyring,
            known: Arc::default(),
        }
    }

    /// `None` when the key is gone or doesn't fit. The player signs in again then.
    pub(super) async fn open(
        &self,
        account: &AccountId,
        mut sealed: Vec<u8>,
    ) -> Result<Option<SignIn>, KeyringUnavailable> {
        let Some(key) = self.run(Self::key).await? else {
            return Ok(None);
        };
        let Some((nonce, secret)) = sealed.split_at_mut_checked(NONCE_LEN) else {
            return Ok(None);
        };
        let nonce = Nonce::try_assume_unique_for_key(nonce).expect("split at its length");
        let opened = cipher(&key).open_in_place(nonce, self.owner(account), secret);
        Ok(opened
            .ok()
            .and_then(|plain| serde_json::from_slice(plain).ok()))
    }

    /// The keyring has the key before anything is sealed with it.
    pub(super) async fn close(
        &self,
        account: &AccountId,
        sign_in: &SignIn,
    ) -> Result<Vec<u8>, KeyringUnavailable> {
        let key = self.run(Self::stored_key).await?;
        let nonce: [u8; NONCE_LEN] = random();
        let mut secret = serde_json::to_vec(sign_in).expect("a sign-in is plain text");
        cipher(&key)
            .seal_in_place_append_tag(
                Nonce::assume_unique_for_key(nonce),
                self.owner(account),
                &mut secret,
            )
            .expect("a sign-in is far below the limit of the cipher");
        Ok([nonce.as_slice(), &secret].concat())
    }

    /// Nobody can move a sign-in to another account or profile.
    fn owner(&self, account: &AccountId) -> Aad<Vec<u8>> {
        Aad::from([self.profile.as_bytes(), account.as_str().as_bytes()].concat())
    }

    fn key(&self) -> Result<Option<Key>, KeyringUnavailable> {
        let mut known = self.known.lock().unwrap_or_else(|lock| lock.into_inner());
        if known.is_none() {
            *known = self.read()?;
        }
        Ok(*known)
    }

    fn stored_key(&self) -> Result<Key, KeyringUnavailable> {
        let mut known = self.known.lock().unwrap_or_else(|lock| lock.into_inner());
        let key = match (self.read(), *known) {
            (Ok(Some(key)), _) | (Err(_), Some(key)) => key,
            (Err(error), None) => return Err(error),
            (Ok(None), known) => {
                let key = known.unwrap_or_else(random);
                // Some keyrings write and still report a failure, or the other
                // way round. Only reading it back counts.
                let _ = self.keyring.set(&self.entry(), &key);
                if self.read()? != Some(key) {
                    return Err(KeyringUnavailable);
                }
                key
            }
        };
        *known = Some(key);
        Ok(key)
    }

    fn read(&self) -> Result<Option<Key>, KeyringUnavailable> {
        let entry = self.keyring.get(&self.entry())?;
        Ok(entry.and_then(|key| key.try_into().ok()))
    }

    fn entry(&self) -> String {
        format!("{}:sign-in-key", self.profile)
    }

    /// A keyring can take its time to answer.
    async fn run<T: Send + 'static>(
        &self,
        ask: impl FnOnce(&Self) -> Result<T, KeyringUnavailable> + Send + 'static,
    ) -> Result<T, KeyringUnavailable> {
        let seal = self.clone();
        tokio::task::spawn_blocking(move || ask(&seal))
            .await
            .unwrap_or(Err(KeyringUnavailable))
    }
}

fn cipher(key: &Key) -> LessSafeKey {
    LessSafeKey::new(UnboundKey::new(&AES_256_GCM, key).expect("the length of its key"))
}

pub(super) fn random<const N: usize>() -> [u8; N] {
    let mut bytes = [0; N];
    SystemRandom::new()
        .fill(&mut bytes)
        .expect("the system gives random bytes");
    bytes
}

#[cfg(test)]
mod tests {
    use super::{super::keyring::MemoryKeyring, *};

    fn account(id: &str) -> AccountId {
        AccountId::parse(id).unwrap()
    }

    fn first() -> AccountId {
        account("12345678-1234-4234-8234-123456789abc")
    }

    fn sign_in() -> SignIn {
        SignIn {
            refresh_token: Some("private-refresh".into()),
            game_token: "private-game".into(),
            game_expires_at: 7,
        }
    }

    #[tokio::test]
    async fn a_sealed_sign_in_opens_only_for_its_account_and_unchanged() {
        let seal = Seal::in_memory();
        let sealed = seal.close(&first(), &sign_in()).await.unwrap();
        assert_ne!(sealed, seal.close(&first(), &sign_in()).await.unwrap());
        assert!(!sealed.windows(8).any(|part| part == b"private-"));
        assert!(!format!("{:?}", sign_in()).contains("private-"));
        assert_eq!(
            seal.open(&first(), sealed.clone()).await.unwrap(),
            Some(sign_in())
        );

        let other = account("22345678-1234-4234-8234-123456789abc");
        assert_eq!(seal.open(&other, sealed.clone()).await.unwrap(), None);
        let elsewhere = Seal {
            profile: Uuid::new_v4(),
            ..seal.clone()
        };
        assert_eq!(elsewhere.open(&first(), sealed.clone()).await, Ok(None));
        for place in 0..sealed.len() {
            let mut changed = sealed.clone();
            changed[place] ^= 1;
            assert_eq!(seal.open(&first(), changed).await.unwrap(), None);
        }
        assert_eq!(seal.open(&first(), vec![0; 3]).await.unwrap(), None);
    }

    #[tokio::test]
    async fn a_locked_keyring_is_not_a_missing_key() {
        let keyring = Arc::new(MemoryKeyring::default());
        let profile = Uuid::new_v4();
        let started = || Seal::with(profile, keyring.clone());
        let sealed = started().close(&first(), &sign_in()).await.unwrap();
        let key = keyring.0.lock().unwrap().entries.clone();

        // Nothing replaces the key while the keyring doesn't answer.
        keyring.0.lock().unwrap().locked = true;
        assert!(started().open(&first(), sealed.clone()).await.is_err());
        assert!(started().close(&first(), &sign_in()).await.is_err());
        keyring.0.lock().unwrap().locked = false;
        assert_eq!(keyring.0.lock().unwrap().entries, key);
        let seal = started();
        assert!(seal.open(&first(), sealed.clone()).await.unwrap().is_some());

        // The running Axial knows its key and can still keep a renewed sign-in.
        keyring.0.lock().unwrap().locked = true;
        assert!(seal.open(&first(), sealed.clone()).await.unwrap().is_some());
        seal.close(&first(), &sign_in()).await.unwrap();
        keyring.0.lock().unwrap().locked = false;
        keyring.0.lock().unwrap().entries.clear();
        seal.close(&first(), &sign_in()).await.unwrap();
        assert_eq!(keyring.0.lock().unwrap().entries, key);

        // Reading never makes a new key. Signing in again does.
        keyring.0.lock().unwrap().entries.clear();
        let seal = started();
        assert_eq!(seal.open(&first(), sealed.clone()).await.unwrap(), None);
        assert!(keyring.0.lock().unwrap().entries.is_empty());
        let again = seal.close(&first(), &sign_in()).await.unwrap();
        assert!(seal.open(&first(), again).await.unwrap().is_some());
        assert_eq!(seal.open(&first(), sealed).await.unwrap(), None);
    }

    #[tokio::test]
    async fn nothing_is_sealed_with_a_key_that_the_keyring_did_not_keep() {
        let keyring = Arc::new(MemoryKeyring::default());
        keyring.0.lock().unwrap().forgetful = true;
        let seal = Seal::with(Uuid::new_v4(), keyring);
        assert!(seal.close(&first(), &sign_in()).await.is_err());
        assert_eq!(seal.open(&first(), vec![0; 64]).await.unwrap(), None);
    }
}
