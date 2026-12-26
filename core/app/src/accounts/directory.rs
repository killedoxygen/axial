//! The accounts, their sealed sign-ins and who plays, in one table.

use std::sync::Arc;

use tokio::sync::watch;

use super::{
    microsoft::{MinecraftProfile, validate_profile},
    model::{Account, AccountError, AccountId, AccountKind, validate_username},
};
use crate::storage::{
    MetadataStore, Migration,
    rusqlite::{Connection, OptionalExtension, Row, Transaction, params},
};

/// An offline account is its name, a Microsoft account its Minecraft profile.
pub const MIGRATION: Migration = Migration {
    id: "accounts.v1",
    sql: "CREATE TABLE accounts (
        account_id TEXT PRIMARY KEY NOT NULL,
        offline_name TEXT,
        profile_json TEXT CHECK(length(profile_json) <= 262144),
        owns_minecraft_java INTEGER NOT NULL DEFAULT 0 CHECK(owns_minecraft_java IN (0, 1)),
        sign_in BLOB,
        selected INTEGER UNIQUE CHECK(selected = 1),
        CHECK((offline_name IS NULL) <> (profile_json IS NULL))
    );",
};

/// Microsoft accounts first, each kind in the order it was added.
const LIST: &str = "SELECT account_id, offline_name, profile_json, owns_minecraft_java,
    selected IS NOT NULL, sign_in FROM accounts ORDER BY profile_json IS NULL, rowid";
const ONE: &str = "SELECT account_id, offline_name, profile_json, owns_minecraft_java,
    selected IS NOT NULL, sign_in FROM accounts WHERE account_id = ?1";

/// An account and its sealed sign-in.
pub(super) type Signed = (Account, Option<Vec<u8>>);

#[derive(Clone)]
pub struct AccountDirectory {
    store: Arc<MetadataStore>,
    changed: watch::Sender<()>,
}

impl AccountDirectory {
    pub fn new(store: Arc<MetadataStore>) -> Result<Self, AccountError> {
        store.migrate(&[MIGRATION])?;
        let directory = Self {
            store,
            changed: watch::Sender::new(()),
        };
        directory.list()?;
        Ok(directory)
    }

    /// Resolves when an account was added, changed, chosen or removed.
    pub fn changes(&self) -> watch::Receiver<()> {
        self.changed.subscribe()
    }

    pub fn list(&self) -> Result<Vec<Account>, AccountError> {
        let accounts = self.signed()?.into_iter();
        Ok(accounts.map(|(account, _)| account).collect())
    }

    pub(super) fn signed(&self) -> Result<Vec<Signed>, AccountError> {
        self.store.read(|connection| {
            connection
                .prepare(LIST)?
                .query_and_then([], read)?
                .collect()
        })
    }

    /// Who plays.
    pub fn selected(&self) -> Result<Option<Account>, AccountError> {
        Ok(self.list()?.into_iter().find(|account| account.selected))
    }

    pub fn get(&self, id: &AccountId) -> Result<Account, AccountError> {
        Ok(self.get_signed(id)?.0)
    }

    pub(super) fn get_signed(&self, id: &AccountId) -> Result<Signed, AccountError> {
        self.store.read(|connection| one(connection, id))
    }

    /// Adds the player, unless they are here already, and chooses them.
    pub fn add_offline(&self, name: &str) -> Result<(), AccountError> {
        let name = validate_username(name)?;
        let id = AccountId::offline(name);
        self.change(|transaction| {
            transaction.execute(
                "INSERT INTO accounts(account_id, offline_name) VALUES(?1, ?2)
                 ON CONFLICT DO NOTHING",
                [id.as_str(), name],
            )?;
            choose(transaction, &id)
        })
    }

    /// Another name is another player to Minecraft, so the account gets the id of it.
    pub fn rename_offline(&self, id: &AccountId, name: &str) -> Result<(), AccountError> {
        let name = validate_username(name)?;
        let next = AccountId::offline(name);
        if id.kind() != AccountKind::Offline {
            return Err(AccountError::InvalidInput(
                "This action requires an offline identity.",
            ));
        }
        self.change(|transaction| {
            if &next != id && exists(transaction, &next)? {
                return Err(AccountError::AlreadyExists);
            }
            found(transaction.execute(
                "UPDATE accounts SET account_id = ?2, offline_name = ?3 WHERE account_id = ?1",
                [id.as_str(), next.as_str(), name],
            )?)
        })
    }

    pub fn select(&self, id: &AccountId) -> Result<(), AccountError> {
        self.change(|transaction| choose(transaction, id))
    }

    /// When nobody plays any more, the first of the others does; an offline
    /// account comes first because it never has to sign in again.
    pub fn remove(&self, id: &AccountId) -> Result<(), AccountError> {
        self.change(|transaction| {
            found(transaction.execute(
                "DELETE FROM accounts WHERE account_id = ?1",
                [id.as_str()],
            )?)?;
            transaction.execute(
                "UPDATE accounts SET selected = 1
                 WHERE NOT EXISTS (SELECT 1 FROM accounts WHERE selected = 1)
                 AND rowid = (SELECT rowid FROM accounts ORDER BY offline_name IS NULL, rowid LIMIT 1)",
                [],
            )?;
            Ok(())
        })
    }

    /// Adds the player who just signed in, or signs them in again, and chooses them.
    pub fn sign_in(
        &self,
        profile: &MinecraftProfile,
        sealed: &[u8],
    ) -> Result<Account, AccountError> {
        let id = AccountId::microsoft(&profile.id)?;
        let profile = encode(&id, profile)?;
        self.change(|transaction| {
            transaction.execute(
                "INSERT INTO accounts(account_id, profile_json, owns_minecraft_java, sign_in)
                 VALUES(?1, ?2, 1, ?3)
                 ON CONFLICT(account_id) DO UPDATE SET profile_json = excluded.profile_json,
                     owns_minecraft_java = excluded.owns_minecraft_java, sign_in = excluded.sign_in",
                params![id.as_str(), profile, sealed],
            )?;
            choose(transaction, &id)?;
            Ok(one(transaction, &id)?.0)
        })
    }

    /// Replaces exactly the sign-in that was renewed, and with it what Minecraft
    /// said about the player, as in `update_profile`.
    pub(super) fn renew(
        &self,
        before: &Account,
        renewed: &[u8],
        sealed: &[u8],
        profile: &MinecraftProfile,
        owns_minecraft_java: bool,
    ) -> Result<Account, AccountError> {
        self.change(|transaction| {
            let changed = transaction.execute(
                "UPDATE accounts SET sign_in = ?3 WHERE account_id = ?1 AND sign_in = ?2",
                params![before.id.as_str(), renewed, sealed],
            )?;
            if changed != 1 {
                return Err(AccountError::Changed);
            }
            update_profile(transaction, before, profile, owns_minecraft_java)?;
            Ok(one(transaction, &before.id)?.0)
        })
    }

    /// Microsoft refused this sign-in. The account stays, to sign in again.
    pub(super) fn forget_sign_in(
        &self,
        id: &AccountId,
        refused: &[u8],
    ) -> Result<(), AccountError> {
        self.change(|transaction| {
            transaction.execute(
                "UPDATE accounts SET sign_in = NULL WHERE account_id = ?1 AND sign_in = ?2",
                params![id.as_str(), refused],
            )?;
            Ok(())
        })
    }

    /// What Minecraft said about the player. It was asked before a skin change
    /// that is stored by now, so that one stays.
    pub(super) fn update_profile(
        &self,
        before: &Account,
        profile: &MinecraftProfile,
        owns_minecraft_java: bool,
    ) -> Result<(), AccountError> {
        self.change(|transaction| update_profile(transaction, before, profile, owns_minecraft_java))
    }

    /// Minecraft's answer to a skin change.
    pub fn set_profile(
        &self,
        id: &AccountId,
        profile: &MinecraftProfile,
    ) -> Result<(), AccountError> {
        let profile = encode(id, profile)?;
        self.change(|transaction| {
            found(transaction.execute(
                "UPDATE accounts SET profile_json = ?2 WHERE account_id = ?1",
                [id.as_str(), &profile],
            )?)
        })
    }

    fn change<T>(
        &self,
        apply: impl FnOnce(&Transaction<'_>) -> Result<T, AccountError>,
    ) -> Result<T, AccountError> {
        let done = self.store.transaction(apply)?;
        self.changed.send_replace(());
        Ok(done)
    }
}

fn choose(transaction: &Transaction<'_>, id: &AccountId) -> Result<(), AccountError> {
    transaction.execute("UPDATE accounts SET selected = NULL WHERE selected = 1", [])?;
    found(transaction.execute(
        "UPDATE accounts SET selected = 1 WHERE account_id = ?1",
        [id.as_str()],
    )?)
}

fn update_profile(
    transaction: &Transaction<'_>,
    before: &Account,
    profile: &MinecraftProfile,
    owns_minecraft_java: bool,
) -> Result<(), AccountError> {
    let known = before.profile.as_ref().ok_or(AccountError::Changed)?;
    found(transaction.execute(
        "UPDATE accounts SET owns_minecraft_java = ?4,
         profile_json = CASE profile_json WHEN ?2 THEN ?3 ELSE profile_json END
         WHERE account_id = ?1",
        params![
            before.id.as_str(),
            encode(&before.id, known)?,
            encode(&before.id, profile)?,
            owns_minecraft_java
        ],
    )?)
}

fn found(rows: usize) -> Result<(), AccountError> {
    (rows == 1).then_some(()).ok_or(AccountError::NotFound)
}

fn exists(transaction: &Transaction<'_>, id: &AccountId) -> Result<bool, AccountError> {
    Ok(transaction
        .prepare("SELECT 1 FROM accounts WHERE account_id = ?1")?
        .exists([id.as_str()])?)
}

fn one(connection: &Connection, id: &AccountId) -> Result<Signed, AccountError> {
    connection
        .query_row(ONE, [id.as_str()], |row| Ok(read(row)))
        .optional()?
        .ok_or(AccountError::NotFound)?
}

fn read(row: &Row<'_>) -> Result<Signed, AccountError> {
    let id: String = row.get(0)?;
    let invalid = |_| AccountError::InvalidStoredData;
    let id = AccountId::parse(&id).map_err(invalid)?;
    let profile = row
        .get::<_, Option<String>>(2)?
        .map(|json| decode(&id, &json))
        .transpose()?;
    let name = match (&profile, row.get::<_, Option<String>>(1)?) {
        (Some(profile), None) => profile.name.clone(),
        (None, Some(name)) if AccountId::offline(&name) == id => name,
        _ => return Err(AccountError::InvalidStoredData),
    };
    let account = Account {
        id,
        name,
        profile,
        owns_minecraft_java: row.get(3)?,
        selected: row.get(4)?,
    };
    Ok((account, row.get(5)?))
}

fn decode(id: &AccountId, json: &str) -> Result<MinecraftProfile, AccountError> {
    serde_json::from_str(json)
        .ok()
        .filter(|profile| belongs(id, profile))
        .ok_or(AccountError::InvalidStoredData)
}

fn encode(id: &AccountId, profile: &MinecraftProfile) -> Result<String, AccountError> {
    if !belongs(id, profile) {
        return Err(AccountError::Changed);
    }
    serde_json::to_string(profile).map_err(|_| AccountError::InvalidStoredData)
}

fn belongs(id: &AccountId, profile: &MinecraftProfile) -> bool {
    validate_profile(profile).is_ok() && AccountId::microsoft(&profile.id).is_ok_and(|of| of == *id)
}

/// Removes the accounts that can't be read. If the one who played is among them,
/// nobody plays until the player chooses.
pub(crate) fn keep_readable(transaction: &Transaction<'_>) -> Result<(), AccountError> {
    let mut rows = transaction.prepare(LIST)?;
    let mut rows = rows.query([])?;
    let mut lost = Vec::new();
    while let Some(row) = rows.next()? {
        if read(row).is_err() {
            lost.push(row.get::<_, String>(0)?);
        }
    }
    for id in lost {
        transaction.execute("DELETE FROM accounts WHERE account_id = ?1", [id])?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    const PROFILE: &str = "12345678123442348234123456789abc";

    fn directory() -> AccountDirectory {
        AccountDirectory::new(Arc::new(MetadataStore::in_memory().unwrap())).unwrap()
    }

    fn names(directory: &AccountDirectory) -> Vec<String> {
        let accounts = directory.list().unwrap().into_iter();
        accounts.map(|account| account.name).collect()
    }

    fn player(directory: &AccountDirectory) -> String {
        directory.selected().unwrap().unwrap().name
    }

    #[test]
    fn a_renamed_player_is_another_one_and_survives_a_restart() {
        let root =
            tempfile::tempdir_in(std::fs::canonicalize(std::env::temp_dir()).unwrap()).unwrap();
        let path = root.path().join("accounts.sqlite");
        let open = || AccountDirectory::new(Arc::new(MetadataStore::open(&path).unwrap())).unwrap();
        let expected = {
            let directory = open();
            directory.add_offline("Steve").unwrap();
            directory.add_offline("Steve").unwrap();
            let steve = directory.selected().unwrap().unwrap();
            directory.rename_offline(&steve.id, "Notch").unwrap();
            assert!(matches!(
                directory.get(&steve.id),
                Err(AccountError::NotFound)
            ));
            directory.list().unwrap()
        };
        let directory = open();
        assert_eq!(directory.list().unwrap(), expected);
        let notch = directory.selected().unwrap().unwrap();
        assert_eq!(notch.id, AccountId::offline("Notch"));
        directory.remove(&notch.id).unwrap();
        assert!(directory.list().unwrap().is_empty());
        assert!(directory.selected().unwrap().is_none());
    }

    #[test]
    fn a_name_is_never_given_twice_and_somebody_else_plays_after_a_removal() {
        let directory = directory();
        for name in ["Steve", "Alex", "Notch"] {
            directory.add_offline(name).unwrap();
        }
        let steve = AccountId::offline("Steve");
        assert!(matches!(
            directory.rename_offline(&steve, "Notch"),
            Err(AccountError::AlreadyExists)
        ));
        assert_eq!(player(&directory), "Notch");
        directory.remove(&AccountId::offline("Alex")).unwrap();
        assert_eq!(player(&directory), "Notch");
        directory.remove(&AccountId::offline("Notch")).unwrap();
        assert_eq!(player(&directory), "Steve");
        assert!(matches!(
            directory.select(&AccountId::offline("Alex")),
            Err(AccountError::NotFound)
        ));
        assert_eq!(player(&directory), "Steve");
    }

    #[test]
    fn what_minecraft_said_before_a_skin_change_does_not_undo_it() {
        let directory = directory();
        let named = |name| MinecraftProfile::fixture(PROFILE, name);
        let before = directory.sign_in(&named("Before"), b"sealed").unwrap();
        directory
            .update_profile(&before, &named("Asked"), false)
            .unwrap();
        assert_eq!(names(&directory), ["Asked"]);
        directory
            .set_profile(&before.id, &named("Changed"))
            .unwrap();
        let renewed = directory.renew(&before, b"sealed", b"renewed", &named("Late"), true);
        let renewed = renewed.unwrap();
        assert_eq!(renewed.name, "Changed");
        assert!(renewed.owns_minecraft_java);
        assert!(matches!(
            directory.renew(&before, b"sealed", b"again", &named("Late"), true),
            Err(AccountError::Changed)
        ));
        let other = MinecraftProfile::fixture("22345678123442348234123456789abc", "Other");
        assert!(directory.set_profile(&before.id, &other).is_err());
        let (_, sealed) = directory.get_signed(&before.id).unwrap();
        assert_eq!(sealed.as_deref(), Some(b"renewed".as_slice()));
    }

    #[test]
    fn an_unreadable_account_is_only_removed_from_damaged_records() {
        let directory = directory();
        directory.add_offline("Steve").unwrap();
        directory.add_offline("Notch").unwrap();
        let damage = "UPDATE accounts SET offline_name = 'Other' WHERE selected = 1";
        let run = |change: &dyn Fn(&Transaction<'_>) -> Result<(), AccountError>| {
            directory.store.transaction(change).unwrap()
        };
        run(&|transaction| Ok(transaction.execute_batch(damage)?));
        assert!(matches!(
            directory.list(),
            Err(AccountError::InvalidStoredData)
        ));
        run(&|transaction| keep_readable(transaction));
        assert_eq!(names(&directory), ["Steve"]);
        assert!(directory.selected().unwrap().is_none());
    }
}
