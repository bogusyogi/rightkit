use super::*;

impl SqliteSettingsRepo {
    pub fn setting_get(&self, key: &str) -> Result<Option<String>, String> {
        let started = std::time::Instant::now();
        let app = &self.app;
        let k = key.to_string();
        let r = with_reader(app, |c| db::get_setting(c, &k));
        record(OP_GET_SETTING, started);
        r
    }

    pub fn setting_set(&self, key: &str, value: &str) -> Result<(), String> {
        let started = std::time::Instant::now();
        let app = &self.app;
        let k = key.to_string();
        let v = value.to_string();
        let r = with_writer(app, |c| db::set_setting(c, &k, &v));
        record(OP_SET_SETTING, started);
        r
    }
}

// Service state

pub(crate) struct SqliteServiceStateRepo {
    pub(crate) app: StateRef,
}

impl SqliteServiceStateRepo {
    pub fn get_history_id(&self, account_id: &str) -> Result<Option<String>, String> {
        let started = std::time::Instant::now();
        let app = &self.app;
        let aid = account_id.to_string();
        let r = with_reader(app, |c| db::get_history_id(c, &aid));
        record(OP_GET_HISTORY_ID, started);
        r
    }

    /// Messages an earlier sync could not fetch and that are due again (`db::missing_messages`).
    pub fn missing_messages(&self, account_id: &str, limit: usize) -> Result<Vec<String>, String> {
        with_reader(&self.app, |c| db::missing_messages(c, account_id, limit))
    }

    pub fn try_acquire_sync_lease(
        &self,
        account_id: &str,
        owner: &str,
        ttl_ms: i64,
    ) -> Result<bool, String> {
        let started = std::time::Instant::now();
        let app = &self.app;
        let aid = account_id.to_string();
        let o = owner.to_string();
        let r = with_writer(app, |c| db::try_acquire_sync_lease(c, &aid, &o, ttl_ms));
        record(OP_TRY_ACQUIRE_LEASE, started);
        r
    }

    pub fn release_sync_lease(&self, account_id: &str) -> Result<(), String> {
        let started = std::time::Instant::now();
        let app = &self.app;
        let aid = account_id.to_string();
        let r = with_writer(app, |c| db::release_sync_lease(c, &aid));
        record(OP_RELEASE_LEASE, started);
        r
    }
}

// Credentials

pub(crate) struct KeychainCredentialRepo;

/// Per-account refresh token key. The host's `oauth_prefix` naming
/// must NOT change without a credential migration — the keychain entries
/// written by previous builds live under this prefix on every user's disk.
fn refresh_key(account_id: &str) -> String {
    crate::credential_store::oauth_name(account_id)
}

impl KeychainCredentialRepo {
    pub fn read_refresh_token(&self, account_id: &str) -> Option<String> {
        crate::credential_store::read_named(&refresh_key(account_id))
    }
}
