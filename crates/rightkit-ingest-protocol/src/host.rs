//! The names an installed app owns. The crates of the ingestion engine name no product: the app
//! supplies one [`IngestHostConfig`] and every process installs it first.
//!
//! These values are an installed app's data. Changing one looks like a lost library, key, licence
//! or sync zone.

use std::sync::OnceLock;

/// The CloudKit names both ends of the sync share. The phone app declares the same ones.
#[derive(Debug, Clone, Copy)]
pub struct CloudNames {
    pub container: &'static str,
    pub zone: &'static str,
    pub subscription: &'static str,
    /// The on/off and device identity file in the sync folder.
    pub settings_file: &'static str,
    /// The key of the job-request state inside the sync ledger's `extras`.
    pub requests_extras_key: &'static str,
    /// The device name this computer publishes when it has none of its own.
    pub default_device_name: &'static str,
}

/// The licence identity both processes must agree on to open the same record.
#[derive(Debug, Clone, Copy)]
pub struct LicenceNames {
    /// The key the licence service matches and every token is minted for.
    pub app_key: &'static str,
    /// The brand host the licence client calls (HTTPS only).
    pub host: &'static str,
    /// The credential-store service that holds the licence record and the device id.
    pub credential_service: &'static str,
    /// The account that holds the device id in that service.
    pub device_account: &'static str,
    /// The argument with which the engine asks the app's own executable for its entitlements.
    pub entitlements_arg: &'static str,
}

#[derive(Debug, Clone, Copy)]
pub struct IngestHostConfig {
    /// The name shown to the user in messages.
    pub product: &'static str,
    /// The folder in the user's data directory that holds settings, history and logs.
    pub data_folder: &'static str,
    /// The engine's name in its `hello` frame, its log family and its stderr prefix.
    pub engine_name: &'static str,
    /// The version of the app's engine binary, reported in `hello` and in crash reports: not this
    /// crate's.
    pub engine_version: &'static str,
    /// The release version of the app, shown by its health report.
    pub app_version: &'static str,
    /// The file name of the app's desktop executable, without a suffix.
    pub app_binary: &'static str,
    /// The marker file that records the browser kind inside a sign-in profile.
    pub browser_marker: &'static str,
    /// The user agent of the app's plain HTTP requests.
    pub user_agent: &'static str,
    /// The environment variable that overrides the bundled TLS client library.
    pub tls_client_env: &'static str,
    pub licence: LicenceNames,
    pub cloud: CloudNames,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HostConfigError {
    /// A name is empty.
    EmptyName(&'static str),
    /// The data folder or a file name holds a path separator.
    NotAFileName(&'static str),
}

impl std::fmt::Display for HostConfigError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::EmptyName(field) => write!(f, "the ingest host config has no {field}"),
            Self::NotAFileName(field) => {
                write!(
                    f,
                    "the ingest host config's {field} is not a plain file name"
                )
            }
        }
    }
}

impl std::error::Error for HostConfigError {}

static HOST: OnceLock<IngestHostConfig> = OnceLock::new();

/// Validate and store the config. First call in every process; the first config stays.
pub fn install(config: IngestHostConfig) -> Result<(), HostConfigError> {
    for (field, value) in [
        ("product", config.product),
        ("engine_name", config.engine_name),
        ("licence.app_key", config.licence.app_key),
        ("licence.host", config.licence.host),
        (
            "licence.credential_service",
            config.licence.credential_service,
        ),
        ("licence.device_account", config.licence.device_account),
        ("cloud.container", config.cloud.container),
        ("cloud.zone", config.cloud.zone),
        ("cloud.subscription", config.cloud.subscription),
        (
            "cloud.requests_extras_key",
            config.cloud.requests_extras_key,
        ),
    ] {
        if value.is_empty() {
            return Err(HostConfigError::EmptyName(field));
        }
    }
    for (field, value) in [
        ("data_folder", config.data_folder),
        ("app_binary", config.app_binary),
        ("browser_marker", config.browser_marker),
        ("cloud.settings_file", config.cloud.settings_file),
    ] {
        if value.is_empty() || value.contains(['/', '\\']) || value == "." || value == ".." {
            return Err(HostConfigError::NotAFileName(field));
        }
    }
    HOST.get_or_init(|| config);
    Ok(())
}

/// The installed config. There is no default: a guessed one would open another data folder or
/// credential item, so a process that skipped [`install`] ends here.
pub fn host() -> &'static IngestHostConfig {
    match HOST.get() {
        Some(config) => config,
        None => {
            eprintln!("no ingest host is installed (host::install)");
            std::process::abort();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::{host_config, install_host};

    #[test]
    fn install_accepts_the_complete_config_and_host_returns_it() {
        install_host();
        let config = host();
        assert_eq!(config.product, "Test Product");
        assert_eq!(config.cloud.zone, "TestZone");
        assert_eq!(config.licence.credential_service, "test-credential-service");
    }

    #[test]
    fn install_rejects_each_empty_required_name_by_its_field() {
        let base = host_config();
        let cases: Vec<(IngestHostConfig, &'static str)> = vec![
            (
                IngestHostConfig {
                    product: "",
                    ..base
                },
                "product",
            ),
            (
                IngestHostConfig {
                    engine_name: "",
                    ..base
                },
                "engine_name",
            ),
            (
                IngestHostConfig {
                    licence: LicenceNames {
                        app_key: "",
                        ..base.licence
                    },
                    ..base
                },
                "licence.app_key",
            ),
            (
                IngestHostConfig {
                    licence: LicenceNames {
                        host: "",
                        ..base.licence
                    },
                    ..base
                },
                "licence.host",
            ),
            (
                IngestHostConfig {
                    licence: LicenceNames {
                        credential_service: "",
                        ..base.licence
                    },
                    ..base
                },
                "licence.credential_service",
            ),
            (
                IngestHostConfig {
                    licence: LicenceNames {
                        device_account: "",
                        ..base.licence
                    },
                    ..base
                },
                "licence.device_account",
            ),
            (
                IngestHostConfig {
                    cloud: CloudNames {
                        container: "",
                        ..base.cloud
                    },
                    ..base
                },
                "cloud.container",
            ),
            (
                IngestHostConfig {
                    cloud: CloudNames {
                        zone: "",
                        ..base.cloud
                    },
                    ..base
                },
                "cloud.zone",
            ),
            (
                IngestHostConfig {
                    cloud: CloudNames {
                        subscription: "",
                        ..base.cloud
                    },
                    ..base
                },
                "cloud.subscription",
            ),
            (
                IngestHostConfig {
                    cloud: CloudNames {
                        requests_extras_key: "",
                        ..base.cloud
                    },
                    ..base
                },
                "cloud.requests_extras_key",
            ),
        ];
        for (config, field) in cases {
            assert_eq!(
                install(config),
                Err(HostConfigError::EmptyName(field)),
                "{field}"
            );
        }
    }

    #[test]
    fn install_rejects_file_names_that_are_empty_have_separators_or_are_dot_segments() {
        let base = host_config();
        for bad in ["a/b", "a\\b", "/abs", ".", "..", ""] {
            let cases = [
                (
                    IngestHostConfig {
                        data_folder: bad,
                        ..base
                    },
                    "data_folder",
                ),
                (
                    IngestHostConfig {
                        app_binary: bad,
                        ..base
                    },
                    "app_binary",
                ),
                (
                    IngestHostConfig {
                        browser_marker: bad,
                        ..base
                    },
                    "browser_marker",
                ),
                (
                    IngestHostConfig {
                        cloud: CloudNames {
                            settings_file: bad,
                            ..base.cloud
                        },
                        ..base
                    },
                    "cloud.settings_file",
                ),
            ];
            for (config, field) in cases {
                assert_eq!(
                    install(config),
                    Err(HostConfigError::NotAFileName(field)),
                    "{field} = {bad:?}"
                );
            }
        }
    }

    #[test]
    fn host_config_errors_name_the_offending_field_in_their_message() {
        assert_eq!(
            HostConfigError::EmptyName("product").to_string(),
            "the ingest host config has no product"
        );
        assert_eq!(
            HostConfigError::NotAFileName("data_folder").to_string(),
            "the ingest host config's data_folder is not a plain file name"
        );
    }

    #[test]
    fn a_later_install_does_not_replace_the_first_config() {
        install_host();
        let other = IngestHostConfig {
            product: "Other Product",
            ..host_config()
        };
        assert_eq!(install(other), Ok(()));
        assert_eq!(host().product, "Test Product");
    }
}
