//! Sync of a browser vault made the way sign-up makes one, against a double that speaks the Worker's routes. Offline,
//! synthetic data. A "tab" that closes keeps only what storage was given.

use std::cell::RefCell;
use std::collections::BTreeMap;
use std::error::Error;

use rightkit_password_vault::KdfParams;
use rightkit_vault_sync::client::chain_link;
use rightkit_vault_sync::{DeviceId, Hash, Roster, RosterEntry, ZERO_HASH};
use serde_json::{json, Value};
use zeroize::Zeroizing;

use super::{Call, Reply, WebSync};
use crate::origin::PinnedOrigin;
use crate::session::Core;

type TestRes<T = ()> = Result<T, Box<dyn Error>>;

const ACCOUNT: &str = "acct_1";
const PASSWORD: &str = "correct horse battery staple";
const ORIGIN: &str = "https://sync.example.com";
const NOW: f64 = 1_700_000_000_000.0;

#[derive(Default)]
struct Worker {
    account: String,
    roster: Vec<Value>,
    ops: Vec<Value>,
    links: Vec<Hash>,
    checkpoints: BTreeMap<String, Value>,
    wraps: Vec<Value>,
    /// Refuse every device sign-in.
    refuse: bool,
    /// The salt and cost of the sign-in key the Worker holds.
    auth: (Value, Value),
    /// A rotate is applied, its answer is lost and the Worker says nothing more about passwords.
    lose_rotate: bool,
    silent_auth: bool,
    /// A rotate is applied and then refused.
    refuse_applied: bool,
    rotates: usize,
    /// Whether the vault's header is taken, and how often it was.
    takes_header: bool,
    headers: usize,
}

fn hex(bytes: &[u8]) -> String {
    crate::crypt::hex_encode(bytes)
}

impl Worker {
    fn active(&self, device: &str) -> Option<bool> {
        let entries: Vec<RosterEntry> = self
            .roster
            .iter()
            .map(|e| serde_json::from_value(e.clone()))
            .collect::<Result<_, _>>()
            .ok()?;
        let mut roster = Roster::new(&self.account, entries.first()?.device.clone());
        for entry in &entries {
            roster.apply(entry).ok()?;
        }
        Some(roster.is_active(&DeviceId::parse(device).ok()?))
    }

    fn head(&self) -> Hash {
        self.links.last().copied().unwrap_or(ZERO_HASH)
    }

    fn answer(&mut self, call: &Call<'_>) -> Option<Value> {
        let body: Value = match &call.json {
            Some(json) => serde_json::from_slice(json).ok()?,
            None => Value::Null,
        };
        let (path, query) = call.path.split_once('?').unwrap_or((call.path, ""));
        let number = |name: &str| -> usize {
            query
                .split('&')
                .find_map(|pair| pair.strip_prefix(name)?.strip_prefix('='))
                .and_then(|n| n.parse().ok())
                .unwrap_or(0)
        };
        if path.starts_with("/v2/device/") {
            if self.refuse || !self.active(body.get("device")?.as_str()?)? {
                return None;
            }
            return Some(if path.ends_with("challenge") {
                json!({ "challenge": "07".repeat(32), "audience": "ignored", "expiresAt": 1 })
            } else {
                json!({ "token": "synthetic", "expiresIn": 600 })
            });
        }
        if path == "/v2/auth/rotate" {
            self.rotates += 1;
            self.auth = (body.get("salt")?.clone(), body.get("kdf")?.clone());
            if self.lose_rotate {
                self.silent_auth = true;
            }
            return Some(json!({}));
        }
        call.bearer?;
        if path == "/v2/auth/header" && self.takes_header {
            self.headers += usize::from(call.post);
            return Some(json!({}));
        }
        if path == "/v2/auth/challenge" {
            if self.silent_auth {
                return None;
            }
            return Some(json!({
                "salt": self.auth.0, "kdf": self.auth.1,
                "nonce": "07".repeat(16), "expires_at": 4_000_000_000_u64,
            }));
        }
        Some(match (call.post, path) {
            (false, "/v2/sync/roster") => {
                json!({ "entries": self.roster.iter().skip(number("after")).collect::<Vec<_>>() })
            }
            (true, "/v2/sync/roster") => {
                let entry = body.get("entry")?.clone();
                let seq = usize::try_from(entry.get("seq")?.as_u64()?).ok()?;
                let outcome = if seq == self.roster.len() + 1 {
                    self.roster.push(entry);
                    "appended"
                } else {
                    "already_present"
                };
                json!({ "outcome": outcome })
            }
            (false, "/v2/sync/log") => {
                let after = number("after");
                let prev = after
                    .checked_sub(1)
                    .and_then(|i| self.links.get(i))
                    .copied()
                    .unwrap_or(ZERO_HASH);
                let floor = |of: Option<&str>| {
                    self.checkpoints
                        .iter()
                        .filter(|(device, _)| of.is_none_or(|of| of == device.as_str()))
                        .filter_map(|(_, cp)| cp.get("server_seq")?.as_u64())
                        .max()
                        .unwrap_or(0)
                };
                let device = query.split('&').find_map(|p| p.strip_prefix("device="));
                json!({
                    "floor": device.map_or(0, |d| floor(Some(d))),
                    "account_floor": floor(None),
                    "ops": self.ops.iter().skip(after).collect::<Vec<_>>(),
                    "head_seq": self.ops.len(),
                    "head_link": hex(&self.head()),
                    "prev_link": hex(&prev),
                    "more": false,
                })
            }
            (true, "/v2/sync/log/push") => {
                let mut outcomes = Vec::new();
                for item in body.get("ops")?.as_array()? {
                    let seq = item.get("seq")?.as_u64()?;
                    let op: rightkit_vault_sync::SignedOp =
                        serde_json::from_value(item.get("op")?.clone()).ok()?;
                    let link = chain_link(&self.head(), seq, &op.envelope_hash());
                    self.links.push(link);
                    self.ops
                        .push(json!({ "server_seq": seq, "op": item.get("op")? }));
                    outcomes.push(
                        json!({ "status": "accepted", "server_seq": seq, "link": hex(&link) }),
                    );
                }
                json!({ "outcomes": outcomes })
            }
            (true, "/v2/sync/checkpoints") => {
                let checkpoint = body.get("checkpoint")?;
                let device = checkpoint.get("device")?.as_str()?.to_string();
                self.checkpoints.insert(device, checkpoint.clone());
                json!({})
            }
            (false, "/v2/sync/checkpoints") => {
                json!({ "checkpoints": self.checkpoints.values().collect::<Vec<_>>() })
            }
            (true, "/v1/sync/zones/wraps") => json!({}),
            (true, "/v1/sync/zones/wraps/save") => {
                let records = body.get("records")?.as_array()?;
                for record in records {
                    if !self
                        .wraps
                        .iter()
                        .any(|w| w.get("name") == record.get("name"))
                    {
                        self.wraps.push(record.clone());
                    }
                }
                let outcomes: Vec<Value> =
                    records.iter().map(|_| json!({ "status": "ok" })).collect();
                json!({ "outcomes": outcomes })
            }
            (false, "/v1/sync/zones/wraps/changes") => {
                json!({ "records": self.wraps, "new_token": "1", "more_coming": false })
            }
            _ => return None,
        })
    }
}

struct Net(RefCell<Worker>);

impl Net {
    fn send(&self, call: Call<'_>) -> Option<Reply> {
        let answer = self.0.borrow_mut().answer(&call);
        if call.path == "/v2/auth/rotate" && self.0.borrow().lose_rotate {
            return None;
        }
        let answer =
            answer.filter(|_| call.path != "/v2/auth/rotate" || !self.0.borrow().refuse_applied);
        Some(Reply {
            status: if answer.is_some() { 200 } else { 401 },
            body: answer.map_or_else(Vec::new, |v| v.to_string().into_bytes()),
            retry_after_seconds: None,
        })
    }
}

fn field(value: &Value, name: &str) -> TestRes<Value> {
    Ok(value.get(name).ok_or_else(|| format!("no {name}"))?.clone())
}

struct Browser {
    net: Net,
    core: Core,
    records: (String, String, String),
    item: String,
}

/// A browser as sign-up leaves it: the vault, its sealed device keys and pin, and the Worker claimed with its entry.
fn browser() -> TestRes<Browser> {
    let mut core =
        Core::create_for_account(ACCOUNT, PASSWORD, KdfParams::recommended(), "dev_pending")?;
    let claim: Value = serde_json::from_str(&core.prepare_owner_claim(None, None)?)?;
    let entry: Value = serde_json::from_str(field(&claim, "entryJson")?.as_str().ok_or("entry")?)?;
    let collection: Value = serde_json::from_str(&core.collections()?)?;
    let collection = collection.pointer("/0/id").ok_or("no collection")?.clone();
    let draft = json!({
        "collection": collection, "kind": "login", "title": "Synthetic",
        "secrets": { "password": "made up" },
    });
    let saved: Value =
        serde_json::from_str(&core.save(Zeroizing::new(draft.to_string()), 1001.0)?)?;
    let item = saved
        .pointer("/item/id")
        .and_then(Value::as_str)
        .ok_or("no item")?
        .to_string();
    let persisted: Value = serde_json::from_str(&core.persisted_json()?)?;
    let records = (
        field(&persisted, "meta")?.to_string(),
        field(&claim, "deviceKeys")?.to_string(),
        field(&claim, "pin")?.to_string(),
    );
    let cost = |name: &str| persisted.pointer(&format!("/meta/kdf/{name}")).cloned();
    let auth = (
        persisted.pointer("/meta/saltHex").ok_or("no salt")?.clone(),
        json!({ "memory_kib": cost("memoryKib"), "iterations": cost("iterations"), "lanes": cost("lanes") }),
    );
    let net = Net(RefCell::new(Worker {
        account: ACCOUNT.to_string(),
        auth,
        roster: vec![entry],
        ..Worker::default()
    }));
    Ok(Browser {
        net,
        core,
        records,
        item,
    })
}

impl Browser {
    fn open(&self, state: Option<&str>) -> TestRes<WebSync> {
        let (meta, keys, pin) = &self.records;
        let address = self.core.seal_sync_address(&PinnedOrigin::parse(ORIGIN)?)?;
        Ok(WebSync::open(&self.core, meta, keys, pin, state, &address)?)
    }

    fn pass(&mut self, sync: &mut WebSync, at: f64) -> TestRes<Value> {
        let net = &self.net;
        let report = sync.pass(&mut self.core, &|call| net.send(call), at)?;
        Ok(serde_json::from_str(&report)?)
    }
}

#[test]
fn a_pass_pushes_the_vault_carries_the_roster_and_returns_a_store_that_reopens() -> TestRes {
    let mut b = browser()?;
    let mut sync = b.open(None)?;
    let report = b.pass(&mut sync, NOW)?;
    assert_eq!(
        report.pointer("/status/code"),
        Some(&json!("ok")),
        "{report}"
    );
    // A new device reads the list on its first pass and pushes on the next, so a first sync is two passes.
    assert!(b.net.0.borrow().ops.is_empty());
    let report = b.pass(&mut sync, NOW + 500.0)?;
    assert_eq!(
        report.pointer("/status/code"),
        Some(&json!("ok")),
        "{report}"
    );
    assert!(!b.net.0.borrow().ops.is_empty(), "the item was pushed");
    assert_ne!(report.get("roster"), Some(&Value::Null));

    let persisted = field(&report, "persisted")?.to_string();
    let reopened = Core::open(&persisted, Zeroizing::new(PASSWORD.into()))?;
    assert!(reopened.get(&b.item)?.contains("Synthetic"));
    assert!(!report.to_string().contains("made up"));

    // The saved state carries on where it left off.
    let state = field(&report, "state")?;
    let mut sync = b.open(state.as_str())?;
    let report = b.pass(&mut sync, NOW + 1000.0)?;
    assert_eq!(
        report.pointer("/status/code"),
        Some(&json!("ok")),
        "{report}"
    );
    Ok(())
}

#[test]
fn a_refused_sign_in_carries_no_roster() -> TestRes {
    let mut b = browser()?;
    b.net.0.borrow_mut().refuse = true;
    let mut sync = b.open(None)?;
    let report = b.pass(&mut sync, NOW)?;
    assert_ne!(report.pointer("/status/code"), Some(&json!("ok")));
    assert_eq!(report.get("roster"), Some(&Value::Null), "{report}");
    assert_eq!(
        report.get("problem_code"),
        Some(&json!("device_refused")),
        "{report}"
    );
    Ok(())
}

#[test]
fn a_server_that_is_silent_or_gone_has_its_own_code() -> TestRes {
    for (status, code) in [
        (None, "storage_unavailable"),
        (Some(503), "storage_unavailable"),
        (Some(404), "storage_withdrawn"),
    ] {
        let mut b = browser()?;
        let mut sync = b.open(None)?;
        let fetch = |_: Call<'_>| {
            status.map(|status| Reply {
                status,
                body: Vec::new(),
                retry_after_seconds: None,
            })
        };
        let report: Value = serde_json::from_str(&sync.pass(&mut b.core, &fetch, NOW)?)?;
        assert_eq!(report.get("problem_code"), Some(&json!(code)), "{report}");
    }
    assert_eq!(
        super::problem_code(Some("self_revoked"), 0),
        Some("device_removed")
    );
    assert_eq!(
        super::problem_code(Some("auth"), 0),
        Some("storage_unavailable")
    );
    assert_eq!(super::problem_code(Some("ok"), 0), None);
    Ok(())
}

#[test]
fn a_first_sync_runs_both_passes_and_says_whether_everything_was_sent() -> TestRes {
    let mut b = browser()?;
    let mut sync = b.open(None)?;
    let net = &b.net;
    let (_, sent) = sync.first_sync(&mut b.core, &|call| net.send(call), NOW)?;
    assert!(sent);
    assert!(!b.net.0.borrow().ops.is_empty());

    let mut b = browser()?;
    b.net.0.borrow_mut().refuse = true;
    let mut sync = b.open(None)?;
    let net = &b.net;
    let (_, sent) = sync.first_sync(&mut b.core, &|call| net.send(call), NOW)?;
    assert!(!sent);
    Ok(())
}

const NEW: &str = "violet anchor pudding 41";

impl Browser {
    /// One step of a password change: what the worker would store.
    fn change(&mut self, sync: &mut WebSync) -> TestRes<Value> {
        let net = &self.net;
        let report = sync.change_password(
            &mut self.core,
            Zeroizing::new(PASSWORD.into()),
            Zeroizing::new(NEW.into()),
            &|call| net.send(call),
            NOW,
        )?;
        Ok(serde_json::from_str(&report)?)
    }
}

/// What a reload would open from the storage `report` asked for.
fn reload(report: &Value, password: &str) -> TestRes<Core> {
    let persisted = field(report, "persisted")?.to_string();
    Ok(Core::open(&persisted, Zeroizing::new(password.into()))?)
}

#[test]
fn the_change_is_in_storage_before_the_worker_is_told() -> TestRes {
    let mut b = browser()?;
    let mut sync = b.open(None)?;
    let first = b.change(&mut sync)?;
    assert_eq!(first.get("more"), Some(&json!(true)));
    assert_eq!(b.net.0.borrow().rotates, 0);
    assert!(reload(&first, PASSWORD).is_ok() && reload(&first, NEW).is_ok());

    let second = b.change(&mut sync)?;
    assert_eq!(b.net.0.borrow().rotates, 1);
    assert_eq!(second.get("password_changed"), Some(&json!(true)));
    assert!(reload(&second, NEW).is_ok() && reload(&second, PASSWORD).is_err());
    Ok(())
}

#[test]
fn a_lost_answer_and_a_reload_are_finished_by_the_next_pass() -> TestRes {
    let mut b = browser()?;
    let mut sync = b.open(None)?;
    let stored = b.change(&mut sync)?;
    b.net.0.borrow_mut().lose_rotate = true;
    assert!(b.change(&mut sync).is_err());

    {
        let mut worker = b.net.0.borrow_mut();
        worker.lose_rotate = false;
        worker.silent_auth = false;
    }
    assert!(reload(&stored, PASSWORD).is_ok());
    b.core = reload(&stored, NEW)?;
    let mut sync = b.open(None)?;
    let report = b.pass(&mut sync, NOW + 1000.0)?;
    assert!(reload(&report, NEW).is_ok() && reload(&report, PASSWORD).is_err());
    Ok(())
}

#[test]
fn a_refusal_of_a_rotate_the_worker_took_commits_it() -> TestRes {
    let mut b = browser()?;
    let mut sync = b.open(None)?;
    b.change(&mut sync)?;
    b.net.0.borrow_mut().refuse_applied = true;
    let report = b.change(&mut sync)?;
    assert_eq!(report.get("password_changed"), Some(&json!(true)));
    assert!(reload(&report, NEW).is_ok() && reload(&report, PASSWORD).is_err());
    Ok(())
}

#[test]
fn a_pass_that_fails_after_the_change_still_returns_what_to_store() -> TestRes {
    let mut b = browser()?;
    let mut pin: Value = serde_json::from_str(&b.records.2)?;
    *pin.get_mut("rosterHash").ok_or("no hash")? = json!("00".repeat(32));
    b.records.2 = pin.to_string();
    let mut sync = b.open(None)?;
    b.change(&mut sync)?;
    let report = b.change(&mut sync)?;
    assert_eq!(report.get("password_changed"), Some(&json!(true)));
    assert_eq!(report.get("sync_owed"), Some(&json!(true)));
    assert_eq!(report.get("roster"), Some(&Value::Null));
    assert!(reload(&report, NEW).is_ok() && reload(&report, PASSWORD).is_err());
    Ok(())
}

#[test]
fn only_an_address_this_vault_sealed_opens_a_sync() -> TestRes {
    let b = browser()?;
    let (meta, keys, pin) = &b.records;
    let other = browser()?;
    let foreign = other
        .core
        .seal_sync_address(&PinnedOrigin::parse(ORIGIN)?)?;
    for stored in [ORIGIN, "https://evil.example.com", "", &foreign] {
        assert!(
            WebSync::open(&b.core, meta, keys, pin, None, stored).is_err(),
            "{stored}"
        );
    }
    Ok(())
}

/// "ok" says how a pass ended, not that the server has everything: the first pass of a new device ends well with nothing
/// sent. Only `sent` may tell the person that nothing would be lost.
#[test]
fn a_pass_that_ends_well_is_not_yet_everything_sent() -> TestRes {
    let sent = |report: &Value| report.get("sent") == Some(&json!(true));
    let mut b = browser()?;
    let mut sync = b.open(None)?;
    let report = b.pass(&mut sync, NOW)?;
    assert_eq!(report.pointer("/status/code"), Some(&json!("ok")));
    assert!(b.net.0.borrow().ops.is_empty() && !sent(&report));
    // The items go out, but the header does not: a new recovery code would not work yet.
    let report = b.pass(&mut sync, NOW + 500.0)?;
    assert!(!b.net.0.borrow().ops.is_empty() && !sent(&report));
    assert_eq!(report.get("header_sent"), Some(&json!(false)));

    b.net.0.borrow_mut().takes_header = true;
    let mut last = Value::Null;
    for pass in 2..6 {
        last = b.pass(&mut sync, NOW + 500.0 * f64::from(pass))?;
        assert!(b.net.0.borrow().headers > 0 || !sent(&last));
    }
    assert!(sent(&last), "{last}");
    assert_eq!(last.get("header_sent"), Some(&json!(true)));
    Ok(())
}

/// Passes until the server has everything, which takes a few after a change; the last report.
fn until_sent(b: &mut Browser, sync: &mut WebSync, from: f64) -> TestRes<Value> {
    let mut last = Value::Null;
    for pass in 0..6 {
        last = b.pass(sync, from + 500.0 * f64::from(pass))?;
        if last.get("sent") == Some(&json!(true)) {
            break;
        }
    }
    Ok(last)
}

#[test]
fn a_whole_first_pull_is_said_and_kept_over_a_reload() -> TestRes {
    let mut b = browser()?;
    b.net.0.borrow_mut().takes_header = true;
    let mut sync = b.open(None)?;
    assert!(!b.core.first_download_done());
    let last = until_sent(&mut b, &mut sync, NOW)?;
    assert_eq!(last.get("first_download_done"), Some(&json!(true)));
    assert!(reload(&last, PASSWORD)?.first_download_done());

    let mut b = browser()?;
    b.net.0.borrow_mut().refuse = true;
    let mut sync = b.open(None)?;
    b.pass(&mut sync, NOW)?;
    assert!(!b.core.first_download_done());
    Ok(())
}

#[test]
fn a_new_folder_a_move_and_the_trash_reach_the_server() -> TestRes {
    let mut b = browser()?;
    b.net.0.borrow_mut().takes_header = true;
    let mut sync = b.open(None)?;
    assert!(!b.core.in_step);
    until_sent(&mut b, &mut sync, NOW)?;
    assert!(b.core.in_step);

    let made = b
        .core
        .manage(r#"{"do":"add_folder","name":"Work"}"#, 1002.0)?;
    let made: Value = serde_json::from_str(&made)?;
    let folder = field(&made, "folder")?;
    let steps = [
        json!({"do": "move", "id": b.item, "folder": folder}),
        json!({"do": "trash", "id": b.item}),
        json!({"do": "restore", "id": b.item}),
        json!({"do": "trash", "id": b.item}),
        json!({"do": "empty_trash"}),
    ];
    for (n, step) in (1_u32..).zip(&steps) {
        let before = b.net.0.borrow().ops.len();
        b.core.manage(&step.to_string(), 1002.0 + f64::from(n))?;
        let report = until_sent(&mut b, &mut sync, NOW + 10_000.0 * f64::from(n))?;
        assert_eq!(report.get("sent"), Some(&json!(true)), "{step}");
        assert!(b.net.0.borrow().ops.len() > before, "{step} was pushed");
    }
    Ok(())
}
