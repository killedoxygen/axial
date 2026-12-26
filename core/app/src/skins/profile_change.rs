//! Account-bound skin intent, accepted task ownership and provider settlement.

use std::{
    collections::{HashMap, HashSet},
    sync::{Arc, Mutex},
    time::Instant,
};

use serde::Serialize;
use tokio::sync::{oneshot, watch};

use crate::{
    accounts::{
        directory::AccountDirectory,
        microsoft::{MinecraftCape, MinecraftProfile},
        model::{Account, AccountError, AccountId},
        session::{AuthError, AuthService},
    },
    library::GenerationPin,
    media::{SkinVariant, texture_key},
    tasks::{CancellationToken, SpawnError, TaskOwner},
};

use super::{
    delivery::{ProfileProvider, TextureDelivery, active_cape, current_skin, profile_texture},
    library::{
        ReplaceSkinOptions, SaveSkinOptions, SavedSkinDeleteResult, SavedSkinLibrary,
        SavedSkinRecord, SkinLibraryError, UpdateSavedSkinRequest, default_profile_skin_name,
        default_username_skin_name,
    },
    lookup::{ProfileLookup, ProfileMediaError},
    pending::{PendingSkin, PendingSkinStatus, PendingSkins},
};

#[derive(Debug, thiserror::Error)]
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
    pub account_id: Option<String>,
    pub skins: Vec<SavedSkinRecord>,
    pub pending: Option<PendingSkinStatus>,
}

#[derive(Default)]
struct Admission {
    active: HashSet<u64>,
    gates: HashMap<String, Arc<tokio::sync::Mutex<()>>>,
}

/// Constructed once per isolated application profile. The root pin and task
/// owner outlive a disconnected HTTP waiter and all accepted provider effects.
pub struct ProfileMedia {
    pub library: Arc<SavedSkinLibrary>,
    pub delivery: TextureDelivery,
    accounts: Arc<AccountDirectory>,
    auth: Arc<AuthService>,
    provider: ProfileProvider,
    pending: Arc<PendingSkins>,
    tasks: TaskOwner,
    root: GenerationPin,
    admission: Mutex<Admission>,
    changed: watch::Sender<()>,
}

impl ProfileMedia {
    pub fn new(
        library: Arc<SavedSkinLibrary>,
        accounts: Arc<AccountDirectory>,
        auth: Arc<AuthService>,
        tasks: TaskOwner,
        root: GenerationPin,
    ) -> Result<Arc<Self>, SkinError> {
        Self::with_clients(
            library,
            accounts,
            auth,
            tasks,
            root,
            TextureDelivery::new(ProfileLookup::new()?),
            ProfileProvider::new()?,
        )
    }

    fn with_clients(
        library: Arc<SavedSkinLibrary>,
        accounts: Arc<AccountDirectory>,
        auth: Arc<AuthService>,
        tasks: TaskOwner,
        root: GenerationPin,
        delivery: TextureDelivery,
        provider: ProfileProvider,
    ) -> Result<Arc<Self>, SkinError> {
        let pending = Arc::new(PendingSkins::default());
        let observer = pending.clone();
        library.set_change_observer(Arc::new(move |change| observer.library_changed(change)))?;
        let service = Arc::new(Self {
            library,
            accounts,
            auth,
            tasks,
            root,
            delivery,
            provider,
            pending,
            admission: Mutex::new(Admission::default()),
            changed: watch::Sender::new(()),
        });
        let weak = Arc::downgrade(&service);
        service
            .auth
            .set_account_removed_observer(Arc::new(move |account_id| {
                if let Some(service) = weak.upgrade() {
                    service.account_removed(account_id);
                }
            }));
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

    fn online(&self, account_id: &AccountId) -> Result<Account, ProfileMediaError> {
        online(self.accounts.get(account_id).map_err(account_error)?)
    }

    pub fn list(&self) -> Result<SavedSkinsResponse, SkinError> {
        let Some(account) = self.accounts.selected().map_err(account_error)? else {
            // Historical application does not identify a currently equipped skin.
            let mut skins = self.library.list()?;
            for skin in &mut skins {
                skin.applied_at = None;
            }
            return Ok(SavedSkinsResponse {
                account_id: None,
                skins,
                pending: None,
            });
        };
        let id = account.id.as_str();
        Ok(SavedSkinsResponse {
            skins: self.library.list_for_account(id)?,
            pending: self.pending.status(id),
            account_id: Some(id.to_owned()),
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
        name: Option<String>,
        variant: Option<SkinVariant>,
        mark_current: bool,
        account_id: &AccountId,
    ) -> Result<SavedSkinRecord, SkinError> {
        let account = self.online(account_id)?;
        self.mutate(move |service| async move {
            let profile = profile(&account)?;
            let bytes = service.delivery.skin(profile_texture(profile)?).await?;
            let worn = profile_variant(profile);
            let options = SaveSkinOptions {
                name: name.unwrap_or_else(|| default_profile_skin_name(&profile.name)),
                variant: Some(variant.unwrap_or(worn)),
                cape_id: active_cape(profile).map(str::to_owned),
            };
            Ok(if mark_current && options.variant == Some(worn) {
                let id = account.id.as_str();
                service.library.save_current_profile(id, &bytes, options)?
            } else {
                service.library.save_from_profile(&bytes, options)?
            })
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

    /// Admission completes before returning. Dropping the caller only drops its
    /// waiter; the task owner retains this intent and its application root.
    pub fn queue(
        self: &Arc<Self>,
        key: &str,
        account_id: &AccountId,
    ) -> Result<PendingSkinStatus, SkinError> {
        self.online(account_id)?;
        let mut admission = self.admission.lock().expect("skin admission lock poisoned");
        self.root
            .revalidate()
            .map_err(|_| ProfileMediaError::ShuttingDown)?;
        let (send, receive) = oneshot::channel::<Option<PendingSkin>>();
        let service = self.clone();
        // Reserve bounded execution before changing the user's previous choice.
        let handle = self
            .tasks
            .try_observe(self.root.clone(), move |cancel| async move {
                if let Ok(Some(pending)) = receive.await {
                    service.run_scheduled(&pending, &cancel).await;
                    service.finished_worker(&pending);
                    service.changed.send_replace(());
                }
            })
            .map_err(refused)?;
        let pending = self
            .library
            .with_skin(key, |snapshot| {
                Ok(snapshot.map(|snapshot| {
                    self.pending.queue(
                        account_id.as_str(),
                        snapshot.record.texture_key,
                        snapshot.revision,
                    )
                }))
            })?
            .ok_or(ProfileMediaError::SavedSkinMissing)?;
        admission.active.insert(pending.generation);
        let status = self
            .pending
            .status(&pending.account_id)
            .expect("just queued skin");
        let _ = send.send(Some(pending));
        self.changed.send_replace(());
        drop(handle);
        Ok(status)
    }

    pub fn cancel(
        &self,
        account_id: &AccountId,
        generation: u64,
    ) -> Result<bool, ProfileMediaError> {
        let result = self
            .pending
            .cancel_generation(account_id.as_str(), generation);
        self.changed.send_replace(());
        result
    }

    /// Expedite only the intent accepted by this request. A later choice cannot
    /// be applied by an older request whose response is still in flight.
    pub async fn flush_generation(
        self: &Arc<Self>,
        account_id: &str,
        generation: u64,
    ) -> Result<(), ProfileMediaError> {
        if !self.pending.expedite_generation(account_id, generation) {
            return self
                .pending
                .outcome(account_id, generation)
                .unwrap_or(Err(ProfileMediaError::StaleIntent));
        }
        self.wait_for_generation(account_id, generation).await
    }

    pub async fn flush_account(
        self: &Arc<Self>,
        account_id: &str,
    ) -> Result<(), ProfileMediaError> {
        let Some(generation) = self.pending.expedite(account_id) else {
            return Ok(());
        };
        self.wait_for_generation(account_id, generation).await
    }

    async fn wait_for_generation(
        self: &Arc<Self>,
        account_id: &str,
        generation: u64,
    ) -> Result<(), ProfileMediaError> {
        {
            let mut admission = self.admission.lock().expect("skin admission lock poisoned");
            if !admission.active.contains(&generation) {
                if let Some(pending) = self.pending.queued(account_id) {
                    self.spawn_worker(pending, &mut admission)?;
                }
            }
        }
        self.changed.send_replace(());
        let mut changed = self.changed.subscribe();
        loop {
            if let Some(outcome) = self.pending.outcome(account_id, generation) {
                return outcome;
            }
            let _ = changed.changed().await;
        }
    }

    /// Applies the skins that still wait, before the app closes.
    pub async fn flush_pending(self: &Arc<Self>) -> Result<(), ProfileMediaError> {
        let mut failure = None;
        for (account, generation) in self.pending.active_intents() {
            if let Err(error) = self.flush_generation(&account, generation).await {
                failure.get_or_insert(error);
            }
        }
        failure.map_or(Ok(()), Err)
    }

    fn spawn_worker(
        self: &Arc<Self>,
        pending: PendingSkin,
        admission: &mut Admission,
    ) -> Result<(), ProfileMediaError> {
        let service = self.clone();
        let generation = pending.generation;
        type Work = std::pin::Pin<Box<dyn std::future::Future<Output = ()> + Send>>;
        let work = move |cancel: CancellationToken| -> Work {
            Box::pin(async move {
                service.run_scheduled(&pending, &cancel).await;
                service.finished_worker(&pending);
            })
        };
        self.tasks
            .try_observe(self.root.clone(), work)
            .map_err(refused)?;
        admission.active.insert(generation);
        Ok(())
    }

    fn finished_worker(self: &Arc<Self>, pending: &PendingSkin) {
        let mut admission = self.admission.lock().expect("skin admission lock poisoned");
        admission.active.remove(&pending.generation);
        if let Some(next) = self.pending.queued(&pending.account_id)
            && !admission.active.contains(&next.generation)
        {
            let _ = self.spawn_worker(next, &mut admission);
        }
        self.changed.send_replace(());
    }

    /// Composition calls this after the account owner's acknowledged removal.
    /// Revocation cancels local intent; it does not promise to undo a provider
    /// request that was already admitted.
    pub fn account_removed(&self, account_id: &str) {
        self.pending.invalidate_account(account_id);
        self.changed.send_replace(());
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
            .try_observe(self.root.clone(), move |_| async move {
                let outcome = apply(service.clone()).await;
                service.changed.send_replace(());
                outcome
            })
            .map_err(refused)?
            .join()
            .await
            .map_err(|_| ProfileMediaError::SettlementFailed)?
    }

    fn gate(&self, account: &str) -> Arc<tokio::sync::Mutex<()>> {
        self.admission
            .lock()
            .expect("skin admission lock poisoned")
            .gates
            .entry(account.to_owned())
            .or_default()
            .clone()
    }

    async fn run_scheduled(&self, scheduled: &PendingSkin, cancel: &CancellationToken) {
        let mut changed = self.changed.subscribe();
        while !cancel.is_cancelled() {
            let Some(due) = self
                .pending
                .due_generation(&scheduled.account_id, scheduled.generation)
            else {
                return;
            };
            if due > Instant::now() {
                tokio::select! {
                    _ = tokio::time::sleep_until(due.into()) => {}
                    _ = changed.changed() => {}
                    () = cancel.cancelled() => {}
                }
                continue;
            }
            let gate = self.gate(&scheduled.account_id);
            let _guard = gate.lock().await;
            let pending = match self
                .pending
                .claim(&scheduled.account_id, Some(scheduled.generation))
            {
                Ok(Some(pending)) => pending,
                _ => return,
            };
            self.changed.send_replace(());
            let outcome = self.apply(&pending).await;
            self.pending.finish(&pending, outcome);
            self.changed.send_replace(());
            // Only known pre-effect failures are put back in the queue. An
            // ambiguous or partial provider write is never automatically retried.
        }
    }

    async fn apply(&self, pending: &PendingSkin) -> Result<(), ProfileMediaError> {
        let account_id = AccountId::parse(&pending.account_id).map_err(account_error)?;
        let account = self.online(&account_id)?;
        let sign_in = self.auth.sign_in(&account.id).await.map_err(auth_error)?;
        let token = sign_in.game_token();
        let uuid = account.id.minecraft_uuid();
        let profile = self.provider.sync(token, &uuid).await?;
        let skin = self
            .library
            .get(&pending.texture_key)
            .map_err(|_| ProfileMediaError::SavedSkinMissing)?
            .filter(|skin| skin.revision == pending.skin_revision)
            .ok_or(ProfileMediaError::SavedSkinMissing)?;
        if skin
            .record
            .cape_id
            .as_ref()
            .is_some_and(|id| !profile.capes.iter().any(|cape| &cape.id == id))
        {
            return Err(ProfileMediaError::MissingCape);
        }
        let png = self
            .library
            .read_png(&pending.texture_key)
            .map_err(|_| ProfileMediaError::SavedSkinMissing)?
            .ok_or(ProfileMediaError::SavedSkinMissing)?;
        self.preserve(&profile).await?;
        self.library
            .with_skin(&pending.texture_key, |skin| {
                Ok(
                    if skin.is_none_or(|skin| skin.revision != pending.skin_revision) {
                        Err(ProfileMediaError::SavedSkinMissing)
                    } else {
                        self.pending.begin_effect(pending)
                    },
                )
            })
            .map_err(|_| ProfileMediaError::SavedSkinMissing)??;
        let uploaded = match self
            .provider
            .upload(token, skin.record.variant, png, &profile.id)
            .await
        {
            Ok(profile) => profile,
            Err(error) => return self.failed_effect(&account.id, token, error).await,
        };
        let uploaded = match uploaded {
            Some(profile) => profile,
            None => match self.provider.sync(token, &profile.id).await {
                Ok(profile) => profile,
                Err(_) => {
                    return self
                        .failed_effect(&account.id, token, ProfileMediaError::SettlementFailed)
                        .await;
                }
            },
        };
        // A superseding intent cannot stop a write already admitted, but it can
        // prevent this old intent from issuing a second, unnecessary cape write.
        if !self.pending.is_current(pending) {
            self.commit(&account.id, &uploaded, None).await?;
            return Err(ProfileMediaError::Cancelled);
        }
        if let Err(error) = self.pending.begin_effect(pending) {
            self.commit(&account.id, &uploaded, None).await?;
            return Err(error);
        }
        let final_profile = match self
            .provider
            .cape(token, &uploaded, skin.record.cape_id.as_deref())
            .await
        {
            Ok(Some(profile)) => profile,
            Ok(None) => match self.provider.sync(token, &profile.id).await {
                Ok(profile) => profile,
                Err(_) => {
                    return self
                        .failed_effect(&account.id, token, ProfileMediaError::SettlementFailed)
                        .await;
                }
            },
            Err(_) => {
                return self
                    .failed_effect(&account.id, token, ProfileMediaError::PartialChange)
                    .await;
            }
        };
        self.commit(&account.id, &final_profile, Some(pending))
            .await
    }

    /// Saves the skin that is about to be replaced.
    async fn preserve(&self, profile: &MinecraftProfile) -> Result<(), ProfileMediaError> {
        let url = match profile_texture(profile) {
            Ok(url) => url,
            Err(ProfileMediaError::MissingSkin) => return Ok(()),
            Err(error) => return Err(error),
        };
        let bytes = self
            .delivery
            .skin(url)
            .await
            .map_err(|_| ProfileMediaError::PreservationFailed)?;
        let saved = || {
            if self.library.get(&texture_key(&bytes))?.is_none() {
                self.library.save_from_profile(
                    &bytes,
                    SaveSkinOptions {
                        name: default_profile_skin_name(&profile.name),
                        variant: Some(profile_variant(profile)),
                        cape_id: active_cape(profile).map(str::to_owned),
                    },
                )?;
            }
            Ok::<_, SkinLibraryError>(())
        };
        saved().map_err(|_| ProfileMediaError::PreservationFailed)
    }

    async fn commit(
        &self,
        account_id: &AccountId,
        profile: &MinecraftProfile,
        pending: Option<&PendingSkin>,
    ) -> Result<(), ProfileMediaError> {
        self.accounts
            .set_profile(account_id, profile)
            .map_err(account_error)?;
        let id = account_id.as_str();
        let marked = || {
            self.library.clear_applied(id)?;
            if let Some(pending) = pending.filter(|pending| self.pending.is_current(pending))
                && !self.library.mark_applied_if_current(
                    id,
                    &pending.texture_key,
                    pending.skin_revision,
                )?
            {
                return Err(SkinLibraryError::Conflict);
            }
            Ok(())
        };
        marked().map_err(|_| ProfileMediaError::SettlementFailed)?;
        if pending.is_some_and(|pending| !self.pending.is_current(pending)) {
            return Err(ProfileMediaError::Cancelled);
        }
        Ok(())
    }

    async fn failed_effect(
        &self,
        account_id: &AccountId,
        token: &str,
        error: ProfileMediaError,
    ) -> Result<(), ProfileMediaError> {
        if matches!(
            error,
            ProfileMediaError::UncertainChange
                | ProfileMediaError::PartialChange
                | ProfileMediaError::SettlementFailed
        ) {
            let uuid = account_id.minecraft_uuid();
            if let Ok(profile) = self.provider.sync(token, &uuid).await {
                self.commit(account_id, &profile, None).await?;
            } else {
                self.library
                    .clear_applied(account_id.as_str())
                    .map_err(|_| ProfileMediaError::SettlementFailed)?;
            }
        }
        Err(error)
    }

    pub async fn reset(
        self: &Arc<Self>,
        skin: bool,
        account_id: &AccountId,
    ) -> Result<(), ProfileMediaError> {
        let account = self.online(account_id)?;
        let service = self.clone();
        let (send, receive) = oneshot::channel::<()>();
        let handle = self
            .tasks
            .try_observe(self.root.clone(), move |_| async move {
                receive.await.map_err(|_| ProfileMediaError::Cancelled)?;
                let outcome = service.reset_account(&account.id, skin).await;
                service.changed.send_replace(());
                outcome
            })
            .map_err(refused)?;
        self.pending.cancel_account(account_id.as_str())?;
        let _ = send.send(());
        self.changed.send_replace(());
        handle
            .join()
            .await
            .map_err(|_| ProfileMediaError::SettlementFailed)?
    }

    async fn reset_account(
        &self,
        account_id: &AccountId,
        skin: bool,
    ) -> Result<(), ProfileMediaError> {
        let gate = self.gate(account_id.as_str());
        let _guard = gate.lock().await;
        let sign_in = self.auth.sign_in(account_id).await.map_err(auth_error)?;
        let token = sign_in.game_token();
        let uuid = account_id.minecraft_uuid();
        let profile = self.provider.sync(token, &uuid).await?;
        self.preserve(&profile).await?;
        let changed = if skin {
            self.provider.reset_skin(token, &profile.id).await
        } else {
            self.provider.cape(token, &profile, None).await
        };
        let final_profile = match changed {
            Ok(Some(profile)) => profile,
            Ok(None) => match self.provider.sync(token, &profile.id).await {
                Ok(profile) => profile,
                Err(_) => {
                    let error = ProfileMediaError::SettlementFailed;
                    return self.failed_effect(account_id, token, error).await;
                }
            },
            Err(error) => return self.failed_effect(account_id, token, error).await,
        };
        self.commit(account_id, &final_profile, None).await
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
        _ => ProfileMediaError::Unavailable,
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
        store::{LIBRARY, SavedSkinStore, WORN},
        tests::{Reply, png, server},
    };
    use crate::{
        accounts::{
            microsoft::{MinecraftCape, MinecraftSkin},
            sign_in::Seal,
        },
        library::LibraryLifecycle,
        storage::MetadataStore,
    };

    const PROFILE_ID: &str = "12345678123442348234123456789abc";
    const FIRST_URL: &str = "https://textures.minecraft.net/texture/1111111111111111111111111111111111111111111111111111111111111111";
    const SECOND_URL: &str = "https://textures.minecraft.net/texture/2222222222222222222222222222222222222222222222222222222222222222";

    async fn close(service: &Arc<ProfileMedia>) {
        let _ = service.flush_pending().await;
        let patience = Duration::from_secs(5);
        service.tasks.shutdown(patience).await.unwrap();
    }

    fn queue(service: &Arc<ProfileMedia>, key: &str) {
        let account = service.accounts.selected().unwrap().unwrap();
        service.queue(key, &account.id).unwrap();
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
        metadata.migrate(&[LIBRARY, WORN]).unwrap();
        let tasks = TaskOwner::new(32);
        let seal = Seal::in_memory();
        let auth = Arc::new(AuthService::new(accounts.clone(), seal, tasks.clone()));
        let account = auth.login_fixture(initial).await;
        let library = Arc::new(SavedSkinLibrary::new(
            SavedSkinStore::new(metadata),
            root.clone(),
        ));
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

    #[tokio::test]
    async fn current_profile_save_publishes_its_texture_and_account_marker() {
        let (_directory, service, account, first, second) =
            fixture("http://127.0.0.1:9", profile(Some(FIRST_URL), false)).await;
        let png = service.library.read_png(&first).unwrap();
        let untouched = service.library.get(&second).unwrap();
        let saved = service
            .save_profile(None, Some(SkinVariant::Classic), true, &account)
            .await
            .unwrap();
        assert_eq!(saved.texture_key, first);
        assert_eq!(saved.variant, SkinVariant::Classic);
        assert_eq!(service.library.read_png(&first).unwrap(), png);
        assert_eq!(service.library.get(&second).unwrap(), untouched);
        let marked = service.library.list_for_account(account.as_str()).unwrap();
        assert!(
            marked
                .iter()
                .any(|skin| skin.texture_key == first && skin.applied_at.is_some())
        );
        assert!(
            marked
                .iter()
                .filter(|skin| skin.texture_key != first)
                .all(|skin| skin.applied_at.is_none())
        );
        close(&service).await;
    }

    #[tokio::test]
    async fn no_account_wardrobe_retains_saved_skins_and_allows_deletion() {
        let (_directory, service, account, first, _) =
            fixture("http://127.0.0.1:9", profile(None, false)).await;
        let saved = service.library.get(&first).unwrap().unwrap();
        assert!(
            service
                .library
                .mark_applied_if_current(account.as_str(), &first, saved.revision)
                .unwrap()
        );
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
        queue(&service, &first);
        service.auth.renewal_fixture(&account).await.unwrap();
        service.flush_account(account.as_str()).await.unwrap();
        assert_eq!(selected_texture(&service).as_deref(), Some(FIRST_URL));
        close(&service).await;
        server.await.unwrap();
    }

    #[tokio::test]
    async fn an_account_without_the_game_changes_no_skin() {
        let (_directory, service, account, first, _) =
            fixture("http://127.0.0.1:9", profile(None, false)).await;
        queue(&service, &first);
        service
            .auth
            .unowned_fixture(&service.accounts.get(&account).unwrap());
        let unowned = Err(ProfileMediaError::OwnershipMissing);
        assert!(matches!(
            service.queue(&first, &account),
            Err(SkinError::Profile(ProfileMediaError::OwnershipMissing))
        ));
        assert_eq!(service.reset(true, &account).await, unowned);
        assert_eq!(service.reset(false, &account).await, unowned);
        assert!(matches!(
            service.save_profile(None, None, false, &account).await,
            Err(SkinError::Profile(ProfileMediaError::OwnershipMissing))
        ));
        assert_eq!(service.flush_account(account.as_str()).await, unowned);
        let skins = service.list().unwrap().skins;
        assert!(skins.iter().all(|skin| skin.applied_at.is_none()));
        close(&service).await;
    }

    #[tokio::test]
    async fn accepted_apply_commits_the_profile_and_only_its_saved_skin() {
        let (base, mut requests, server) = server(vec![
            Reply::json(profile(None, false)),
            Reply::json(profile(Some(FIRST_URL), false)),
            Reply::json(profile(Some(FIRST_URL), false)),
        ])
        .await;
        let (_directory, service, account, first, second) =
            fixture(&base, profile(None, false)).await;
        queue(&service, &first);
        service.flush_pending().await.unwrap();
        let records = service.library.list_for_account(account.as_str()).unwrap();
        assert!(
            records
                .iter()
                .find(|record| record.texture_key == first)
                .unwrap()
                .applied_at
                .is_some()
        );
        assert!(
            records
                .iter()
                .find(|record| record.texture_key == second)
                .unwrap()
                .applied_at
                .is_none()
        );
        assert_eq!(service.list().unwrap().skins, records);
        assert_eq!(selected_texture(&service).as_deref(), Some(FIRST_URL));
        close(&service).await;
        server.await.unwrap();
        assert!(requests.recv().await.unwrap().starts_with("GET /profile "));
        assert!(requests.recv().await.unwrap().starts_with("POST /skins "));
        assert!(requests.recv().await.unwrap().starts_with("GET /profile "));
        assert!(requests.try_recv().is_err());
    }

    #[tokio::test]
    async fn partial_cape_failure_is_reconciled_and_never_reported_or_retried_as_success() {
        let (base, mut requests, server) = server(vec![
            Reply::json(profile(None, true)),
            Reply::json(profile(Some(FIRST_URL), true)),
            Reply {
                status: 503,
                body: Vec::new(),
                resume: None,
            },
            Reply::json(profile(Some(FIRST_URL), true)),
        ])
        .await;
        let (_directory, service, account, first, _) = fixture(&base, profile(None, true)).await;
        queue(&service, &first);
        assert_eq!(
            service.flush_account(account.as_str()).await,
            Err(ProfileMediaError::PartialChange)
        );
        assert_eq!(selected_texture(&service).as_deref(), Some(FIRST_URL));
        assert!(
            service
                .library
                .list_for_account(account.as_str())
                .unwrap()
                .iter()
                .all(|record| record.applied_at.is_none())
        );
        assert_eq!(
            service.pending.status(account.as_str()).unwrap().phase,
            crate::skins::pending::PendingSkinPhase::Failed
        );
        close(&service).await;
        server.await.unwrap();
        let mut sent = Vec::new();
        while let Ok(request) = requests.try_recv() {
            sent.push(request);
        }
        assert_eq!(
            sent.iter()
                .filter(|request| request.starts_with("POST"))
                .count(),
            1
        );
        assert_eq!(
            sent.iter()
                .filter(|request| request.starts_with("DELETE"))
                .count(),
            1
        );
    }

    #[tokio::test]
    async fn removal_while_provider_write_finishes_cannot_restore_profile_or_applied_marker() {
        let (resume, paused) = oneshot::channel();
        let mut upload = Reply::json(profile(Some(FIRST_URL), false));
        upload.resume = Some(paused);
        let (base, mut requests, server) =
            server(vec![Reply::json(profile(None, false)), upload]).await;
        let (_directory, service, account, first, _) = fixture(&base, profile(None, false)).await;
        queue(&service, &first);
        let waiter_service = service.clone();
        let waiting = account.clone();
        let waiter =
            tokio::spawn(async move { waiter_service.flush_account(waiting.as_str()).await });
        assert!(requests.recv().await.unwrap().starts_with("GET"));
        assert!(requests.recv().await.unwrap().starts_with("POST"));
        service.auth.remove(account.clone()).await.unwrap();
        resume.send(()).unwrap();
        assert!(waiter.await.unwrap().is_err());
        assert!(service.accounts.get(&account).is_err());
        assert!(
            service
                .library
                .list()
                .unwrap()
                .iter()
                .all(|record| record.applied_at.is_none())
        );
        server.await.unwrap();
    }

    #[tokio::test]
    async fn an_uncertain_change_can_be_applied_again() {
        let (base, _, server) = server(vec![
            Reply::json(profile(None, false)),
            Reply {
                status: 200,
                body: b"not a profile".to_vec(),
                resume: None,
            },
            Reply {
                status: 503,
                body: Vec::new(),
                resume: None,
            },
            Reply::json(profile(None, false)),
            Reply::json(profile(Some(FIRST_URL), false)),
            Reply::json(profile(Some(FIRST_URL), false)),
        ])
        .await;
        let (_directory, service, account, first, _) = fixture(&base, profile(None, false)).await;
        queue(&service, &first);
        assert_eq!(
            service.flush_account(account.as_str()).await,
            Err(ProfileMediaError::UncertainChange)
        );
        // The next explicit apply first reads what the provider really has.
        queue(&service, &first);
        service.flush_account(account.as_str()).await.unwrap();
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
    async fn a_waiting_skin_change_does_not_keep_the_app_open() {
        let (base, _requests, server) = server(Vec::new()).await;
        let (_directory, service, _, first, _) = fixture(&base, profile(None, false)).await;
        queue(&service, &first);
        service.tasks.try_close().unwrap();
        let patience = Duration::from_secs(1);
        service.tasks.shutdown(patience).await.unwrap();
        server.await.unwrap();
    }

    #[tokio::test]
    async fn newer_intent_survives_old_profile_completion_and_disconnected_waiter() {
        let (resume, paused) = oneshot::channel();
        let mut upload = Reply::json(profile(Some(FIRST_URL), false));
        upload.resume = Some(paused);
        let (base, mut requests, server) = server(vec![
            Reply::json(profile(None, false)),
            upload,
            Reply::json(profile(Some(FIRST_URL), false)),
            Reply::json(profile(Some(SECOND_URL), false)),
            Reply::json(profile(Some(SECOND_URL), false)),
        ])
        .await;
        let (_directory, service, account, first, second) =
            fixture(&base, profile(None, false)).await;
        queue(&service, &first);
        let waiter_service = service.clone();
        let waiter = tokio::spawn(async move { waiter_service.flush_pending().await });
        assert!(requests.recv().await.unwrap().starts_with("GET"));
        assert!(requests.recv().await.unwrap().starts_with("POST"));
        waiter.abort();
        queue(&service, &second);
        resume.send(()).unwrap();
        service.flush_account(account.as_str()).await.unwrap();
        let records = service.library.list_for_account(account.as_str()).unwrap();
        assert!(
            records
                .iter()
                .find(|record| record.texture_key == first)
                .unwrap()
                .applied_at
                .is_none()
        );
        assert!(
            records
                .iter()
                .find(|record| record.texture_key == second)
                .unwrap()
                .applied_at
                .is_some()
        );
        assert_eq!(selected_texture(&service).as_deref(), Some(SECOND_URL));
        close(&service).await;
        server.await.unwrap();
    }
}
