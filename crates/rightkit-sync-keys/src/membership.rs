//! This computer's place on the list of a single-owner sync server (`rightkit-vault-sync`'s signed roster), for a host whose
//! [`SyncHost`](crate::runtime::SyncHost) keeps its records there.
//!
//! * The first computer takes a setup code, `<server>#<claim secret>` ([`Membership::claim`]), once.
//! * A later one is listed by the computer that approved its key: [`Membership::join`] and [`Membership::enrol`] are the host's
//!   `join` and `enrol`. The owner's codes were compared for the key, and the link names both computers, so the roster pairing's
//!   own codes are compared by the two programs.
//! * [`Membership::remove`] takes a computer off the list. The server refuses it from then on.
//!
//! What a computer needs to sign in (server, account, root of the list, its own device keys) is one entry of the OS credential
//! store. An entry is written before the server is asked and becomes the current one once the server admits it, so an answer
//! that was lost is found again by the next try.
//!
//! Which list entry belongs to which computer is kept on the server too, sealed with the sync key.

use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use rightkit_http::{Client, ClientConfig};
use rightkit_sync::cipher::EncryptingBackend;
use rightkit_sync::http::{HttpBackend, HttpBackendConfig, TokenSource};
use rightkit_sync::{field, Backend, FieldValue, RawRecord, SavePolicy};
use rightkit_vault_sync::{
    random_id, Action, ApproverSession, Config, DeviceId, DeviceKeys, DeviceTokens, HttpSyncServer,
    NewDeviceSession, PairingOffer, PairingRequest, PairingReveal, RosterEntry, SyncClient,
    TransportError,
};
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use zeroize::Zeroizing;

use crate::runtime::{Ask, Failure, HostedStore};
use crate::{HostKeys, SyncKeys, ZoneKeys};

/// The zone that says which list entry is which computer. A host names it in [`SyncHost::own_zones`](crate::runtime::SyncHost::own_zones).
pub const COMPUTERS: &str = "sync-computers";
const CURRENT: &str = "current";
const NEXT: &str = "next";

/// How a server is reached.
pub struct Reach {
    pub client: Client,
    /// The address requests go to.
    pub base_url: String,
    /// The `https://` origin the server knows itself by.
    pub audience: String,
}

/// Over HTTPS, to `server` only.
pub fn https(server: &str) -> Reach {
    let origin = format!("https://{server}");
    Reach {
        client: Client::new(ClientConfig::first_party(vec![server.to_owned()]).https_only(true)),
        base_url: origin.clone(),
        audience: origin,
    }
}

#[derive(Clone, Serialize, Deserialize)]
struct Place {
    server: String,
    account: String,
    root: DeviceId,
    sign: Zeroizing<[u8; 32]>,
    enc: Zeroizing<[u8; 32]>,
}

impl Place {
    fn new(server: &str, account: &str, root: Option<DeviceId>) -> Result<Place, Failure> {
        let mut seeds = Zeroizing::new([0u8; 64]);
        getrandom::fill(seeds.as_mut_slice()).map_err(|e| fail("sync_place_failed", e))?;
        let mut sign = Zeroizing::new([0; 32]);
        let mut enc = Zeroizing::new([0; 32]);
        sign.copy_from_slice(&seeds[..32]);
        enc.copy_from_slice(&seeds[32..]);
        let root = match root {
            Some(root) => root,
            None => DeviceKeys::from_seeds(&sign, &enc)
                .map_err(|e| fail("sync_place_failed", e))?
                .id()
                .clone(),
        };
        Ok(Place {
            server: server.to_owned(),
            account: account.to_owned(),
            root,
            sign,
            enc,
        })
    }

    fn keys(&self) -> Result<DeviceKeys, Failure> {
        DeviceKeys::from_seeds(&self.sign, &self.enc).map_err(|e| fail("sync_place_failed", e))
    }

    fn joins(&self, server: &str, account: &str) -> bool {
        self.server == server && self.account == account
    }
}

/// One step of [`Membership::join`], as the joining computer sends it.
#[derive(Serialize, Deserialize)]
#[serde(tag = "step", rename_all = "snake_case")]
enum Step {
    Server,
    Request { request: PairingRequest },
    Reveal { reveal: PairingReveal, code: String },
    Signed { signature: String },
}

struct Approval {
    device: String,
    session: ApproverSession,
    roster: SyncClient,
}

type Live = Option<(HostedStore, Arc<DeviceTokens>)>;

pub struct Membership {
    /// The server's name for the application.
    app: &'static str,
    keys: &'static HostKeys,
    reach: fn(&str) -> Reach,
    live: Mutex<Live>,
    approving: Mutex<Option<Approval>>,
}

fn fail(code: &'static str, message: impl ToString) -> Failure {
    (code, message.to_string())
}

fn refused(error: &TransportError) -> Failure {
    match error {
        TransportError::Refused { .. } => fail("sync_server_refused", error),
        _ => fail("sync_server_unreachable", error),
    }
}

fn read<T: DeserializeOwned>(value: &Value, what: &str) -> Result<T, Failure> {
    T::deserialize(value).map_err(|_| fail("invalid_request", format!("{what} is not valid")))
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

fn now_ms() -> i64 {
    rightkit_time::unix_millis_now()
}

impl Membership {
    pub const fn new(
        app: &'static str,
        keys: &'static HostKeys,
        reach: fn(&str) -> Reach,
    ) -> Membership {
        Membership {
            app,
            keys,
            reach,
            live: Mutex::new(None),
            approving: Mutex::new(None),
        }
    }

    /// The host's `hosted`: the store this computer signs in to. An error while it has none, never `None`.
    pub fn hosted(&self) -> Result<Option<HostedStore>, Failure> {
        self.store().map(|(store, _)| Some(store))
    }

    /// Whether this computer has a server.
    pub fn known(&self) -> Result<bool, Failure> {
        Ok(self.place(CURRENT)?.is_some())
    }

    /// Makes this computer the first one of the server that `setup_code` names. Done already when that server lists it.
    pub fn claim(&self, setup_code: &str) -> Result<(), Failure> {
        let code = setup_code.trim();
        let code = code.strip_prefix("https://").unwrap_or(code);
        let (server, secret) = code
            .split_once('#')
            .map(|(server, secret)| (server.trim_end_matches('/'), secret))
            .filter(|(server, secret)| !server.is_empty() && !secret.is_empty())
            .ok_or_else(|| fail("invalid_request", "the setup code is not complete"))?;
        if let Some(place) = self.place(CURRENT)?.filter(|p| p.server == server) {
            let listed = self.tokens(&place)?.bearer();
            if listed
                .map_err(|e| fail("sync_server_unreachable", e))?
                .is_some()
            {
                return Ok(());
            }
        }
        let place = match self.place(NEXT)? {
            Some(place) if place.server == server && place.keys()?.id() == &place.root => place,
            _ => {
                let account = random_id("owner-").map_err(|e| fail("sync_place_failed", e))?;
                let place = Place::new(server, &account, None)?;
                self.keep(NEXT, &place)?;
                place
            }
        };
        self.tokens(&place)?
            .claim(self.app, secret)
            .map_err(|e| refused(&e))?;
        self.settle(&place)
    }

    /// The host's `join`. `device` is this computer's name on the link.
    pub fn join(&self, device: &str, ask: &Ask<'_>) -> Result<(), Failure> {
        let told = ask(json!(Step::Server))?;
        let (server, account): (String, String) = (
            read(&told["server"], "server")?,
            read(&told["account"], "account")?,
        );
        for kept in [CURRENT, NEXT] {
            let Some(place) = self.place(kept)?.filter(|p| p.joins(&server, &account)) else {
                continue;
            };
            let listed = self.tokens(&place)?.bearer();
            if listed
                .map_err(|e| fail("sync_server_unreachable", e))?
                .is_some()
            {
                self.settle(&place)?;
                return self.name(device);
            }
        }

        let bad = |e: rightkit_vault_sync::Error| fail("sync_join_failed", e);
        let place = Place::new(&server, &account, Some(read(&told["root"], "root")?))?;
        let keys = place.keys()?;
        let (mut session, request) = NewDeviceSession::start(&keys, &account).map_err(bad)?;
        let offer: PairingOffer = read(&ask(json!(Step::Request { request }))?["offer"], "offer")?;
        if offer.root != place.root {
            return Err(fail("sync_join_failed", "the offer names another list"));
        }
        let (reveal, code) = session.receive_offer(&offer).map_err(bad)?;
        let answer = ask(json!(Step::Reveal { reveal, code }))?;
        session
            .confirm_code(answer["code"].as_str().unwrap_or(""))
            .map_err(bad)?;
        let draft: RosterEntry = read(&answer["draft"], "draft")?;
        let signature = session.countersign(&keys, &draft).map_err(bad)?;
        self.keep(NEXT, &place)?;
        ask(json!(Step::Signed {
            signature: rightkit_crypto::base64_encode(&signature),
        }))?;
        self.settle(&place)?;
        self.name(device)
    }

    /// The host's `enrol`.
    pub fn enrol(&self, device: &str, message: &Value) -> Result<Value, Failure> {
        let bad = |e: rightkit_vault_sync::Error| fail("sync_join_failed", e);
        let mut approving = lock(&self.approving);
        match read(message, "join")? {
            Step::Server => {
                let place = self.current()?;
                Ok(json!({ "server": place.server, "account": place.account, "root": place.root }))
            }
            Step::Request { request } => {
                let roster = self.roster(&self.current()?)?;
                let (session, offer) = roster.begin_pairing(&request).map_err(bad)?;
                *approving = Some(Approval {
                    device: device.to_owned(),
                    session,
                    roster,
                });
                Ok(json!({ "offer": offer }))
            }
            Step::Reveal { reveal, code } => {
                let Some(asked) = approving.as_mut().filter(|a| a.device == device) else {
                    return Err(fail("sync_join_failed", "no request from that computer"));
                };
                let shown = asked.session.receive_reveal(&reveal).map_err(bad)?;
                asked.session.confirm_code(&code).map_err(bad)?;
                let draft = asked.roster.draft_enrollment(&asked.session).map_err(bad)?;
                Ok(json!({ "code": shown, "draft": draft }))
            }
            Step::Signed { signature } => {
                let Some(mut asked) = approving.take().filter(|a| a.device == device) else {
                    return Err(fail("sync_join_failed", "no request from that computer"));
                };
                let draft = asked.roster.draft_enrollment(&asked.session).map_err(bad)?;
                let signature = rightkit_crypto::base64_decode(&signature)
                    .map_err(|_| fail("invalid_request", "signature is not valid"))?;
                let listed = draft.device.clone();
                asked
                    .roster
                    .finish_enrollment(draft, signature)
                    .map_err(bad)?;
                self.publish(&mut asked.roster)?;
                if !asked.roster.confirmed_roster().is_active(&listed) {
                    return Err(fail("sync_join_failed", "the list changed; try again"));
                }
                Ok(json!({ "listed": true }))
            }
        }
    }

    /// Says on the server which list entry is this computer. `device` is its name on the link. For the first computer once it has
    /// made the key, and for the one that revoked another, because the key changed.
    pub fn name(&self, device: &str) -> Result<(), Failure> {
        let me = self.current()?.keys()?.id().clone();
        let mut record = RawRecord::new("SyncComputer", &record_name(device));
        record.set(field::UPDATED_AT, FieldValue::Date(now_ms()));
        record.set("entry", FieldValue::Text(me.to_string()));
        let zone = self.computers()?;
        let unsaved = |e| fail("sync_server_unreachable", e);
        zone.prepare().map_err(unsaved)?;
        for saved in zone
            .save_records(&[record], SavePolicy::Overwrite)
            .map_err(unsaved)?
        {
            saved.result.map_err(unsaved)?;
        }
        Ok(())
    }

    /// Takes `device` off the list, and every entry it put there, except this computer's: those computers need a new approval
    /// anyway once the key changes. `false` when the list has no computer known by that name.
    pub fn remove(&self, device: &str) -> Result<bool, Failure> {
        let unread = |e| fail("sync_server_unreachable", e);
        let zone = self.computers()?;
        zone.prepare().map_err(unread)?;
        let record = zone.fetch_record(&record_name(device)).map_err(unread)?;
        let Some(FieldValue::Text(entry)) = record.as_ref().and_then(|r| r.get("entry")) else {
            return Ok(false);
        };
        let bad = |e: rightkit_vault_sync::Error| fail("sync_remove_failed", e);
        let entry = DeviceId::parse(entry).map_err(bad)?;
        let place = self.current()?;
        let me = place.keys()?.id().clone();
        if me == entry {
            return Err(fail("sync_remove_failed", "that is this computer"));
        }
        let mut roster = self.roster(&place)?;
        let active = |roster: &SyncClient| -> Vec<DeviceId> {
            let list = roster.confirmed_roster();
            let mut listed = brought(list.entries(), &entry, &me);
            listed.retain(|id| list.is_active(id));
            listed
        };
        // One at a time: each is signed over the list as the server has it.
        for gone in active(&roster) {
            roster.revoke(&gone).map_err(bad)?;
            self.publish(&mut roster)?;
        }
        if !active(&roster).is_empty() {
            return Err(fail("sync_remove_failed", "the list changed; try again"));
        }
        Ok(true)
    }

    /// Forgets the server and this computer's device keys, as part of a wipe.
    pub fn forget(&self) -> Result<(), String> {
        if let Some((_, tokens)) = lock(&self.live).take() {
            tokens.sign_out();
        }
        let store = self.keys.store_beside("server")?;
        for entry in [CURRENT, NEXT] {
            store.delete(entry).map_err(|e| e.to_string())?;
        }
        Ok(())
    }

    fn place(&self, entry: &str) -> Result<Option<Place>, Failure> {
        let text = self
            .keys
            .store_beside("server")
            .and_then(|store| store.get_text(entry))
            .map_err(|e| fail("sync_key_unavailable", e))?;
        text.map(Zeroizing::new)
            .map(|text| serde_json::from_str(&text))
            .transpose()
            .map_err(|_| fail("sync_place_failed", "the saved sign-in cannot be read"))
    }

    fn current(&self) -> Result<Place, Failure> {
        self.place(CURRENT)?.ok_or_else(|| {
            fail(
                "sync_no_server",
                "this computer is not connected to a sync server yet",
            )
        })
    }

    fn keep(&self, entry: &str, place: &Place) -> Result<(), Failure> {
        let text = serde_json::to_string(place).map(Zeroizing::new);
        let text = text.map_err(|e| fail("sync_place_failed", e))?;
        self.keys
            .store_beside("server")
            .and_then(|store| store.set_str(entry, &text).map_err(|e| e.to_string()))
            .map_err(|e| fail("sync_key_unavailable", e))
    }

    /// The server admits `place`: it is the one from now on.
    fn settle(&self, place: &Place) -> Result<(), Failure> {
        self.keep(CURRENT, place)?;
        if let Some((_, tokens)) = lock(&self.live).take() {
            tokens.sign_out();
        }
        let store = self.keys.store_beside("server");
        store
            .and_then(|store| store.delete(NEXT).map_err(|e| e.to_string()))
            .map(|_| ())
            .map_err(|e| fail("sync_key_unavailable", e))
    }

    fn tokens(&self, place: &Place) -> Result<DeviceTokens, Failure> {
        let reach = (self.reach)(&place.server);
        DeviceTokens::with_client(
            reach.client,
            &reach.base_url,
            &reach.audience,
            &place.account,
            place.keys()?,
        )
        .map_err(|e| fail("invalid_request", e))
    }

    fn store(&self) -> Result<(HostedStore, Arc<DeviceTokens>), Failure> {
        let mut live = lock(&self.live);
        if let Some(live) = live.as_ref() {
            return Ok(live.clone());
        }
        let place = self.current()?;
        let reach = (self.reach)(&place.server);
        let tokens = Arc::new(self.tokens(&place)?);
        let store = HostedStore {
            client: reach.client,
            base_url: reach.base_url,
            tokens: tokens.clone(),
        };
        Ok(live.insert((store, tokens)).clone())
    }

    fn server(&self, place: &Place) -> Result<HttpSyncServer, Failure> {
        let reach = (self.reach)(&place.server);
        HttpSyncServer::with_device_session(
            reach.client,
            &reach.base_url,
            &reach.audience,
            &place.account,
            place.keys()?,
            Box::new(|| None),
        )
        .map_err(|e| fail("invalid_request", e))
    }

    /// The list as the server has it, checked from its root.
    fn roster(&self, place: &Place) -> Result<SyncClient, Failure> {
        let config = Config::default();
        let mut roster =
            SyncClient::join(&place.account, place.keys()?, place.root.clone(), config)
                .map_err(|e| fail("sync_place_failed", e))?;
        self.publish(&mut roster)?;
        Ok(roster)
    }

    fn publish(&self, roster: &mut SyncClient) -> Result<(), Failure> {
        let server = self.server(&self.current()?)?;
        roster
            .sync(&server, now_ms().unsigned_abs())
            .map(|_| ())
            .map_err(|e| fail("sync_server_unreachable", e))
    }

    fn computers(&self) -> Result<EncryptingBackend, Failure> {
        let (store, _) = self.store()?;
        let keys = self
            .keys
            .manager()
            .and_then(|m| ZoneKeys::new(m, self.keys.app(), COMPUTERS).map_err(|e| e.to_string()))
            .map_err(|e| fail("sync_key_unavailable", e))?;
        Ok(EncryptingBackend::new_versioned(
            Arc::new(HttpBackend::new(
                store.client,
                store.tokens,
                HttpBackendConfig::new(&store.base_url, COMPUTERS),
            )),
            COMPUTERS,
            Arc::new(SyncKeys::new(Arc::new(keys))),
        ))
    }
}

/// `first` and every entry it or one of those put on the list, but not `me` and what `me` put there.
fn brought(entries: &[RosterEntry], first: &DeviceId, me: &DeviceId) -> Vec<DeviceId> {
    let mut found = vec![first.clone()];
    for entry in entries {
        if entry.action == Action::Enroll && &entry.device != me && found.contains(&entry.signer) {
            found.push(entry.device.clone());
        }
    }
    found
}

/// The server sees that there are so many computers, not what they are called.
fn record_name(device: &str) -> String {
    rightkit_fs::digest::sha256_bytes(device.as_bytes())
}

#[cfg(test)]
#[path = "membership_tests.rs"]
mod tests;
