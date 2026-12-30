//! The native host over real connections: its own database, key and limits, with the outgoing calls scripted.
#![cfg(all(feature = "server", not(target_arch = "wasm32")))]
#![forbid(unsafe_code)]

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use rightkit_account_client::PRANA;
use rightkit_account_service::client::account_pw_verifier;
use rightkit_account_service::server::{
    serve_over, ConfigError, NativeOutbound, Running, ServerConfig, SqliteAccountStore,
};
use rightkit_account_service::{
    Account, AccountStore, HttpCall, HttpReply, Outbound, Result as ServiceResult,
};
use rightkit_cloudflare_setup::sha256_hex;
use rightkit_vault_sync_server::Ticket;
use serde_json::{json, Value};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;

type Outcome = Result<(), Box<dyn std::error::Error>>;

struct Folder(PathBuf);

/// `manifest.json` as `@rightkit/cloudflare-workers` publishes it, with one file.
fn package(path: &str, code: &[u8]) -> String {
    json!({"schema": "rightkit-cloudflare-workers/1", "name": "@rightkit/cloudflare-workers", "version": "0.2.0",
        "workers": {"vault-sync": {"crate": "rightkit-vault-sync-worker", "crate_version": "0.3.0",
            "main_module": path, "compatibility_date": "2026-04-01", "bindings": {"d1": [], "r2": []}, "crons": [],
            "files": [{"path": path, "content_type": "application/javascript+module", "bytes": code.len(),
                "sha256": sha256_hex(code)}]}}})
    .to_string()
}

impl Folder {
    fn new() -> std::io::Result<Self> {
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        let dir = std::env::temp_dir().join(format!(
            "account-server-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("bundle/vault-sync"))?;
        let code = b"export default {}";
        std::fs::write(dir.join("bundle/vault-sync/index.js"), code)?;
        std::fs::write(dir.join("bundle/manifest.json"), package("index.js", code))?;
        Ok(Self(dir))
    }

    fn setting(&self, name: &str) -> Option<String> {
        let at = |part: &str| self.0.join(part).to_str().map(str::to_owned);
        match name {
            "LISTEN" => Some("127.0.0.1:0".into()),
            "DATA_DIR" => at("data"),
            "BUNDLE_DIR" => at("bundle"),
            "CLIENT_IP_HEADER" => Some("X-Real-IP".into()),
            "APP_PROFILE" => Some("prana".into()),
            "WEB_ORIGIN" | "IDENTITY_ORIGIN" => Some("https://prana.example.com".into()),
            "CF_CLIENT_ID" => Some("made-up-client".into()),
            "IDENTITY_STORE" => Some("prana".into()),
            "IDENTITY_STORE_HOST" => Some("prana.example.com".into()),
            _ => None,
        }
    }
}

impl Drop for Folder {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// The shop: one signed-in customer. Keeps the cookies it was sent.
#[derive(Clone, Default)]
struct Shop(Arc<Mutex<Vec<String>>>);

#[async_trait(?Send)]
impl Outbound for Shop {
    async fn send(&self, call: HttpCall) -> ServiceResult<HttpReply> {
        let cookie = call
            .headers
            .iter()
            .find(|(name, _)| *name == "cookie")
            .map(|(_, value)| value.clone())
            .unwrap_or_default();
        let known = cookie == "sr_cust=tok1";
        if let Ok(mut seen) = self.0.lock() {
            seen.push(cookie);
        }
        let me = json!({"id": "1b4e28ba-2fa1-4d3b-a3f5-ef19b5a7633b", "email": "a@example.com", "emailVerified": true});
        Ok(HttpReply {
            status: if known { 200 } else { 401 },
            body: me.to_string().into_bytes(),
        })
    }
}

async fn start(
    folder: &Folder,
    shop: Shop,
) -> Result<(Running, tokio::sync::oneshot::Sender<()>), Box<dyn std::error::Error>> {
    let config = ServerConfig::from_lookup(|name| folder.setting(name))?;
    let (stop, stopped) = tokio::sync::oneshot::channel::<()>();
    let running = serve_over(config, shop, async move {
        let _ = stopped.await;
    })
    .await?;
    Ok((running, stop))
}

struct Answer {
    status: u16,
    head: String,
    body: Value,
}

async fn send(
    running: &Running,
    line: &str,
    headers: &[(&str, &str)],
    body: &str,
) -> Result<Answer, Box<dyn std::error::Error>> {
    let mut stream = TcpStream::connect(running.address).await?;
    let mut text = format!("{line} HTTP/1.1\r\nhost: internal\r\nconnection: close\r\n");
    for (name, value) in headers {
        text.push_str(&format!("{name}: {value}\r\n"));
    }
    text.push_str(&format!("content-length: {}\r\n\r\n{body}", body.len()));
    stream.write_all(text.as_bytes()).await?;
    let mut answer = String::new();
    stream.read_to_string(&mut answer).await?;
    let (head, body) = answer.split_once("\r\n\r\n").ok_or("no head")?;
    Ok(Answer {
        status: head
            .split(' ')
            .nth(1)
            .and_then(|s| s.parse().ok())
            .ok_or("no status")?,
        head: head.to_ascii_lowercase(),
        body: serde_json::from_str(body).unwrap_or(Value::Null),
    })
}

const JSON: (&str, &str) = ("content-type", "application/json");
const IP: (&str, &str) = ("x-real-ip", "192.0.2.7");
const WEB: (&str, &str) = ("origin", "https://prana.example.com");
const SESSION: &str = "POST /api/account/v1/session";

fn code(answer: &Answer) -> Option<&str> {
    answer.body.pointer("/error/code").and_then(Value::as_str)
}

#[tokio::test(flavor = "multi_thread")]
async fn a_shop_customer_signs_in_and_is_the_same_after_a_restart() -> Outcome {
    let folder = Folder::new()?;
    let shop = Shop::default();
    let mut accounts = Vec::new();
    let mut keys = Vec::new();
    for _ in 0..2 {
        let (running, stop) = start(&folder, shop.clone()).await?;
        let cookie = ("cookie", "other=priv\u{e9}; sr_cust=tok1");
        let answer = send(&running, SESSION, &[JSON, IP, WEB, cookie], "{}").await?;
        assert_eq!(answer.status, 200, "{}", answer.body);
        assert!(answer
            .head
            .contains("access-control-allow-origin: https://prana.example.com"));
        assert!(answer.head.contains("cache-control: no-store"));
        let session = answer
            .body
            .get("level1_session")
            .and_then(Value::as_str)
            .ok_or("no session")?;
        assert!(Ticket::decode(PRANA.level1_session_domain, session).is_some());
        accounts.push(answer.body.get("account_id").cloned());
        keys.push(std::fs::read(folder.0.join("data/ticket.key"))?);
        let _ = stop.send(());
        running.stopped().await?;
    }
    let ([Some(account), Some(account_again)], [key, key_again]) =
        (accounts.as_slice(), keys.as_slice())
    else {
        return Err("no account id".into());
    };
    assert_eq!(account, account_again);
    assert!(key == key_again, "the ticket key was made again");
    let seen = shop.0.lock().map_err(|_| "poisoned")?.clone();
    assert_eq!(seen, ["sr_cust=tok1", "sr_cust=tok1"]);
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = |path: &str| -> std::io::Result<u32> {
            Ok(std::fs::metadata(folder.0.join(path))?.permissions().mode() & 0o777)
        };
        assert_eq!((mode("data")?, mode("data/ticket.key")?), (0o700, 0o600));
    }
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn what_does_not_come_from_the_site_is_refused() -> Outcome {
    let folder = Folder::new()?;
    let shop = Shop::default();
    let (running, stop) = start(&folder, shop.clone()).await?;
    let signed_in = ("cookie", "sr_cust=tok1");
    let long = "x".repeat(40 * 1024);
    let evil = ("origin", "https://evil.example.com");
    type Case<'a> = (
        &'a str,
        Vec<(&'a str, &'a str)>,
        &'a str,
        u16,
        Option<&'a str>,
    );
    let cases: Vec<Case<'_>> = vec![
        (
            SESSION,
            vec![JSON, IP, evil, signed_in],
            "{}",
            403,
            Some("origin_refused"),
        ),
        (
            SESSION,
            vec![JSON, IP, signed_in],
            "{}",
            403,
            Some("origin_refused"),
        ),
        (SESSION, vec![JSON, IP, WEB], "{}", 401, Some("signed_out")),
        // A second cookie header with another value is no credential.
        (
            SESSION,
            vec![JSON, IP, WEB, signed_in, ("cookie", "sr_cust=planted")],
            "{}",
            401,
            Some("signed_out"),
        ),
        // Not through the web server, or with an address that is none.
        (
            SESSION,
            vec![JSON, WEB, signed_in],
            "{}",
            400,
            Some("bad_request"),
        ),
        (
            SESSION,
            vec![JSON, IP, ("x-real-ip", "198.51.100.9"), WEB, signed_in],
            "{}",
            400,
            Some("bad_request"),
        ),
        (
            SESSION,
            vec![JSON, ("x-real-ip", "1.2.3.4, 5.6.7.8"), WEB, signed_in],
            "{}",
            400,
            Some("bad_request"),
        ),
        (
            SESSION,
            vec![JSON, IP, WEB, signed_in],
            &long,
            413,
            Some("body_too_large"),
        ),
        (
            SESSION,
            vec![IP, WEB, signed_in],
            "{}",
            415,
            Some("bad_content_type"),
        ),
        (
            "GET /api/account/v1/session",
            vec![IP, WEB, signed_in],
            "",
            405,
            Some("method_not_allowed"),
        ),
        (
            "POST /v1/shop/auth/me",
            vec![JSON, IP, WEB],
            "{}",
            404,
            Some("not_found"),
        ),
        ("OPTIONS /api/account/v1/session", vec![evil], "", 204, None),
        ("GET /healthz", vec![], "", 200, None),
    ];
    for (line, headers, body, status, expected) in cases {
        let answer = send(&running, line, &headers, body).await?;
        assert_eq!(
            (answer.status, code(&answer)),
            (status, expected),
            "{line} {headers:?}"
        );
        assert!(!answer.head.contains("evil.example.com"));
    }
    assert!(shop.0.lock().map_err(|_| "poisoned")?.is_empty());
    let _ = stop.send(());
    running.stopped().await?;
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn guesses_are_limited_by_the_address_the_web_server_gives() -> Outcome {
    let folder = Folder::new()?;
    let (running, stop) = start(&folder, Shop::default()).await?;
    let verifier = account_pw_verifier("a@example.com", "made up").ok_or("no verifier")?;
    let body = json!({"email": "a@example.com", "account_pw_verifier": verifier}).to_string();
    let login = "POST /api/account/v1/login/email";
    let mut last = 0;
    for _ in 0..6 {
        last = send(&running, login, &[JSON, IP], &body).await?.status;
    }
    assert_eq!(last, 429);
    let other = ("x-real-ip", "198.51.100.9");
    assert_eq!(
        send(&running, login, &[JSON, other], &body).await?.status,
        401
    );
    let _ = stop.send(());
    running.stopped().await?;
    Ok(())
}

/// The statements both hosts share, run by SQLite itself.
#[tokio::test]
async fn the_shared_statements_keep_their_rules() -> Outcome {
    let store = SqliteAccountStore::in_memory()?;
    let was = Account {
        account_id: "acct_1".to_owned(),
        login_identity: "email:a@example.com".to_owned(),
        sync_worker_url: None,
        password_check: Some("00$00".to_owned()),
        totp_seed: None,
    };
    assert!(store.create(&was).await?);
    assert!(!store.create(&was).await?);
    let shop = Account {
        login_identity: "sellright:prana:1b4e28ba-2fa1-4d3b-a3f5-ef19b5a7633b".to_owned(),
        password_check: None,
        ..was.clone()
    };
    assert!(store.set_login(&was, &shop).await?);
    assert!(
        !store.set_login(&was, &shop).await?,
        "made from what is no longer there"
    );
    assert!(store.by_login("email:a@example.com").await?.is_none());
    assert!(
        store
            .set_worker("acct_1", "https://w.example", "cf1")
            .await?
    );
    for (url, cloudflare) in [
        ("https://other.example", "cf1"),
        ("https://w.example", "cf2"),
    ] {
        assert!(!store.set_worker("acct_1", url, cloudflare).await?);
    }
    assert!(
        store
            .set_worker("acct_1", "https://w.example", "cf1")
            .await?
    );
    assert_eq!(store.by_worker("https://w.example", "cf1").await?.len(), 1);
    assert!(store
        .by_worker("https://w.example", "cf2")
        .await?
        .is_empty());
    assert!(
        !store.set_login(&shop, &was).await?,
        "a vault was recorded meanwhile"
    );
    let now = store.by_id("acct_1").await?.ok_or("gone")?;
    assert!(
        store
            .set_login(
                &now,
                &Account {
                    totp_seed: Some("A".into()),
                    ..now.clone()
                }
            )
            .await?
    );

    assert!(store.insert_once("id", 5).await?);
    assert!(!store.insert_once("id", 5).await?);
    store.prune(6)?;
    assert!(store.insert_once("id", 5).await?);
    for _ in 0..2 {
        assert_eq!(store.count_window("net", 2, 1_000).await?, 0);
    }
    assert_eq!(store.count_window("net", 2, 1_000).await?, 61_000);
    assert_eq!(store.blocked_until("net").await?, 61_000);
    Ok(())
}

#[test]
fn wrong_settings_stop_the_start_and_never_show_a_value() -> Outcome {
    let folder = Folder::new()?;
    let with = |changed: &str, value: Option<&str>| {
        ServerConfig::from_lookup(|name| {
            if name == changed {
                value.map(str::to_owned)
            } else {
                folder.setting(name)
            }
        })
        .map(|_| ())
        .map_err(|ConfigError(name, _)| name)
    };
    for (name, value, refused) in [
        ("APP_PROFILE", None, "APP_PROFILE"),
        ("APP_PROFILE", Some("other"), "APP_PROFILE"),
        (
            "WEB_ORIGIN",
            Some("https://prana.example.com/"),
            "WEB_ORIGIN",
        ),
        ("WEB_ORIGIN", Some("http://prana.example.com"), "WEB_ORIGIN"),
        ("IDENTITY_STORE", None, "IDENTITY_ORIGIN"),
        (
            "IDENTITY_ORIGIN",
            Some("http://prana.example.com"),
            "IDENTITY_ORIGIN",
        ),
        ("IDENTITY_COOKIE", Some("other"), "IDENTITY_ORIGIN"),
        ("CLIENT_IP_HEADER", None, "CLIENT_IP_HEADER"),
        ("LISTEN", Some("everywhere"), "LISTEN"),
        ("CF_CLIENT_ID", Some(" "), "CF_CLIENT_ID"),
    ] {
        assert_eq!(with(name, value), Err(refused), "{name}");
    }
    assert_eq!(with("IDENTITY_COOKIE", Some("__Host-sr_cust")), Ok(()));
    Ok(())
}

/// A caller cannot make the service reach into the machine it runs on: nothing even connects.
#[tokio::test(flavor = "multi_thread")]
async fn outgoing_calls_reach_the_public_web_only() -> Outcome {
    let inside = std::net::TcpListener::bind("127.0.0.1:0")?;
    inside.set_nonblocking(true)?;
    let port = inside.local_addr()?.port();
    let calls = [
        format!("https://127.0.0.1:{port}/"),
        format!("https://localhost:{port}/"),
        format!("http://127.0.0.1:{port}/"),
        "http://example.com/".to_owned(),
    ];
    let refused = tokio::task::spawn_blocking(move || {
        let outbound = NativeOutbound::new(Some("https://prana.example.com"));
        calls.map(|url| {
            let call = HttpCall {
                method: "GET",
                url,
                headers: Vec::new(),
                body: None,
            };
            tokio::runtime::Handle::current()
                .block_on(outbound.send(call))
                .is_err()
        })
    })
    .await?;
    assert_eq!(refused, [true; 4]);
    assert!(inside.accept().is_err(), "something connected");
    Ok(())
}

#[tokio::test]
async fn a_damaged_key_file_stops_the_start_and_is_not_replaced() -> Outcome {
    let folder = Folder::new()?;
    let key: &Path = &folder.0.join("data/ticket.key");
    std::fs::create_dir_all(folder.0.join("data"))?;
    std::fs::write(key, "not a key")?;
    assert!(start(&folder, Shop::default()).await.is_err());
    assert_eq!(std::fs::read_to_string(key)?, "not a key");
    Ok(())
}

/// A new key would lock every vault out.
#[tokio::test(flavor = "multi_thread")]
async fn a_key_missing_beside_accounts_stops_the_start() -> Outcome {
    let folder = Folder::new()?;
    let (running, stop) = start(&folder, Shop::default()).await?;
    let cookie = ("cookie", "sr_cust=tok1");
    let answer = send(&running, SESSION, &[JSON, IP, WEB, cookie], "{}").await?;
    assert_eq!(answer.status, 200);
    let _ = stop.send(());
    running.stopped().await?;
    let key = folder.0.join("data/ticket.key");
    let kept = std::fs::read(&key)?;
    std::fs::remove_file(&key)?;
    assert!(start(&folder, Shop::default()).await.is_err());
    assert!(!key.exists());
    std::fs::write(&key, kept)?;
    let (running, stop) = start(&folder, Shop::default()).await?;
    let _ = stop.send(());
    running.stopped().await?;
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn one_folder_serves_one_app_and_a_whole_bundle() -> Outcome {
    let folder = Folder::new()?;
    let (running, stop) = start(&folder, Shop::default()).await?;
    let _ = stop.send(());
    running.stopped().await?;
    let ward = ServerConfig::from_lookup(|name| match name {
        "APP_PROFILE" => Some("ward".to_owned()),
        _ => folder.setting(name),
    })?;
    assert!(serve_over(ward, Shop::default(), async {}).await.is_err());
    std::fs::write(folder.0.join("bundle/vault-sync/index.js"), "changed")?;
    assert!(start(&folder, Shop::default()).await.is_err());
    // A file outside the Worker's folder is refused though its hash is right.
    let code = b"export default {}";
    std::fs::write(folder.0.join("bundle/outside.js"), code)?;
    let at = folder.0.join("bundle/manifest.json");
    std::fs::write(&at, package("../outside.js", code))?;
    assert!(start(&folder, Shop::default()).await.is_err());
    std::fs::write(folder.0.join("bundle/vault-sync/index.js"), code)?;
    let other = package("index.js", code).replace("vault-sync", "relay");
    std::fs::write(&at, other)?;
    assert!(start(&folder, Shop::default()).await.is_err());
    std::fs::write(&at, package("index.js", code))?;
    let (running, stop) = start(&folder, Shop::default()).await?;
    let _ = stop.send(());
    running.stopped().await?;
    Ok(())
}
