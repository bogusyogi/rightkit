//! Sharing with the paired devices of one owner over the host's device link and the local
//! network: what the host supplies ([`MeshHost`], [`MeshRules`], [`Words`], [`MeshLink`]) and
//! the router state ([`Mesh`]).

use std::collections::HashSet;
use std::io::{self, Read};
use std::path::PathBuf;
use std::sync::atomic::AtomicBool;
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

use rightkit_device_link_core::phone_outbox;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::batch::Stall;
use crate::headless::HeadlessKind;
use crate::inbound::LegacySenders;
use crate::intake::SinkRefusal;
use crate::lan_first::Waiting;
use crate::manifest_store::ManifestStore;
use crate::mesh_host::HostBase;
use crate::mesh_identity::Told;
use crate::mesh_phone::{MailWait, is_phone};
use crate::mesh_receive::Card;
use crate::mesh_route::{LanFirst, SendRecord};
use crate::mesh_state::{StateDevice, StateSources};
use crate::mesh_table::{SeenIds, TableHost, TransferTable};
use crate::mesh_trust::{MeshTrust, SaveFailure, TrustHost};
use crate::peer_gate::PeerHello;
use crate::quota::RollingQuota;
use crate::resend::Claims;
use crate::transport::{FileDelivery, SmallFailure, SmallStage};
use crate::{TrustState, lock};
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct AgentTag {
    pub chat: String,
    #[serde(rename = "ref")]
    pub reference: String,
}

/// Whether an announce tag names a chat and a reference that can be used.
pub fn valid_agent_tag(tag: &AgentTag) -> bool {
    crate::tagged::valid_tag(&tag.chat, &tag.reference)
}

#[derive(Clone, Debug)]
pub struct MeshDevice {
    pub device_id: String,
    pub name: String,
    pub platform: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MeshKind {
    File,
    ClipboardImage,
}

#[derive(Clone, Debug)]
pub struct MeshOffer {
    pub id: String,
    pub kind: MeshKind,
    pub name: String,
    pub size: u64,
    pub mime: Option<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MeshDelivery {
    Live,
    Queued { seq: u64 },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum LinkSendFailure {
    Failed(String),
    Lost,
    Cancelled,
}

pub trait MeshLink: Send + Sync + 'static {
    fn devices(&self) -> Vec<MeshDevice>;

    fn send_file(
        &self,
        device_id: &str,
        offer: &MeshOffer,
        data: &mut (dyn Read + Send),
        progress: &(dyn Fn(u64) + Sync),
        cancel: &AtomicBool,
    ) -> Result<FileDelivery, LinkSendFailure>;

    fn send_small(
        &self,
        device_id: &str,
        bytes: &[u8],
        live_only: bool,
    ) -> Result<MeshDelivery, SmallFailure>;

    fn pairing_id(&self, _device_id: &str) -> Option<String> {
        None
    }

    fn path_of(&self, _device_id: &str) -> Option<&'static str> {
        None
    }

    fn peer_hello(&self, _device_id: &str) -> PeerHello {
        PeerHello::Unknown
    }

    /// [`MeshLink::peer_hello`] asked for again, not from a cache. May block.
    fn peer_hello_now(&self, device_id: &str) -> PeerHello {
        self.peer_hello(device_id)
    }

    fn peer_lan_ip(&self, _device_id: &str) -> Option<std::net::IpAddr> {
        None
    }

    fn own_computer(&self, _device_id: &str) -> bool {
        false
    }
}

pub trait MeshSink: Send {
    fn saved_path(&self) -> Option<String> {
        None
    }
    fn write(&mut self, chunk: &[u8]) -> Result<(), String>;
    fn finish(self: Box<Self>) -> Result<(), String>;
    fn abort(self: Box<Self>);
    fn finish_receipt(self: Box<Self>) -> Result<bool, String> {
        self.finish().map(|()| true)
    }
    /// [`MeshSink::finish`], also saying where the item went.
    fn finish_at(self: Box<Self>) -> Result<String, String> {
        let path = self.saved_path().unwrap_or_default();
        self.finish().map(|()| path)
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SmallVerdict {
    Handled,
    Dropped(&'static str),
    Held,
    Headless(HeadlessKind, &'static str),
    Unsupported,
}

pub use crate::mesh_receive::MeshBegin;
pub use crate::mesh_route::SendError;

pub fn is_target(to: &str) -> bool {
    to.starts_with("dev_")
}

/// The event names the host's surface listens to.
#[derive(Clone, Copy)]
pub struct MeshEvents {
    pub devices: &'static str,
    pub incoming: &'static str,
    pub incoming_resolved: &'static str,
    pub progress: &'static str,
}

/// The host's limits, timings, names and paths.
#[derive(Clone, Copy)]
pub struct MeshRules {
    /// How long an accept card waits.
    pub answer_wait: Duration,
    pub send_start_wait: Duration,
    pub send_stall_wait: Duration,
    /// Wait for the receiver's confirmation of a file of this size.
    pub send_confirm_wait: fn(u64) -> Duration,
    pub send_abort_grace: Duration,
    /// How long a local send is waited on before it is forgotten.
    pub lan_first_life: Duration,
    /// Bytes of a send that are hashed for its record.
    pub hash_budget: u64,
    /// How long a queued message waits for its answer.
    pub mail_kept_ms: u64,
    pub receipt_life: Duration,
    /// Told the batch of a send record that could not be written.
    pub record_failed: fn(&str),
    /// The code of a send refused because the other side's build is too old.
    pub older_peer_code: &'static str,
    /// The capability a peer must announce to take files tagged for a chat.
    pub files_capability: &'static str,
    /// Folders under the state folder.
    pub attempts_dir: &'static str,
    pub receipts_dir: &'static str,
    pub arrivals_dir: &'static str,
    pub agent_files_max: usize,
    pub agent_bytes_max: u64,
    pub hour_sends: usize,
    pub hour_bytes: u64,
    pub agent_reserve_min: u64,
    pub agent_record_life: Duration,
    /// The shared inbox of a computer with no screen (Linux).
    pub inbox_dir: &'static str,
    /// Its presence marks a computer whose service and chat run as different users (Linux).
    pub split_user_config: &'static str,
    pub events: MeshEvents,
}

/// A sentence the host words.
pub enum Words<'a> {
    SendOff,
    LinkDown,
    NotPaired,
    Blocked,
    NothingToSend,
    AgentTagInvalid,
    AgentPhone,
    StillRunning,
    SendingViaLink,
    NothingToRetry,
    FilesChanged,
    Expand(&'a crate::Error),
    PhoneSendOff,
    PhoneUnpaired,
    PhoneBacklog,
    PhoneTooBig {
        name: &'a str,
    },
    ReadFailed {
        name: &'a str,
        error: &'a io::Error,
    },
    WaitingForPhone,
    PhoneExpired,
    PhoneDropped,
    MailLapsed,
    UnreachableBoth {
        who: &'a str,
    },
    PrepareFailed(&'a serde_json::Error),
    Small {
        who: &'a str,
        failure: &'a SmallFailure,
        stage: SmallStage,
        build: Option<&'a str>,
    },
    CancelledUnconfirmed {
        who: &'a str,
        name: &'a str,
    },
    Older {
        who: &'a str,
        build: Option<&'a str>,
    },
    FilesUnsupported {
        who: &'a str,
    },
    FilesUnknown {
        who: &'a str,
    },
    ReadFile(&'a io::Error),
    NoThread(&'a io::Error),
    Uncertain {
        who: &'a str,
        name: &'a str,
    },
    Stalled {
        who: &'a str,
        stall: Stall,
        limit: Duration,
        route: Option<&'static str>,
    },
    Lost {
        who: &'a str,
    },
    AlreadyQueued,
    DeviceRemoved,
    SenderStopped,
    StoppedBeforeFile,
    Sink(SinkRefusal),
    SaveList(&'a io::Error),
}

/// The two switches sharing with paired devices stands on.
#[derive(Debug, Clone, Copy)]
pub struct MeshSwitches {
    /// Sharing over the device link.
    pub send: bool,
    /// Sharing with nearby devices as a whole.
    pub nearby: bool,
}

impl MeshSwitches {
    /// Sharing over the device link runs only with both switches on.
    #[must_use]
    pub fn on(self) -> bool {
        self.send && self.nearby
    }
}

/// What the router asks of its host.
pub trait MeshHost: HostBase + Send + Sync + 'static {
    type Trust: TrustHost + Send + Sync + 'static;
    type Table: TableHost + Send + Sync + 'static;

    fn trust(&self) -> &'static MeshTrust<Self::Trust>;
    fn table(&self) -> &'static TransferTable<Self::Table, Option<AgentTag>>;

    fn words(&self, words: Words<'_>) -> String;
    fn platform_label(&self, platform: &str) -> String;
    /// A line for the security audit.
    fn security(&self, event: &str, fields: Value);

    /// The owner's switches, read together.
    fn switches(&self) -> MeshSwitches;
    fn phone_receive_on(&self) -> bool;
    fn phone_ttl_minutes(&self) -> Option<u64>;
    /// Files for a chat from the owner's own computers are taken without asking.
    fn auto_accept_files(&self) -> bool;

    fn save_dir(&self) -> PathBuf;
    /// Total and available bytes of the volume holding `path`.
    fn capacity(&self, path: &str) -> Option<(u64, u64)>;

    /// Run `job` on a named thread; false when none could be started.
    fn spawn(&self, name: &str, job: Box<dyn FnOnce() + Send>) -> bool;
    fn result_unread(&self);
    fn worker_ended(&self, joined: std::thread::Result<()>);
}

/// Local-network transfers whose start and end were logged, kept so each is logged once.
const LAN_LOGGED: usize = 256;

/// The router. One per process: its methods take `&'static self` because they start threads.
pub struct Mesh<H: MeshHost> {
    pub(crate) host: H,
    pub(crate) rules: MeshRules,
    pub(crate) link: Mutex<Option<Arc<dyn MeshLink>>>,
    pub(crate) cards: Mutex<Vec<Card>>,
    pub(crate) card_wake: Condvar,
    pub(crate) manifests: Mutex<ManifestStore<String>>,
    pub(crate) lan_first: Waiting<LanFirst>,
    pub(crate) retry_claims: Claims,
    pub(crate) lan_started: SeenIds,
    pub(crate) lan_end_logged: SeenIds,
    pub(crate) running: Mutex<Option<HashSet<String>>>,
    pub(crate) phone_waits: Mutex<Vec<(String, String)>>,
    pub(crate) mail_waits: Mutex<Vec<MailWait>>,
    pub(crate) legacy_senders: LegacySenders,
    pub(crate) told: Told,
    pub(crate) agent_window: Mutex<RollingQuota>,
}

impl<H: MeshHost> Mesh<H> {
    pub const fn new(host: H, rules: MeshRules) -> Self {
        Mesh {
            host,
            rules,
            link: Mutex::new(None),
            cards: Mutex::new(Vec::new()),
            card_wake: Condvar::new(),
            manifests: Mutex::new(ManifestStore::new()),
            lan_first: Waiting::new(rules.lan_first_life),
            retry_claims: Claims::new(),
            lan_started: SeenIds::new(LAN_LOGGED),
            lan_end_logged: SeenIds::new(LAN_LOGGED),
            running: Mutex::new(None),
            phone_waits: Mutex::new(Vec::new()),
            mail_waits: Mutex::new(Vec::new()),
            legacy_senders: LegacySenders::new(),
            told: Told::new(),
            agent_window: Mutex::new(RollingQuota::new(
                rules.hour_sends,
                rules.hour_bytes,
                Duration::from_secs(3600),
            )),
        }
    }

    pub(crate) fn say(&self, words: Words<'_>) -> String {
        self.host.words(words)
    }

    pub(crate) fn trust(&self) -> &'static MeshTrust<H::Trust> {
        self.host.trust()
    }

    pub(crate) fn table(&self) -> &'static TransferTable<H::Table, Option<AgentTag>> {
        self.host.table()
    }

    pub fn trust_of(&self, device_id: &str) -> TrustState {
        self.trust().trust_of(device_id)
    }

    pub(crate) fn set_trust_checked(
        &self,
        device_id: &str,
        state: TrustState,
    ) -> Result<(), String> {
        self.trust()
            .set_trust(device_id, state)
            .map_err(|failure| match failure {
                SaveFailure::Encode(e) => e.to_string(),
                SaveFailure::Write(e) => self.say(Words::SaveList(&e)),
            })
    }
}

impl<H: MeshHost> Mesh<H> {
    pub fn set_link(&'static self, link: Option<Arc<dyn MeshLink>>) {
        *lock(&self.link) = link;
        self.host
            .lan()
            .mesh_changed(self.rules.events.devices, Value::Null);
    }

    pub fn link(&'static self) -> Option<Arc<dyn MeshLink>> {
        lock(&self.link).clone()
    }

    pub fn enabled(&'static self) -> bool {
        self.host.switches().on()
    }

    pub(crate) fn device(&'static self, device_id: &str) -> Option<MeshDevice> {
        self.link()?
            .devices()
            .into_iter()
            .find(|d| d.device_id == device_id)
    }

    pub fn knows_transfer(&'static self, transfer_id: &str) -> bool {
        self.table().knows(transfer_id) || self.record_of(transfer_id).is_some()
    }

    /// Refuses, with the error code, a transfer that neither the table nor a send record knows.
    pub(crate) fn require_known(&'static self, transfer_id: &str) -> Result<(), &'static str> {
        if self.knows_transfer(transfer_id) {
            Ok(())
        } else {
            Err("not_found")
        }
    }
    pub(crate) fn record_of(&'static self, transfer_id: &str) -> Option<SendRecord> {
        self.records().of(transfer_id)
    }

    pub fn cancel(&'static self, id: &str) -> bool {
        self.table().cancel(id, || {
            let queued = lock(&self.mail_waits).iter().any(|w| w.transfer == id);
            queued.then(|| self.say(Words::AlreadyQueued))
        })
    }

    pub fn device_removed(&'static self, device_id: &str) {
        self.table()
            .remove_peer(device_id, &self.say(Words::DeviceRemoved), || {
                self.trust().unbind_lan_twin(device_id)
            });
        {
            let mut cards = lock(&self.cards);
            for card in cards
                .iter_mut()
                .filter(|c| c.incoming.fingerprint == device_id && c.decision.is_none())
            {
                card.decision = Some(false);
            }
        }
        self.card_wake.notify_all();
        lock(&self.manifests).forget_peer(&device_id.to_string());
    }

    pub fn dismiss(&'static self, id: &str) -> bool {
        self.table().dismiss(id)
    }

    pub(crate) fn send_small_logged(
        &'static self,
        link: &dyn MeshLink,
        target: &MeshDevice,
        stage: SmallStage,
        bytes: &[u8],
        live_only: bool,
    ) -> Result<MeshDelivery, SmallFailure> {
        let started = Instant::now();
        self.host.log(
            false,
            "share.small.begin",
            json!({ "peer": target.device_id, "stage": stage.as_str(), "bytes": bytes.len() }),
        );
        let result = link.send_small(&target.device_id, bytes, live_only);
        let outcome = match &result {
            Ok(MeshDelivery::Live) => "live",
            Ok(MeshDelivery::Queued { .. }) => "queued",
            Err(failure) => failure.code(),
        };
        let fields = json!({
            "peer": target.device_id,
            "stage": stage.as_str(),
            "bytes": bytes.len(),
            "outcome": outcome,
            "path": link.path_of(&target.device_id),
            "ms": u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX),
        });
        if result.is_ok() {
            self.host.log(false, "share.small.sent", fields);
        } else {
            self.host.log(true, "share.small.sent", fields);
        }
        result
    }

    pub fn append_state(&'static self, object: &mut serde_json::Map<String, Value>, apply: bool) {
        if apply {
            self.lan_first_sweep();
            self.trust().retire_unconfirmed_twins();
        }
        if !self.enabled() {
            return;
        }
        let Some(link) = self.link() else { return };
        if apply {
            self.table().sessions(|_| ());
            phone_outbox::sweep();
        }
        let phones_on = self.phone_receive_on();
        let paired: Vec<MeshDevice> = link
            .devices()
            .into_iter()
            .filter(|d| phones_on || !is_phone(&d.platform))
            .collect();
        if apply {
            self.tell_share_fingerprint(&link, &paired);
        }
        let devices: Vec<StateDevice> = paired
            .into_iter()
            .map(|d| StateDevice {
                platform_label: self.host.platform_label(&d.platform),
                device_id: d.device_id,
                name: d.name,
            })
            .collect();
        self.trust().append_state(
            object,
            apply,
            &StateSources {
                devices: &devices,
                path_of: &|id| link.path_of(id),
                peer_ip: &|id| link.peer_lan_ip(id),
                legacy_sender: &|id| self.legacy_senders.contains(id),
                incoming: &|| {
                    lock(&self.cards)
                        .iter()
                        .filter(|c| c.decision.is_none())
                        .filter_map(|c| serde_json::to_value(&c.incoming).ok())
                        .collect()
                },
                transfers: &|| self.table().state_rows(|id| self.record_of(id).is_some()),
            },
        );
    }

    pub fn memory_counts(&'static self) -> Value {
        json!({
            "transfers": self.table().rows_held(),
            "cancels": self.table().cancel_flags_held(),
            "sessions": self.table().sessions_held(),
            "manifests": lock(&self.manifests).len(),
            "cards": lock(&self.cards).len(),
            "lanFirst": self.lan_first.len(),
            "lanTwin": self.trust().twins_held(),
            "legacySenders": self.legacy_senders.len(),
        })
    }
}

/// The usual [`MeshRules::send_confirm_wait`]: two minutes, and a second more for every 50 MiB.
pub fn confirm_wait_for_size(size: u64) -> Duration {
    Duration::from_secs(120 + size / (50 * 1024 * 1024))
}

#[cfg(test)]
mod switch_tests {
    use super::MeshSwitches;

    #[test]
    fn sharing_over_the_device_link_needs_both_switches() {
        let on = |send, nearby| MeshSwitches { send, nearby }.on();
        assert!(on(true, true));
        assert!(!on(true, false));
        assert!(!on(false, true));
        assert!(!on(false, false));
    }
}
