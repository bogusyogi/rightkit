//! The install gate (#1019) through the public `UpdateHost`: an install is refused as `deferred`
//! while the app is busy, and the same handle installs once the flag is cleared. The transport reads
//! and writes real files; the authority is a public-only one, as an unlicensed host would supply.

use std::path::{Path, PathBuf};

use rightkit_tauri_shell::update::{
    current_platform, BindingToken, DownloadState, InstallReason, InstallState, ReleaseInfo,
    RequestAuthorizer, RequestHeaders, StagedArtifact, StagedIdentity, TransportError,
    UpdateAuthority, UpdateHost, UpdateHostPolicy, UpdateKind, UpdateMessage, UpdatePolicy,
    UpdateRefusal, UpdateRoute, UpdateTransport,
};
use sha2::{Digest, Sha256};
use tauri::Url;

const PAYLOAD: &[u8] = b"release 2.0.0 payload";

struct PublicOnly;

impl UpdateAuthority for PublicOnly {
    fn begin(&self, route: UpdateRoute) -> Result<BindingToken, UpdateRefusal> {
        match route {
            UpdateRoute::Public => Ok(BindingToken::new(())),
            UpdateRoute::Private => Err(UpdateRefusal::NotLicensed),
        }
    }
    fn with_release(&self, binding: &BindingToken, _release_id: &str) -> BindingToken {
        binding.clone()
    }
    fn validate(&self, _binding: &BindingToken) -> Result<(), UpdateRefusal> {
        Ok(())
    }
    fn authorize(
        &self,
        _binding: &BindingToken,
        _url: &Url,
    ) -> Result<RequestHeaders, UpdateRefusal> {
        Ok(RequestHeaders::none())
    }
}

struct FileTransport {
    staged: PathBuf,
    installed: PathBuf,
}

fn identity(path: &Path) -> Result<StagedIdentity, TransportError> {
    let bytes = std::fs::read(path).map_err(|_| TransportError::Failed)?;
    Ok(StagedIdentity {
        sha256: Sha256::digest(&bytes)
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect(),
        length: bytes.len() as u64,
    })
}

impl UpdateTransport for FileTransport {
    fn check(&self, _auth: &RequestAuthorizer<'_>) -> Result<Option<ReleaseInfo>, TransportError> {
        Ok(Some(ReleaseInfo {
            release_id: "2.0.0".into(),
            version: "2.0.0".into(),
            kind: UpdateKind::Patch,
            date: None,
            notes_summary: None,
            tier: None,
            platform: current_platform(),
            artifact_url: Url::parse("https://updates.example.com/2.0.0")
                .map_err(|_| TransportError::Failed)?,
        }))
    }
    fn download(
        &self,
        _release: &ReleaseInfo,
        _auth: &RequestAuthorizer<'_>,
        _progress: &mut dyn FnMut(u64, Option<u64>) -> bool,
    ) -> Result<StagedArtifact, TransportError> {
        std::fs::write(&self.staged, PAYLOAD).map_err(|_| TransportError::Failed)?;
        Ok(StagedArtifact {
            identity: identity(&self.staged)?,
            token: Box::new(self.staged.clone()),
        })
    }
    fn staged_identity(&self, staged: &StagedArtifact) -> Result<StagedIdentity, TransportError> {
        identity(
            staged
                .token
                .downcast_ref::<PathBuf>()
                .ok_or(TransportError::Failed)?,
        )
    }
    fn install(&self, staged: StagedArtifact) -> Result<(), TransportError> {
        let from = staged
            .token
            .downcast_ref::<PathBuf>()
            .ok_or(TransportError::Failed)?;
        std::fs::rename(from, &self.installed).map_err(|_| TransportError::Failed)
    }
}

#[test]
fn install_waits_while_busy_and_the_same_handle_installs_after() {
    let dir = tempfile::tempdir().expect("temp dir");
    let staged = dir.path().join("staged.bin");
    let installed = dir.path().join("installed.bin");
    let hosts = UpdateHostPolicy::new(["updates.example.com"], ["updates.example.com"])
        .expect("host policy");
    let host = UpdateHost::new(
        UpdatePolicy::new(hosts).allow_managed_install(true),
        PublicOnly,
        FileTransport {
            staged: staged.clone(),
            installed: installed.clone(),
        },
    )
    .expect("update host");

    // A check and a download are not held back by the flag.
    host.set_busy(true);
    let handle = host
        .check()
        .expect("check while busy")
        .handle_id
        .expect("an eligible release");
    let download = host
        .download(&handle, &|_| {})
        .expect("download while busy");
    assert_eq!(download.state, DownloadState::Downloaded);

    // Refused twice: the refusal does not spend the handle or drop the staged bytes.
    for _ in 0..2 {
        let refused = host.install(&handle).expect("install while busy");
        assert_eq!(refused.state, InstallState::Refused);
        assert_eq!(refused.reason, Some(InstallReason::Deferred));
        assert_eq!(refused.message, UpdateMessage::Deferred);
        assert!(!host.install_completed());
        assert!(!installed.exists(), "nothing is installed while busy");
        assert_eq!(std::fs::read(&staged).expect("staged bytes kept"), PAYLOAD);
    }

    host.set_busy(false);
    let result = host.install(&handle).expect("install when idle");
    assert_eq!(result.state, InstallState::Installing);
    assert_eq!(result.reason, None);
    assert!(host.install_completed());
    assert_eq!(std::fs::read(&installed).expect("installed bytes"), PAYLOAD);
}
