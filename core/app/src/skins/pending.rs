//! When a chosen skin goes to Minecraft. The choice itself is stored until
//! Minecraft has the skin, so it also outlives a restart.

use std::{
    collections::HashMap,
    sync::{Arc, MutexGuard},
    time::{Duration, Instant},
};

use serde::Serialize;

use crate::{
    accounts::model::{AccountError, AccountId},
    tasks::CancellationToken,
};

use super::{
    library::SkinLibraryError,
    lookup::ProfileMediaError,
    profile_change::{ProfileMedia, SkinError, worn_by},
    store::Chosen,
};

/// How long a player can think again, and how long Axial waits before another try.
const DELAY: Duration = Duration::from_secs(10);

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, ts_rs::TS)]
#[serde(rename_all = "snake_case")]
pub enum PendingSkinPhase {
    Queued,
    Applying,
    Failed,
}

#[derive(Clone, Debug, Serialize, ts_rs::TS)]
pub struct PendingSkinStatus {
    pub account_id: AccountId,
    pub texture_key: Option<String>,
    pub phase: PendingSkinPhase,
    pub error: Option<String>,
}

#[derive(Default)]
pub(super) struct Turn {
    /// When the chosen skin goes to Minecraft.
    due: Option<Instant>,
    /// It was chosen before Axial started. Somebody can have changed the skin
    /// elsewhere since.
    found: bool,
    sending: Option<Sending>,
    /// How sending the last skin ended.
    last: Option<(String, Result<(), ProfileMediaError>)>,
}

struct Sending {
    texture_key: String,
    /// Minecraft can have it already.
    begun: bool,
}

impl Turn {
    fn sends(&self, key: &str) -> bool {
        self.sending
            .as_ref()
            .is_some_and(|sending| sending.texture_key == key)
    }
}

/// The choices that the last run of Axial left behind.
pub(super) fn left_behind(accounts: Vec<AccountId>) -> HashMap<AccountId, Turn> {
    let due = Some(Instant::now() + DELAY);
    let turns = accounts.into_iter().map(|account_id| {
        let turn = Turn {
            due,
            found: true,
            ..Turn::default()
        };
        (account_id, turn)
    });
    turns.collect()
}

impl ProfileMedia {
    fn turns(&self) -> MutexGuard<'_, HashMap<AccountId, Turn>> {
        self.turns.lock().expect("skin turns lock poisoned")
    }

    fn chosen(&self, account_id: &AccountId) -> Result<Option<Chosen>, SkinLibraryError> {
        self.library.store.chosen(account_id)
    }

    fn is_chosen(&self, account_id: &AccountId, key: &str) -> Result<bool, SkinLibraryError> {
        let chosen = self.chosen(account_id)?;
        Ok(chosen.is_some_and(|chosen| chosen.texture_key == key))
    }

    /// The skin that still has to reach Minecraft, or why the last one didn't.
    pub(super) fn pending(
        &self,
        account_id: &AccountId,
    ) -> Result<Option<PendingSkinStatus>, SkinLibraryError> {
        let turns = self.turns();
        let Some(turn) = turns.get(account_id) else {
            return Ok(None);
        };
        let sending = turn.sending.as_ref();
        let sending = sending.map(|sending| sending.texture_key.clone());
        let chosen = self.chosen(account_id)?.map(|chosen| chosen.texture_key);
        let error = match &turn.last {
            Some((_, Err(error))) if *error != ProfileMediaError::Cancelled => {
                Some(error.to_string())
            }
            _ => None,
        };
        let phase = match (&sending, &chosen, &error) {
            (Some(_), ..) => PendingSkinPhase::Applying,
            (_, Some(_), _) => PendingSkinPhase::Queued,
            (.., Some(_)) => PendingSkinPhase::Failed,
            _ => return Ok(None),
        };
        Ok(Some(PendingSkinStatus {
            account_id: account_id.clone(),
            texture_key: chosen.or(sending),
            phase,
            error,
        }))
    }

    /// The account wears this saved skin in a moment.
    pub fn choose(&self, key: &str, account_id: &AccountId) -> Result<(), SkinError> {
        let worn = worn_by(&self.online(account_id)?)?;
        let mut turns = self.turns();
        if !self.library.store.choose(account_id, key, &worn)? {
            return Err(ProfileMediaError::SavedSkinMissing.into());
        }
        let turn = turns.entry(account_id.clone()).or_default();
        turn.due = Some(Instant::now() + DELAY);
        turn.found = false;
        turn.last = None;
        drop(turns);
        self.changed.send_replace(());
        Ok(())
    }

    pub fn cancel(&self, key: &str, account_id: &AccountId) -> Result<(), SkinError> {
        let mut turns = self.turns();
        let turn = turns.entry(account_id.clone()).or_default();
        if turn.sends(key) && turn.sending.as_ref().is_some_and(|sending| sending.begun) {
            return Err(ProfileMediaError::Busy.into());
        }
        if !self.library.store.unchoose(account_id, key)? {
            return Err(ProfileMediaError::StaleIntent.into());
        }
        turn.due = None;
        turn.last = None;
        drop(turns);
        self.changed.send_replace(());
        Ok(())
    }

    /// Whatever the account has chosen is not sent any more.
    pub(super) fn forget_choice(&self, account_id: &AccountId) -> Result<(), SkinLibraryError> {
        let mut turns = self.turns();
        if let Some(chosen) = self.chosen(account_id)? {
            self.library
                .store
                .unchoose(account_id, &chosen.texture_key)?;
        }
        if let Some(turn) = turns.get_mut(account_id) {
            turn.due = None;
            turn.last = None;
        }
        Ok(())
    }

    /// Sends this skin now instead of in a moment, and says how that ended.
    pub async fn flush(&self, key: &str, account_id: &AccountId) -> Result<(), SkinError> {
        let mut changed = self.changed.subscribe();
        if let Some(turn) = self.turns().get_mut(account_id) {
            let waits = self.is_chosen(account_id, key)? && !turn.sends(key);
            if waits {
                turn.due = Some(Instant::now());
            }
            if waits || turn.sends(key) {
                turn.last = None;
            }
        }
        self.changed.send_replace(());
        loop {
            {
                let turns = self.turns();
                let turn = turns.get(account_id);
                if let Some((sent, outcome)) = turn.and_then(|turn| turn.last.as_ref())
                    && sent == key
                {
                    return Ok((*outcome)?);
                }
                let sends = turn.is_some_and(|turn| turn.sends(key));
                if !sends && !self.is_chosen(account_id, key)? {
                    return Err(ProfileMediaError::StaleIntent.into());
                }
                if !sends && self.tasks.is_closing() {
                    return Err(ProfileMediaError::ShuttingDown.into());
                }
            }
            let _ = changed.changed().await;
        }
    }

    /// Sends what this account has chosen now.
    pub async fn flush_account(&self, account_id: &AccountId) -> Result<(), SkinError> {
        let key = self
            .pending(account_id)?
            .and_then(|pending| pending.texture_key);
        match key {
            Some(key) => self.flush(&key, account_id).await,
            None => Ok(()),
        }
    }

    /// Sends the skins that still wait, before the app closes.
    pub async fn flush_pending(&self) -> Result<(), SkinError> {
        let mut outcome = Ok(());
        for account_id in self.library.store.waiting()? {
            let flushed = self.flush_account(&account_id).await;
            outcome = outcome.and(flushed);
        }
        outcome
    }

    /// Sends each chosen skin when its time comes, one after the other.
    pub(super) async fn send_chosen(self: Arc<Self>, cancel: CancellationToken) {
        let mut changed = self.changed.subscribe();
        let mut accounts = self.accounts.changes();
        while !cancel.is_cancelled() {
            let next = self.next_turn();
            if let Some((account_id, due)) = &next
                && *due <= Instant::now()
            {
                self.send(account_id).await;
                continue;
            }
            let due = async {
                match next {
                    Some((_, due)) => tokio::time::sleep_until(due.into()).await,
                    None => std::future::pending().await,
                }
            };
            tokio::select! {
                () = due => {}
                _ = changed.changed() => {}
                _ = accounts.changed() => {}
                () = cancel.cancelled() => {}
            }
        }
        // Nobody sends the rest before the next start.
        self.changed.send_replace(());
    }

    fn next_turn(&self) -> Option<(AccountId, Instant)> {
        let mut turns = self.turns();
        turns.retain(|id, _| !matches!(self.accounts.get(id), Err(AccountError::NotFound)));
        let due = turns
            .iter()
            .filter_map(|(id, turn)| Some((id.clone(), turn.due?)));
        due.min_by_key(|(_, due)| *due)
    }

    async fn send(&self, account_id: &AccountId) {
        let _one = self.gate.lock().await;
        let Some((chosen, found)) = self.start(account_id) else {
            return;
        };
        self.changed.send_replace(());
        let outcome = self.apply(account_id, &chosen, found).await;
        self.finish(account_id, chosen.texture_key, outcome);
        self.changed.send_replace(());
    }

    fn start(&self, account_id: &AccountId) -> Option<(Chosen, bool)> {
        let mut turns = self.turns();
        let turn = turns.get_mut(account_id)?;
        turn.due = None;
        let chosen = self.chosen(account_id).ok().flatten()?;
        turn.sending = Some(Sending {
            texture_key: chosen.texture_key.clone(),
            begun: false,
        });
        Some((chosen, turn.found))
    }

    /// Asked right before Minecraft is. From here on it is too late to cancel.
    pub(super) fn begin(&self, account_id: &AccountId, key: &str) -> Result<(), ProfileMediaError> {
        let mut turns = self.turns();
        let sending = turns
            .get_mut(account_id)
            .and_then(|turn| turn.sending.as_mut());
        match sending {
            Some(sending) if self.is_chosen(account_id, key) == Ok(true) => {
                sending.begun = true;
                Ok(())
            }
            _ => Err(ProfileMediaError::Cancelled),
        }
    }

    fn finish(&self, account_id: &AccountId, key: String, outcome: Result<(), ProfileMediaError>) {
        let mut turns = self.turns();
        let Some(turn) = turns.get_mut(account_id) else {
            return;
        };
        match outcome {
            // Minecraft did not get it, so another try can't repeat anything.
            Ok(())
            | Err(
                ProfileMediaError::Cancelled
                | ProfileMediaError::RateLimited
                | ProfileMediaError::Unavailable
                | ProfileMediaError::PreservationFailed,
            ) => {}
            Err(_) => {
                let _ = self.library.store.unchoose(account_id, &key);
            }
        }
        turn.sending = None;
        turn.last = Some((key, outcome));
        // This one again, or one that was chosen meanwhile.
        let waits = matches!(self.chosen(account_id), Ok(Some(_)));
        turn.due = waits.then(|| turn.due.unwrap_or_else(|| Instant::now() + DELAY));
    }
}
