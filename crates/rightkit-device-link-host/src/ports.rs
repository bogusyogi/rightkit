//! What the app supplies: names, words, settings, storage and the work only it can do.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use rightkit_agent_task_journal::Journal;
use rightkit_google_identity::PendingGrant;
use rightkit_mesh::devicelink::PairedDevice;
use rightkit_mesh::devicelink::host::{CircleLock, ServiceHostStatus};
use rightkit_mesh::devicelink::link_inbound::KindRule;
use rightkit_mesh::devicelink::phone_outbox::Settled;
use rightkit_mesh::devicelink::phone_service::{Caller, Phone};
use rightkit_mesh::mail_route::MailItem;
use rightkit_mesh::queue::Taken;
use rightkit_mesh::{KeyStore, MeshError, PeerInfo, PeerTrust, SealedKeyStore, SyncMesh};
use rightkit_send::intake::BeginRefusal;
use rightkit_send::mesh::{MeshBegin, MeshDelivery, MeshDevice, MeshLink, MeshOffer, SmallVerdict};
use rightkit_send::transport::SmallFailure;
use serde_json::{Map, Value};

use crate::error::HostError;
use crate::live::LiveMesh;
use crate::log::{self, HostLog};

/// The app's fixed names on the wire, in the vault and in logs.
#[derive(Clone)]
pub struct HostNames {
    pub alpn_pair: &'static [u8],
    pub alpn_link: &'static [u8],
    pub alpn_phone: &'static [u8],
    pub alpn_small: &'static [u8],
    pub alpn_ssh: &'static [u8],
    pub alpn_owner_run: &'static [u8],
    pub vault_service: &'static str,
    /// The first word of every thread name.
    pub thread_prefix: &'static str,
    /// The subject of the journal records of browser sign-ins.
    pub browser_subject: &'static str,
    /// The build text other devices see.
    pub hello_build: String,
    /// What this build can do, as other devices ask.
    pub hello_caps: Vec<String>,
    /// The methods a paired computer may call for device sync.
    pub sync_methods: &'static [&'static str],
    /// The circle's data key.
    #[cfg(feature = "sync")]
    pub circle_keys: &'static rightkit_mesh::circle_keys::CircleKeys,
}

impl HostNames {
    pub(crate) fn thread(&self, what: &str) -> String {
        format!("{}-{what}", self.thread_prefix)
    }
}

/// A setting the host reads.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HostSetting {
    Listen,
    RelayUrl,
    RelayAdmission,
    Local,
    Mailbox,
    PhoneChats,
    PhoneRead,
    PhoneSend,
    PhoneReceive,
    ChatOverLink,
    CircleSync,
}

/// A sentence that names the app or its screens.
#[derive(Clone, Copy)]
pub enum Say<'a> {
    /// An enrollment request expired.
    RequestExpired,
    /// An enrollment request was denied, replaced or expired while the owner confirmed.
    RequestClosed,
    /// This computer does not hand items to phones.
    PhoneReceiveOff,
    /// Chat over the device link is off.
    ChatOff,
    /// This computer cannot hold a Google sign-in.
    GoogleNotBuiltHere,
    /// A Google sign-in is made on another kind of computer.
    GoogleNotBuiltCarry,
    /// No Google sign-in waits here.
    GoogleNoSignIn,
    /// Receiving from devices is off.
    PhoneSendOff,
    /// This build cannot read the item a phone sent.
    PhoneItemUnsupported,
    /// The owner did not answer the card for a phone's item.
    PhoneAskTimeout,
    /// The list of paired devices cannot be read now.
    ListUnreadable,
    /// No paired device has the name or id given.
    UnknownNamedDevice,
    /// The other computer did not answer a run request.
    OwnerRunNoAnswer,
    /// The other computer did not answer an SSH request.
    SshNoAnswer,
    /// A chat confirmation came from a build that is too old.
    LegacyMessage,
    /// This computer does not serve phones.
    PhoneOff,
    /// No paired phone may approve privileged commands.
    AdminOff,
    /// The text given is not a join command.
    NotAJoinToken,
    /// Joined; the relay is unsaved, but a restart finds it again.
    RelayUnsavedRecoverable,
    /// Joined; the relay is unsaved and lost if the app stops.
    RelayUnsavedLost,
    /// The command another computer runs to join, for this token.
    JoinCommand(&'a str),
    /// The app's name on an approval card.
    CardApp,
    /// Why a file offered by a phone was refused.
    SendRefused(&'a BeginRefusal),
}

/// The app itself.
pub trait DeviceApp: Send + Sync + 'static {
    /// The published value of a setting; `None` when the owner chose nothing.
    fn setting(&self, key: HostSetting) -> Option<Value>;
    fn say(&self, words: Say<'_>) -> String;
    /// An event for the app's own screens and clients. The host logs it first.
    fn emit(&self, event: &str, payload: Value);
    /// Who may ask for a task of this kind.
    fn kind(&self, name: &str) -> KindRule;
    /// Who hosts the circle when this app does.
    fn host_status(&self) -> ServiceHostStatus;
    /// The identity was opened; the paired devices are listed in `registry`.
    fn identity_open(&self, registry: &Path);
    /// This computer's id as the journal knows it.
    fn local_device_id(&self) -> Option<String>;
    /// An error while the owner has stopped all agent work.
    fn require_not_stopped(&self) -> Result<(), HostError>;
    /// Record that `client` is in use now; false when it was not recorded.
    fn lease(&self, client: &str) -> bool;
    /// Called on the host's main thread when it starts.
    fn thread_started(&self) {}
    /// What a Linux computer needs to install the app and join with `pass`.
    fn linux_offer(&self, pass: &str) -> Result<Value, String>;
}

/// A call from a paired computer that a feature of the app answers.
pub enum PeerFeature<'a> {
    Duty {
        device: &'a str,
        method: &'a str,
        params: &'a Value,
    },
    Sync {
        device: &'a str,
        method: &'a str,
        params: &'a Value,
    },
    Relay {
        record: &'a PairedDevice,
        root: &'a Path,
        method: &'a str,
        params: &'a Value,
    },
}

/// The computer a run request came from.
#[derive(Clone, Copy, Debug)]
pub struct RunVia<'a> {
    pub device_id: &'a str,
    pub name: &'a str,
}

/// What paired devices ask of the app. The host has checked who asks before each call, except for
/// `assistant`.
pub trait PeerWork: Send + Sync + 'static {
    fn assistant_serves(&self, method: &str) -> bool;
    /// The host has only turned guests away: the app checks that the caller is the owner's phone.
    fn assistant(
        &self,
        record: &PairedDevice,
        root: &Path,
        caller: &Caller,
        door_on: bool,
        method: &str,
        params: &Value,
    ) -> Result<Value, HostError>;
    fn trim_hello(&self, hello: Value, record: &PairedDevice, root: &Path) -> Value;
    /// The answer, or a code and a sentence.
    fn feature(&self, call: PeerFeature<'_>) -> Result<Value, (String, String)>;
    fn usage(&self) -> Value;
    fn history(&self, cursor: &Map<String, Value>) -> Result<Value, HostError>;
    fn run(
        &self,
        params: &Value,
        machine: &str,
        phone: bool,
        own_id: &str,
        via: RunVia<'_>,
    ) -> Result<Value, HostError>;
    fn run_grants(&self) -> Value;
    fn run_revoke(&self, device: &str) -> Value;
}

/// The owner's own services: phone alerts, the push key and the Google sign-in.
pub trait OwnerServices: Send + Sync + 'static {
    /// Send phone alerts until `stop`. Runs on its own thread.
    fn push_run(&self, phones: &dyn Fn() -> Option<Vec<String>>, stop: &dyn Fn() -> bool);
    /// Send a phone's chat message through `send`, and watch for the reply to alert on.
    fn chat_send(
        &self,
        computer: Option<&str>,
        phone: &str,
        params: &Value,
        send: &mut dyn FnMut() -> Result<Value, HostError>,
    ) -> Result<Value, HostError>;
    fn chat_was_read(&self, phone: &str, answer: &Value);
    fn push_forget(&self, device: &str);
    fn push_key_digest(&self, key: &str, team: &str, p8: &str) -> String;
    fn push_key_set(&self, key: &str, team: &str, p8: &str) -> Result<(), HostError>;
    /// Whether there was a key.
    fn push_key_clear(&self) -> Result<bool, HostError>;
    /// Tells the alert sender to load the key again. Called after a set or a clear that succeeded.
    fn push_key_changed(&self);
    fn push_key_status(&self) -> Result<Value, HostError>;
    /// The Google sign-in made here and not carried yet.
    fn google_pending(&self) -> Result<Option<PendingGrant>, HostError>;
    fn google_forget(&self) -> bool;
    /// An error while this computer may not hold a Google sign-in. Asked before the token is read.
    fn google_allowed(&self) -> Result<(), HostError>;
    /// Keep a carried Google sign-in.
    fn google_install(&self, token: &str) -> Result<(), HostError>;
}

/// Sharing files, text and clipboards. Implemented for [`rightkit_send::mesh::Mesh`].
pub trait SharePort: Send + Sync + 'static {
    fn set_link(&'static self, link: Option<Arc<dyn MeshLink>>);
    fn enabled(&'static self) -> bool;
    /// The owner blocked this device.
    fn denied(&'static self, device: &str) -> bool;
    fn device_removed(&'static self, device: &str);
    fn receive_small(&'static self, from: &MeshDevice, body: &[u8]) -> SmallVerdict;
    fn receive_begin(
        &'static self,
        from: &MeshDevice,
        offer: &MeshOffer,
    ) -> Result<MeshBegin, BeginRefusal>;
    fn abandon(&'static self, device: &str, batch: &str);
    fn mailbox_sweep(&'static self);
    fn mailbox_settled(
        &'static self,
        device: &str,
        seq: u64,
        answer: Result<MeshDelivery, SmallFailure>,
    );
    fn phone_item_settled(&'static self, item: &str, how: Settled);
    fn headless_folder(&'static self) -> Option<PathBuf>;
}

/// The mailbox of a sleeping device. Implemented for [`rightkit_mesh::mail_route::MailSlot`].
pub trait MailPort: Send + Sync + 'static {
    fn start(
        &self,
        mesh: Arc<SyncMesh>,
        trust: Arc<dyn PeerTrust>,
        keys: Arc<dyn KeyStore>,
        root: &Path,
    );
    fn stop(&self);
    /// The mail, only while its mailbox is configured.
    fn current(&self) -> Option<Arc<dyn MailRun>>;
    fn forget(&self, peer: &[u8; 32]);
}

/// One running mailbox queue.
pub trait MailRun: Send + Sync {
    fn deposit(&self, to: &[u8; 32], item: &MailItem) -> Result<u64, MeshError>;
    fn deposit_unless(
        &self,
        to: &[u8; 32],
        item: &MailItem,
        done: &mut dyn FnMut() -> bool,
    ) -> Result<Option<u64>, MeshError>;
    fn woke(&self);
    fn round(&self, handle: &dyn Fn(&PeerInfo, MailItem) -> Taken) -> bool;
}

/// Everything [`DeviceLinkHost::start`](crate::DeviceLinkHost::start) needs.
pub struct DeviceHostInit {
    pub names: HostNames,
    /// The circle's state folder, from [`circle_root`](crate::circle_root).
    pub root: PathBuf,
    /// The circle lock, from [`take_circle_lock`](crate::take_circle_lock).
    pub lock: Option<CircleLock>,
    /// Who hosts the circle, when it is not this app. The host then starts nothing.
    pub elsewhere: Option<ServiceHostStatus>,
    pub phone: Arc<Phone>,
    pub journal: Option<Arc<Journal>>,
    pub app: Arc<dyn DeviceApp>,
    pub work: Arc<dyn PeerWork>,
    pub owner: Arc<dyn OwnerServices>,
    pub share: &'static dyn SharePort,
    pub mail: &'static dyn MailPort,
    /// Open the mailbox's sealed pair keys under the root, with this computer's seed.
    pub open_keys: fn(&Path, &[u8; 32]) -> SealedKeyStore,
    pub live: &'static LiveMesh,
    pub log: HostLog,
}

/// What the app supplied, shared by every part of the host.
pub(crate) struct Ports {
    pub(crate) names: HostNames,
    pub(crate) root: PathBuf,
    pub(crate) phone: Arc<Phone>,
    pub(crate) journal: Option<Arc<Journal>>,
    pub(crate) app: Arc<dyn DeviceApp>,
    pub(crate) work: Arc<dyn PeerWork>,
    pub(crate) owner: Arc<dyn OwnerServices>,
    pub(crate) share: &'static dyn SharePort,
    pub(crate) mail: &'static dyn MailPort,
    pub(crate) open_keys: fn(&Path, &[u8; 32]) -> SealedKeyStore,
    pub(crate) live: &'static LiveMesh,
}

impl Ports {
    /// Log an event and send it to the app.
    pub(crate) fn emit(&self, event: &str, payload: Value) {
        log::info(event, payload.clone());
        self.app.emit(event, payload);
    }

    pub(crate) fn say(&self, words: Say<'_>) -> String {
        self.app.say(words)
    }

    pub(crate) fn registry_path(&self) -> PathBuf {
        self.root.join("registry.json")
    }
}
