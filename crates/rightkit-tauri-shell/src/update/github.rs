//! The update host of a public app released on GitHub (feature `update-free`). The app reads `latest.json` from its
//! repository's newest release and downloads the installer from there; it needs no server of ours.
//!
//! GitHub answers a release download with a redirect, so this source has a client of its own that follows one, to the
//! hosts below and no others. Every other update client still follows none. The hosts are not what makes a download
//! safe: its signature is, checked against the same keys as for every suite app.
//!
//! There is no way to give this source a licence or a header: [`GitHubUpdates`] is the only one that builds it.

use std::path::PathBuf;
use std::time::Duration;

use rightkit_license::suite_api;
use tauri::{AppHandle, Url, Wry};

use super::free::{register_free, PublicAuthority};
use super::tauri_transport::{client_policy, SuiteParts};
use super::{TauriUpdateConfig, TauriUpdateTransport, UpdateHost, UpdateHostPolicy, UpdatePolicy};
use crate::host::HostServicesBuilder;

const GITHUB: &str = "github.com";
/// Where GitHub sends a release download (seen on 2026-12-27). If GitHub moves its files, updates stop with a network
/// error until the app is installed again by hand.
const GITHUB_FILES: &str = "release-assets.githubusercontent.com";
/// `latest` to the version's own address, then to the file.
const MAX_REDIRECTS: usize = 2;

/// A public app's update service. The values are compiled into the app; never take them from settings or a page.
#[derive(Debug, Clone, Copy)]
pub struct GitHubUpdates {
    /// `owner/name`.
    pub repository: &'static str,
    /// One timeout for the update transport.
    pub update_timeout: Duration,
    /// What an earlier licensed build stored in the OS credential store, as `(service, account)`.
    pub retired: &'static [(&'static str, &'static str)],
}

impl GitHubUpdates {
    fn parts(&self) -> Result<SuiteParts, String> {
        let endpoint = latest_json(self.repository)
            .ok_or_else(|| format!("{:?} is not a GitHub repository", self.repository))?;
        let config = TauriUpdateConfig {
            endpoint,
            public_key: suite_api::UPDATER_SIGNING_KEY.public_key.to_owned(),
            timeout: self.update_timeout,
            check_timeout: self.update_timeout,
        };
        Ok((config, suite_api::updater_keys()))
    }

    fn host(&self, app: &AppHandle<Wry>) -> Result<UpdateHost, String> {
        let hosts = UpdateHostPolicy::new([GITHUB], [GITHUB])
            .map_err(|error| format!("update policy refused: {error}"))?;
        // `tauri_plugin_updater` must be registered before `setup` runs, as the transport needs.
        let transport = TauriUpdateTransport::from_parts(app.clone(), self.parts()?)
            .map_err(|error| format!("update transport could not start: {error:?}"))?
            .with_client(github_client);
        UpdateHost::new(UpdatePolicy::new(hosts), PublicAuthority, transport)
            .map_err(|error| format!("update host refused: {error:?}"))
    }

    /// As [`FreeUpdates::register`](super::free::FreeUpdates::register).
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

fn latest_json(repository: &str) -> Option<Url> {
    let (owner, name) = repository.split_once('/')?;
    let valid = |part: &str| {
        part.starts_with(|c: char| c.is_ascii_alphanumeric())
            && part
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'))
    };
    if !valid(owner) || !valid(name) {
        return None;
    }
    Url::parse(&format!(
        "https://{GITHUB}/{owner}/{name}/releases/latest/download/latest.json"
    ))
    .ok()
}

/// [`client_policy`], and GitHub's own redirects.
fn github_client(client: reqwest::ClientBuilder) -> reqwest::ClientBuilder {
    client_policy(client).redirect(follow_only(
        "https",
        vec![GITHUB.into(), GITHUB_FILES.into()],
    ))
}

/// Follows at most [`MAX_REDIRECTS`] redirects, each to one of `hosts` by its exact name. Any other redirect is the
/// answer, which the updater refuses.
pub(super) fn follow_only(scheme: &'static str, hosts: Vec<String>) -> reqwest::redirect::Policy {
    reqwest::redirect::Policy::custom(move |attempt| {
        // `previous` starts with the address first asked for.
        if attempt.previous().len() <= MAX_REDIRECTS && listed(attempt.url(), scheme, &hosts) {
            attempt.follow()
        } else {
            attempt.stop()
        }
    })
}

/// A port other than the scheme's own is part of the name, so it is refused unless it is listed.
fn listed(url: &Url, scheme: &str, hosts: &[String]) -> bool {
    let host = url.host_str().unwrap_or_default();
    let name = match url.port() {
        Some(port) => format!("{host}:{port}"),
        None => host.to_owned(),
    };
    url.scheme() == scheme
        && url.username().is_empty()
        && url.password().is_none()
        && hosts.contains(&name)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn updates(repository: &'static str) -> GitHubUpdates {
        GitHubUpdates {
            repository,
            update_timeout: Duration::from_secs(5),
            retired: &[],
        }
    }

    #[test]
    fn the_newest_release_is_asked_for_and_every_suite_key_is_accepted() {
        let (config, keys) = updates("Orthic-Labs/viewright").parts().unwrap();
        assert_eq!(
            config.endpoint.as_str(),
            "https://github.com/Orthic-Labs/viewright/releases/latest/download/latest.json"
        );
        assert_eq!(config.public_key, suite_api::UPDATER_SIGNING_KEY.public_key);
        assert_eq!(keys, suite_api::updater_keys());
    }

    #[test]
    fn only_a_repository_name_is_accepted() {
        for name in [
            "",
            "viewright",
            "/viewright",
            "Orthic-Labs/",
            "Orthic-Labs/viewright/x",
            "Orthic-Labs/..",
            "../viewright",
            "Orthic-Labs/view right",
            "Orthic-Labs/viewright?x",
            "https://github.com/Orthic-Labs/viewright",
        ] {
            assert!(updates(name).parts().is_err(), "{name:?} was accepted");
        }
    }

    #[test]
    fn a_redirect_goes_only_to_githubs_two_hosts_over_https() {
        let hosts = [GITHUB.to_owned(), GITHUB_FILES.to_owned()];
        for (url, allowed) in [
            ("https://github.com/a/b/releases/download/v1/x", true),
            ("https://release-assets.githubusercontent.com/x?sig=1", true),
            ("https://release-assets.githubusercontent.com:443/x", true),
            ("https://release-assets.githubusercontent.com:8443/x", false),
            ("http://release-assets.githubusercontent.com/x", false),
            ("https://user@release-assets.githubusercontent.com/x", false),
            ("https://raw.githubusercontent.com/x", false),
            ("https://githubusercontent.com/x", false),
            (
                "https://release-assets.githubusercontent.com.example.com/x",
                false,
            ),
            ("https://xrelease-assets.githubusercontent.com/x", false),
            (
                "https://example.com/release-assets.githubusercontent.com",
                false,
            ),
        ] {
            assert_eq!(
                listed(&Url::parse(url).unwrap(), "https", &hosts),
                allowed,
                "{url}"
            );
        }
    }
}
