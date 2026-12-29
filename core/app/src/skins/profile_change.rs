//! What an account wears: its saved skins, and every change at Minecraft.

use std::{
    collections::HashMap,
    sync::{Arc, Mutex},
};

use serde::Serialize;
use tokio::sync::watch;

use crate::{
    accounts::{
        directory::AccountDirectory,
        microsoft::{MinecraftCape, MinecraftProfile},
        model::{Account, AccountError, AccountId},
        session::{AuthError, AuthService},
    },
    library::GenerationPin,
    media::{SkinVariant, texture_key},
    storage::MetadataStore,
    tasks::{SpawnError, TaskOwner},
};

use super::{
    delivery::{
        ProfileProvider, TextureDelivery, active_cape, current_skin, profile_texture,
        provider_error,
    },
    library::{
        ReplaceSkinOptions, SaveSkinOptions, SavedSkinDeleteResult, SavedSkinLibrary,
        SavedSkinRecord, SkinLibraryError, UpdateSavedSkinRequest, default_profile_skin_name,
        default_username_skin_name,
    },
    lookup::{ProfileLookup, ProfileMediaError},
    pending::{PendingSkinStatus, Turn, left_behind},
    store::{Chosen, Worn},
};

#[derive(Debug, PartialEq, Eq, thiserror::Error)]
pub enum SkinError {
    #[error(transparent)]
    Library(#[from] SkinLibraryError),
    #[error(transparent)]
    Profile(#[from] ProfileMediaError),
}

/// The wardrobe of the selected account: the saved skins and its queued change, if any.
#[derive(Clone, Debug, Serialize, ts_rs::TS)]
pub struct SavedSkinsResponse {
    /// The selected account.
    pub account_id: Option<AccountId>,
    pub skins: Vec<SavedSkinRecord>,
    pub pending: Option<PendingSkinStatus>,
}

/// Constructed once per isolated application profile. The root pin and task
/// owner outlive a disconnected HTTP waiter and all accepted provider effects.
pub struct ProfileMedia {
    pub library: SavedSkinLibrary,
    pub delivery: TextureDelivery,
    pub(super) accounts: Arc<AccountDirectory>,
    auth: Arc<AuthService>,
    provider: ProfileProvider,
    pub(super) turns: Mutex<HashMap<AccountId, Turn>>,
    /// One change at Minecraft at a time.
    pub(super) gate: tokio::sync::Mutex<()>,
    pub(super) tasks: TaskOwner,
    root: GenerationPin,
    pub(super) changed: watch::Sender<()>,
}

impl ProfileMedia {
    pub fn new(
        metadata: Arc<MetadataStore>,
        accounts: Arc<AccountDirectory>,
        auth: Arc<AuthService>,
        tasks: TaskOwner,
        root: GenerationPin,
    ) -> Result<Arc<Self>, SkinError> {
        Self::with_clients(
            SavedSkinLibrary::new(metadata),
            accounts,
            auth,
            tasks,
            root,
            TextureDelivery::new(ProfileLookup::new()?),
            ProfileProvider::new()?,
        )
    }

    fn with_clients(
        library: SavedSkinLibrary,
        accounts: Arc<AccountDirectory>,
        auth: Arc<AuthService>,
        tasks: TaskOwner,
        root: GenerationPin,
        delivery: TextureDelivery,
        provider: ProfileProvider,
    ) -> Result<Arc<Self>, SkinError> {
        let service = Arc::new(Self {
            turns: Mutex::new(left_behind(library.store.waiting()?)),
            library,
            accounts,
            auth,
            tasks,
            root,
            delivery,
            provider,
            gate: tokio::sync::Mutex::default(),
            changed: watch::Sender::new(()),
        });
        let sender = service.clone();
        service
            .tasks
            .try_spawn(service.root.clone(), move |cancel| {
                sender.send_chosen(cancel)
            })
            .map_err(refused)?;
        Ok(service)
    }

    /// Resolves when a saved skin or a waiting change is another one.
    pub fn changes(&self) -> watch::Receiver<()> {
        self.changed.subscribe()
    }

    /// The chosen account, if its Minecraft profile can be changed.
    fn selected_online(&self) -> Result<Account, ProfileMediaError> {
        let account = self.accounts.selected().map_err(account_error)?;
        online(account.ok_or(ProfileMediaError::AccountRequired)?)
    }

    pub(super) fn online(&self, account_id: &AccountId) -> Result<Account, ProfileMediaError> {
        online(self.accounts.get(account_id).map_err(account_error)?)
    }

    pub fn list(&self) -> Result<SavedSkinsResponse, SkinError> {
        let account_id = self
            .accounts
            .selected()
            .map_err(account_error)?
            .map(|account| account.id);
        let pending = match &account_id {
            Some(account_id) => self.pending(account_id)?,
            None => None,
        };
        Ok(SavedSkinsResponse {
            skins: self.library.store.list(account_id.as_ref())?,
            pending,
            account_id,
        })
    }

    pub async fn profile_file(&self, texture: Option<&str>) -> Result<Vec<u8>, ProfileMediaError> {
        if let Some(texture) = texture {
            return self.delivery.skin(texture).await;
        }
        let account = self.selected_online()?;
        self.delivery
            .skin(profile_texture(profile(&account)?)?)
            .await
    }

    pub async fn profile_file_for_identity(
        &self,
        texture: Option<&str>,
        profile_id: Option<&str>,
        skin_id: Option<&str>,
    ) -> Result<Vec<u8>, ProfileMediaError> {
        if profile_id.is_none() && skin_id.is_none() {
            return self.profile_file(texture).await;
        }
        let (Some(texture), Some(profile_id)) = (texture, profile_id) else {
            return Err(ProfileMediaError::InvalidTexture);
        };
        let account_id =
            AccountId::microsoft(profile_id).map_err(|_| ProfileMediaError::InvalidTexture)?;
        let account = self.accounts.get(&account_id).map_err(account_error)?;
        let requested = self.delivery.lookup.texture_url(texture)?;
        if !profile(&account)?.skins.iter().any(|skin| {
            skin_id.is_none_or(|id| skin.id == id)
                && self
                    .delivery
                    .lookup
                    .texture_url(&skin.url)
                    .is_ok_and(|url| url == requested)
        }) {
            return Err(ProfileMediaError::StaleIdentity);
        }
        self.delivery.skin(requested.as_str()).await
    }

    pub async fn cape_file(&self, id: &str) -> Result<Vec<u8>, ProfileMediaError> {
        let account = self.selected_online()?;
        self.delivery.cape(&owned_cape(&account, id)?.url).await
    }

    pub async fn save_upload(
        self: &Arc<Self>,
        bytes: &[u8],
        options: SaveSkinOptions,
        source: Option<&str>,
    ) -> Result<SavedSkinRecord, SkinError> {
        self.check_cape(options.cape_id.as_deref())?;
        let bytes = bytes.to_vec();
        let source = source.map(str::to_owned);
        self.mutate(move |service| async move {
            let library = &service.library;
            Ok(library.save_upload(&bytes, options, source.as_deref())?)
        })
        .await
    }

    pub async fn update_saved(
        self: &Arc<Self>,
        key: &str,
        update: UpdateSavedSkinRequest,
    ) -> Result<Option<SavedSkinRecord>, SkinError> {
        self.check_cape(update.cape_id.chosen())?;
        let key = key.to_owned();
        self.mutate(
            move |service| async move { Ok(service.library.update_metadata(&key, update)?) },
        )
        .await
    }

    pub async fn replace_saved(
        self: &Arc<Self>,
        key: &str,
        bytes: &[u8],
        options: ReplaceSkinOptions,
    ) -> Result<Option<SavedSkinRecord>, SkinError> {
        self.check_cape(options.cape_id.chosen())?;
        let key = key.to_owned();
        let bytes = bytes.to_vec();
        self.mutate(move |service| async move {
            Ok(service.library.replace_texture(&key, &bytes, options)?)
        })
        .await
    }

    /// Only a cape of the chosen account can go with a saved skin.
    fn check_cape(&self, id: Option<&str>) -> Result<(), ProfileMediaError> {
        let Some(id) = id else { return Ok(()) };
        owned_cape(&self.selected_online()?, id).map(drop)
    }

    /// Saves what this account wears.
    pub async fn save_profile(
        self: &Arc<Self>,
        account_id: &AccountId,
    ) -> Result<SavedSkinRecord, SkinError> {
        let account = self.online(account_id)?;
        self.mutate(move |service| async move {
            let profile = profile(&account)?;
            let bytes = service.delivery.skin(profile_texture(profile)?).await?;
            let library = &service.library;
            Ok(library.save_worn(&account.id, &bytes, profile_skin(profile))?)
        })
        .await
    }

    pub async fn save_username(
        self: &Arc<Self>,
        username: &str,
        name: Option<String>,
        variant: Option<SkinVariant>,
    ) -> Result<SavedSkinRecord, SkinError> {
        let username = username.to_owned();
        self.mutate(move |service| async move {
            service.save_username_inner(&username, name, variant).await
        })
        .await
    }

    async fn save_username_inner(
        &self,
        username: &str,
        name: Option<String>,
        variant: Option<SkinVariant>,
    ) -> Result<SavedSkinRecord, SkinError> {
        let profile = self.delivery.lookup.lookup(username).await?;
        let bytes = self.delivery.skin(&profile.texture_url).await?;
        Ok(self.library.save_from_username(
            &bytes,
            SaveSkinOptions {
                name: name.unwrap_or_else(|| default_username_skin_name(&profile.username)),
                variant: variant.or(Some(profile.variant)),
                cape_id: None,
            },
        )?)
    }

    pub async fn delete_saved(
        self: &Arc<Self>,
        key: &str,
    ) -> Result<SavedSkinDeleteResult, SkinError> {
        let key = key.to_owned();
        self.mutate(move |service| async move { Ok(service.library.delete_unapplied(&key)?) })
            .await
    }

    async fn mutate<T, F, Fut>(self: &Arc<Self>, apply: F) -> Result<T, SkinError>
    where
        T: Send + 'static,
        F: FnOnce(Arc<Self>) -> Fut + Send + 'static,
        Fut: std::future::Future<Output = Result<T, SkinError>> + Send + 'static,
    {
        let service = self.clone();
        self.root
            .revalidate()
            .map_err(|_| ProfileMediaError::ShuttingDown)?;
        self.tasks
            .try_spawn(self.root.clone(), move |_| async move {
                let outcome = apply(service.clone()).await;
                // The interface saves the worn skin after every change, so a save that failed is none.
                if outcome.is_ok() {
                    service.changed.send_replace(());
                }
                outcome
            })
            .map_err(refused)?
            .join()
            .await
            .map_err(|_| ProfileMediaError::SettlementFailed)?
    }

    /// Gives the account the skin it has chosen.
    pub(super) async fn apply(
        &self,
        account_id: &AccountId,
        chosen: &Chosen,
        found: bool,
    ) -> Result<(), ProfileMediaError> {
        self.online(account_id)?;
        let ready = self.auth.ready_sign_in(account_id).await;
        let (_, sign_in) = ready.map_err(auth_error)?;
        let token = sign_in.game_token();
        let profile = self
            .provider
            .sync(token, &account_id.minecraft_uuid())
            .await?;
        let key = &chosen.texture_key;
        let read =
            || Ok::<_, SkinLibraryError>((self.library.get(key)?, self.library.read_png(key)?));
        let (Some(skin), Some(png)) = read().map_err(|_| ProfileMediaError::SavedSkinMissing)?
        else {
            return Err(ProfileMediaError::Cancelled);
        };
        let picture = self.preserve(&profile).await?;
        let now = worn(&profile);
        let changed = found && now != chosen.before;
        // It was on its way when Axial ended. The cape comes after the skin.
        let arrived = picture.as_ref() == Some(key)
            && now.variant == skin.variant
            && (now.cape == skin.cape_id || now.cape == chosen.before.cape);
        if changed && !arrived {
            // Somebody chose another skin elsewhere, and that is the newer choice.
            self.library
                .store
                .unchoose(account_id, key)
                .map_err(|_| ProfileMediaError::Unavailable)?;
            self.commit(account_id, &profile, None)?;
            return Err(ProfileMediaError::Cancelled);
        }
        let mut capes = profile.capes.iter();
        if (skin.cape_id.as_ref()).is_some_and(|id| !capes.any(|cape| &cape.id == id)) {
            return Err(ProfileMediaError::MissingCape);
        }
        self.begin(account_id, key)?;
        let sent = async {
            let wearing = if changed {
                profile
            } else {
                let uploaded = self
                    .provider
                    .upload(token, skin.variant, png, &profile.id)
                    .await;
                self.after_change(token, account_id, uploaded).await?
            };
            let cape = skin.cape_id.as_deref();
            let caped = self.provider.cape(token, &wearing, cape).await;
            let caped = caped.map_err(|_| ProfileMediaError::PartialChange);
            self.after_change(token, account_id, caped).await
        };
        match sent.await {
            Ok(profile) => self.commit(account_id, &profile, Some(&skin)),
            Err(error) => Err(self.failed_change(account_id, token, error).await),
        }
    }

    /// Saves the skin that is about to be replaced and says which picture it is.
    async fn preserve(
        &self,
        profile: &MinecraftProfile,
    ) -> Result<Option<String>, ProfileMediaError> {
        let url = match profile_texture(profile) {
            Ok(url) => url,
            Err(ProfileMediaError::MissingSkin) => return Ok(None),
            Err(error) => return Err(error),
        };
        let bytes = self
            .delivery
            .skin(url)
            .await
            .map_err(|_| ProfileMediaError::PreservationFailed)?;
        let key = texture_key(&bytes);
        let saved = || {
            if self.library.get(&key)?.is_none() {
                self.library
                    .save_from_profile(&bytes, profile_skin(profile))?;
            }
            Ok::<_, SkinLibraryError>(())
        };
        saved().map_err(|_| ProfileMediaError::PreservationFailed)?;
        Ok(Some(key))
    }

    /// What the account wears after a change. Minecraft doesn't always say it.
    async fn after_change(
        &self,
        token: &str,
        account_id: &AccountId,
        answer: Result<Option<MinecraftProfile>, ProfileMediaError>,
    ) -> Result<MinecraftProfile, ProfileMediaError> {
        if let Some(profile) = answer? {
            return Ok(profile);
        }
        let uuid = account_id.minecraft_uuid();
        let asked = self.provider.sync(token, &uuid).await;
        asked.map_err(|_| ProfileMediaError::SettlementFailed)
    }

    fn commit(
        &self,
        account_id: &AccountId,
        profile: &MinecraftProfile,
        sent: Option<&SavedSkinRecord>,
    ) -> Result<(), ProfileMediaError> {
        self.accounts
            .set_profile(account_id, profile)
            .map_err(account_error)?;
        self.library
            .store
            .settle(account_id, &worn(profile), sent)
            .map_err(|_| ProfileMediaError::SettlementFailed)
    }

    /// Asks what Minecraft made of a change that can have ended halfway.
    async fn failed_change(
        &self,
        account_id: &AccountId,
        token: &str,
        error: ProfileMediaError,
    ) -> ProfileMediaError {
        if !matches!(
            error,
            ProfileMediaError::UncertainChange
                | ProfileMediaError::PartialChange
                | ProfileMediaError::SettlementFailed
        ) {
            return error;
        }
        let uuid = account_id.minecraft_uuid();
        let settled = match self.provider.sync(token, &uuid).await {
            Ok(profile) => self.commit(account_id, &profile, None),
            Err(_) => self
                .library
                .store
                .clear_worn(account_id)
                .map_err(|_| ProfileMediaError::SettlementFailed),
        };
        settled.err().unwrap_or(error)
    }

    pub async fn reset(
        self: &Arc<Self>,
        skin: bool,
        account_id: &AccountId,
    ) -> Result<(), SkinError> {
        self.online(account_id)?;
        let account_id = account_id.clone();
        self.mutate(move |service| async move {
            service.forget_choice(&account_id)?;
            let reset = service.reset_account(&account_id, skin).await;
            service.changed.send_replace(());
            Ok(reset?)
        })
        .await
    }

    async fn reset_account(
        &self,
        account_id: &AccountId,
        skin: bool,
    ) -> Result<(), ProfileMediaError> {
        let _one = self.gate.lock().await;
        let ready = self.auth.ready_sign_in(account_id).await;
        let (_, sign_in) = ready.map_err(auth_error)?;
        let token = sign_in.game_token();
        let profile = self
            .provider
            .sync(token, &account_id.minecraft_uuid())
            .await?;
        self.preserve(&profile).await?;
        let reset = if skin {
            self.provider.reset_skin(token, &profile.id).await
        } else {
            self.provider.cape(token, &profile, None).await
        };
        match self.after_change(token, account_id, reset).await {
            Ok(profile) => self.commit(account_id, &profile, None),
            Err(error) => Err(self.failed_change(account_id, token, error).await),
        }
    }
}

fn online(account: Account) -> Result<Account, ProfileMediaError> {
    profile(&account)?;
    if !account.owns_minecraft_java {
        return Err(ProfileMediaError::OwnershipMissing);
    }
    Ok(account)
}

fn profile(account: &Account) -> Result<&MinecraftProfile, ProfileMediaError> {
    let profile = account.profile.as_ref();
    profile.ok_or(ProfileMediaError::AccountRequired)
}

fn owned_cape<'a>(account: &'a Account, id: &str) -> Result<&'a MinecraftCape, ProfileMediaError> {
    let mut capes = profile(account)?.capes.iter();
    let cape = capes.find(|cape| cape.id == id);
    cape.ok_or(ProfileMediaError::MissingCape)
}

fn profile_variant(profile: &MinecraftProfile) -> SkinVariant {
    current_skin(profile).map_or(SkinVariant::Classic, |skin| {
        SkinVariant::from_provider(&skin.variant)
    })
}

/// The worn skin as the library saves it.
fn profile_skin(profile: &MinecraftProfile) -> SaveSkinOptions {
    SaveSkinOptions {
        name: default_profile_skin_name(&profile.name),
        variant: Some(profile_variant(profile)),
        cape_id: active_cape(profile).map(str::to_owned),
    }
}

fn worn(profile: &MinecraftProfile) -> Worn {
    Worn {
        url: profile_texture(profile).ok().map(str::to_owned),
        variant: profile_variant(profile),
        cape: active_cape(profile).map(str::to_owned),
    }
}

/// What the account wears as far as Axial knows.
pub(super) fn worn_by(account: &Account) -> Result<Worn, ProfileMediaError> {
    profile(account).map(worn)
}

fn account_error(error: AccountError) -> ProfileMediaError {
    match error {
        AccountError::NotFound => ProfileMediaError::StaleIdentity,
        _ => ProfileMediaError::Unavailable,
    }
}

fn refused(error: SpawnError) -> ProfileMediaError {
    match error {
        SpawnError::AtCapacity => ProfileMediaError::Busy,
        SpawnError::Closed => ProfileMediaError::ShuttingDown,
    }
}

fn auth_error(error: AuthError) -> ProfileMediaError {
    match error {
        AuthError::Account(error) => account_error(error),
        AuthError::SignInRequired => ProfileMediaError::AccountRequired,
        AuthError::Provider(error) => provider_error(error),
        AuthError::Keyring(_) | AuthError::Unavailable => ProfileMediaError::Unavailable,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    fn selected_texture(service: &ProfileMedia) -> Option<String> {
        let account = service.accounts.selected().unwrap()?;
        let worn = profile_texture(account.profile.as_ref()?);
        worn.ok().map(str::to_owned)
    }
    use crate::skins::{
        library::{DEFAULT_SKIN_SOURCE, LOCAL_UPLOAD_SOURCE},
        pending::PendingSkinPhase,
        store::MIGRATION,
        tests::{Reply, png, server},
    };
    use crate::{
        accounts::{
            microsoft::{MinecraftCape, MinecraftSkin},
            sign_in::Seal,
        },
        library::LibraryLifecycle,
    };
    use tokio::sync::oneshot;

    const PROFILE_ID: &str = "12345678123442348234123456789abc";
    const FIRST_URL: &str = "https://textures.minecraft.net/texture/1111111111111111111111111111111111111111111111111111111111111111";
    const SECOND_URL: &str = "https://textures.minecraft.net/texture/2222222222222222222222222222222222222222222222222222222222222222";

    async fn close(service: &Arc<ProfileMedia>) {
        let _ = service.flush_pending().await;
        let patience = Duration::from_secs(5);
        service.tasks.shutdown(patience).await.unwrap();
    }

    fn choose(service: &ProfileMedia, key: &str) {
        let account = service.accounts.selected().unwrap().unwrap();
        service.choose(key, &account.id).unwrap();
    }

    /// Which saved skin the account wears.
    fn marked(service: &ProfileMedia, account_id: &AccountId) -> Option<String> {
        let skins = service.library.store.list(Some(account_id)).unwrap();
        let mut worn = skins.into_iter().filter(|skin| skin.applied_at.is_some());
        let key = worn.next().map(|skin| skin.texture_key);
        assert!(worn.next().is_none());
        key
    }

    /// Axial ended before the chosen skin reached Minecraft, and starts again.
    async fn restarted(service: Arc<ProfileMedia>, base: &str) -> Arc<ProfileMedia> {
        let patience = Duration::from_secs(5);
        service.tasks.shutdown(patience).await.unwrap();
        ProfileMedia::with_clients(
            service.library.clone(),
            service.accounts.clone(),
            service.auth.clone(),
            TaskOwner::new(32),
            service.root.clone(),
            service.delivery.clone(),
            ProfileProvider::fixture(base),
        )
        .unwrap()
    }

    fn profile(url: Option<&str>, cape: bool) -> MinecraftProfile {
        MinecraftProfile {
            id: PROFILE_ID.into(),
            name: "PlayerOne".into(),
            skins: url
                .into_iter()
                .map(|url| MinecraftSkin {
                    id: "skin".into(),
                    state: "ACTIVE".into(),
                    url: url.into(),
                    variant: "CLASSIC".into(),
                })
                .collect(),
            capes: if cape {
                vec![MinecraftCape {
                    id: "cape-one".into(),
                    state: "ACTIVE".into(),
                    url: "https://textures.minecraft.net/texture/cccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccc".into(),
                }]
            } else {
                vec![]
            },
        }
    }

    async fn fixture(
        base: &str,
        initial: MinecraftProfile,
    ) -> (
        tempfile::TempDir,
        Arc<ProfileMedia>,
        AccountId,
        String,
        String,
    ) {
        assert!(crate::accounts::microsoft::validate_profile(&initial).is_ok());
        let directory = tempfile::tempdir().unwrap();
        let roots = LibraryLifecycle::open(&directory.path().canonicalize().unwrap()).unwrap();
        let root = roots.admit().unwrap();
        let metadata = Arc::new(MetadataStore::in_memory().unwrap());
        let accounts = Arc::new(AccountDirectory::new(metadata.clone()).unwrap());
        metadata.migrate(&[MIGRATION]).unwrap();
        let tasks = TaskOwner::new(32);
        let seal = Seal::in_memory();
        let auth = Arc::new(AuthService::new(accounts.clone(), seal, tasks.clone()));
        let account = auth.login_fixture(initial).await;
        let library = SavedSkinLibrary::new(metadata);
        let first = library
            .save_upload(
                &png(11),
                SaveSkinOptions {
                    name: "First".into(),
                    variant: Some(SkinVariant::Classic),
                    cape_id: None,
                },
                None,
            )
            .unwrap();
        let second = library
            .save_upload(
                &png(22),
                SaveSkinOptions {
                    name: "Second".into(),
                    variant: Some(SkinVariant::Classic),
                    cape_id: None,
                },
                None,
            )
            .unwrap();
        let delivery = TextureDelivery::new(ProfileLookup::new().unwrap());
        delivery.fixture_skin(FIRST_URL, &png(11)).await;
        delivery.fixture_skin(SECOND_URL, &png(22)).await;
        let service = ProfileMedia::with_clients(
            library,
            accounts,
            auth,
            tasks,
            root,
            delivery,
            ProfileProvider::fixture(base),
        )
        .unwrap();
        (
            directory,
            service,
            account.id,
            first.texture_key,
            second.texture_key,
        )
    }

    fn refused(status: u16) -> Reply {
        Reply {
            status,
            body: Vec::new(),
            resume: None,
        }
    }

    async fn sent(mut requests: tokio::sync::mpsc::UnboundedReceiver<String>) -> Vec<String> {
        let mut sent = Vec::new();
        while let Some(request) = requests.recv().await {
            sent.push(request.trim_end_matches(" HTTP/1.1").to_owned());
        }
        sent
    }

    #[tokio::test]
    async fn a_saved_skin_keeps_its_name_when_it_is_worn() {
        let (_directory, service, account, first, second) =
            fixture("http://127.0.0.1:9", profile(Some(FIRST_URL), true)).await;
        let before = service.library.get(&first).unwrap().unwrap();
        let untouched = service.library.get(&second).unwrap();
        let saved = service.save_profile(&account).await.unwrap();
        assert_eq!(saved.texture_key, first);
        assert_eq!((&saved.name, &saved.source), (&before.name, &before.source));
        assert_eq!(saved.cape_id.as_deref(), Some("cape-one"));
        assert_eq!(service.library.get(&second).unwrap(), untouched);
        assert_eq!(marked(&service, &account), Some(first.clone()));

        // A skin that still has to be sent also keeps the cape to send.
        let bare = UpdateSavedSkinRequest {
            cape_id: super::super::library::CapeUpdate::Clear,
            ..Default::default()
        };
        service.update_saved(&first, bare).await.unwrap();
        choose(&service, &first);
        assert_eq!(service.save_profile(&account).await.unwrap().cape_id, None);
        close(&service).await;
    }

    #[tokio::test]
    async fn a_saved_skin_keeps_its_name_and_cape_when_it_is_saved_again() {
        let (_directory, service, _, first, _) =
            fixture("http://127.0.0.1:9", profile(None, false)).await;
        let library = &service.library;
        let save = |png: &[u8], name: &str, source| {
            let name = name.into();
            let options = SaveSkinOptions {
                name,
                ..Default::default()
            };
            let saved = library.save_upload(png, options, source).unwrap();
            (saved.name, saved.source)
        };
        let caped = UpdateSavedSkinRequest {
            cape_id: super::super::library::CapeUpdate::Set("cape-one".into()),
            ..Default::default()
        };
        library.update_metadata(&first, caped).unwrap();
        let png = library.read_png(&first).unwrap().unwrap();
        let before = library.get(&first).unwrap().unwrap();
        let default = Some(DEFAULT_SKIN_SOURCE);
        for source in [None, default] {
            let saved = save(&png, "Again", source);
            assert_eq!(saved, (before.name.clone(), before.source.clone()));
            let after = library.get(&first).unwrap().unwrap();
            assert_eq!(after.cape_id.as_deref(), Some("cape-one"));
        }
        let alex = crate::skins::tests::png(33);
        assert_eq!(save(&alex, "Alex", default).0, "Alex");
        let own = ("Mine".to_owned(), LOCAL_UPLOAD_SOURCE.to_owned());
        assert_eq!(save(&alex, "Mine", None), own);
        close(&service).await;
    }

    #[tokio::test]
    async fn a_save_that_failed_is_no_change() {
        let (_directory, service, account, ..) =
            fixture("http://127.0.0.1:9", profile(None, false)).await;
        let changes = service.changes();
        assert!(service.save_profile(&account).await.is_err());
        assert!(!changes.has_changed().unwrap());
        close(&service).await;
    }

    #[tokio::test]
    async fn no_account_wardrobe_retains_saved_skins_and_allows_deletion() {
        let (_directory, service, account, first, _) =
            fixture("http://127.0.0.1:9", profile(Some(FIRST_URL), false)).await;
        service.save_profile(&account).await.unwrap();
        assert!(matches!(
            service.delete_saved(&first).await.unwrap(),
            SavedSkinDeleteResult::Applied
        ));
        service.auth.remove(account).await.unwrap();
        assert!(service.accounts.selected().unwrap().is_none());
        let public = service.list().unwrap();
        assert_eq!(public.skins.len(), 2);
        assert!(public.skins.iter().all(|skin| skin.applied_at.is_none()));
        assert!(public.pending.is_none());
        assert!(matches!(
            service.delete_saved(&first).await.unwrap(),
            SavedSkinDeleteResult::Deleted(record) if record.texture_key == first
        ));
        assert_eq!(service.list().unwrap().skins.len(), 1);
        close(&service).await;
    }

    #[tokio::test]
    async fn a_queued_skin_survives_the_renewal_of_the_sign_in() {
        let (base, _requests, server) = server(vec![
            Reply::json(profile(None, false)),
            Reply::json(profile(Some(FIRST_URL), false)),
            Reply::json(profile(Some(FIRST_URL), false)),
        ])
        .await;
        let (_directory, service, account, first, _) = fixture(&base, profile(None, false)).await;
        choose(&service, &first);
        service.auth.renewal_fixture(&account).await.unwrap();
        service.flush_account(&account).await.unwrap();
        assert_eq!(selected_texture(&service).as_deref(), Some(FIRST_URL));
        close(&service).await;
        server.await.unwrap();
    }

    #[tokio::test]
    async fn an_account_without_the_game_changes_no_skin() {
        let (_directory, service, account, first, _) =
            fixture("http://127.0.0.1:9", profile(None, false)).await;
        choose(&service, &first);
        service
            .auth
            .unowned_fixture(&service.accounts.get(&account).unwrap());
        let unowned = SkinError::Profile(ProfileMediaError::OwnershipMissing);
        assert_eq!(service.choose(&first, &account).unwrap_err(), unowned);
        assert_eq!(service.reset(true, &account).await.unwrap_err(), unowned);
        assert_eq!(service.reset(false, &account).await.unwrap_err(), unowned);
        assert_eq!(service.save_profile(&account).await.unwrap_err(), unowned);
        assert_eq!(service.flush_account(&account).await.unwrap_err(), unowned);
        assert_eq!(marked(&service, &account), None);
        close(&service).await;
    }

    #[tokio::test]
    async fn a_chosen_skin_is_sent_once_and_worn_by_its_account() {
        let (base, requests, server) = server(vec![
            Reply::json(profile(None, false)),
            Reply::json(profile(Some(FIRST_URL), false)),
            Reply::json(profile(Some(FIRST_URL), false)),
        ])
        .await;
        let (_directory, service, account, first, _) = fixture(&base, profile(None, false)).await;
        choose(&service, &first);
        let waiting = service.list().unwrap().pending.unwrap();
        assert_eq!(waiting.phase, PendingSkinPhase::Queued);
        assert_eq!(waiting.texture_key.as_ref(), Some(&first));
        service.flush_pending().await.unwrap();
        // The answer to the same request, when the first one got lost.
        service.flush(&first, &account).await.unwrap();
        assert!(service.list().unwrap().pending.is_none());
        assert_eq!(marked(&service, &account), Some(first));
        assert_eq!(selected_texture(&service).as_deref(), Some(FIRST_URL));
        close(&service).await;
        server.await.unwrap();
        assert_eq!(
            sent(requests).await,
            ["GET /profile", "POST /skins", "GET /profile"]
        );
    }

    #[tokio::test]
    async fn a_skin_without_its_cape_is_told_and_not_sent_again() {
        let (base, requests, server) = server(vec![
            Reply::json(profile(None, true)),
            Reply::json(profile(Some(FIRST_URL), true)),
            refused(503),
            Reply::json(profile(Some(FIRST_URL), true)),
        ])
        .await;
        let (_directory, service, account, first, _) = fixture(&base, profile(None, true)).await;
        choose(&service, &first);
        assert_eq!(
            service.flush_account(&account).await,
            Err(ProfileMediaError::PartialChange.into())
        );
        assert_eq!(selected_texture(&service).as_deref(), Some(FIRST_URL));
        assert_eq!(marked(&service, &account), None);
        let failed = service.list().unwrap().pending.unwrap();
        assert_eq!(failed.phase, PendingSkinPhase::Failed);
        assert!(failed.error.is_some());
        assert!(service.library.store.waiting().unwrap().is_empty());
        close(&service).await;
        server.await.unwrap();
        assert_eq!(
            sent(requests).await,
            [
                "GET /profile",
                "POST /skins",
                "DELETE /cape",
                "GET /profile"
            ]
        );
    }

    #[tokio::test]
    async fn an_unreachable_minecraft_keeps_the_choice() {
        let (base, _requests, server) = server(vec![
            refused(503),
            Reply::json(profile(None, false)),
            Reply::json(profile(Some(FIRST_URL), false)),
            Reply::json(profile(Some(FIRST_URL), false)),
        ])
        .await;
        let (_directory, service, account, first, _) = fixture(&base, profile(None, false)).await;
        choose(&service, &first);
        assert_eq!(
            service.flush(&first, &account).await,
            Err(ProfileMediaError::Unavailable.into())
        );
        let waiting = service.list().unwrap().pending.unwrap();
        assert_eq!(waiting.phase, PendingSkinPhase::Queued);
        assert!(waiting.error.is_some());
        service.flush(&first, &account).await.unwrap();
        assert_eq!(marked(&service, &account), Some(first));
        close(&service).await;
        server.await.unwrap();
    }

    #[tokio::test]
    async fn after_a_restart_only_an_older_choice_gives_way() {
        let bare = || profile(None, false);
        let other = || Reply::json(profile(Some(SECOND_URL), false));
        let arrived = || Reply::json(profile(Some(FIRST_URL), false));
        // What Minecraft answers after the restart, what Axial sends, and what is worn then.
        let cases = [
            (
                vec![Reply::json(bare()), arrived(), arrived()],
                vec!["GET /profile", "POST /skins", "GET /profile"],
                Some(FIRST_URL),
            ),
            // It had arrived when Axial ended.
            (
                vec![arrived(), arrived()],
                vec!["GET /profile", "GET /profile"],
                Some(FIRST_URL),
            ),
            // Somebody chose another one on minecraft.net.
            (vec![other()], vec!["GET /profile"], Some(SECOND_URL)),
        ];
        for (answers, requests, texture) in cases {
            let (base, sending, server) = server(answers).await;
            let (_directory, service, account, first, _) = fixture(&base, bare()).await;
            choose(&service, &first);
            let service = restarted(service, &base).await;
            let waiting = service.list().unwrap().pending.unwrap();
            assert_eq!(waiting.phase, PendingSkinPhase::Queued);
            assert_eq!(waiting.texture_key.as_ref(), Some(&first));
            let flushed = service.flush_account(&account).await;
            let worn = texture == Some(FIRST_URL);
            assert_eq!(flushed.is_ok(), worn);
            assert_eq!(marked(&service, &account), worn.then_some(first));
            assert_eq!(selected_texture(&service).as_deref(), texture);
            assert!(service.list().unwrap().pending.is_none());
            close(&service).await;
            server.await.unwrap();
            assert_eq!(sent(sending).await, requests);
        }
    }

    #[tokio::test]
    async fn after_a_restart_a_skin_that_arrived_still_gets_its_cape() {
        let (base, requests, server) = server(vec![
            Reply::json(profile(Some(FIRST_URL), true)),
            Reply::json(profile(Some(FIRST_URL), false)),
        ])
        .await;
        let (_directory, service, account, first, _) = fixture(&base, profile(None, true)).await;
        choose(&service, &first);
        let service = restarted(service, &base).await;
        service.flush_account(&account).await.unwrap();
        assert_eq!(marked(&service, &account), Some(first));
        close(&service).await;
        server.await.unwrap();
        assert_eq!(sent(requests).await, ["GET /profile", "DELETE /cape"]);
    }

    #[tokio::test]
    async fn a_choice_can_be_cancelled_until_minecraft_is_asked_to_change() {
        let (resume_first, paused) = oneshot::channel();
        let mut looked = Reply::json(profile(None, false));
        looked.resume = Some(paused);
        let (resume_second, paused) = oneshot::channel();
        let mut upload = Reply::json(profile(Some(FIRST_URL), false));
        upload.resume = Some(paused);
        let (base, mut requests, server) = server(vec![
            looked,
            Reply::json(profile(None, false)),
            upload,
            Reply::json(profile(Some(FIRST_URL), false)),
        ])
        .await;
        let (_directory, service, account, first, _) = fixture(&base, profile(None, false)).await;
        let flush = |service: &Arc<ProfileMedia>| {
            let (service, account) = (service.clone(), account.clone());
            tokio::spawn(async move { service.flush_account(&account).await })
        };
        choose(&service, &first);
        let cancelled = flush(&service);
        assert!(requests.recv().await.unwrap().starts_with("GET"));
        service.cancel(&first, &account).unwrap();
        resume_first.send(()).unwrap();
        assert!(cancelled.await.unwrap().is_err());
        assert!(service.list().unwrap().pending.is_none());

        choose(&service, &first);
        let sending = flush(&service);
        assert!(requests.recv().await.unwrap().starts_with("GET"));
        assert!(requests.recv().await.unwrap().starts_with("POST"));
        assert_eq!(
            service.cancel(&first, &account),
            Err(ProfileMediaError::Busy.into())
        );
        resume_second.send(()).unwrap();
        sending.await.unwrap().unwrap();
        assert_eq!(marked(&service, &account), Some(first));
        close(&service).await;
        server.await.unwrap();
    }

    #[tokio::test]
    async fn removal_while_provider_write_finishes_cannot_restore_profile_or_applied_marker() {
        let (resume, paused) = oneshot::channel();
        let mut upload = Reply::json(profile(Some(FIRST_URL), false));
        upload.resume = Some(paused);
        let (base, mut requests, server) = server(vec![
            Reply::json(profile(None, false)),
            upload,
            Reply::json(profile(Some(FIRST_URL), false)),
        ])
        .await;
        let (_directory, service, account, first, _) = fixture(&base, profile(None, false)).await;
        choose(&service, &first);
        let waiter = tokio::spawn({
            let (service, account) = (service.clone(), account.clone());
            async move { service.flush_account(&account).await }
        });
        assert!(requests.recv().await.unwrap().starts_with("GET"));
        assert!(requests.recv().await.unwrap().starts_with("POST"));
        service.auth.remove(account.clone()).await.unwrap();
        resume.send(()).unwrap();
        assert!(waiter.await.unwrap().is_err());
        assert!(service.accounts.get(&account).is_err());
        assert_eq!(marked(&service, &account), None);
        assert!(service.library.store.waiting().unwrap().is_empty());
        server.await.unwrap();
        close(&service).await;
    }

    #[tokio::test]
    async fn an_uncertain_change_can_be_applied_again() {
        let (base, _, server) = server(vec![
            Reply::json(profile(None, false)),
            Reply {
                body: b"not a profile".to_vec(),
                ..refused(200)
            },
            refused(503),
            Reply::json(profile(None, false)),
            Reply::json(profile(Some(FIRST_URL), false)),
            Reply::json(profile(Some(FIRST_URL), false)),
        ])
        .await;
        let (_directory, service, account, first, _) = fixture(&base, profile(None, false)).await;
        choose(&service, &first);
        assert_eq!(
            service.flush_account(&account).await,
            Err(ProfileMediaError::UncertainChange.into())
        );
        // The next explicit apply first reads what the provider really has.
        choose(&service, &first);
        service.flush_account(&account).await.unwrap();
        close(&service).await;
        assert!(matches!(
            service.delete_saved(&first).await,
            Err(SkinError::Profile(ProfileMediaError::ShuttingDown))
        ));
        server.await.unwrap();
    }

    #[tokio::test]
    async fn profile_texture_queries_validate_the_complete_identity_tuple() {
        let (_directory, service, _, _, _) =
            fixture("http://127.0.0.1:1", profile(Some(FIRST_URL), false)).await;
        assert!(
            service
                .profile_file_for_identity(Some(FIRST_URL), Some(PROFILE_ID), Some("skin"))
                .await
                .is_ok()
        );
        assert_eq!(
            service
                .profile_file_for_identity(Some(SECOND_URL), Some(PROFILE_ID), Some("skin"))
                .await,
            Err(ProfileMediaError::StaleIdentity)
        );
        assert_eq!(
            service
                .profile_file_for_identity(
                    Some(FIRST_URL),
                    Some("22345678123442348234123456789abc"),
                    Some("skin")
                )
                .await,
            Err(ProfileMediaError::StaleIdentity)
        );
        assert_eq!(
            service
                .profile_file_for_identity(Some(FIRST_URL), None, Some("skin"))
                .await,
            Err(ProfileMediaError::InvalidTexture)
        );
        service.accounts.add_offline("Steve").unwrap();
        assert!(
            service
                .profile_file_for_identity(Some(FIRST_URL), Some(PROFILE_ID), None)
                .await
                .is_ok()
        );
        close(&service).await;
        assert!(matches!(
            service
                .save_upload(
                    &png(33),
                    SaveSkinOptions {
                        name: "Blocked".into(),
                        ..Default::default()
                    },
                    None
                )
                .await,
            Err(SkinError::Profile(ProfileMediaError::ShuttingDown))
        ));
    }

    #[tokio::test]
    async fn a_waiting_skin_change_ends_with_the_app() {
        let (base, _requests, server) = server(Vec::new()).await;
        let (_directory, service, _, first, _) = fixture(&base, profile(None, false)).await;
        choose(&service, &first);
        let patience = Duration::from_secs(1);
        service.tasks.shutdown(patience).await.unwrap();
        server.await.unwrap();
    }

    #[tokio::test]
    async fn a_newer_choice_survives_the_end_of_the_older_one() {
        let (resume, paused) = oneshot::channel();
        let mut upload = Reply::json(profile(Some(FIRST_URL), false));
        upload.resume = Some(paused);
        let (base, mut requests, server) = server(vec![
            Reply::json(profile(None, false)),
            upload,
            Reply::json(profile(Some(FIRST_URL), false)),
            Reply::json(profile(Some(FIRST_URL), false)),
            Reply::json(profile(Some(SECOND_URL), false)),
            Reply::json(profile(Some(SECOND_URL), false)),
        ])
        .await;
        let (_directory, service, account, first, second) =
            fixture(&base, profile(None, false)).await;
        choose(&service, &first);
        let waiter = tokio::spawn({
            let service = service.clone();
            async move { service.flush_pending().await }
        });
        assert!(requests.recv().await.unwrap().starts_with("GET"));
        assert!(requests.recv().await.unwrap().starts_with("POST"));
        waiter.abort();
        choose(&service, &second);
        resume.send(()).unwrap();
        service.flush_account(&account).await.unwrap();
        assert_eq!(marked(&service, &account), Some(second));
        assert_eq!(selected_texture(&service).as_deref(), Some(SECOND_URL));
        close(&service).await;
        server.await.unwrap();
    }
}
