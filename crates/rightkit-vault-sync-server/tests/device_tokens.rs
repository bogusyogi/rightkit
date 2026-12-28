//! The device sign-in of `rightkit-vault-sync` (`sync-store`) and the record store of `rightkit-sync` against the native
//! server: the first device claims it, a second one is enrolled by pairing, a revoked one is turned away.

#![cfg(all(feature = "selfhost", not(target_arch = "wasm32")))]
#![forbid(unsafe_code)]

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::Arc;

use rightkit_http::{AddressPolicy, Client, ClientConfig};
use rightkit_sync::http::{HttpBackend, HttpBackendConfig, TokenSource};
use rightkit_sync::{field, Backend, FieldValue, RawRecord, SavePolicy, SyncError};
use rightkit_vault_sync::{
    Config, DeviceKeys, DeviceTokens, HttpSyncServer, NewDeviceSession, SyncClient, TransportError,
};
use rightkit_vault_sync_server::{serve_selfhost, SelfHostConfig};

type Outcome = Result<(), Box<dyn std::error::Error + Send + Sync>>;

const ORIGIN: &str = "https://sync.example.com";
const ACCOUNT: &str = "owner-1";
const CLAIM: &str = "device-tokens-test-claim-secret-0123456789abcdef";

struct TempDir(PathBuf);

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn client() -> Client {
    Client::new(
        ClientConfig::default()
            .https_only(false)
            .address_policy(AddressPolicy::default().allow_loopback()),
    )
}

fn keys(seed: u8) -> Result<DeviceKeys, rightkit_vault_sync::Error> {
    DeviceKeys::from_seeds(&[seed; 32], &[seed + 100; 32])
}

fn tokens(
    url: &str,
    seed: u8,
) -> Result<Arc<DeviceTokens>, Box<dyn std::error::Error + Send + Sync>> {
    let tokens = DeviceTokens::with_client(client(), url, ORIGIN, ACCOUNT, keys(seed)?)?;
    Ok(Arc::new(tokens))
}

fn store(url: &str, tokens: &Arc<DeviceTokens>) -> HttpBackend {
    let config = HttpBackendConfig::new(url, "facts");
    HttpBackend::new(client(), tokens.clone(), config)
}

fn journey(url: &str) -> Outcome {
    let first = tokens(url, 1)?;
    assert_eq!(first.bearer()?, None, "nobody has claimed the server");
    let wrong = first.claim("prana", "another-secret-0123456789abcdef-0123456789");
    assert!(
        matches!(wrong, Err(TransportError::Refused { .. })),
        "{wrong:?}"
    );
    first.claim("prana", CLAIM)?;
    first.claim("prana", CLAIM)?;

    let mut record = RawRecord::new("Fact", "fact:1");
    record.set(field::UPDATED_AT, FieldValue::Date(1_700_000_000_000));
    record.set("enc", FieldValue::Bytes(b"sealed".to_vec()));
    let on_first = store(url, &first);
    on_first.prepare()?;
    let saved = on_first.save_records(&[record], SavePolicy::IfServerUnchanged)?;
    assert!(saved.iter().all(|outcome| outcome.result.is_ok()));

    let second = tokens(url, 2)?;
    assert_eq!(second.bearer()?, None, "a computer nobody enrolled");
    assert!(second.claim("prana", CLAIM).is_err(), "one claim only");

    let server = HttpSyncServer::with_device_session(
        client(),
        url,
        ORIGIN,
        ACCOUNT,
        keys(1)?,
        Box::new(|| None),
    )?;
    let mut roster = SyncClient::create(ACCOUNT, keys(1)?, Config::default())?;
    roster.sync(&server, 1)?;
    let (mut joining, request) = NewDeviceSession::start(&keys(2)?, ACCOUNT)?;
    let (mut approving, offer) = roster.begin_pairing(&request)?;
    let (reveal, shown) = joining.receive_offer(&offer)?;
    let code = approving.receive_reveal(&reveal)?;
    approving.confirm_code(&shown)?;
    joining.confirm_code(&code)?;
    let draft = roster.draft_enrollment(&approving)?;
    let proof = joining.countersign(&keys(2)?, &draft)?;
    roster.finish_enrollment(draft, proof)?;
    roster.sync(&server, 2)?;

    let second = tokens(url, 2)?;
    let read = store(url, &second).fetch_changes(None)?;
    assert_eq!(read.records.len(), 1);
    assert_eq!(second.account_scope(), first.account_scope());

    let before = second.generation();
    second.sign_out();
    assert_eq!(second.bearer()?, None);
    assert_ne!(second.generation(), before);

    let held = tokens(url, 2)?;
    store(url, &held).fetch_changes(None)?;
    roster.revoke(keys(2)?.id())?;
    roster.sync(&server, 3)?;
    assert!(held.bearer()?.is_some(), "its token has not run out");
    assert!(store(url, &held).fetch_changes(None).is_err());
    assert_eq!(tokens(url, 2)?.bearer()?, None, "a revoked computer");
    assert!(tokens(url, 1)?.bearer()?.is_some());
    Ok(())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn devices_claim_join_sync_and_are_turned_away() -> Outcome {
    let dir =
        TempDir(std::env::temp_dir().join(format!("rk-device-tokens-{}", std::process::id())));
    std::fs::create_dir_all(&dir.0)?;
    let env: BTreeMap<&str, String> = [
        ("SELFHOST_DATA_DIR", dir.0.to_string_lossy().into_owned()),
        ("SELFHOST_HOST", "127.0.0.1".into()),
        ("SELFHOST_PORT", "0".into()),
        ("SELFHOST_PUBLIC_ORIGIN", ORIGIN.into()),
        (
            "SYNC_JWT_SECRET",
            "device-tokens-test-jwt-secret-0123456789abcdef".into(),
        ),
        ("ALLOWED_APPS", "prana".into()),
        ("RECOVERY_APP", "prana".into()),
        ("DEPLOYMENT_MODE", "single-owner".into()),
        ("ENROLMENT_CLAIM_SECRET", CLAIM.into()),
    ]
    .into();
    let running = serve_selfhost(SelfHostConfig::from_env_lookup(|key| {
        env.get(key).cloned()
    })?)
    .await?;
    let url = format!("http://{}", running.addr());
    let at = url.clone();
    tokio::task::spawn_blocking(move || journey(&at)).await??;
    running.shutdown().await?;

    // A server that is gone is an error to try again, never a sign-out.
    let gone = tokio::task::spawn_blocking(move || tokens(&url, 1).map(|t| t.bearer())).await??;
    assert!(matches!(gone, Err(SyncError::Transient(_))), "{gone:?}");
    Ok(())
}
