//! From an account to the Google client the agent's Gmail adapters act with: the lock first, then
//! the stored credentials. The one place the adapters get a client from.

use crate::engine_api::StateRef;
use crate::google::Google;
use crate::AppState;
use std::sync::Arc;

/// Makes the client of one account.
pub(super) type Connect = dyn Fn(&AppState, &str) -> Result<Google, String> + Send + Sync;

pub(super) struct GmailAccounts {
    pub(super) app: StateRef,
    pub(super) connect: Arc<Connect>,
}

impl GmailAccounts {
    pub(super) fn new(app: StateRef) -> Self {
        GmailAccounts {
            app,
            connect: Arc::new(from_stored_credentials),
        }
    }

    /// The account's client, or `None` without credentials or while the app is locked. The gate
    /// checked the lock before; this is right before use.
    pub(super) fn client(&self, account: &str) -> Option<Google> {
        let state = self.app.app_state();
        if crate::db_gate::is_locked(state) {
            return None;
        }
        (self.connect)(state, account).ok()
    }
}

fn from_stored_credentials(state: &AppState, account: &str) -> Result<Google, String> {
    let (cid, secret, refresh) =
        crate::engine_api::creds::workspace_creds_for_state(state, account)?;
    Ok(Google::new(cid, secret, refresh))
}
