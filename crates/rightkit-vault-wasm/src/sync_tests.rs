//! Recovery and sync of a browser against a worker double that speaks the worker's routes. Offline, synthetic data.
//! A "tab" that closes keeps only what storage was given: the record, the header, the sealed device keys and the pin.

use std::cell::{Cell, RefCell};
use std::collections::BTreeMap;
use std::error::Error;

use rightkit_vault_sync::client::chain_link;
use rightkit_vault_sync::mirror::Mirror;
use rightkit_vault_sync::wire::WireServer;
use rightkit_vault_sync::{
    recovery_device_keys, Action, Config, DeviceId, DeviceKeys, Hash, Roster, RosterEntry,
    SyncClient, ZERO_HASH,
};
use serde_json::{json, Value};
use zeroize::Zeroizing;

use super::{Call, RecoverySession, Reply, Signed, WebSync};
use crate::error::Code;
use crate::roster::roster_verify;
use crate::session::Core;

type TestRes<T = ()> = Result<T, Box<dyn Error>>;

const PASSWORD: &str = "synthetic test password";
const KDF: &str = r#"{"memoryKib":19456,"iterations":2,"lanes":1}"#;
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
    registered: Option<Value>,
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
            if !self.active(body.get("device")?.as_str()?)? {
                return None;
            }
            return Some(if path.ends_with("challenge") {
                json!({ "challenge": "07".repeat(32), "audience": "ignored", "expiresAt": 1 })
            } else {
                json!({ "token": "synthetic", "expiresIn": 600 })
            });
        }
        call.bearer?;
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
            (true, "/v2/recovery/register") => {
                self.registered = Some(body);
                json!({})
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

/// The worker, reachable for `left` more requests.
struct Net {
    worker: RefCell<Worker>,
    left: Cell<usize>,
}

impl Net {
    fn send(&self, call: Call<'_>) -> Option<Reply> {
        self.left.set(self.left.get().checked_sub(1)?);
        let answer = self.worker.borrow_mut().answer(&call);
        Some(Reply {
            status: if answer.is_some() { 200 } else { 401 },
            body: answer.map_or_else(Vec::new, |v| v.to_string().into_bytes()),
            retry_after_seconds: None,
        })
    }
}

fn secret(text: &str) -> Zeroizing<String> {
    Zeroizing::new(text.to_string())
}

fn field<'a>(value: &'a Value, name: &str) -> TestRes<&'a Value> {
    value.get(name).ok_or_else(|| format!("no {name}").into())
}

fn string(value: &Value, name: &str) -> TestRes<String> {
    Ok(field(value, name)?.as_str().ok_or("not text")?.to_string())
}

struct Lost {
    net: Net,
    account: String,
    kit: String,
    code: Zeroizing<String>,
    root_device: String,
    bundle: Value,
    item: String,
}

/// The first device's synthetic keys, so a test can sign a roster entry as that device.
fn root_keys() -> TestRes<DeviceKeys> {
    Ok(DeviceKeys::from_seeds(&[7; 32], &[8; 32])?)
}

/// An account with one item and a recovery code, whose only device is then lost.
fn lost_account() -> TestRes<Lost> {
    let (mut core, made) = Core::create(secret(PASSWORD), KDF, "device_test", 1000.0)?;
    let made: Value = serde_json::from_str(&made)?;
    let kit = string(&made, "kit")?;
    let stored = field(&made, "persisted")?;
    let collection = stored
        .pointer("/collections/0/id")
        .ok_or("no collection")?
        .clone();
    let draft = json!({
        "collection": collection, "kind": "login", "title": "Synthetic",
        "secrets": { "password": "made up" },
    });
    let saved: Value = serde_json::from_str(&core.save(secret(&draft.to_string()), 1001.0)?)?;
    let item = saved
        .pointer("/item/id")
        .and_then(Value::as_str)
        .ok_or("no item")?
        .to_string();

    let account = core.account().to_string();
    let net = Net {
        worker: RefCell::new(Worker {
            account: account.clone(),
            ..Worker::default()
        }),
        left: Cell::new(usize::MAX),
    };
    let fetch = |call: Call<'_>| net.send(call);
    let keys = root_keys()?;
    let root_device = keys.id().as_str().to_string();
    let mut mirror = Mirror::new(SyncClient::create(&account, keys, Config::default())?, None);
    let server = WireServer::new(Signed {
        fetch: &fetch,
        token: Some(secret("synthetic")),
    });
    mirror.pass(core.vault_mut(), &server, true, 1_699_999_000_000);
    let code = rightkit_vault_sync::generate_recovery_code()?;
    let device = recovery_device_keys(&code, core.root_key()?.expose(), &account)?;
    if mirror.replace_recovery(core.vault_mut(), &device).is_err() {
        return Err("the code was not enrolled".into());
    }
    mirror.pass(core.vault_mut(), &server, true, 1_699_999_001_000);
    if !mirror.settled() {
        return Err(format!("not settled: {}", mirror.status()).into());
    }
    let mut header = field(stored, "meta")?.clone();
    header
        .as_object_mut()
        .ok_or("no header")?
        .remove("deviceId");
    let bundle = json!({
        "meta": header, "roster": net.worker.borrow().roster, "generation": 3, "statements": [],
    });
    Ok(Lost {
        net,
        account,
        kit,
        code,
        root_device,
        bundle,
        item,
    })
}

/// What the browser stored before it sent the entry.
struct Tab {
    prepared: Value,
}

impl Tab {
    fn recover(lost: &Lost) -> TestRes<Tab> {
        let mut session = RecoverySession::start(lost.code.clone(), &lost.account)?;
        session.accept_bundle(&lost.bundle.to_string(), &lost.root_device, 3.0)?;
        let prepared = session.prepare(secret(PASSWORD), secret(&lost.kit))?;
        let prepared: Value = serde_json::from_str(&prepared)?;
        let entry: Value = serde_json::from_str(&string(&prepared, "entryJson")?)?;
        lost.net.worker.borrow_mut().roster.push(entry);
        Ok(Tab { prepared })
    }

    fn open(&self, lost: &Lost) -> TestRes<(Core, WebSync)> {
        let persisted = json!({
            "meta": field(&self.prepared, "meta")?, "collections": [], "revisions": [], "queue": [],
        });
        let mut core = Core::open(
            &persisted.to_string(),
            secret(PASSWORD),
            Some(secret(&lost.kit)),
        )?;
        let sync = WebSync::open(
            &mut core,
            &field(&self.prepared, "meta")?.to_string(),
            &field(&self.prepared, "deviceKeys")?.to_string(),
            &field(&self.prepared, "pin")?.to_string(),
            None,
            ORIGIN,
        )?;
        Ok((core, sync))
    }

    fn finish(&self, lost: &Lost, core: &mut Core, sync: &mut WebSync) -> TestRes<Value> {
        let record = string(&self.prepared, "record")?;
        let report =
            sync.finish_recovery(core, &record, false, &|call| lost.net.send(call), NOW)?;
        Ok(serde_json::from_str(&report)?)
    }
}

fn assert_restored(lost: &Lost, core: &Core, report: &Value) -> TestRes {
    assert_eq!(report.get("finished"), Some(&json!(true)), "{report}");
    assert_eq!(report.get("missingKeys"), Some(&json!(0)));
    assert_eq!(core.reveal(&lost.item, "password")?.as_str(), "made up");
    Ok(())
}

#[test]
fn a_browser_with_the_kit_password_and_code_restores_the_vault_and_replaces_the_code() -> TestRes {
    let lost = lost_account()?;
    let tab = Tab::recover(&lost)?;
    let (mut core, mut sync) = tab.open(&lost)?;
    let report = tab.finish(&lost, &mut core, &mut sync)?;
    assert_restored(&lost, &core, &report)?;
    // The code comes out of the sealed record, so a tab that never saw `prepare` can show it.
    assert_eq!(
        report.get("newRecoveryCode"),
        tab.prepared.get("newRecoveryCode")
    );

    // The server may have stopped before it stored the new code's sign-in, so it is told again.
    let told = lost
        .net
        .worker
        .borrow()
        .registered
        .clone()
        .ok_or("not registered")?;
    assert_eq!(told.get("verifier"), tab.prepared.get("newVerifier"));
    assert_eq!(told.get("generation"), Some(&json!(4)));
    assert_eq!(told.get("meta"), lost.bundle.get("meta"));

    // What was stored opens again, with the item, and keeps syncing from the stored state.
    let persisted = field(&report, "persisted")?.to_string();
    let state = string(&report, "state")?;
    let mut again = Core::open(&persisted, secret(PASSWORD), Some(secret(&lost.kit)))?;
    assert_eq!(again.reveal(&lost.item, "password")?.as_str(), "made up");
    let mut sync = WebSync::open(
        &mut again,
        &field(&tab.prepared, "meta")?.to_string(),
        &field(&tab.prepared, "deviceKeys")?.to_string(),
        &field(&tab.prepared, "pin")?.to_string(),
        Some(&state),
        ORIGIN,
    )?;
    let ops = lost.net.worker.borrow().ops.len();
    let draft = json!({ "id": lost.item, "collection": core_collection(&persisted)?,
        "kind": "login", "title": "Changed", "secrets": { "password": "new" } });
    again.save(secret(&draft.to_string()), 1_700_000_100.0)?;
    sync.pass(&mut again, &|call| lost.net.send(call), NOW + 1000.0)?;
    assert_eq!(lost.net.worker.borrow().ops.len(), ops + 1);

    // The used code is over: the same bundle, brought up to date, enrolls nobody.
    let mut session = RecoverySession::start(lost.code.clone(), &lost.account)?;
    let mut bundle = lost.bundle.clone();
    if let Some(roster) = bundle.get_mut("roster") {
        *roster = json!(lost.net.worker.borrow().roster);
    }
    session.accept_bundle(&bundle.to_string(), &lost.root_device, 3.0)?;
    let refused = session.prepare(secret(PASSWORD), secret(&lost.kit));
    assert_eq!(refused.err().map(|e| e.code()), Some(Code::RecoveryInvalid));

    // The new one works.
    let code = secret(&string(&tab.prepared, "newRecoveryCode")?);
    let mut session = RecoverySession::start(code, &lost.account)?;
    session.accept_bundle(&bundle.to_string(), &lost.root_device, 3.0)?;
    session.prepare(secret(PASSWORD), secret(&lost.kit))?;
    Ok(())
}

fn core_collection(persisted: &str) -> TestRes<Value> {
    let value: Value = serde_json::from_str(persisted)?;
    Ok(value
        .pointer("/collections/0/id")
        .ok_or("no collection")?
        .clone())
}

#[test]
fn a_recovery_cut_at_any_request_is_finished_by_the_next_tab() -> TestRes {
    let mut cut = 0;
    loop {
        let lost = lost_account()?;
        let tab = Tab::recover(&lost)?;
        let (mut core, mut sync) = tab.open(&lost)?;
        lost.net.left.set(cut);
        // The connection drops after `cut` requests and the tab closes: nothing it answered was stored.
        let whole = tab.finish(&lost, &mut core, &mut sync).is_ok_and(|report| {
            report.get("finished") == Some(&json!(true)) && lost.net.left.get() > 0
        });
        drop((core, sync));
        lost.net.left.set(usize::MAX);
        let (mut core, mut sync) = tab.open(&lost)?;
        let report = tab.finish(&lost, &mut core, &mut sync)?;
        assert_restored(&lost, &core, &report).map_err(|e| format!("cut at {cut}: {e}"))?;
        if whole {
            assert!(cut > 5, "the cut never reached the exchange");
            return Ok(());
        }
        cut += 1;
    }
}

#[test]
fn the_kit_the_password_and_the_server_are_all_checked() -> TestRes {
    let lost = lost_account()?;
    let start = || RecoverySession::start(lost.code.clone(), &lost.account);
    let bundle = lost.bundle.to_string();
    let code = |e: crate::error::CoreError| e.code();

    let mut session = start()?;
    let stranger = DeviceKeys::generate()?.id().as_str().to_string();
    let other_root = session.accept_bundle(&bundle, &stranger, 3.0);
    assert_eq!(other_root.err().map(code), Some(Code::RosterInvalid));
    let older = session.accept_bundle(&bundle, &lost.root_device, 4.0);
    assert_eq!(older.err().map(code), Some(Code::Rollback));
    let early = session.prepare(secret(PASSWORD), secret(&lost.kit));
    assert_eq!(early.err().map(code), Some(Code::PairOrder));

    session.accept_bundle(&bundle, &lost.root_device, 3.0)?;
    let wrong = session.prepare(secret("another password"), secret(&lost.kit));
    assert_eq!(wrong.err().map(code), Some(Code::UnlockFailed));

    let guess = rightkit_vault_sync::generate_recovery_code()?;
    let mut session = RecoverySession::start(guess, &lost.account)?;
    session.accept_bundle(&bundle, &lost.root_device, 3.0)?;
    let guessed = session.prepare(secret(PASSWORD), secret(&lost.kit));
    assert_eq!(guessed.err().map(code), Some(Code::RecoveryInvalid));
    Ok(())
}

/// The first device revokes the recovered browser, on the worker double.
fn revoke(lost: &Lost, device: &str) -> TestRes {
    let signer = root_keys()?;
    let mut worker = lost.net.worker.borrow_mut();
    let entries: Vec<RosterEntry> = serde_json::from_value(json!(worker.roster))?;
    let subject = entries
        .iter()
        .find(|e| e.device.as_str() == device)
        .ok_or("the browser is not on the list")?;
    let last = entries.last().ok_or("no roster")?;
    let mut entry = RosterEntry {
        account: lost.account.clone(),
        seq: last.seq + 1,
        prev_hash: last.hash(),
        action: Action::Revoke,
        signer: signer.id().clone(),
        log_seq: u64::try_from(worker.links.len())?,
        log_link: worker.head(),
        pairing: None,
        signature: Vec::new(),
        subject_signature: Vec::new(),
        ..subject.clone()
    };
    entry.sign(&signer);
    worker.roster.push(serde_json::to_value(&entry)?);
    Ok(())
}

/// The state `roster_verify` gives this browser for the roster a report carries.
fn verdict(tab: &Tab, report: &Value) -> TestRes<String> {
    let pin = field(&tab.prepared, "pin")?.to_string();
    let device = string(field(&tab.prepared, "meta")?, "deviceId")?;
    let verdict = roster_verify(&pin, &string(report, "roster")?, &device)?;
    string(&serde_json::from_str(&verdict)?, "state")
}

fn pass(lost: &Lost, core: &mut Core, sync: &mut WebSync, at: f64) -> TestRes<Value> {
    let report = sync.pass(core, &|call| lost.net.send(call), at)?;
    Ok(serde_json::from_str(&report)?)
}

/// The vault and its sync as a new tab opens them, from what a report said to store.
fn reopen(lost: &Lost, tab: &Tab, report: &Value) -> TestRes<(Core, WebSync)> {
    let persisted = field(report, "persisted")?.to_string();
    let mut core = Core::open(&persisted, secret(PASSWORD), Some(secret(&lost.kit)))?;
    let sync = WebSync::open(
        &mut core,
        &field(&tab.prepared, "meta")?.to_string(),
        &field(&tab.prepared, "deviceKeys")?.to_string(),
        &field(&tab.prepared, "pin")?.to_string(),
        Some(&string(report, "state")?),
        ORIGIN,
    )?;
    Ok((core, sync))
}

#[test]
fn a_verified_pass_carries_the_roster_and_a_failed_one_does_not() -> TestRes {
    let lost = lost_account()?;
    let tab = Tab::recover(&lost)?;
    let (mut core, mut sync) = tab.open(&lost)?;
    tab.finish(&lost, &mut core, &mut sync)?;
    let report = pass(&lost, &mut core, &mut sync, NOW + 1000.0)?;
    assert_eq!(verdict(&tab, &report)?, "active", "{report}");

    lost.net.left.set(0);
    let report = pass(&lost, &mut core, &mut sync, NOW + 2000.0)?;
    assert_ne!(report.pointer("/status/code"), Some(&json!("ok")));
    assert_eq!(report.get("roster"), Some(&Value::Null), "{report}");
    Ok(())
}

// Covers only a revocation that lands after the server admitted the request: the double still serves the roster to a
// token taken before it. The real server (`sync-worker` guard.ts `admit`) answers 401 `device_revoked` to that token on
// every later request, the roster included, so the later pass below is the core's stored verdict, not that server.
#[test]
fn a_verified_revocation_is_in_the_roster_of_that_pass_and_of_later_ones() -> TestRes {
    let lost = lost_account()?;
    let tab = Tab::recover(&lost)?;
    let (mut core, mut sync) = tab.open(&lost)?;
    tab.finish(&lost, &mut core, &mut sync)?;
    revoke(&lost, &string(field(&tab.prepared, "meta")?, "deviceId")?)?;

    let report = pass(&lost, &mut core, &mut sync, NOW + 1000.0)?;
    let code = report.pointer("/status/code");
    assert_eq!(code, Some(&json!("self_revoked")), "{report}");
    assert_eq!(verdict(&tab, &report)?, "revoked");

    // A tab that closed before the wipe reads the same verdict from the stored state.
    let (mut core, mut sync) = reopen(&lost, &tab, &report)?;
    let report = pass(&lost, &mut core, &mut sync, NOW + 2000.0)?;
    assert_eq!(verdict(&tab, &report)?, "revoked", "{report}");
    Ok(())
}

// The double refuses a revoked device's sign-in, so this browser never verifies its revocation.
#[test]
fn a_refused_sign_in_carries_no_roster() -> TestRes {
    let lost = lost_account()?;
    let tab = Tab::recover(&lost)?;
    let (mut core, mut sync) = tab.open(&lost)?;
    let report = tab.finish(&lost, &mut core, &mut sync)?;
    revoke(&lost, &string(field(&tab.prepared, "meta")?, "deviceId")?)?;

    let (mut core, mut sync) = reopen(&lost, &tab, &report)?;
    let report = pass(&lost, &mut core, &mut sync, NOW + 1000.0)?;
    assert_eq!(report.get("roster"), Some(&Value::Null), "{report}");
    Ok(())
}
