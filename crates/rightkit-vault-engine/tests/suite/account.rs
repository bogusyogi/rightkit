//! Account creation over a real vault; the account service is a stand-in that records what it was sent.
use std::sync::{Arc, Mutex};

use rightkit_account_client::{Request, Transport};
use rightkit_password_vault::engine::{CommandSet, DeviceKeyStore, Sink, VaultCommands};
use rightkit_password_vault::KdfParams;
use rightkit_vault_engine::account::{
    AccountCommands, Worker, WorkerCall, ACCOUNT_BROWSER_BEGIN, ACCOUNT_BROWSER_FINISH,
    ACCOUNT_BROWSER_OPEN, ACCOUNT_CREATE, ACCOUNT_SIGN_IN,
};
use serde_json::{json, Value};
use zeroize::Zeroizing;

#[derive(Default)]
struct Keys(Mutex<Option<Vec<u8>>>);

impl DeviceKeyStore for Keys {
    fn load(&self) -> Result<Option<Zeroizing<Vec<u8>>>, String> {
        Ok(self
            .0
            .lock()
            .map_err(|e| e.to_string())?
            .clone()
            .map(Zeroizing::new))
    }

    fn save(&self, key: &[u8]) -> Result<(), String> {
        *self.0.lock().map_err(|e| e.to_string())? = Some(key.to_vec());
        Ok(())
    }
}

#[derive(Clone, Default)]
struct Service {
    taken: bool,
    /// Where the account's vault is; none when unset.
    vault_at: Option<&'static str>,
    sent: Arc<Mutex<Vec<(String, String)>>>,
}

impl Transport for Service {
    fn post(&self, request: &Request) -> Result<(u16, Vec<u8>), String> {
        if let Ok(mut sent) = self.sent.lock() {
            sent.push((request.url.clone(), request.body.clone()));
        }
        let answer = if request.url.ends_with("/signup/email") {
            if self.taken {
                (409, json!({ "error": { "code": "account_exists" } }))
            } else {
                (200, json!({ "account_id": "made-up-account" }))
            }
        } else {
            (
                200,
                json!({ "account_id": "made-up-account", "access_ticket": "t", "ticket_expires_at": 1,
                    "level1_session": "made-up-session", "sync_worker_url": self.vault_at }),
            )
        };
        Ok((answer.0, answer.1.to_string().into_bytes()))
    }
}

/// A sync server that refuses the ticket.
impl Worker for Service {
    fn call(&self, call: &WorkerCall<'_>) -> Result<(u16, Vec<u8>), String> {
        if let Ok(mut sent) = self.sent.lock() {
            sent.push((call.url.clone(), call.body.clone().unwrap_or_default()));
        }
        Ok((401, Vec::new()))
    }
}

const MASTER: &str = "made-up master passphrase 41";
const ACCOUNT: &str = "made-up account passphrase 7";

#[test]
fn an_account_is_signed_up_and_the_vault_made_for_it_and_no_password_is_sent() {
    for taken in [false, true] {
        let dir = std::env::temp_dir().join(format!("rk-account-{}-{taken}", std::process::id()));
        let _removed = std::fs::remove_dir_all(&dir).is_ok();
        assert!(std::fs::create_dir_all(&dir).is_ok());
        let service = Service {
            taken,
            ..Service::default()
        };
        let vault = VaultCommands::new(
            dir.join("vault"),
            KdfParams::minimum(),
            Box::new(Keys::default()),
        );
        let commands = AccountCommands::new(Arc::new(vault), service.clone());
        let sink: Sink = Arc::new(|_| {});
        let create = |account_password: &str| -> Result<Value, String> {
            commands
                .call(
                    ACCOUNT_CREATE,
                    &json!({ "email": "Ward-Dev@example.com", "account_password": account_password, "password": MASTER }),
                    false,
                    &sink,
                )
                .map_err(|e| e.code.to_string())
        };

        assert_eq!(create(MASTER).err().as_deref(), Some("same_password"));
        assert!(
            service.sent.lock().is_ok_and(|s| s.is_empty()),
            "nothing was sent"
        );
        assert_eq!(
            create(ACCOUNT).map(|v| v["account"].clone()).ok(),
            Some(json!("made-up-account"))
        );
        let sent = service.sent.lock().map(|s| s.clone()).unwrap_or_default();
        assert_eq!(sent.len(), if taken { 2 } else { 1 });
        assert!(sent.iter().all(
            |(url, body)| url.starts_with("https://ward.orthiclabs.com/")
                && !body.contains(ACCOUNT)
                && !body.contains(MASTER)
        ));
        assert_eq!(create(ACCOUNT).err().as_deref(), Some("exists"));
        let _removed = std::fs::remove_dir_all(&dir).is_ok();
    }
}

#[test]
fn signing_in_needs_a_server_and_writes_nothing_when_it_refuses() {
    let dir = std::env::temp_dir().join(format!("rk-signin-{}", std::process::id()));
    let _removed = std::fs::remove_dir_all(&dir).is_ok();
    assert!(std::fs::create_dir_all(&dir).is_ok());
    let service = Service::default();
    let vault = VaultCommands::new(
        dir.join("vault"),
        KdfParams::minimum(),
        Box::new(Keys::default()),
    );
    let commands = AccountCommands::new(Arc::new(vault), service.clone());
    let sink: Sink = Arc::new(|_| {});
    let answer = commands.call(
        ACCOUNT_SIGN_IN,
        &json!({ "email": "ward-dev@example.com", "account_password": ACCOUNT, "password": MASTER }),
        false,
        &sink,
    );
    // The stand-in account names no server.
    assert_eq!(
        answer.err().map(|e| e.code.to_string()).as_deref(),
        Some("no_vault")
    );
    assert!(!dir.join("vault").exists());
    let _removed = std::fs::remove_dir_all(&dir).is_ok();
}

/// The browser coming back to this computer with `query`.
fn come_back(port: &str, query: &str) -> std::io::Result<String> {
    use std::io::{Read, Write};
    let mut stream = std::net::TcpStream::connect(format!("127.0.0.1:{port}"))?;
    write!(
        stream,
        "GET /signed-in?{query} HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\n\r\n"
    )?;
    let mut answer = String::new();
    stream.read_to_string(&mut answer)?;
    Ok(answer)
}

#[test]
fn a_sign_in_through_the_browser_waits_for_its_own_answer_and_sends_no_password() {
    for vault_at in [None, Some("https://vault.example.workers.dev")] {
        let dir = std::env::temp_dir().join(format!(
            "rk-browser-{}-{}",
            std::process::id(),
            vault_at.is_some()
        ));
        let _removed = std::fs::remove_dir_all(&dir).is_ok();
        assert!(std::fs::create_dir_all(&dir).is_ok());
        let service = Service {
            vault_at,
            ..Service::default()
        };
        let vault = VaultCommands::new(
            dir.join("vault"),
            KdfParams::minimum(),
            Box::new(Keys::default()),
        );
        let commands = AccountCommands::new(Arc::new(vault), service.clone());
        let sink: Sink = Arc::new(|_| {});
        let call = |method: &str, params: Value| {
            commands
                .call(method, &params, false, &sink)
                .map_err(|e| e.code.to_string())
        };
        let finish = || call(ACCOUNT_BROWSER_FINISH, json!({}));
        let open = || call(ACCOUNT_BROWSER_OPEN, json!({ "password": MASTER }));
        assert_eq!(
            open().err().as_deref(),
            Some("signed_out"),
            "nobody signed in"
        );
        assert_eq!(finish().err().as_deref(), Some("browser"), "none was begun");

        let new = call(ACCOUNT_BROWSER_BEGIN, json!({ "new": true })).unwrap_or_default();
        assert!(new["page"]
            .as_str()
            .is_some_and(|p| p.contains("/sign-in/app/new?redirect_uri=")));
        let begun = call(ACCOUNT_BROWSER_BEGIN, json!({})).unwrap_or_default();
        let page = begun["page"].as_str().unwrap_or_default().to_string();
        assert!(page.starts_with(
            "https://ward.orthiclabs.com/sign-in/app?redirect_uri=http%3A%2F%2F127.0.0.1%3A"
        ));
        let after = |mark: &str| page.split(mark).nth(1).unwrap_or_default().to_string();
        let port: String = after("127.0.0.1%3A")
            .chars()
            .take_while(char::is_ascii_digit)
            .collect();
        let state = after("state=");
        let browser = std::thread::spawn(move || {
            let other = come_back(&port, "code=stolen&state=another-sign-ins-state-0000");
            let own = come_back(&port, &format!("code=made-up-code&state={state}"));
            (other, own)
        });
        let finished = finish();
        assert!(browser.join().is_ok_and(|(_, own)| own.is_ok()));
        if vault_at.is_none() {
            // Said before a master password is asked for.
            assert_eq!(finished.err().as_deref(), Some("no_vault"));
            assert_eq!(open().err().as_deref(), Some("signed_out"));
        } else {
            assert_eq!(finished.ok(), Some(json!({ "account": "made-up-account" })));
            // The stand-in for the sync server refuses every password: each try has a ticket of its own.
            assert_eq!(open().err().as_deref(), Some("login_refused"));
            assert_eq!(open().err().as_deref(), Some("login_refused"));
        }

        let sent = service.sent.lock().map(|s| s.clone()).unwrap_or_default();
        let asked = sent.first().cloned().unwrap_or_default();
        assert_eq!(
            asked.0,
            "https://ward.orthiclabs.com/api/account/v1/login/app"
        );
        assert!(asked.1.contains("made-up-code") && !asked.1.contains("stolen"));
        let again = sent.iter().filter(|(url, body)| {
            url.ends_with("/login/again") && body.contains("made-up-session")
        });
        assert_eq!(again.count(), if vault_at.is_some() { 2 } else { 0 });
        assert!(sent.iter().all(|(_, body)| !body.contains(MASTER)));
        assert!(!dir.join("vault").exists(), "nothing was written");
        let _removed = std::fs::remove_dir_all(&dir).is_ok();
    }
}
