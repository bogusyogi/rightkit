//! What the service persists. [`Account`] is everything kept about a person.

use std::collections::BTreeMap;
use std::sync::{Mutex, MutexGuard};

use async_trait::async_trait;
use rightkit_vault_sync_server::{AuthStore, MemorySyncStore};

use crate::error::{Error, Result};

pub const SCHEMA_SQL: &str = concat!(
    include_str!("../migrations/0001_accounts.sql"),
    include_str!("../migrations/0002_vault_created.sql")
);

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
    /// The accounts whose vault is at `url` in the Cloudflare account `cloudflare_account`.
    async fn by_worker(&self, url: &str, cloudflare_account: &str) -> Result<Vec<Account>>;
    /// Replace how an account signs in. `false` if another account has that login.
    /// Also `false` if the stored account is no longer `was`.
    async fn set_login(&self, was: &Account, account: &Account) -> Result<bool>;
    /// Set the vault address. `false` if the account already has a different one.
    async fn set_worker(
        &self,
        account_id: &str,
        url: &str,
        cloudflare_account: &str,
    ) -> Result<bool>;
    /// Keep when an account's vault was first recorded, in unix seconds. The first call stands.
    async fn record_vault_created(&self, _account_id: &str, _at_s: i64) -> Result<()> {
        Ok(())
    }
    /// `None` for a vault whose time was not kept.
    async fn vault_created(&self, _account_id: &str) -> Result<Option<i64>> {
        Ok(None)
    }
    /// Record a one-use id. `false` if it was already recorded.
    async fn insert_once(&self, id: &str, expires_at_ms: i64) -> Result<bool>;
    /// Count an attempt and return the time `key` is blocked until (past or `0`: not blocked).
    async fn count_attempt(&self, key: &str, now_ms: i64) -> Result<i64>;
    /// Count a request against a ceiling of `limit` a minute and return the time `key` is blocked
    /// until (past or `0`: not blocked). The request over the limit blocks for a minute; the block
    /// does not double.
    async fn count_window(&self, key: &str, limit: i64, now_ms: i64) -> Result<i64>;
    /// The time a ceiling's `key` is blocked until, without counting anything. `0`: no row.
    async fn blocked_until(&self, key: &str) -> Result<i64>;
}

/// SQL for SQL-backed hosts. The one-use and throttle statements are the sync server's.
pub mod sql {
    pub use rightkit_vault_sync_server::worker_auth::sql::{
        COUNT_ATTEMPT, INSERT_ONCE, PRUNE_ATTEMPTS, PRUNE_ONCE,
    };

    /// `?1` key, `?2` now in ms, `?3` requests allowed in 60 s. The next one blocks for 60 s.
    /// Rows share the attempt table, and so its pruning; `level` is unused.
    pub const COUNT_WINDOW: &str =
        "INSERT INTO v2_proof_throttle (key, window_start, failures, level, blocked_until)
         VALUES (?1, ?2, 1, 0, 0)
         ON CONFLICT (key) DO UPDATE SET
           window_start = CASE
             WHEN blocked_until > ?2 THEN window_start
             WHEN ?2 - window_start >= 60000 OR failures >= ?3 THEN ?2
             ELSE window_start END,
           failures = CASE
             WHEN blocked_until > ?2 THEN failures
             WHEN ?2 - window_start >= 60000 THEN 1
             WHEN failures >= ?3 THEN 0
             ELSE failures + 1 END,
           blocked_until = CASE
             WHEN blocked_until > ?2 THEN blocked_until
             WHEN ?2 - window_start < 60000 AND failures >= ?3 THEN ?2 + 60000
             ELSE blocked_until END
         RETURNING blocked_until";

    pub const BLOCKED_UNTIL: &str = "SELECT blocked_until FROM v2_proof_throttle WHERE key = ?1";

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
         WHERE account_id = ?1
           AND login_identity = ?5 AND password_check IS ?6 AND totp_seed IS ?7
           AND sync_worker_url IS ?8
           AND NOT EXISTS
           (SELECT 1 FROM accounts WHERE login_identity = ?2 AND account_id <> ?1)
         RETURNING account_id";
    pub const SELECT_WORKER: &str = "SELECT account_id, login_identity,
         sync_worker_url, password_check, totp_seed
         FROM accounts WHERE sync_worker_url = ?1 AND cloudflare_account = ?2 LIMIT 16";
    pub const SET_WORKER: &str = "UPDATE accounts SET sync_worker_url = ?2, cloudflare_account = ?3
         WHERE account_id = ?1 AND (sync_worker_url IS NULL
           OR (sync_worker_url = ?2 AND cloudflare_account = ?3))
         RETURNING account_id";
    /// `?1` account, `?2` unix seconds.
    pub const INSERT_VAULT_CREATED: &str = "INSERT INTO vault_created (account_id, created_at)
         VALUES (?1, ?2) ON CONFLICT DO NOTHING";
    pub const SELECT_VAULT_CREATED: &str =
        "SELECT created_at FROM vault_created WHERE account_id = ?1";
}

/// One ceiling's row, as [`sql::COUNT_WINDOW`] keeps it.
struct Window {
    start: i64,
    count: i64,
    blocked_until: i64,
}

/// In-memory store for tests.
#[derive(Default)]
pub struct MemoryAccountStore {
    accounts: Mutex<BTreeMap<String, Account>>,
    auth: MemorySyncStore,
    windows: Mutex<BTreeMap<String, Window>>,
    /// The Cloudflare account of each account's vault.
    cloudflare: Mutex<BTreeMap<String, String>>,
    created: Mutex<BTreeMap<String, i64>>,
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

    async fn by_worker(&self, url: &str, cloudflare_account: &str) -> Result<Vec<Account>> {
        let cloudflare = self.cloudflare.lock().map_err(|_| Error::storage())?;
        Ok(self
            .accounts()?
            .values()
            .filter(|a| {
                a.sync_worker_url.as_deref() == Some(url)
                    && cloudflare.get(&a.account_id).map(String::as_str) == Some(cloudflare_account)
            })
            .cloned()
            .collect())
    }

    async fn set_login(&self, was: &Account, account: &Account) -> Result<bool> {
        let mut accounts = self.accounts()?;
        if accounts.values().any(|a| {
            a.login_identity == account.login_identity && a.account_id != account.account_id
        }) {
            return Ok(false);
        }
        match accounts.get_mut(&account.account_id) {
            Some(stored) if *stored == *was => {
                stored.login_identity = account.login_identity.clone();
                stored.password_check = account.password_check.clone();
                stored.totp_seed = account.totp_seed.clone();
                Ok(true)
            }
            _ => Ok(false),
        }
    }

    async fn set_worker(
        &self,
        account_id: &str,
        url: &str,
        cloudflare_account: &str,
    ) -> Result<bool> {
        let mut accounts = self.accounts()?;
        let mut cloudflare = self.cloudflare.lock().map_err(|_| Error::storage())?;
        let Some(account) = accounts.get_mut(account_id) else {
            return Ok(false);
        };
        let moved = account.sync_worker_url.as_deref().is_some_and(|old| {
            old != url || cloudflare.get(account_id).map(String::as_str) != Some(cloudflare_account)
        });
        if moved {
            return Ok(false);
        }
        account.sync_worker_url = Some(url.to_owned());
        cloudflare.insert(account_id.to_owned(), cloudflare_account.to_owned());
        Ok(true)
    }

    async fn record_vault_created(&self, account_id: &str, at_s: i64) -> Result<()> {
        let mut created = self.created.lock().map_err(|_| Error::storage())?;
        created.entry(account_id.to_owned()).or_insert(at_s);
        Ok(())
    }

    async fn vault_created(&self, account_id: &str) -> Result<Option<i64>> {
        let created = self.created.lock().map_err(|_| Error::storage())?;
        Ok(created.get(account_id).copied())
    }

    async fn insert_once(&self, id: &str, expires_at_ms: i64) -> Result<bool> {
        Ok(self.auth.insert_once(id, expires_at_ms).await?)
    }

    async fn count_attempt(&self, key: &str, now_ms: i64) -> Result<i64> {
        Ok(self.auth.count_proof_attempt(key, now_ms).await?)
    }

    async fn blocked_until(&self, key: &str) -> Result<i64> {
        let windows = self.windows.lock().map_err(|_| Error::storage())?;
        Ok(windows.get(key).map_or(0, |row| row.blocked_until))
    }

    async fn count_window(&self, key: &str, limit: i64, now_ms: i64) -> Result<i64> {
        let mut windows = self.windows.lock().map_err(|_| Error::storage())?;
        let Some(row) = windows.get_mut(key) else {
            let first = Window {
                start: now_ms,
                count: 1,
                blocked_until: 0,
            };
            windows.insert(key.to_owned(), first);
            return Ok(0);
        };
        if row.blocked_until > now_ms {
            return Ok(row.blocked_until);
        }
        if now_ms.saturating_sub(row.start) >= 60_000 {
            row.start = now_ms;
            row.count = 1;
        } else if row.count >= limit {
            row.blocked_until = now_ms.saturating_add(60_000);
            row.start = now_ms;
            row.count = 0;
        } else {
            row.count = row.count.saturating_add(1);
        }
        Ok(row.blocked_until)
    }
}
