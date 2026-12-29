use super::*;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use crate::update::TauriUpdateConfig;
use tauri::Url;

const GATED: &str = "rightapps-license-gate.adrdsouza.workers.dev";
const PUBLIC: &str = "pub-6c73208d46c245a9b4881d5e02f6b618.r2.dev";

fn url(text: &str) -> Url {
    Url::parse(text).unwrap()
}

#[test]
fn the_check_host_and_the_artifact_hosts_are_allowed_for_the_app() {
    let hosts = UpdateHostPolicy::right_suite("coderight").unwrap();
    for allowed in [
        "https://api.orthiclabs.com/v1/apps/coderight/releases/latest.json",
        "https://api.orthiclabs.com/v1/apps/coderight/releases/status.json",
        &format!("https://{GATED}/coderight/updates/windows/current/CodeRight_x64-setup.exe"),
        &format!(
            "https://{PUBLIC}/coderight/installers/windows/current/CodeRight_x64-setup.exe"
        ),
    ] {
        assert!(hosts.allows(&url(allowed)), "{allowed}");
    }
}

#[test]
fn the_legacy_host_lookalikes_and_unsafe_urls_are_refused() {
    let hosts = UpdateHostPolicy::right_suite("coderight").unwrap();
    for refused in [
        "http://api.orthiclabs.com/latest.json",
        "https://api.orthiclabs.com:8443/latest.json",
        "https://user@api.orthiclabs.com/latest.json",
        // The retired host (sellright#331): its 301s are never followed, so it is not allowlisted.
        "https://api.spoares.com/v1/apps/coderight/releases/latest.json",
        "https://api.orthiclabs.com.evil.com/v1/apps/coderight/releases/latest.json",
        "https://evilapi.orthiclabs.com/v1/apps/coderight/releases/latest.json",
        "https://api.coderight.cc/releases/status.json",
        "https://evil.example/coderight/updates/windows/current/CodeRight_x64-setup.exe",
        &format!("https://{PUBLIC}.evil.com/coderight/x"),
    ] {
        assert!(!hosts.allows(&url(refused)), "{refused}");
    }
}

#[test]
fn viewright_never_receives_the_gated_host() {
    let hosts = UpdateHostPolicy::right_suite("viewright").unwrap();
    assert!(!hosts.allows(&url(&format!("https://{GATED}/viewright/updates/x"))));
    assert!(hosts.allows(&url(&format!("https://{PUBLIC}/viewright/installers/x"))));
    let mail = UpdateHostPolicy::right_suite("mailright").unwrap();
    assert!(mail.allows(&url(&format!("https://{GATED}/mailright/updates/x"))));
}

// ---- the release-status command's host side ----------------------------------------------------

struct Seen(Arc<Mutex<Vec<String>>>);

impl UpdateTransport for Seen {
    fn check(&self, _: &RequestAuthorizer<'_>) -> Result<Option<ReleaseInfo>, TransportError> {
        Err(TransportError::Failed)
    }
    fn download(
        &self,
        _: &ReleaseInfo,
        _: &RequestAuthorizer<'_>,
        _: &mut dyn FnMut(u64, Option<u64>) -> bool,
    ) -> Result<StagedArtifact, TransportError> {
        Err(TransportError::Failed)
    }
    fn staged_identity(&self, _: &StagedArtifact) -> Result<StagedIdentity, TransportError> {
        Err(TransportError::Failed)
    }
    fn install(&self, _: StagedArtifact) -> Result<(), TransportError> {
        Err(TransportError::Failed)
    }
    fn release_status(&self, url: &Url) -> Result<ReleaseStatusView, TransportError> {
        self.0.lock().unwrap().push(url.to_string());
        Ok(ReleaseStatusView {
            schema: 1,
            app_key: "viewright".into(),
            platform: None,
            patch_version: Some("1.0.0".into()),
            update_version: None,
        })
    }
}

struct NoAuthority;

impl UpdateAuthority for NoAuthority {
    fn begin(&self, _: UpdateRoute) -> Result<BindingToken, UpdateRefusal> {
        Err(UpdateRefusal::NotLicensed)
    }
    fn with_release(&self, binding: &BindingToken, _: &str) -> BindingToken {
        binding.clone()
    }
    fn validate(&self, _: &BindingToken) -> Result<(), UpdateRefusal> {
        Err(UpdateRefusal::NotLicensed)
    }
    fn authorize(&self, _: &BindingToken, _: &Url) -> Result<RequestHeaders, UpdateRefusal> {
        Err(UpdateRefusal::NotLicensed)
    }
}

fn host(policy: UpdatePolicy) -> (UpdateHost, Arc<Mutex<Vec<String>>>) {
    let seen = Arc::new(Mutex::new(Vec::new()));
    let host = UpdateHost::new(policy, NoAuthority, Seen(Arc::clone(&seen))).unwrap();
    (host, seen)
}

#[test]
fn release_status_reads_the_contracts_url_through_the_transport() {
    let (host, seen) = host(UpdatePolicy::right_suite("viewright").unwrap());
    let view = host.release_status().unwrap();
    assert_eq!(view.patch_version.as_deref(), Some("1.0.0"));
    // Without the platform the endpoint answers the latest release of any platform (#1069).
    let asked = if cfg!(windows) {
        "https://api.orthiclabs.com/v1/apps/viewright/releases/status.json?platform=windows"
    } else if cfg!(target_os = "macos") {
        "https://api.orthiclabs.com/v1/apps/viewright/releases/status.json?platform=darwin"
    } else {
        "https://api.orthiclabs.com/v1/apps/viewright/releases/status.json?platform=linux"
    };
    assert_eq!(seen.lock().unwrap().as_slice(), [asked]);
    // The answer is closed: exactly the fields `isReleaseStatus` accepts.
    assert_eq!(
        serde_json::to_value(&view).unwrap(),
        serde_json::json!({
            "schema": 1, "appKey": "viewright", "platform": null,
            "patchVersion": "1.0.0", "updateVersion": null
        })
    );
}

#[test]
fn the_licensed_host_policy_reads_the_release_status_from_the_contract() {
    let (host, seen) = host(right_suite_update_policy("viewright").unwrap());
    host.release_status().unwrap();
    let seen = seen.lock().unwrap();
    assert_eq!(seen.len(), 1);
    assert!(
        seen[0].starts_with(
            "https://api.orthiclabs.com/v1/apps/viewright/releases/status.json?platform="
        ),
        "{}",
        seen[0]
    );
}
#[test]
fn release_status_without_a_url_or_with_a_disallowed_host_is_unsupported_and_never_read() {
    let unsupported =
        UpdateHostError::new(UpdateErrorCode::Unsupported, UpdateMessage::Unsupported);
    let hosts = UpdateHostPolicy::right_suite("viewright").unwrap();
    let (none, seen) = host(UpdatePolicy::new(hosts.clone()));
    assert_eq!(none.release_status().unwrap_err(), unsupported);
    for refused in [
        "https://api.spoares.com/v1/apps/viewright/releases/status.json",
        "http://api.orthiclabs.com/v1/apps/viewright/releases/status.json",
        "https://evil.example/status.json",
    ] {
        let (h, seen2) =
            host(UpdatePolicy::new(hosts.clone()).release_status_url(url(refused)));
        assert_eq!(h.release_status().unwrap_err(), unsupported, "{refused}");
        assert!(seen2.lock().unwrap().is_empty(), "{refused} was read");
    }
    assert!(seen.lock().unwrap().is_empty());
}

#[test]
fn a_transport_without_release_status_fails_closed() {
    struct Plain;
    impl UpdateTransport for Plain {
        fn check(
            &self,
            _: &RequestAuthorizer<'_>,
        ) -> Result<Option<ReleaseInfo>, TransportError> {
            Ok(None)
        }
        fn download(
            &self,
            _: &ReleaseInfo,
            _: &RequestAuthorizer<'_>,
            _: &mut dyn FnMut(u64, Option<u64>) -> bool,
        ) -> Result<StagedArtifact, TransportError> {
            Err(TransportError::Failed)
        }
        fn staged_identity(
            &self,
            _: &StagedArtifact,
        ) -> Result<StagedIdentity, TransportError> {
            Err(TransportError::Failed)
        }
        fn install(&self, _: StagedArtifact) -> Result<(), TransportError> {
            Ok(())
        }
    }
    let host = UpdateHost::new(
        UpdatePolicy::right_suite("viewright").unwrap(),
        NoAuthority,
        Plain,
    )
    .unwrap();
    assert_eq!(
        host.release_status().unwrap_err(),
        UpdateHostError::new(UpdateErrorCode::Unknown, UpdateMessage::UpdateFailed)
    );
}

#[test]
fn the_release_status_shape_matches_the_typescript_guard() {
    let ok = |body: &str| parse_release_status(body.as_bytes());
    assert!(ok(r#"{"schema":1,"appKey":"a","platform":"darwin-aarch64","patchVersion":"1","updateVersion":null}"#).is_some());
    for bad in [
        r#"{"schema":1,"appKey":"a","platform":null,"patchVersion":null}"#,
        r#"{"schema":"1","appKey":"a","platform":null,"patchVersion":null,"updateVersion":null}"#,
        r#"{"schema":1,"appKey":7,"platform":null,"patchVersion":null,"updateVersion":null}"#,
        r#"{"schema":1,"appKey":"a","platform":null,"patchVersion":null,"updateVersion":null,"x":0}"#,
        r#"{"schema":1,"appKey":"a\u0000","platform":null,"patchVersion":null,"updateVersion":null}"#,
        "null",
        "",
    ] {
        assert!(ok(bad).is_none(), "{bad}");
    }
}

#[test]
fn the_suite_config_takes_the_feed_and_the_key_from_the_contract_for_every_registered_app() {
    use rightkit_license::suite_api;
    for app in suite_api::registered_apps() {
        let config = TauriUpdateConfig::suite(app, Duration::from_secs(60))
            .unwrap_or_else(|e| panic!("{app}: {e:?}"));
        assert_eq!(
            config.endpoint.as_str(),
            suite_api::updater_endpoint(app).unwrap(),
            "{app}"
        );
        // The key is the contract's signing key, not something the app passed or a tauri.conf.json copy.
        assert_eq!(
            config.public_key,
            suite_api::UPDATER_SIGNING_KEY.public_key,
            "{app}"
        );
        assert_eq!(config.timeout, Duration::from_secs(60));
    }
    for bad in ["", "Mail", "a/b", "../x", "nosuchapp", "ember"] {
        assert!(
            TauriUpdateConfig::suite(bad, Duration::from_secs(1)).is_err(),
            "{bad:?}"
        );
    }
    assert!(TauriUpdateConfig::suite("mailright", Duration::ZERO).is_err());
}
