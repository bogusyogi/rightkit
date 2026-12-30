//! What the service persists. [`Account`] is everything kept about a person.

use std::collections::BTreeMap;
use std::sync::{Mutex, MutexGuard};

use async_trait::async_trait;
use rightkit_vault_sync_server::{AuthStore, MemorySyncStore};

use crate::error::{Error, Result};

pub const SCHEMA_SQL: &str = include_str!("../migrations/0001_accounts.sql");

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Account {
    pub account_id: String,
    pub login_identity: String,
    pub sync_worker_url: Option<String>,
    /// `salt$hmac` over the browser's Argon2id verifier; email route only.
    pub password_check: Option<String>,
    /// Base32 authenticator seed; email route only, optional.
    pub totp_seed: Option<String>,
}

#[async_trait(?Send)]
pub trait AccountStore {
    /// `false` if the login identity or account id is taken.
    async fn create(&self, account: &Account) -> Result<bool>;
    async fn by_login(&self, login_identity: &str) -> Result<Option<Account>>;
    async fn by_id(&self, account_id: &str) -> Result<Option<Account>>;
    async fn by_worker_url(&self, url: &str) -> Result<Vec<Account>>;
    /// Replace how an account signs in. `false` if another account has that login.
    async fn set_login(&self, account: &Account) -> Result<bool>;
    /// Set the vault address. `false` if the account already has a different one.
    async fn set_worker_url(&self, account_id: &str, url: &str) -> Result<bool>;
    /// Record a one-use id. `false` if it was already recorded.
    async fn insert_once(&self, id: &str, expires_at_ms: i64) -> Result<bool>;
    /// Count an attempt and return the time `key` is blocked until (past or `0`: not blocked).
    async fn count_attempt(&self, key: &str, now_ms: i64) -> Result<i64>;
    async fn clear_attempts(&self, key: &str) -> Result<()>;
}

/// SQL for SQL-backed hosts. The one-use and throttle statements are the sync server's.
pub mod sql {
    pub use rightkit_vault_sync_server::worker_auth::sql::{
        CLEAR_ATTEMPTS, COUNT_ATTEMPT, INSERT_ONCE, PRUNE_ATTEMPTS, PRUNE_ONCE,
    };

    pub const INSERT_ACCOUNT: &str = "INSERT INTO accounts
           (account_id, login_identity, sync_worker_url, password_check, totp_seed)
         VALUES (?1, ?2, ?3, ?4, ?5) ON CONFLICT DO NOTHING RETURNING account_id";
    const COLUMNS: &str = "account_id, login_identity, sync_worker_url, password_check, totp_seed";
    pub fn select_by(column: &str) -> String {
        format!("SELECT {COLUMNS} FROM accounts WHERE {column} = ?1 LIMIT 16")
    }
    /// `?1` account, `?2` login, `?3` password check, `?4` authenticator seed.
    pub const SET_LOGIN: &str = "UPDATE accounts
         SET login_identity = ?2, password_check = ?3, totp_seed = ?4
         WHERE account_id = ?1 AND NOT EXISTS
           (SELECT 1 FROM accounts WHERE login_identity = ?2 AND account_id <> ?1)
         RETURNING account_id";
    pub const SET_WORKER_URL: &str = "UPDATE accounts SET sync_worker_url = ?2
         WHERE account_id = ?1 AND (sync_worker_url IS NULL OR sync_worker_url = ?2)
         RETURNING account_id";
}

/// In-memory store for tests.
#[derive(Default)]
pub struct MemoryAccountStore {
    accounts: Mutex<BTreeMap<String, Account>>,
    auth: MemorySyncStore,
}

impl MemoryAccountStore {
    fn accounts(&self) -> Result<MutexGuard<'_, BTreeMap<String, Account>>> {
        self.accounts.lock().map_err(|_| Error::storage())
    }

    /// Every stored account, as a dump of the service's database would show it.
    pub fn dump(&self) -> Result<Vec<Account>> {
        Ok(self.accounts()?.values().cloned().collect())
    }
}

#[async_trait(?Send)]
impl AccountStore for MemoryAccountStore {
    async fn create(&self, account: &Account) -> Result<bool> {
        let mut accounts = self.accounts()?;
        if accounts.contains_key(&account.account_id)
            || accounts
                .values()
                .any(|a| a.login_identity == account.login_identity)
        {
            return Ok(false);
        }
        accounts.insert(account.account_id.clone(), account.clone());
        Ok(true)
    }

    async fn by_login(&self, login_identity: &str) -> Result<Option<Account>> {
        Ok(self
            .accounts()?
            .values()
            .find(|a| a.login_identity == login_identity)
            .cloned())
    }

    async fn by_id(&self, account_id: &str) -> Result<Option<Account>> {
        Ok(self.accounts()?.get(account_id).cloned())
    }

    async fn by_worker_url(&self, url: &str) -> Result<Vec<Account>> {
        Ok(self
            .accounts()?
            .values()
            .filter(|a| a.sync_worker_url.as_deref() == Some(url))
            .cloned()
            .collect())
    }

    async fn set_login(&self, account: &Account) -> Result<bool> {
        let mut accounts = self.accounts()?;
        if accounts.values().any(|a| {
            a.login_identity == account.login_identity && a.account_id != account.account_id
        }) {
            return Ok(false);
        }
        match accounts.get_mut(&account.account_id) {
            Some(stored) => {
                stored.login_identity = account.login_identity.clone();
                stored.password_check = account.password_check.clone();
                stored.totp_seed = account.totp_seed.clone();
                Ok(true)
            }
            None => Ok(false),
        }
    }

    async fn set_worker_url(&self, account_id: &str, url: &str) -> Result<bool> {
        let mut accounts = self.accounts()?;
        match accounts.get_mut(account_id) {
            Some(a) if a.sync_worker_url.as_deref().is_none_or(|old| old == url) => {
                a.sync_worker_url = Some(url.to_owned());
                Ok(true)
            }
            _ => Ok(false),
        }
    }

    async fn insert_once(&self, id: &str, expires_at_ms: i64) -> Result<bool> {
        Ok(self.auth.insert_once(id, expires_at_ms).await?)
    }

    async fn count_attempt(&self, key: &str, now_ms: i64) -> Result<i64> {
        Ok(self.auth.count_proof_attempt(key, now_ms).await?)
    }

    async fn clear_attempts(&self, key: &str) -> Result<()> {
        Ok(self.auth.clear_proof_attempts(key).await?)
    }
}
