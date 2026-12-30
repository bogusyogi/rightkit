//! Opening the identity, starting and stopping the mesh, and calls over it.

use std::collections::BTreeSet;
use std::sync::atomic::Ordering;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use rightkit_agent_task_contract::engine_source::local_platform;
use rightkit_agent_task_journal::replay::JournalReplay;
use rightkit_fs::digest::hex;
use rightkit_mesh::devicelink::host_support::{self, PathAggregate};
use rightkit_mesh::devicelink::relay_repair::{self, Retried};
use rightkit_mesh::devicelink::wire::unhex;
use rightkit_mesh::devicelink::{
    DeviceIdentity, DeviceLink, PairedDevice, RegistryStore, ReplayStore, open_vault, relay_admit,
};
use rightkit_mesh::link_call::{LineFailure, exchange_line};
use rightkit_mesh::pair_stream::PairService;
use rightkit_mesh::{
    MailboxTarget, MeshInit, MeshSettings, MeshShape, PeerTrust, RegistryTrust, StreamService,
    SyncMesh,
};
use serde_json::{Value, json};

use crate::circle_records;
use crate::consts::{CORE_RETRY, LAN_ADDRS_MAX, MESH_DIAL_WAIT, MESH_LINE_MAX, PEER_RETRY};
use crate::doors::{Door, Gated, ListedHidden, ListedOut};
use crate::error::HostError;
use crate::inbound::LinkService;
use crate::log;
use crate::phone_door::PhoneService;
use crate::relay_admission::RelayEnrolService;
use crate::runs::{OwnerRunService, SshService};
use crate::settings::{
    keep_learned_relay, learned_relay, listen_published, listen_setting, local_setting,
    mailbox_setting, relay_chosen, relay_setting,
};
use crate::share_link::{HostLink, ShareBulk, SmallService};
use crate::shared::{Core, Inbound, MeshRun, Shared};
use crate::util::{lock, now_ms};

impl Shared {
    pub(crate) fn emit(&self, name: &str, payload: Value) {
        self.p.emit(name, payload);
    }

    pub(crate) fn mesh_relay(&self) -> Option<String> {
        if let Some(relay) = relay_setting(&self.p) {
            return Some(relay);
        }
        if let Some(joining) = lock(&self.token_join).as_ref() {
            return joining.clone();
        }
        learned_relay(&self.p).or_else(|| {
            if relay_chosen(&self.p) {
                return None;
            }
            lock(&self.relay_repair).as_ref().map(|r| r.relay.clone())
        })
    }

    pub(crate) fn relay_recover(self: &Arc<Self>) {
        if relay_chosen(&self.p)
            || lock(&self.relay_repair).is_some()
            || lock(&self.token_join).is_some()
            || learned_relay(&self.p).is_some()
        {
            return;
        }
        let Ok(core) = self.core() else {
            return;
        };
        let Ok(registry) = core.link.registry() else {
            return;
        };
        if relay_repair::recover(&self.relay_repair, &registry.devices) {
            log::warn("device.relay.recovered", json!({ "source": "registry" }));
        }
    }

    pub(crate) fn relay_repair_retry(&self) {
        match relay_repair::retry(&self.relay_repair, |relay| {
            keep_learned_relay(&self.p, Some(relay))
        }) {
            Retried::Quiet => {}
            Retried::Saved { failures, source } => log::info(
                "device.relay.repaired",
                json!({ "failures": failures, "source": source }),
            ),
            Retried::Failed { error, failures } => log::warn(
                "device.relay.learn_failed",
                json!({ "error": error, "failures": failures }),
            ),
        }
    }

    pub(crate) fn relay_repair_status(&self) -> Value {
        relay_repair::status(&self.relay_repair)
    }

    pub(crate) fn wake(&self) {
        *lock(&self.wake.0) = true;
        self.wake.1.notify_all();
    }

    pub(crate) fn registry_store(&self) -> RegistryStore {
        RegistryStore::new(self.p.registry_path())
    }

    pub(crate) fn pairing_active(&self) -> bool {
        let host = lock(&self.host);
        host.pairing
            .as_ref()
            .is_some_and(|slot| now_ms() < slot.expires_at_ms && !lock(&slot.view).ended)
    }

    pub(crate) fn core(self: &Arc<Self>) -> Result<Arc<Core>, HostError> {
        let mut slot = lock(&self.core);
        if let Some(core) = slot.as_ref() {
            return Ok(core.clone());
        }
        if let Some(at) = *lock(&self.core_failed_at)
            && at.elapsed() < CORE_RETRY
        {
            return Err(HostError::retry(
                "vault_unavailable",
                "the device identity could not be opened a moment ago",
            ));
        }
        match self.open_core() {
            Ok(core) => {
                *lock(&self.core_failed_at) = None;
                *slot = Some(core.clone());
                Ok(core)
            }
            Err(error) => {
                *lock(&self.core_failed_at) = Some(Instant::now());
                log::warn("device.link.core_failed", json!({ "code": error.code }));
                Err(error)
            }
        }
    }

    fn open_core(&self) -> Result<Arc<Core>, HostError> {
        rightkit_fs::ensure_private_dir(&self.p.root)
            .map_err(|e| HostError::retry("state_unavailable", e.to_string()))?;
        let vault = open_vault(self.p.names.vault_service, &self.p.root)?;
        let mut seed = vault.load_or_create_seed()?;
        let label = host_support::host_label();
        let built = (|| -> Result<_, HostError> {
            let for_link = DeviceIdentity::from_seed(&seed, local_platform(), label.clone())?;
            let for_channel = Arc::new(DeviceIdentity::from_seed(
                &seed,
                local_platform(),
                label.clone(),
            )?);
            Ok((for_link, for_channel))
        })();
        seed.fill(0);
        let (for_link, identity) = built?;
        self.p.phone.set_computer_id(identity.device_id());
        self.p.live.set_own_id(identity.device_id().to_string());
        self.p.app.identity_open(&self.p.registry_path());

        let replay: Arc<dyn ReplayStore> = Arc::new(JournalReplay::new(self.p.journal.clone()));
        let link = Arc::new(DeviceLink::new(for_link, self.registry_store(), replay));
        let inbound = Arc::new(Inbound {
            link: link.clone(),
            p: self.p.clone(),
        });
        Ok(Arc::new(Core {
            link,
            identity,
            inbound,
        }))
    }

    pub(crate) fn up_set(&self) -> BTreeSet<String> {
        lock(&self.mesh_up).clone()
    }

    pub(crate) fn ensure_mesh(
        &self,
        core: &Arc<Core>,
        relay: Option<&str>,
        accept: bool,
        exact: bool,
    ) -> Result<Arc<SyncMesh>, HostError> {
        let _start = lock(&self.mesh_start);
        let local = local_setting(&self.p);
        let mailbox = relay.and_then(|_| mailbox_setting(&self.p));
        let mut slot = lock(&self.mesh);
        if let Some(run) = slot.as_ref() {
            let running = MeshShape {
                relay: run.relay.as_deref(),
                local: run.local,
                mailbox: run.mailbox.as_deref(),
                accept: run.accept,
            };
            let wanted = MeshShape {
                relay,
                local,
                mailbox: mailbox.as_deref(),
                accept,
            };
            if running.serves(&wanted, exact) {
                return Ok(run.mesh.clone());
            }
        }
        if let Some(old) = slot.take() {
            self.unpublish_mesh();
            drop(slot);
            old.mesh.shutdown();
            slot = lock(&self.mesh);
        }
        let vault = open_vault(self.p.names.vault_service, &self.p.root)?;
        let mut seed = vault.load_or_create_seed()?;
        let trust = Arc::new(RegistryTrust::new(self.p.registry_path()));
        let keys = Arc::new((self.p.open_keys)(&self.p.root, &seed));
        let init = MeshInit {
            seed,
            settings: MeshSettings {
                hello_build: self.p.names.hello_build.clone(),
                hello_caps: self.p.names.hello_caps.clone(),
                mailbox: mailbox
                    .clone()
                    .map(|endpoint_id| MailboxTarget { endpoint_id }),
                ..MeshSettings::for_device_link(relay, accept, local)
            },
            trust: trust.clone(),
            keys: keys.clone(),
            budget_path: self.p.root.join("mesh-budget.json"),
            records: circle_records::records(&self.p, &trust).map(|records| {
                let store = self.registry_store();
                Arc::new(ListedOut { store, records }) as _
            }),
            bulk: Some(Arc::new(ShareBulk { p: self.p.clone() })),
            // Each behind its door (doors.rs): a new service needs one.
            services: [
                (
                    self.p.names.alpn_pair,
                    Door::Pair,
                    Arc::new(PairService {
                        slot: self.mesh_pair.clone(),
                    }) as Arc<dyn StreamService>,
                ),
                (
                    self.p.names.alpn_link,
                    Door::Link,
                    Arc::new(LinkService {
                        inbound: core.inbound.clone(),
                    }) as Arc<dyn StreamService>,
                ),
                (
                    self.p.names.alpn_small,
                    Door::Small,
                    Arc::new(SmallService {
                        trust: trust.clone(),
                        store: self.registry_store(),
                        p: self.p.clone(),
                    }) as Arc<dyn StreamService>,
                ),
                (
                    self.p.names.alpn_phone,
                    Door::Phone,
                    Arc::new(PhoneService {
                        store: self.registry_store(),
                        p: self.p.clone(),
                    }) as Arc<dyn StreamService>,
                ),
                (
                    self.p.names.alpn_ssh,
                    Door::Ssh,
                    Arc::new(SshService {
                        trust: trust.clone(),
                        p: self.p.clone(),
                    }) as Arc<dyn StreamService>,
                ),
                (
                    self.p.names.alpn_owner_run,
                    Door::OwnerRun,
                    Arc::new(OwnerRunService {
                        shared: self.this.clone(),
                        trust: trust.clone(),
                        p: self.p.clone(),
                    }) as Arc<dyn StreamService>,
                ),
                (
                    relay_admit::ALPN,
                    Door::RelayEnrol,
                    Arc::new(RelayEnrolService {
                        shared: self.this.clone(),
                    }) as Arc<dyn StreamService>,
                ),
            ]
            .into_iter()
            .map(|(alpn, door, service)| {
                let store = self.registry_store();
                let service = Arc::new(Gated {
                    door,
                    store,
                    service,
                });
                (alpn, service as Arc<dyn StreamService>)
            })
            .collect(),
            open_alpns: vec![self.p.names.alpn_pair, relay_admit::ALPN],
            guest_alpns: vec![
                self.p.names.alpn_link,
                self.p.names.alpn_small,
                self.p.names.alpn_phone,
            ],
        };
        seed.fill(0);
        rightkit_mesh::set_path_observer({
            let trust = trust.clone();
            let aggregate = Mutex::new(PathAggregate::default());
            move |event| {
                let device = observed_device(&trust, &event.peer);
                let (log_now, summaries) = lock(&aggregate).observe(&device, event, Instant::now());
                if log_now {
                    log::info(
                        "mesh.path",
                        json!({
                            "peer": device,
                            "kind": event.label.as_str(),
                            "rttMs": event.rtt_ms,
                            "side": event.side,
                            "change": event.change,
                            "ageMs": event.age_ms,
                        }),
                    );
                }
                for line in summaries {
                    log::info("mesh.path.summary", line);
                }
            }
        });
        rightkit_mesh::set_hello_observer({
            let trust = trust.clone();
            move |event| {
                let device = observed_device(&trust, &event.peer);
                log::info(
                    "mesh.peer.hello",
                    json!({
                        "peer": device,
                        "result": event.result,
                        "build": event.build,
                        "caps": event.caps,
                        "cause": event.cause,
                    }),
                );
            }
        });
        let mesh = SyncMesh::start(init)
            .map_err(|e| HostError::retry("mesh_unavailable", e.to_string()))?;
        if mesh.id() != core.identity.public_key() {
            mesh.shutdown();
            return Err(HostError::new(
                "mesh_identity",
                "the mesh endpoint id is not the device-link key",
            ));
        }
        let mesh = Arc::new(mesh);
        self.p.live.set_mesh(Some(mesh.clone()));
        let mailing = mailbox.is_some();
        *slot = Some(MeshRun {
            mesh: mesh.clone(),
            relay: relay.map(str::to_string),
            accept,
            local,
            mailbox,
        });
        drop(slot);
        self.p.mail.start(
            mesh.clone(),
            Arc::new(ListedHidden {
                store: self.registry_store(),
                trust: trust.clone(),
            }),
            keys,
            &self.p.root,
        );
        *lock(&self.mail_due) = Instant::now();
        self.p.live.set_trust(Some(trust.clone()));
        self.p.share.set_link(Some(Arc::new(HostLink {
            trust,
            p: self.p.clone(),
        })));
        log::info(
            "device.mesh.up",
            json!({
                "accept": accept,
                "relay": relay.is_some(),
                "local": local,
                "mailbox": mailing,
            }),
        );
        Ok(mesh)
    }

    /// Take the mail, mesh, link and trust away from their users, before the mesh shuts down.
    fn unpublish_mesh(&self) {
        self.p.mail.stop();
        self.p.live.set_mesh(None);
        self.p.share.set_link(None);
        self.p.live.set_trust(None);
    }

    pub(crate) fn stop_mesh(&self) {
        let _start = lock(&self.mesh_start);
        let old = lock(&self.mesh).take();
        lock(&self.mesh_up).clear();
        if let Some(old) = old {
            self.unpublish_mesh();
            old.mesh.shutdown();
            log::info("device.mesh.down", json!({}));
        }
    }

    fn reconcile_mesh(&self, core: &Arc<Core>, relay: Option<&str>, accept: bool, wanted: bool) {
        if !wanted {
            self.stop_mesh();
            return;
        }
        if lock(&self.mesh_failed_at).is_some_and(|at| at.elapsed() < PEER_RETRY) {
            return;
        }
        match self.ensure_mesh(core, relay, accept, true) {
            Ok(_) => {
                *lock(&self.mesh_failed_at) = None;
            }
            Err(error) => {
                *lock(&self.mesh_failed_at) = Some(Instant::now());
                log::warn("device.mesh.start_refused", json!({ "code": error.code }));
            }
        }
    }

    pub(crate) fn mesh_call(
        &self,
        record: &PairedDevice,
        method: &str,
        params: Value,
        wait: Duration,
    ) -> Result<Value, HostError> {
        let mesh = self.p.live.mesh().ok_or_else(|| {
            HostError::retry(
                "mesh_off",
                "the device link is not running on this computer",
            )
        })?;
        let key = unhex::<32>(&record.public_key)
            .map_err(|_| HostError::new("malformed", "the device key is malformed"))?;
        let id = record.device.device_id.clone();
        let reached = |ok: bool| {
            let mut up = lock(&self.mesh_up);
            if ok {
                if up.insert(id.clone()) {
                    *lock(&self.pump_due) = Instant::now();
                    self.wake();
                }
            } else {
                up.remove(&id);
            }
        };
        let mut stream = mesh
            .open_stream(&key, self.p.names.alpn_link, MESH_DIAL_WAIT.min(wait))
            .map_err(|e| {
                reached(false);
                HostError::retry("host_unreachable", e.to_string())
            })?;
        stream.control().set_timeout(wait);
        let request = json!({ "method": method, "params": params });
        let outcome = exchange_line(&mut stream, &request, MESH_LINE_MAX as usize, MESH_LINE_MAX);
        if let Err(LineFailure::Send(detail) | LineFailure::Receive(detail)) = &outcome {
            reached(false);
            return Err(HostError::retry("request_failed", detail.clone()));
        }
        reached(true);
        outcome.map_err(|failure| match failure {
            LineFailure::Refused(refused) => HostError::from(refused),
            _ => HostError::retry("request_failed", "the device answered unreadably"),
        })
    }

    pub(crate) fn reconcile(self: &Arc<Self>) {
        let published = listen_published(&self.p);
        let pairing = self.pairing_active();
        {
            let mut host = lock(&self.host);
            if host
                .pairing
                .as_ref()
                .is_some_and(|s| lock(&s.view).ended || now_ms() >= s.expires_at_ms + 30_000)
            {
                host.pairing = None;
            }
        }
        let devices = self
            .registry_store()
            .load()
            .map(|r| r.devices)
            .unwrap_or_default();
        let peers = devices.iter().any(|d| d.is_active());
        let listen = published.unwrap_or_else(|| peers && listen_setting(&self.p));
        let joining = lock(&self.join).as_ref().is_some_and(|s| s.running())
            || lock(&self.token_join).is_some();
        let opened = lock(&self.core).is_some();
        if !(listen || pairing || peers || opened) {
            return;
        }
        let Ok(core) = self.core() else {
            return;
        };

        let relay = self.mesh_relay();
        if self.parting.load(Ordering::SeqCst) == 0 {
            self.reconcile_mesh(
                &core,
                relay.as_deref(),
                listen || pairing,
                listen || pairing || peers || joining,
            );
        }
        self.publish_lan_addrs();

        let now_up = self.up_set();
        let previous = std::mem::replace(&mut *lock(&self.up), now_up.clone());
        for id in now_up.difference(&previous) {
            self.emit("device.link.up", json!({ "deviceId": id }));
        }
        for id in previous.difference(&now_up) {
            self.emit("device.link.down", json!({ "deviceId": id }));
        }
    }

    fn publish_lan_addrs(&self) {
        let Some(mesh) = self.p.live.mesh() else {
            return;
        };
        mesh.publish_lan_addrs(LAN_ADDRS_MAX);
    }

    pub(crate) fn teardown(&self) {
        let pairing = lock(&self.host).pairing.take();
        if let Some(slot) = pairing {
            slot.channel.close();
        }
        if let Some(slot) = lock(&self.join).take() {
            *lock(&slot.code_tx) = None;
        }
        self.stop_mesh();
    }
}

/// The name a mesh observer logs for an endpoint: the paired device's id, or the start of its key.
fn observed_device(trust: &RegistryTrust, endpoint: &[u8; 32]) -> String {
    let peer = trust.peer(endpoint).unwrap_or_else(|error| {
        log::step_failed("device.peer.lookup_failed", error);
        None
    });
    peer.map(|p| p.device_id)
        .unwrap_or_else(|| hex(&endpoint[..4]))
}
