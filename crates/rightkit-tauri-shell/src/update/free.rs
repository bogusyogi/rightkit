//! The update host of a suite app that sells nothing (feature `update-free`): every release on the app's
//! feed is for everyone, no request carries a key, and what an earlier licensed build stored is removed.
//!
//! The feed must answer a request without credentials with the newest release, and that release's artifact
//! must be downloadable without one.

use std::path::{Path, PathBuf};
use std::time::Duration;

use rightkit_credentials::{Config, Namespace, Store, WindowsTarget};
use tauri::{AppHandle, Url, Wry};

use super::{
    tauri_transport::{suite_parts, SuiteParts},
    BindingToken, RequestHeaders, TauriUpdateTransport, TransportError, UpdateAuthority,
    UpdateHost, UpdatePolicy, UpdateRefusal, UpdateRoute,
};
use crate::host::{HostServicesBuilder, ServiceTrust};

/// Allows both routes and adds nothing to a request.
pub struct PublicAuthority;

impl UpdateAuthority for PublicAuthority {
    fn begin(&self, _: UpdateRoute) -> Result<BindingToken, UpdateRefusal> {
        Ok(BindingToken::new(()))
    }

    fn with_release(&self, binding: &BindingToken, _: &str) -> BindingToken {
        binding.clone()
    }

    fn validate(&self, _: &BindingToken) -> Result<(), UpdateRefusal> {
        Ok(())
    }

    fn authorize(&self, _: &BindingToken, _: &Url) -> Result<RequestHeaders, UpdateRefusal> {
        Ok(RequestHeaders::none())
    }
}

/// A free app's update service.
#[derive(Debug, Clone, Copy)]
pub struct FreeUpdates {
    pub app_key: &'static str,
    /// One timeout for the update transport.
    pub update_timeout: Duration,
    /// What an earlier licensed build stored in the OS credential store, as `(service, account)`.
    pub retired: &'static [(&'static str, &'static str)],
}

impl FreeUpdates {
    /// The suite transport's settings and keys, rotated ones included.
    fn parts(&self) -> Result<SuiteParts, TransportError> {
        suite_parts(self.app_key, self.update_timeout)
    }

    fn host(&self, app: &AppHandle<Wry>) -> Result<UpdateHost, String> {
        let policy = UpdatePolicy::right_suite(self.app_key)
            .map_err(|error| format!("update policy refused: {error}"))?;
        // The suite transport, so a release signed by a rotated suite key is still accepted.
        // `tauri_plugin_updater` must be registered before `setup` runs, as the transport needs.
        let transport = self
            .parts()
            .and_then(|parts| TauriUpdateTransport::from_parts(app.clone(), parts))
            .map_err(|error| format!("update transport could not start: {error:?}"))?;
        UpdateHost::new(policy, PublicAuthority, transport)
            .map_err(|error| format!("update host refused: {error:?}"))
    }

    /// Register the update service, trusting only `windows`, and start removing what a licensed build
    /// left. `data_root` is the app's data folder, or why it has none. A failure to configure goes to
    /// `unavailable` and leaves the service unregistered.
    pub fn register(
        &self,
        builder: HostServicesBuilder,
        app: &AppHandle<Wry>,
        data_root: Result<PathBuf, String>,
        windows: &[&str],
        unavailable: impl FnOnce(String),
    ) -> HostServicesBuilder {
        register_free(
            self.host(app),
            self.retired,
            builder,
            data_root,
            windows,
            unavailable,
        )
    }
}

/// What [`FreeUpdates::register`] says, for whichever source `host` reads.
pub(super) fn register_free(
    host: Result<UpdateHost, String>,
    retired: &'static [(&'static str, &'static str)],
    builder: HostServicesBuilder,
    data_root: Result<PathBuf, String>,
    windows: &[&str],
    unavailable: impl FnOnce(String),
) -> HostServicesBuilder {
    if let Ok(root) = data_root {
        // A credential store can block, so not on the thread that starts the app.
        if !root.join(REMOVED).exists() {
            std::thread::spawn(move || remove_license(retired, &root));
        }
    }
    match host {
        Ok(host) => builder.update(ServiceTrust::for_labels(windows.iter().copied()), host),
        Err(error) => {
            unavailable(error);
            builder
        }
    }
}

/// Present once everything a licensed build left is gone.
const REMOVED: &str = "license-removed";

/// Removes the stored items and the `license` folder. What cannot be removed now is tried again at the
/// next start.
fn remove_license(retired: &[(&str, &str)], data_root: &Path) {
    let mut removed = true;
    for &(service, account) in retired {
        match Namespace::new(service) {
            Ok(namespace) => {
                for namespace in stored_under(namespace) {
                    removed &= Store::open(Config::new(namespace)).delete(account).is_ok();
                }
            }
            Err(_) => removed = false,
        }
    }
    let folder = data_root.join("license");
    if folder.symlink_metadata().is_ok() {
        removed &= std::fs::remove_dir_all(&folder).is_ok();
    }
    if removed {
        let _ = std::fs::write(data_root.join(REMOVED), b"");
    }
}

/// The names an item may be under. Releases that used the `keyring` crate wrote Windows entries as
/// `account.service`, later ones as `service/account`; on the other systems both are the same item.
fn stored_under(namespace: Namespace) -> [Namespace; 2] {
    let keyring = namespace
        .clone()
        .windows_target(WindowsTarget::KeyringCompat);
    [namespace, keyring]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_free_app_may_take_any_release_and_sends_no_key() {
        let url = Url::parse("https://updates.example.com/build").unwrap();
        for route in [UpdateRoute::Public, UpdateRoute::Private] {
            let binding = PublicAuthority.begin(route).unwrap();
            PublicAuthority.validate(&binding).unwrap();
            let headers = PublicAuthority.authorize(&binding, &url).unwrap();
            assert_eq!(
                format!("{headers:?}"),
                format!("{:?}", RequestHeaders::none())
            );
        }
    }

    #[test]
    fn both_windows_names_of_a_stored_item_are_removed() {
        let names = stored_under(Namespace::new("app.example.updates").unwrap())
            .map(|namespace| namespace.windows_target_name("activation"));
        assert_eq!(
            names,
            [
                "app.example.updates/activation",
                "activation.app.example.updates"
            ]
        );
    }

    #[test]
    fn a_free_host_accepts_every_suite_updater_key() {
        let free = FreeUpdates {
            app_key: "viewright",
            update_timeout: Duration::from_secs(5),
            retired: &[],
        };
        let (_, keys) = free.parts().unwrap();
        assert!(!keys.is_empty());
        assert_eq!(keys, rightkit_license::suite_api::updater_keys());
    }

    #[test]
    fn the_licence_folder_goes_once_and_is_marked_gone() {
        let root = tempfile::tempdir().unwrap();
        std::fs::create_dir(root.path().join("license")).unwrap();
        std::fs::write(root.path().join("license/operation.lock"), b"").unwrap();
        // No stored items: a test never touches the real credential store.
        remove_license(&[], root.path());
        assert!(!root.path().join("license").exists());
        assert!(root.path().join(REMOVED).exists());
    }
}
