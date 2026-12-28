use std::sync::{Arc, OnceLock};

use rightkit_credentials::{Config, Namespace, Store};

use super::*;
use crate::test_backend::MemoryBackend;

const ORIGIN: &str = "https://sync.example.com";
const SECRET: &str = "membership-test-claim-secret-0123456789";

fn store(namespace: Namespace) -> Result<Store, String> {
    static BACKEND: OnceLock<Arc<MemoryBackend>> = OnceLock::new();
    let backend = BACKEND.get_or_init(Default::default).clone();
    Ok(Store::open(Config::new(namespace).backend(backend)))
}

fn loopback(server: &str) -> Reach {
    Reach {
        client: Client::new(
            ClientConfig::default()
                .https_only(false)
                .address_policy(rightkit_http::AddressPolicy::default().allow_loopback()),
        ),
        base_url: format!("http://{server}"),
        audience: ORIGIN.into(),
    }
}

/// `name` is also the computer's name on the link.
fn computer(name: &'static str) -> &'static Membership {
    let keys = Box::leak(Box::new(HostKeys::in_store(name, "one-owner", store)));
    Box::leak(Box::new(Membership::new("prana", keys, loopback)))
}

fn signed_in(computer: &Membership) -> bool {
    let store = computer.hosted().unwrap().unwrap();
    store.tokens.bearer().unwrap().is_some()
}

fn give_key(from: &Membership, to: &Membership) {
    let key = from.keys.manager().unwrap().require_current().unwrap();
    to.keys.manager().unwrap().install(&key, true).unwrap();
}

#[test]
fn computers_claim_a_server_list_each_other_and_are_taken_off() {
    let dir = std::env::temp_dir().join(format!("rk-membership-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let config = rightkit_vault_sync_server::SelfHostConfig::from_env_lookup(|name| {
        Some(match name {
            "SELFHOST_DATA_DIR" => dir.to_string_lossy().into_owned(),
            "SELFHOST_HOST" => "127.0.0.1".into(),
            "SELFHOST_PORT" => "0".into(),
            "SELFHOST_PUBLIC_ORIGIN" => ORIGIN.into(),
            "SYNC_JWT_SECRET" => "membership-test-jwt-secret-0123456789abcdef".into(),
            "ALLOWED_APPS" | "RECOVERY_APP" => "prana".into(),
            "DEPLOYMENT_MODE" => "single-owner".into(),
            "ENROLMENT_CLAIM_SECRET" => SECRET.into(),
            _ => return None,
        })
    });
    let threads = tokio::runtime::Runtime::new().unwrap();
    let server = threads
        .block_on(rightkit_vault_sync_server::serve_selfhost(config.unwrap()))
        .unwrap();
    let address = server.addr();
    let (first, second, third) = (
        computer("m-first"),
        computer("m-second"),
        computer("m-third"),
    );

    // Without a server the host has an error, not the Drive store.
    let none = first.hosted().err().unwrap();
    assert_eq!(none.0, "sync_no_server");
    let wrong = first.claim(&format!("{address}#{SECRET}-wrong"));
    assert_eq!(wrong.unwrap_err().0, "sync_server_refused");
    assert!(!first.known().unwrap());
    let code = format!(" https://{address}/#{SECRET}\n");
    first.claim(&code).unwrap();
    first.claim(&code).unwrap();
    first.keys.create().unwrap();
    first.name("m-first").unwrap();
    assert!(signed_in(first));
    assert_eq!(second.claim(&code).unwrap_err().0, "sync_server_refused");

    // The answer that the entry is on the list is lost. The next try finds the computer listed.
    give_key(first, second);
    let lossy = |message: Value| {
        let last = message["step"] == "signed";
        let answer = first.enrol("m-second", &message)?;
        if last {
            return Err(fail("sync_peer_refused", "lost"));
        }
        Ok(answer)
    };
    assert_eq!(
        second.join("m-second", &lossy).unwrap_err().0,
        "sync_peer_refused"
    );
    assert!(!second.known().unwrap());
    let only_server = |message: Value| {
        assert_eq!(message["step"], "server");
        first.enrol("m-second", &message)
    };
    second.join("m-second", &only_server).unwrap();
    assert!(signed_in(second));

    // A computer that was listed lists the next one, and another computer cannot step into its request.
    give_key(second, third);
    let stranger = |message: Value| {
        let from = if message["step"] == "reveal" {
            "m-other"
        } else {
            "m-third"
        };
        second.enrol(from, &message)
    };
    assert_eq!(
        third.join("m-third", &stranger).unwrap_err().0,
        "sync_join_failed"
    );
    let ask = |message: Value| second.enrol("m-third", &message);
    third.join("m-third", &ask).unwrap();
    assert!(signed_in(third));

    // Taken off, a computer is refused with the sign-in it still holds. The others stay.
    let held = second.hosted().unwrap().unwrap();
    let zone = HttpBackend::new(
        held.client,
        held.tokens,
        HttpBackendConfig::new(&held.base_url, COMPUTERS),
    );
    zone.fetch_changes(None).unwrap();
    assert!(!third.remove("m-nobody").unwrap());
    assert!(third.remove("m-third").is_err());
    assert!(third.remove("m-second").unwrap());
    assert!(third.remove("m-second").unwrap());
    assert!(zone.fetch_changes(None).is_err());
    assert!(signed_in(first) && signed_in(third));

    // It comes back only as a new entry, by a new approval.
    let ask = |message: Value| first.enrol("m-second", &message);
    second.forget().unwrap();
    assert!(!second.known().unwrap());
    second.join("m-second", &ask).unwrap();
    assert!(signed_in(second));
    assert!(first.remove("m-second").unwrap());

    // What a computer put on the list goes with it, and comes back by a new approval.
    let fourth = computer("m-fourth");
    give_key(first, fourth);
    fourth
        .join("m-fourth", &|message| third.enrol("m-fourth", &message))
        .unwrap();
    let zone = fourth.computers().unwrap();
    zone.fetch_changes(None).unwrap();
    assert!(first.remove("m-third").unwrap());
    assert!(zone.fetch_changes(None).is_err());
    assert!(first.computers().unwrap().fetch_changes(None).is_ok());
    fourth
        .join("m-fourth", &|message| first.enrol("m-fourth", &message))
        .unwrap();
    let zone = fourth.computers().unwrap();
    zone.fetch_changes(None).unwrap();

    threads.block_on(server.shutdown()).unwrap();
    let _ = std::fs::remove_dir_all(&dir);
}
