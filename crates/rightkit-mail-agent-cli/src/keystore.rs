//! The pairing key, read ONLY from the OS credential store through
//! `rightkit-credentials`. The host names an entry separate from its database key.
//! No flag, argument, environment variable or file supplies or overrides it.

use crate::AgentCliConfig;
use rightkit_credentials::{Config, Namespace, Store, WindowsTarget};

/// The account name of the entry: Windows targets carry the prefix, so theirs is shorter.
pub fn account(config: &AgentCliConfig, windows: bool) -> &'static str {
    if windows {
        config.key_windows_account
    } else {
        config.key_item
    }
}

/// Where the pairing key comes from. The only production source is the OS store.
pub trait KeySource {
    /// `Ok(None)` when no key is stored; `Err` when the store itself failed.
    fn pairing_key(&self) -> Result<Option<String>, String>;
}

pub struct OsKeys<'a> {
    pub config: &'a AgentCliConfig,
}

impl KeySource for OsKeys<'_> {
    fn pairing_key(&self) -> Result<Option<String>, String> {
        let unavailable = || "credential store unavailable".to_string();
        let namespace = Namespace::new(self.config.keychain_service)
            .map_err(|_| unavailable())?
            .windows_target(WindowsTarget::Slash {
                prefix: Some(self.config.windows_prefix.to_string()),
            });
        let secret = Store::open(Config::new(namespace))
            .get(account(self.config, cfg!(windows)))
            .map_err(|_| unavailable())?;
        let key = secret
            .map(|s| {
                s.expose_str()
                    .map(str::to_string)
                    .map_err(|_| unavailable())
            })
            .transpose()?;
        Ok(key.filter(|k| !k.trim().is_empty()))
    }
}
