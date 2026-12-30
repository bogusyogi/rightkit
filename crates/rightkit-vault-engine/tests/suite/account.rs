//! Account creation over a real vault; the account service is a stand-in that records what it was sent.
use std::sync::{Arc, Mutex};

use rightkit_account_client::{Request, Transport};
use rightkit_password_vault::engine::{CommandSet, DeviceKeyStore, JobResult, Sink, VaultCommands};
use rightkit_password_vault::KdfParams;
use rightkit_vault_engine::account::{
    AccountCommands, Worker, WorkerCall, ACCOUNT_BROWSER_BEGIN, ACCOUNT_BROWSER_CANCEL,
    ACCOUNT_BROWSER_FINISH, ACCOUNT_BROWSER_OPEN, ACCOUNT_CREATE, ACCOUNT_RESET_PAGE,
    ACCOUNT_SIGN_IN,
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
pub(crate) fn come_back(port: &str, query: &str) -> std::io::Result<String> {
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

/// The commands behind the account's: a vault is here once `vault.sync.sign_in_finish` wrote it.
#[derive(Default)]
struct Window {
    asked: Mutex<Vec<String>>,
    /// Says that there is no vault even then.
    forgets: bool,
}

impl CommandSet for Window {
    fn methods(&self) -> Vec<String> {
        Vec::new()
    }

    fn call(&self, method: &str, params: &Value, _: bool, _: &Sink) -> JobResult<Value> {
        let mut asked = self.asked.lock().unwrap_or_else(|e| e.into_inner());
        let forgotten = params.get("write").and_then(Value::as_bool) == Some(false);
        asked.push(format!(
            "{method}{}",
            if forgotten { " forget" } else { "" }
        ));
        let brought = !self.forgets && asked.iter().any(|m| m == "vault.sync.sign_in_finish");
        Ok(match method {
            "vault.status" => json!({ "exists": brought }),
            "vault.sync.sign_in_begin" => {
                json!({ "device_id": "dev-made-up", "enroll": { "entry": 1 } })
            }
            _ => json!({}),
        })
    }
}

/// A sync server that takes the password; its answer to the first enrolment is lost.
#[derive(Clone, Default)]
struct Lossy {
    account: Service,
    enrolments: Arc<Mutex<u32>>,
}

impl Transport for Lossy {
    fn post(&self, request: &Request) -> Result<(u16, Vec<u8>), String> {
        self.account.post(request)
    }
}

impl Worker for Lossy {
    fn call(&self, call: &WorkerCall<'_>) -> Result<(u16, Vec<u8>), String> {
        let mut enrolments = self.enrolments.lock().map_err(|e| e.to_string())?;
        let kdf = KdfParams::minimum();
        let answer = if call.url.ends_with("/v2/auth/challenge") {
            json!({ "salt": "00".repeat(16), "nonce": "11".repeat(16), "expires_at": 4_102_444_800_u64,
                "kdf": { "memory_kib": kdf.memory_kib, "iterations": kdf.iterations, "lanes": kdf.lanes } })
        } else if call.url.ends_with("/v2/auth/prove") {
            json!({ "session": "made-up-short-session", "expires_at": 4_102_444_800_u64 })
        } else if call.url.ends_with("/v2/auth/header") {
            json!({ "roster": [] })
        } else if call.url.ends_with("/v2/auth/enroll") {
            *enrolments += 1;
            if *enrolments == 1 {
                return Err("the connection went".to_owned());
            }
            json!({})
        } else {
            return Err(format!("unexpected {}", call.url));
        };
        Ok((200, answer.to_string().into_bytes()))
    }
}

/// Signs in at the site: the browser comes back with this sign-in's state.
fn through_the_browser(
    call: &dyn Fn(&str, Value) -> Result<Value, String>,
) -> Result<Value, String> {
    let begun = call(ACCOUNT_BROWSER_BEGIN, json!({}))?;
    let page = begun["page"].as_str().unwrap_or_default().to_owned();
    let port: String = page
        .split("127.0.0.1%3A")
        .nth(1)
        .unwrap_or_default()
        .chars()
        .take_while(char::is_ascii_digit)
        .collect();
    let state = page.split("state=").nth(1).unwrap_or_default().to_owned();
    let browser = std::thread::spawn(move || {
        come_back(&port, &format!("code=made-up-code&state={state}")).is_ok()
    });
    let finished = call(ACCOUNT_BROWSER_FINISH, json!({}));
    assert!(browser.join().unwrap_or(false));
    finished
}

fn with_a_vault() -> Service {
    Service {
        vault_at: Some("https://vault.example.workers.dev"),
        ..Service::default()
    }
}

#[test]
fn a_connection_lost_at_the_last_step_leaves_no_vault_and_the_next_try_works() {
    for forgets in [false, true] {
        let window = Arc::new(Window {
            forgets,
            ..Window::default()
        });
        let server = Lossy {
            account: with_a_vault(),
            ..Lossy::default()
        };
        let commands = AccountCommands::new(window.clone(), server);
        let sink: Sink = Arc::new(|_| {});
        let call = |method: &str, params: Value| {
            commands
                .call(method, &params, false, &sink)
                .map_err(|e| e.code.to_string())
        };
        let open = || call(ACCOUNT_BROWSER_OPEN, json!({ "password": MASTER }));
        let asked = || window.asked.lock().map(|a| a.clone()).unwrap_or_default();
        assert!(through_the_browser(&call).is_ok());
        assert!(open().is_err(), "the enrolment's answer is lost");
        assert!(!asked().iter().any(|m| m == "vault.sync.sign_in_finish"));
        assert_eq!(
            asked().last().map(String::as_str),
            Some("vault.sync.sign_in_finish forget")
        );
        assert_eq!(
            open().map(|v| v["device_id"].clone()),
            Ok(json!("dev-made-up"))
        );
        let steps: Vec<String> = asked().into_iter().rev().take(3).collect();
        assert_eq!(
            steps,
            [
                "vault.sync.sign_in_finish",
                "vault.sync.configure",
                "vault.sync.sign_in_begin"
            ]
        );
        // The sign-in is used up even where no vault is in the way.
        let next = if forgets { "signed_out" } else { "exists" };
        assert_eq!(open().err().as_deref(), Some(next));
    }
}

/// Holds its answer to the browser's code until it is told to go on.
struct Held {
    service: Service,
    reached: std::sync::mpsc::Sender<()>,
    go_on: Mutex<std::sync::mpsc::Receiver<()>>,
}

impl Transport for Held {
    fn post(&self, request: &Request) -> Result<(u16, Vec<u8>), String> {
        self.reached.send(()).map_err(|e| e.to_string())?;
        let go_on = self.go_on.lock().map_err(|e| e.to_string())?;
        go_on.recv().map_err(|e| e.to_string())?;
        self.service.post(request)
    }
}

impl Worker for Held {
    fn call(&self, call: &WorkerCall<'_>) -> Result<(u16, Vec<u8>), String> {
        self.service.call(call)
    }
}

#[test]
fn an_answer_that_comes_after_the_person_left_is_not_kept() {
    let (reached, arrived) = std::sync::mpsc::channel();
    let (release, go_on) = std::sync::mpsc::channel();
    let commands = AccountCommands::new(
        Arc::new(Window::default()),
        Held {
            service: with_a_vault(),
            reached,
            go_on: Mutex::new(go_on),
        },
    );
    let sink: Sink = Arc::new(|_| {});
    let call = |method: &str, params: Value| {
        commands
            .call(method, &params, false, &sink)
            .map_err(|e| e.code.to_string())
    };
    std::thread::scope(|threads| {
        let finished = threads.spawn(|| through_the_browser(&call));
        assert!(arrived.recv().is_ok());
        assert!(call(ACCOUNT_BROWSER_CANCEL, json!({})).is_ok());
        assert!(release.send(()).is_ok());
        assert!(finished.join().is_ok_and(|f| f.is_err()));
    });
    let open = call(ACCOUNT_BROWSER_OPEN, json!({ "password": MASTER }));
    assert_eq!(open.err().as_deref(), Some("signed_out"));
}

#[test]
fn leaving_the_sign_in_ends_the_wait_and_keeps_nothing() {
    let commands = AccountCommands::new(Arc::new(Window::default()), with_a_vault());
    let sink: Sink = Arc::new(|_| {});
    let call = |method: &str, params: Value| {
        commands
            .call(method, &params, false, &sink)
            .map_err(|e| e.code.to_string())
    };
    assert!(through_the_browser(&call).is_ok());
    assert!(call(ACCOUNT_BROWSER_CANCEL, json!({})).is_ok());
    let open = call(ACCOUNT_BROWSER_OPEN, json!({ "password": MASTER }));
    assert_eq!(open.err().as_deref(), Some("signed_out"));
    assert!(call(ACCOUNT_BROWSER_BEGIN, json!({})).is_ok());
    std::thread::scope(|threads| {
        let waiting = threads.spawn(|| call(ACCOUNT_BROWSER_FINISH, json!({})));
        std::thread::sleep(std::time::Duration::from_millis(200));
        assert!(call(ACCOUNT_BROWSER_CANCEL, json!({})).is_ok());
        let ended = waiting.join().map(|w| w.err()).unwrap_or_default();
        assert_eq!(ended.as_deref(), Some("browser"));
    });
}

/// A vault that is here with its window locked, as after a master password was reset at the site.
struct Forgotten {
    account: &'static str,
    asked: Mutex<Vec<String>>,
}

impl CommandSet for Forgotten {
    fn methods(&self) -> Vec<String> {
        Vec::new()
    }

    fn call(&self, method: &str, _: &Value, _: bool, _: &Sink) -> JobResult<Value> {
        if method == "vault.status" {
            return Ok(
                json!({ "exists": true, "unlocked": false, "account": self.account,
                "lock_generation": 1 }),
            );
        }
        if method == "vault.sync.status" {
            return Ok(json!({ "host": "vault.example.workers.dev" }));
        }
        self.asked
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .push(method.to_owned());
        Ok(json!({}))
    }
}

/// A sync server that refuses the first password it is shown.
#[derive(Clone)]
struct SecondTry {
    server: Lossy,
    proofs: Arc<Mutex<u32>>,
}

impl Transport for SecondTry {
    fn post(&self, request: &Request) -> Result<(u16, Vec<u8>), String> {
        self.server.post(request)
    }
}

impl Worker for SecondTry {
    fn call(&self, call: &WorkerCall<'_>) -> Result<(u16, Vec<u8>), String> {
        if call.url.ends_with("/v2/auth/prove") {
            let mut proofs = self.proofs.lock().map_err(|e| e.to_string())?;
            *proofs += 1;
            if *proofs == 1 {
                return Ok((401, Vec::new()));
            }
        }
        self.server.call(call)
    }
}

#[test]
fn a_forgotten_password_takes_the_new_one_into_the_vault_that_is_here() {
    for account in ["made-up-account", "another-account"] {
        let vault = Arc::new(Forgotten {
            account,
            asked: Mutex::default(),
        });
        let service = SecondTry {
            server: Lossy {
                account: with_a_vault(),
                ..Lossy::default()
            },
            proofs: Arc::default(),
        };
        let commands = AccountCommands::new(vault.clone(), service);
        let sink: Sink = Arc::new(|_| {});
        let call = |method: &str, params: Value| {
            commands
                .call(method, &params, false, &sink)
                .map_err(|e| e.code.to_string())
        };
        let open = || call(ACCOUNT_BROWSER_OPEN, json!({ "password": MASTER }));
        let asked = || vault.asked.lock().map(|a| a.clone()).unwrap_or_default();

        assert_eq!(
            call(ACCOUNT_RESET_PAGE, json!({})).ok(),
            Some(json!({ "page": "https://ward.orthiclabs.com/start/?recover=master" }))
        );
        assert_eq!(
            call(ACCOUNT_BROWSER_BEGIN, json!({})).err().as_deref(),
            Some("exists")
        );

        let begun = call(ACCOUNT_BROWSER_BEGIN, json!({ "forgot": true })).unwrap_or_default();
        let page = begun["page"].as_str().unwrap_or_default().to_owned();
        let port: String = page
            .split("127.0.0.1%3A")
            .nth(1)
            .unwrap_or_default()
            .chars()
            .take_while(char::is_ascii_digit)
            .collect();
        let state = page.split("state=").nth(1).unwrap_or_default().to_owned();
        let browser = std::thread::spawn(move || {
            come_back(&port, &format!("code=made-up-code&state={state}")).is_ok()
        });
        let finished = call(ACCOUNT_BROWSER_FINISH, json!({}));
        assert!(browser.join().unwrap_or(false));

        if account == "another-account" {
            assert_eq!(finished.err().as_deref(), Some("other_account"));
            assert_eq!(open().err().as_deref(), Some("signed_out"));
            assert!(asked().is_empty());
            continue;
        }
        assert!(finished.is_ok());
        assert_eq!(open().err().as_deref(), Some("login_refused"));
        assert!(asked().is_empty());
        assert_eq!(
            open().ok(),
            Some(json!({ "signed_in": true, "account": "made-up-account" }))
        );
        // No device is enrolled and no vault written: the header is taken, then the vault unlocked.
        assert_eq!(asked(), ["vault.sync.take_header", "vault.unlock"]);
    }
}
