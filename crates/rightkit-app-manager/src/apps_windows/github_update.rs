//! The host app's own update from a GitHub `releases/latest` feed with a pinned installer: asking
//! the feed, and downloading, verifying and starting the installer. These are the two steps an
//! [`UpdateHost`](crate::apps::self_update::UpdateHost) does for
//! [`SelfUpdater`](crate::apps::self_update::SelfUpdater). Failure reasons are the codes of
//! [`release_feed`](crate::apps::release_feed) and [`pinned_update`](super::pinned_update).

use super::pinned_update::{self, InstallerDownload};
use crate::apps::release_feed::{self as feed, FeedRules, Release};
use crate::apps::self_update::InstallStep;
use rightkit_child_process::OwnedCommand;
use rightkit_http::HttpError;
use rightkit_http::client::{Client, Request};
use std::path::Path;
use std::time::Duration;

/// What differs between hosts.
#[derive(Clone, Copy)]
pub struct GithubUpdate {
    /// `https://host/path` of the feed; `None` when the host has no source.
    pub feed_url: Option<&'static str>,
    /// The only host the installer may be downloaded from.
    pub download_host: &'static str,
    /// The installer asset's exact name.
    pub asset_name: &'static str,
    pub user_agent: &'static str,
    /// The running version, `major.minor.patch`.
    pub current_version: &'static str,
    pub feed_timeout: Duration,
    pub download_timeout: Duration,
    pub max_installer_bytes: u64,
    /// Version-resource strings the installer must carry exactly.
    pub binding: &'static [(&'static str, &'static str)],
    /// The reason code for an installer whose binding strings differ.
    pub wrong_product: &'static str,
    pub installer_args: &'static [&'static str],
    pub installer_env: &'static [(&'static str, &'static str)],
    /// The host's pinned https client for one host name.
    pub client: fn(&str, Duration) -> Result<Client, HttpError>,
    /// Refuses with a reason code unless the held file is signed by the host's publisher.
    pub verify_publisher: fn(&std::fs::File) -> Result<(), &'static str>,
    /// An event name with its fields.
    pub log: fn(&str, &[(&str, &str)]),
}

impl GithubUpdate {
    /// The newer release, `None` when up to date.
    pub fn fetch(&self) -> Result<Option<Release>, &'static str> {
        let url = self.feed_url.ok_or("not_configured")?;
        let (host, path) = feed::split_feed(url).ok_or("bad_feed")?;
        let mut request = Request::get(format!("https://{host}{path}"));
        for (name, value) in [
            ("Accept", "application/vnd.github+json"),
            ("X-GitHub-Api-Version", "2022-11-28"),
            ("User-Agent", self.user_agent),
        ] {
            request = request.secret_header(name, value);
        }
        let response = (self.client)(host, self.feed_timeout)
            .and_then(|client| client.send_any(&request))
            .map_err(|_| "unreachable")?;
        if let Err(reason) = feed::status_reason(response.status) {
            if response.status != 200 && !matches!(response.status, 403 | 429) {
                (self.log)(
                    "update_check_status",
                    &[("status", &response.status.to_string()), ("url", url)],
                );
            }
            return Err(reason);
        }
        feed::parse_release(
            response.body.as_ref(),
            &FeedRules {
                asset_name: self.asset_name,
                download_host: self.download_host,
                current_version: self.current_version,
            },
        )
    }

    /// Downloads `release` to `part`, publishes it as `file`, verifies it and starts it detached,
    /// holding it unwritable until it has started.
    pub fn download_and_launch(
        &self,
        release: &Release,
        part: &Path,
        file: &Path,
        step: &dyn Fn(InstallStep),
    ) -> Result<(), &'static str> {
        let client = (self.client)(self.download_host, self.download_timeout)
            .map_err(|_| "download_failed")?;
        let held = pinned_update::fetch_verified(
            &client,
            &InstallerDownload {
                host: self.download_host,
                path: &release.path,
                headers: &[
                    ("User-Agent", self.user_agent),
                    ("Accept", "application/octet-stream"),
                ],
                size: release.size,
                sha256: &release.sha256,
                version: &release.version,
                max_bytes: self.max_installer_bytes,
                binding: self.binding,
            },
            part,
            file,
            self.verify_publisher,
            |done, total| step(InstallStep::Received { done, total }),
            || step(InstallStep::Preparing),
        )
        .map_err(|reason| match reason {
            "wrong_product" => self.wrong_product,
            other => other,
        })?;
        step(InstallStep::Installing);
        let mut installer = OwnedCommand::new(file);
        installer
            .command_mut()
            .args(self.installer_args)
            .envs(self.installer_env.iter().copied());
        installer
            .spawn_uncontained_detached()
            .map_err(|_| "cannot_run")?;
        drop(held);
        Ok(())
    }
}
