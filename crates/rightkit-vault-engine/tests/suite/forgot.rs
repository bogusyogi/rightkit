//! A forgotten master password, from the account's commands down to a real vault and sync host: the unlock, and what
//! stops it. The site and the sync server's proof routes are stand-ins.

#[path = "../../../rightkit-vault-sync/tests/driver_support/mod.rs"]
mod driver_support;

use std::sync::mpsc::{Receiver, Sender};
use std::sync::{Arc, Mutex};

use driver_support::*;
use rightkit_account_client::{Request, Transport};
use rightkit_password_vault::engine::{CommandSet, JobResult, Sink};
use rightkit_password_vault::KdfParams;
use rightkit_vault_engine::account::{
    AccountCommands, Worker, WorkerCall, ACCOUNT_BROWSER_BEGIN, ACCOUNT_BROWSER_CANCEL,
    ACCOUNT_BROWSER_FINISH, ACCOUNT_BROWSER_OPEN,
};
use serde_json::{json, Value};

use crate::account::come_back;

const OWN: &str = "https://sync.example.com";

/// Stops the answer with the header until it is told to go on.
struct Hold {
    reached: Sender<()>,
    go_on: Mutex<Receiver<()>>,
}

/// The account service and the sync server's proof routes, over the driver tests' server.
struct Site {
    url: &'static str,
    server: MemServer,
    asked: Arc<Mutex<Vec<String>>>,
    hold: Option<Hold>,
}

impl Transport for Site {
    fn post(&self, _: &Request) -> Result<(u16, Vec<u8>), String> {
        let answer = json!({ "account_id": "acct_drivertest", "access_ticket": "t",
            "ticket_expires_at": 1, "level1_session": "made-up-session", "sync_worker_url": self.url });
        Ok((200, answer.to_string().into_bytes()))
    }
}

impl Worker for Site {
    fn call(&self, call: &WorkerCall<'_>) -> Result<(u16, Vec<u8>), String> {
        held(&self.asked).push(call.url.clone());
        let kdf = KdfParams::minimum();
        let answer = if call.url.ends_with("/v2/auth/challenge") {
            json!({ "salt": "00".repeat(16), "nonce": "11".repeat(16), "expires_at": 4_102_444_800_u64,
                "kdf": { "memory_kib": kdf.memory_kib, "iterations": kdf.iterations, "lanes": kdf.lanes } })
        } else if call.url.ends_with("/v2/auth/prove") {
            json!({ "session": "made-up-short-session", "expires_at": 4_102_444_800_u64 })
        } else {
            if let Some(hold) = &self.hold {
                hold.reached.send(()).map_err(|e| e.to_string())?;
                held(&hold.go_on).recv().map_err(|e| e.to_string())?;
            }
            served(&self.server)
        };
        Ok((200, answer.to_string().into_bytes()))
    }
}

/// A desktop with the window locked, whose password was since reset elsewhere.
fn forgotten(server: &MemServer) -> R<Device> {
    let (first, second) = two_devices(server)?;
    first.save(None, &first.first_collection()?, "kept")?;
    first.run("vault.lock", json!({}))?;
    reset(&second)?;
    Ok(first)
}

fn site(server: &MemServer) -> Site {
    Site {
        url: OWN,
        server: server.clone(),
        asked: Arc::default(),
        hold: None,
    }
}

fn run(commands: &dyn CommandSet, method: &str, params: Value) -> Result<Value, String> {
    let sink: Sink = Arc::new(|_| {});
    commands
        .call(method, &params, false, &sink)
        .map_err(|e| e.code.to_string())
}

/// Signs in at the site for a forgotten password.
fn sign_in(commands: &dyn CommandSet) -> R {
    let begun = run(commands, ACCOUNT_BROWSER_BEGIN, json!({ "forgot": true }))?;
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
    run(commands, ACCOUNT_BROWSER_FINISH, json!({}))?;
    assert!(browser.join().unwrap_or(false));
    Ok(())
}

fn open(commands: &dyn CommandSet) -> Result<Value, String> {
    run(commands, ACCOUNT_BROWSER_OPEN, json!({ "password": NEW }))
}

fn unlocked(device: &Device) -> R<bool> {
    Ok(device.run("vault.status", json!({}))?["unlocked"] == true)
}

#[test]
fn the_new_password_opens_the_vault_that_is_here() -> R {
    let server = MemServer::default();
    let first = forgotten(&server)?;
    let commands = AccountCommands::new(Arc::clone(&first.commands), site(&server));
    sign_in(&commands)?;
    open(&commands)?;
    assert!(unlocked(&first)?);
    assert_eq!(first.titles()?, ["kept"]);
    first.run("vault.lock", json!({}))?;
    assert!(!opens(&first, PASSPHRASE));
    assert!(opens(&first, NEW));
    Ok(())
}

#[test]
fn what_happens_while_the_server_is_asked_stops_the_open() -> R {
    for what in ["cancel", "begin", "lock", "shutdown"] {
        let server = MemServer::default();
        let first = forgotten(&server)?;
        let (reached, arrived) = std::sync::mpsc::channel();
        let (release, go_on) = std::sync::mpsc::channel();
        let held_site = Site {
            hold: Some(Hold {
                reached,
                go_on: Mutex::new(go_on),
            }),
            ..site(&server)
        };
        let commands = AccountCommands::new(Arc::clone(&first.commands), held_site);
        sign_in(&commands)?;
        let kept = bytes(&first)?;
        let answer = std::thread::scope(|threads| -> R<Result<Value, String>> {
            let opening = threads.spawn(|| open(&commands));
            arrived.recv().map_err(|e| e.to_string())?;
            match what {
                "cancel" => {
                    run(&commands, ACCOUNT_BROWSER_CANCEL, json!({}))?;
                }
                "begin" => {
                    run(&commands, ACCOUNT_BROWSER_BEGIN, json!({ "forgot": true }))?;
                }
                "lock" => {
                    first.run("vault.lock", json!({}))?;
                }
                _ => commands.shutdown(),
            }
            release.send(()).map_err(|e| e.to_string())?;
            opening.join().map_err(|_| "the open panicked".to_string())
        })?;
        assert_eq!(answer.err().as_deref(), Some("locked_meanwhile"), "{what}");
        assert_eq!(bytes(&first)?, kept, "{what}");
        assert!(!unlocked(&first)?, "{what}");
    }
    Ok(())
}

/// Locks the window as soon as the header has been taken.
struct LocksBetween(Arc<dyn CommandSet>);

impl CommandSet for LocksBetween {
    fn methods(&self) -> Vec<String> {
        self.0.methods()
    }

    fn call(&self, method: &str, params: &Value, dry_run: bool, emit: &Sink) -> JobResult<Value> {
        let answer = self.0.call(method, params, dry_run, emit)?;
        if method == "vault.sync.take_header" {
            self.0.call("vault.lock", &json!({}), false, emit)?;
        }
        Ok(answer)
    }
}

#[test]
fn a_lock_after_the_header_is_taken_leaves_the_window_locked() -> R {
    let server = MemServer::default();
    let first = forgotten(&server)?;
    let inner = Arc::new(LocksBetween(Arc::clone(&first.commands)));
    let commands = AccountCommands::new(inner, site(&server));
    sign_in(&commands)?;
    assert_eq!(open(&commands).err().as_deref(), Some("locked_meanwhile"));
    assert!(!unlocked(&first)?);
    assert!(!opens(&first, PASSPHRASE));
    assert!(opens(&first, NEW));
    Ok(())
}

#[test]
fn another_sync_server_is_sent_nothing() -> R {
    let server = MemServer::default();
    let first = forgotten(&server)?;
    let other = Site {
        url: "https://other.example.com",
        ..site(&server)
    };
    let asked = Arc::clone(&other.asked);
    let commands = AccountCommands::new(Arc::clone(&first.commands), other);
    sign_in(&commands)?;
    let kept = bytes(&first)?;
    assert_eq!(open(&commands).err().as_deref(), Some("other_server"));
    assert!(held(&asked).is_empty());
    assert_eq!(bytes(&first)?, kept);
    Ok(())
}

#[test]
fn a_forgotten_password_is_for_a_locked_vault_only() -> R {
    let server = MemServer::default();
    let begin = |commands: &dyn CommandSet| {
        run(commands, ACCOUNT_BROWSER_BEGIN, json!({ "forgot": true })).err()
    };
    let none = Device::new("none", &server)?;
    let commands = AccountCommands::new(Arc::clone(&none.commands), site(&server));
    assert_eq!(begin(&commands).as_deref(), Some("not_found"));

    let first = forgotten(&server)?;
    let commands = AccountCommands::new(Arc::clone(&first.commands), site(&server));
    sign_in(&commands)?;
    first.run("vault.unlock", json!({ "password": PASSPHRASE }))?;
    assert_eq!(open(&commands).err().as_deref(), Some("unlocked"));
    assert_eq!(begin(&commands).as_deref(), Some("unlocked"));
    Ok(())
}

#[test]
fn an_open_extension_keeps_answering_through_the_reset() -> R {
    let server = MemServer::default();
    let (first, second) = two_devices(&server)?;
    let session = first.open_extension()?;
    first.run("vault.lock", json!({}))?;
    reset(&second)?;
    let commands = AccountCommands::new(Arc::clone(&first.commands), site(&server));
    sign_in(&commands)?;
    let status = || first.popup(Some(&session), "vault.status", json!({}));
    assert_eq!(status()?["unlocked"], true);
    open(&commands)?;
    assert!(unlocked(&first)?);
    assert_eq!(status()?["unlocked"], true);
    Ok(())
}

#[test]
fn what_was_saved_with_sync_off_is_sent_after_the_reset() -> R {
    let server = MemServer::default();
    let (first, second) = two_devices(&server)?;
    let sync_key = || -> R<Vec<u8>> {
        let kept = first.store.get("device-keys").map_err(|e| e.to_string())?;
        Ok(kept.ok_or("no sync key")?.expose_bytes().to_vec())
    };
    let before = sync_key()?;
    let collection = first.first_collection()?;
    first.sync_off()?;
    first.save(None, &collection, "not sent yet")?;
    // Sync is turned on again and held as it connects, so the window locks before anything is sent.
    let (reached, arrived) = std::sync::mpsc::channel();
    let (release, go_on) = std::sync::mpsc::channel::<()>();
    let on_connect = held(&server.0).on_connect.clone();
    *held(&on_connect) = Some(Box::new(move || {
        let _told = reached.send(());
        let _waited = go_on.recv_timeout(std::time::Duration::from_secs(30));
    }));
    first.sync_on()?;
    arrived
        .recv_timeout(std::time::Duration::from_secs(30))
        .map_err(|e| e.to_string())?;
    first.run("vault.lock", json!({}))?;
    release.send(()).map_err(|e| e.to_string())?;
    reset(&second)?;
    assert!(second.titles()?.is_empty());

    let commands = AccountCommands::new(Arc::clone(&first.commands), site(&server));
    sign_in(&commands)?;
    open(&commands)?;
    assert_eq!(first.places()?, [("not sent yet".to_string(), collection)]);
    first.sync()?;
    second.sync()?;
    assert_eq!(second.titles()?, ["not sent yet"]);
    assert_eq!(sync_key()?, before);
    Ok(())
}
