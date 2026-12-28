//! One application's sync key on this computer: the key in the OS credential store and the
//! sessions that hand it to another of the owner's computers.
use rightkit_credentials::{Config, Namespace, Store};

use crate::manager::KeyManager;
use crate::session::DeviceSessions;
use crate::transfer::TransferContext;

pub struct HostKeys {
    namespace: &'static str,
    app: &'static str,
    account: &'static str,
    open: fn(Namespace) -> Result<Store, String>,
    sessions: DeviceSessions,
}

/// Refused while the credential store is not durable: a key kept there would be lost.
fn open_os_store(namespace: Namespace) -> Result<Store, String> {
    let store = Store::open(Config::new(namespace));
    if store.is_durable() {
        Ok(store)
    } else {
        Err("the OS credential store is guarded or unavailable on this computer".into())
    }
}

impl HostKeys {
    pub const fn new(
        namespace: &'static str,
        app: &'static str,
        account: &'static str,
    ) -> HostKeys {
        HostKeys {
            namespace,
            app,
            account,
            open: open_os_store,
            sessions: DeviceSessions::new(),
        }
    }

    /// Keys in a store of the test's own, never the computer's.
    #[cfg(all(test, feature = "runtime"))]
    pub(crate) const fn in_store(
        namespace: &'static str,
        account: &'static str,
        open: fn(Namespace) -> Result<Store, String>,
    ) -> HostKeys {
        HostKeys {
            namespace,
            app: "test.rightkit",
            account,
            open,
            sessions: DeviceSessions::new(),
        }
    }

    pub fn app(&self) -> &'static str {
        self.app
    }

    /// A store of the same kind as the key's, for what else this application keeps beside it.
    #[cfg(feature = "membership")]
    pub(crate) fn store_beside(&self, name: &str) -> Result<Store, String> {
        let namespace = Namespace::new(format!("{}.{name}", self.namespace));
        (self.open)(namespace.map_err(|e| e.to_string())?)
    }

    pub fn manager(&self) -> Result<KeyManager, String> {
        let namespace = Namespace::new(self.namespace.to_string()).map_err(|e| e.to_string())?;
        KeyManager::new((self.open)(namespace)?, self.account).map_err(|e| e.to_string())
    }

    fn context(&self) -> Result<TransferContext, String> {
        TransferContext::new(self.app, self.account).map_err(|e| e.to_string())
    }

    /// Makes the key when there is none. `true` when it was made now.
    pub fn create(&self) -> Result<bool, String> {
        self.manager()?
            .create_if_absent()
            .map(|(_, created)| created)
            .map_err(|e| e.to_string())
    }

    /// [`HostKeys::create`] for a key that replaces one the owner gave up as lost
    /// ([`crate::KeyManager::create_replacement`]).
    pub fn create_replacement(&self, above: u32) -> Result<bool, String> {
        self.manager()?
            .create_replacement(above)
            .map(|(_, created)| created)
            .map_err(|e| e.to_string())
    }

    pub fn enrolled(&self) -> bool {
        self.manager()
            .and_then(|m| m.is_enrolled().map_err(|e| e.to_string()))
            .unwrap_or(false)
    }

    pub fn request_begin(&self, label: &str) -> Result<Vec<u8>, String> {
        self.sessions.request_begin(self.context()?, label)
    }

    pub fn request_offer(&self, offer: &[u8]) -> Result<(Vec<u8>, String), String> {
        self.sessions.request_offer(offer)
    }

    pub fn request_accept(&self, typed: &str, transfer: &[u8]) -> Result<(), String> {
        self.sessions
            .request_accept(typed, transfer, || self.manager())
    }

    pub fn approve_begin(
        &self,
        device: &str,
        begin: &[u8],
    ) -> Result<(Vec<u8>, Option<String>), String> {
        self.sessions.approve_begin(self.context()?, device, begin)
    }

    pub fn approve_reveal(&self, device: &str, reveal: &[u8]) -> Result<(), String> {
        self.sessions.approve_reveal(device, reveal)
    }

    pub fn approve_show(&self) -> Result<(Option<String>, String, String), String> {
        self.sessions.approve_show()
    }

    pub fn approve_commit(&self, typed: &str) -> Result<(), String> {
        self.sessions.approve_commit(typed, &self.manager()?)
    }

    pub fn approve_take_transfer(&self, device: &str) -> Option<Vec<u8>> {
        self.sessions.approve_take_transfer(device)
    }
}
