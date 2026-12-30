//! Where the device link meets sharing and the mailbox: what a paired device sends here, what
//! sharing sends over the link, and the only place where a sharing refusal becomes a code and words.

use std::fmt;
use std::io::{self, Read};
use std::net::{IpAddr, SocketAddr};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::AtomicBool;

use rightkit_mesh::devicelink::phone_outbox::Settled;
use rightkit_mesh::devicelink::phone_service::{Caller, Inbox, PhoneError, Sink};
use rightkit_mesh::devicelink::policy;
use rightkit_mesh::devicelink::{MemberRole, RegistryStore};
use rightkit_mesh::mail_route::{Mail, MailItem, MailNames, MailSlot};
use rightkit_mesh::pump::{BulkFailure, PumpEnd, send_blocking};
use rightkit_mesh::queue::Taken;
use rightkit_mesh::small_item::{self, NoVerdict, SendPlan, SmallHost};
use rightkit_mesh::{
    Begin, BlockingStream, BulkReceiver, BulkSink, Delivery, KeyStore, Kind, MeshError, Offer,
    PathLabel, PeerHello, PeerInfo, PeerTrust, Refusal, RefusalCode, RegistryTrust, StreamService,
    SyncMesh,
};
use rightkit_send::TrustState;
use rightkit_send::headless::HeadlessKind;
use rightkit_send::intake::BeginRefusal;
use rightkit_send::mesh::{
    LinkSendFailure, Mesh, MeshBegin, MeshDelivery, MeshDevice, MeshHost, MeshKind, MeshLink,
    MeshOffer, MeshSink, SmallVerdict,
};
use rightkit_send::peer_gate::PeerHello as PeerHelloView;
use rightkit_send::transport::{FileDelivery, SmallFailure};
use serde_json::json;

use crate::consts::{MESH_CALL_WAIT, MESH_DIAL_WAIT, PATH_FRESH_MS, SMALL_ANSWER_WAIT, SMALL_MAX};
use crate::log;
use crate::ports::{DeviceApp, MailPort, MailRun, Ports, Say, SharePort};
use crate::util::{audit, now_ms, short};

pub(crate) fn mesh_device(info: &PeerInfo) -> MeshDevice {
    MeshDevice {
        device_id: info.device_id.clone(),
        name: info
            .display_name
            .as_deref()
            .map(str::trim)
            .filter(|n| !n.is_empty())
            .unwrap_or(&info.device_id)
            .to_string(),
        platform: info.platform.clone(),
    }
}

/// Hand a small item to sharing and give the verdict byte its sender reads.
pub(crate) fn take_small(p: &Ports, from: &PeerInfo, body: &[u8]) -> u8 {
    match p.share.receive_small(&mesh_device(from), body) {
        SmallVerdict::Handled => small_item::HANDLED,
        SmallVerdict::Dropped(_) => small_item::DROPPED,
        SmallVerdict::Held => small_item::HELD,
        SmallVerdict::Headless(kind, _) => match kind {
            HeadlessKind::NoScreen => small_item::NO_SCREEN,
            HeadlessKind::NoInbox => small_item::NO_INBOX,
            HeadlessKind::NoSpace => small_item::NO_SPACE,
            HeadlessKind::QuotaFull => small_item::QUOTA_FULL,
        },
        SmallVerdict::Unsupported => small_item::UNSUPPORTED,
    }
}

/// What a verdict byte from the other side means; `None` for a byte nobody knows.
pub(crate) fn small_answer(p: &Ports, verdict: u8) -> Option<Result<MeshDelivery, SmallFailure>> {
    Some(match verdict {
        small_item::HANDLED => Ok(MeshDelivery::Live),
        small_item::DROPPED => Err(SmallFailure::Declined),
        small_item::HELD => Err(SmallFailure::Held),
        small_item::NO_SCREEN => Err(SmallFailure::NoScreen {
            device_id: p.live.own_id(),
        }),
        small_item::NO_INBOX => Err(SmallFailure::NoInbox),
        small_item::NO_SPACE => Err(SmallFailure::NoSpace),
        small_item::QUOTA_FULL => Err(SmallFailure::QuotaFull),
        small_item::UNSUPPORTED => Err(SmallFailure::Unsupported),
        _ => return None,
    })
}

/// Where a phone's items land: sharing's own receive handling.
pub(crate) struct PhoneInbox {
    pub(crate) app: Arc<dyn DeviceApp>,
    pub(crate) share: &'static dyn SharePort,
}

impl PhoneInbox {
    fn device(from: &Caller) -> MeshDevice {
        MeshDevice {
            device_id: from.device_id.clone(),
            name: from.name.clone(),
            platform: from.platform.clone(),
        }
    }

    fn gate(&self, from: &Caller) -> Result<(), PhoneError> {
        if !self.share.enabled() {
            return Err(PhoneError::new("send_off", self.app.say(Say::PhoneSendOff)));
        }
        if self.share.denied(&from.device_id) {
            return Err(PhoneError::new(
                "denied",
                "this computer does not accept items from this phone",
            ));
        }
        Ok(())
    }

    fn verdict(&self, v: SmallVerdict) -> Result<(), PhoneError> {
        match v {
            SmallVerdict::Handled => Ok(()),
            SmallVerdict::Dropped("owner_or_trust_declined") => Err(PhoneError::new(
                "declined",
                "the owner declined this on the computer",
            )),
            SmallVerdict::Dropped(_) => Err(PhoneError::new(
                "malformed",
                "the computer could not accept this item as sent",
            )),
            SmallVerdict::Unsupported => Err(PhoneError::new(
                "unsupported",
                self.app.say(Say::PhoneItemUnsupported),
            )),
            SmallVerdict::Headless(kind, _) => Err(match kind {
                HeadlessKind::NoScreen => PhoneError::new(
                    "no_screen",
                    "the computer has no screen to approve this on: its owner sets this phone's Send to Allow there",
                ),
                HeadlessKind::NoInbox => PhoneError::new(
                    "no_inbox",
                    "the computer has no folder set up for received files: its owner sets that up there",
                ),
                HeadlessKind::NoSpace => PhoneError::new(
                    "no_space",
                    "the computer does not have enough free space to take this",
                ),
                HeadlessKind::QuotaFull => PhoneError::new(
                    "quota_full",
                    "the computer has reached its hourly limit for taking items without asking: try again later",
                ),
            }),
            SmallVerdict::Held => Err(PhoneError::retry(
                "ask_timeout",
                self.app.say(Say::PhoneAskTimeout),
            )),
        }
    }
}

impl Inbox for PhoneInbox {
    fn text(&self, from: &Caller, id: &str, text: &str) -> Result<(), PhoneError> {
        self.gate(from)?;
        let body = json!({ "t": "text", "id": id, "text": text, "clipboard": true });
        self.verdict(
            self.share
                .receive_small(&Self::device(from), body.to_string().as_bytes()),
        )
    }

    fn begin(
        &self,
        from: &Caller,
        count: usize,
        total: u64,
        preview: &[String],
    ) -> Result<String, PhoneError> {
        self.gate(from)?;
        let batch = format!("b{}", rightkit_send::proto::random_hex(8));
        let body = json!({
            "t": "batch", "id": batch, "count": count, "bytes": total, "names": preview,
            "clipboard": false,
        });
        self.verdict(
            self.share
                .receive_small(&Self::device(from), body.to_string().as_bytes()),
        )?;
        Ok(batch)
    }

    fn open(
        &self,
        from: &Caller,
        batch: &str,
        rel: &str,
        size: u64,
    ) -> Result<Box<dyn Sink>, PhoneError> {
        let offer = MeshOffer {
            id: rightkit_send::proto::random_hex(16),
            kind: MeshKind::File,
            name: format!("{batch}/{rel}"),
            size,
            mime: None,
        };
        match self
            .share
            .receive_begin(&Self::device(from), &offer)
            .map_err(|why| PhoneError::new("refused", self.app.say(Say::SendRefused(&why))))?
        {
            MeshBegin::Sink(sink) => Ok(Box::new(PhoneFile(sink))),
            MeshBegin::AlreadyCommitted => Err(PhoneError::new("refused", "already received")),
        }
    }

    fn abandon(&self, device_id: &str, batch: &str) {
        self.share.abandon(device_id, batch);
    }
}

struct PhoneFile(Box<dyn MeshSink>);

fn sink_error(why: String) -> PhoneError {
    if why == "Cancelled" {
        PhoneError::new(
            "cancelled",
            "the owner cancelled this transfer on the computer",
        )
    } else {
        PhoneError::new("write_failed", why)
    }
}

impl Sink for PhoneFile {
    fn write(&mut self, chunk: &[u8]) -> Result<(), PhoneError> {
        self.0.write(chunk).map_err(sink_error)
    }

    fn finish(self: Box<Self>) -> Result<String, PhoneError> {
        self.0.finish_at().map_err(sink_error)
    }

    fn abort(self: Box<Self>) {
        self.0.abort();
    }
}

/// Small items from paired devices over their own streams.
pub(crate) struct SmallService {
    pub(crate) trust: Arc<RegistryTrust>,
    pub(crate) store: RegistryStore,
    pub(crate) p: Arc<Ports>,
}

struct SmallFrom<'a> {
    info: PeerInfo,
    store: &'a RegistryStore,
    p: &'a Ports,
}

impl SmallHost for SmallFrom<'_> {
    fn take(&self, body: &[u8]) -> u8 {
        let verdict = take_small(self.p, &self.info, body);
        if self.info.guest && verdict == small_item::HANDLED {
            self.store.note_guest_seen(&self.info.device_id);
        }
        verdict
    }

    fn frame_failed(&self, outcome: &str, detail: Option<String>) {
        log::warn(
            "share.small.frame",
            json!({ "peer": self.info.device_id, "outcome": outcome, "detail": detail }),
        );
    }

    fn peer_gone(&self, written: io::Result<()>) {
        log::peer_gone(written);
    }
}

/// A peer that is turned away before anything it sent is read.
fn refuse_small(outcome: &str, reason: &str) {
    log::warn("share.small.frame", json!({ "outcome": outcome }));
    audit(
        "link.peer_refused",
        json!({ "door": "send_small", "reason": reason }),
    );
}

impl StreamService for SmallService {
    fn serve(&self, peer: [u8; 32], mut stream: BlockingStream) {
        let info = match self.trust.peer(&peer) {
            Ok(Some(info)) => info,
            Ok(None) => return refuse_small("unknown_peer", "not_paired"),
            Err(error) => {
                log::step_failed("device.link.peer_lookup", error);
                return refuse_small("state_unavailable", "state_unavailable");
            }
        };
        let from = SmallFrom {
            info,
            store: &self.store,
            p: &self.p,
        };
        small_item::serve(&from, &mut stream, SMALL_MAX, MESH_CALL_WAIT);
    }
}

/// Files from paired devices on the bulk protocol.
pub(crate) struct ShareBulk {
    pub(crate) p: Arc<Ports>,
}

impl fmt::Debug for ShareBulk {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("ShareBulk")
    }
}

struct ShareSink(Box<dyn MeshSink>);

impl BulkSink for ShareSink {
    fn write(&mut self, chunk: &[u8]) -> Result<(), MeshError> {
        self.0.write(chunk).map_err(MeshError::Store)
    }

    fn finish(self: Box<Self>) -> Result<(), MeshError> {
        self.0.finish().map_err(MeshError::Store)
    }

    fn finish_with_receipt(self: Box<Self>) -> Result<bool, MeshError> {
        self.0.finish_receipt().map_err(MeshError::Store)
    }

    fn abort(self: Box<Self>) {
        self.0.abort();
    }
}

fn refusal_code(refusal: &BeginRefusal) -> &'static str {
    match refusal {
        BeginRefusal::Off => "send_off",
        BeginRefusal::Blocked => "blocked",
        BeginRefusal::NotPaired => "not_paired",
        BeginRefusal::NotASend => "not_send_transfer",
        BeginRefusal::Name(_) => "other",
        BeginRefusal::NotAccepted => "not_accepted",
        BeginRefusal::Save(_) => "save_failed",
    }
}

impl BulkReceiver for ShareBulk {
    fn begin(&self, from: &PeerInfo, offer: &Offer) -> Result<Box<dyn BulkSink>, Refusal> {
        match self.begin_typed(from, offer)? {
            Begin::Sink(sink) => Ok(sink),
            Begin::AlreadyCommitted => Err(Refusal {
                code: RefusalCode::Declined,
                message: "This file was already received.".to_string(),
            }),
        }
    }

    fn begin_typed(&self, from: &PeerInfo, offer: &Offer) -> Result<Begin, Refusal> {
        let store = RegistryStore::new(self.p.registry_path());
        if crate::doors::turned_away(
            &store,
            &rightkit_fs::digest::hex(&from.endpoint),
            crate::doors::Door::Files,
        ) {
            return Err(Refusal {
                code: RefusalCode::Declined,
                message: "A computer of your account's list may only chat.".to_string(),
            });
        }
        let kind = match offer.kind {
            Kind::ClipboardImage => MeshKind::ClipboardImage,
            _ => MeshKind::File,
        };
        let offer = MeshOffer {
            id: offer.id.clone(),
            kind,
            name: offer.name.clone(),
            size: offer.size,
            mime: offer.mime.clone(),
        };
        match self.p.share.receive_begin(&mesh_device(from), &offer) {
            Ok(MeshBegin::Sink(sink)) => {
                Ok(Begin::Sink(Box::new(ShareSink(sink)) as Box<dyn BulkSink>))
            }
            Ok(MeshBegin::AlreadyCommitted) => Ok(Begin::AlreadyCommitted),
            Err(why) => {
                let reason = refusal_code(&why);
                log::warn(
                    "share.bulk.refused",
                    json!({ "peer": from.device_id, "size": offer.size, "reason": reason }),
                );
                audit(
                    "send.refused",
                    json!({
                        "door": "bulk",
                        "device": short(&from.device_id),
                        "reason": reason,
                    }),
                );
                Err(Refusal {
                    code: RefusalCode::Declined,
                    message: self.p.say(Say::SendRefused(&why)),
                })
            }
        }
    }
}

/// What sharing sends over the device link.
pub(crate) struct HostLink {
    pub(crate) trust: Arc<RegistryTrust>,
    pub(crate) p: Arc<Ports>,
}

impl HostLink {
    fn key_of(&self, device_id: &str) -> Result<[u8; 32], String> {
        match self.trust.peer_by_device(device_id) {
            Ok(Some(peer)) => Ok(peer.endpoint),
            Ok(None) => Err("That device is no longer paired.".to_string()),
            Err(error) => {
                log::step_failed("device.link.peer_lookup", error);
                Err(self.p.say(Say::ListUnreadable))
            }
        }
    }
}

fn refusal_words(refusal: &Refusal) -> String {
    match refusal.code {
        RefusalCode::DirectRequired => "That needs a direct connection to the other computer.",
        RefusalCode::RelayBudgetSpent => {
            "The device link's relay allowance for this month is used up."
        }
        RefusalCode::TooLarge => "That is too large to send this way; send it as a file.",
        RefusalCode::Declined => "The other computer didn't accept it.",
    }
    .to_string()
}

fn unreachable_text(error: &MeshError) -> String {
    match error {
        MeshError::Refused(refusal) => refusal_words(refusal),
        MeshError::NotPaired => "That device is no longer paired.".to_string(),
        _ => rightkit_send::transport::UNREACHABLE.to_string(),
    }
}

fn small_failure_of(error: &MeshError) -> SmallFailure {
    match error {
        MeshError::Refused(_) | MeshError::NotPaired => SmallFailure::Local {
            detail: unreachable_text(error),
        },
        _ => SmallFailure::Unreachable {
            detail: unreachable_text(error),
        },
    }
}

fn hello_view(hello: PeerHello) -> PeerHelloView {
    match hello {
        PeerHello::Known { build, caps } => PeerHelloView::Known { build, caps },
        PeerHello::Legacy => PeerHelloView::Legacy,
        PeerHello::Unknown => PeerHelloView::Unknown,
    }
}

impl MeshLink for HostLink {
    fn devices(&self) -> Vec<MeshDevice> {
        match self.trust.members() {
            Ok(members) => members.iter().map(mesh_device).collect(),
            Err(error) => {
                log::step_failed("device.link.peer_lookup", error);
                Vec::new()
            }
        }
    }

    fn path_of(&self, device_id: &str) -> Option<&'static str> {
        let key = self.key_of(device_id).ok()?;
        self.p
            .live
            .mesh()?
            .peer_path(&key)
            .filter(|p| p.live || now_ms().saturating_sub(p.seen_ms) < PATH_FRESH_MS)
            .map(|p| p.label.as_str())
    }

    fn peer_lan_ip(&self, device_id: &str) -> Option<IpAddr> {
        let key = self.key_of(device_id).ok()?;
        let path = self.p.live.mesh()?.peer_path(&key)?;
        let observed = now_ms().saturating_sub(path.seen_ms) <= 15_000;
        (path.live && observed && path.label == PathLabel::Nearby)
            .then(|| path.remote.parse::<SocketAddr>().ok())
            .flatten()
            .map(|addr| addr.ip())
    }

    fn peer_hello(&self, device_id: &str) -> PeerHelloView {
        let Ok(key) = self.key_of(device_id) else {
            return PeerHelloView::Unknown;
        };
        let Some(mesh) = self.p.live.mesh() else {
            return PeerHelloView::Unknown;
        };
        hello_view(mesh.peer_hello(&key))
    }

    fn peer_hello_now(&self, device_id: &str) -> PeerHelloView {
        let Ok(key) = self.key_of(device_id) else {
            return PeerHelloView::Unknown;
        };
        let Some(mesh) = self.p.live.mesh() else {
            return PeerHelloView::Unknown;
        };
        hello_view(mesh.peer_hello_now(&key))
    }

    fn pairing_id(&self, device_id: &str) -> Option<String> {
        RegistryStore::new(self.p.registry_path())
            .load()
            .ok()?
            .devices
            .into_iter()
            .find(|d| d.is_active() && d.device.device_id == device_id)
            .map(|d| d.pairing_id)
    }

    fn own_computer(&self, device_id: &str) -> bool {
        let Ok(registry) = RegistryStore::new(self.p.registry_path()).load() else {
            return false;
        };
        registry
            .devices
            .iter()
            .find(|d| d.is_active() && d.device.device_id == device_id)
            .is_some_and(|record| {
                policy::is_own_computer(record)
                    && record.member_role() == MemberRole::Computer
                    && policy::authorize(record, now_ms()) == Ok("owner")
            })
    }

    fn send_file(
        &self,
        device_id: &str,
        offer: &MeshOffer,
        data: &mut (dyn Read + Send),
        progress: &(dyn Fn(u64) + Sync),
        cancel: &AtomicBool,
    ) -> Result<FileDelivery, LinkSendFailure> {
        let key = self.key_of(device_id).map_err(LinkSendFailure::Failed)?;
        let mesh =
            self.p.live.mesh().ok_or_else(|| {
                LinkSendFailure::Failed("The device link isn't running.".to_string())
            })?;
        let wire = Offer {
            id: offer.id.clone(),
            kind: match offer.kind {
                MeshKind::File => Kind::File,
                MeshKind::ClipboardImage => Kind::ClipboardImage,
            },
            name: offer.name.clone(),
            size: offer.size,
            mime: offer.mime.clone(),
        };
        match send_blocking(&mesh, &key, wire, data, progress, cancel) {
            Ok(Delivery::Saved) => Ok(FileDelivery::Saved),
            Ok(Delivery::AlreadyCommitted) => Ok(FileDelivery::AlreadyCommitted),
            Ok(Delivery::SavedNoReceipt) => Ok(FileDelivery::SavedNoReceipt),
            Err(BulkFailure { error, pump }) => match error {
                MeshError::Cancelled => Err(LinkSendFailure::Cancelled),
                MeshError::Refused(refusal) => {
                    Err(LinkSendFailure::Failed(refusal_words(&refusal)))
                }
                MeshError::NotPaired => Err(LinkSendFailure::Failed(
                    "That device is no longer paired.".to_string(),
                )),
                error => {
                    let pump_end = match &pump {
                        Ok(()) => "done",
                        Err(PumpEnd::Cancelled) => "cancelled",
                        Err(PumpEnd::Local(_)) => "local",
                        Err(PumpEnd::Pipe) => "pipe",
                    };
                    log::warn(
                        "share.bulk.lost",
                        json!({ "peer": device_id, "error": error.code(), "pump": pump_end }),
                    );
                    match pump {
                        Err(PumpEnd::Local(message)) => Err(LinkSendFailure::Failed(message)),
                        Err(PumpEnd::Cancelled) => Err(LinkSendFailure::Cancelled),
                        _ => Err(LinkSendFailure::Lost),
                    }
                }
            },
        }
    }

    fn send_small(
        &self,
        device_id: &str,
        bytes: &[u8],
        live_only: bool,
    ) -> Result<MeshDelivery, SmallFailure> {
        if bytes.is_empty() || bytes.len() > SMALL_MAX {
            return Err(SmallFailure::Local {
                detail: "That is too large to send this way.".to_string(),
            });
        }
        let key = self
            .key_of(device_id)
            .map_err(|detail| SmallFailure::Local { detail })?;
        let mesh = self
            .p
            .live
            .mesh()
            .ok_or_else(|| SmallFailure::Unreachable {
                detail: "The device link isn't running.".to_string(),
            })?;
        let sent = small_item::send(
            &mesh,
            &key,
            bytes,
            &SendPlan {
                alpn: self.p.names.alpn_small,
                max: SMALL_MAX,
                dial_wait: MESH_DIAL_WAIT,
                answer_wait: SMALL_ANSWER_WAIT,
            },
            |error, attempt, retry| {
                log::warn(
                    "share.small.dial_failed",
                    json!({
                        "peer": device_id,
                        "error": error.code(),
                        "live_only": live_only,
                        "attempt": attempt,
                        "retrying": retry,
                    }),
                );
            },
            |gap| {
                rightkit_wait::named("devicelink_host send_small pause").settle(gap);
            },
        );
        match sent {
            Ok(verdict) => small_answer(&self.p, verdict).unwrap_or_else(|| {
                log::warn(
                    "share.small.exchange_failed",
                    json!({ "peer": device_id, "step": "verdict_unknown", "detail": verdict }),
                );
                Err(SmallFailure::NoAnswer)
            }),
            Err(NoVerdict::Exchange(step, detail)) => {
                log::warn(
                    "share.small.exchange_failed",
                    json!({ "peer": device_id, "step": step, "detail": detail }),
                );
                Err(SmallFailure::NoAnswer)
            }
            Err(NoVerdict::NotReached(error)) => {
                let failure = small_failure_of(&error);
                if live_only || !matches!(failure, SmallFailure::Unreachable { .. }) {
                    return Err(failure);
                }
                let queued = self.p.mail.current().and_then(|mail| {
                    let body = serde_json::from_slice(bytes).ok()?;
                    mail.deposit(&key, &MailItem::Small { body }).ok()
                });
                queued
                    .map(|seq| MeshDelivery::Queued { seq })
                    .ok_or(failure)
            }
        }
    }
}

impl<H: MeshHost> SharePort for Mesh<H> {
    fn set_link(&'static self, link: Option<Arc<dyn MeshLink>>) {
        Mesh::set_link(self, link);
    }

    fn enabled(&'static self) -> bool {
        Mesh::enabled(self)
    }

    fn denied(&'static self, device: &str) -> bool {
        self.trust_of(device) == TrustState::Deny
    }

    fn device_removed(&'static self, device: &str) {
        Mesh::device_removed(self, device);
    }

    fn receive_small(&'static self, from: &MeshDevice, body: &[u8]) -> SmallVerdict {
        Mesh::receive_small(self, from, body)
    }

    fn receive_begin(
        &'static self,
        from: &MeshDevice,
        offer: &MeshOffer,
    ) -> Result<MeshBegin, BeginRefusal> {
        Mesh::receive_begin(self, from, offer)
    }

    fn abandon(&'static self, device: &str, batch: &str) {
        Mesh::abandon(self, device, batch);
    }

    fn mailbox_sweep(&'static self) {
        Mesh::mailbox_sweep(self);
    }

    fn mailbox_settled(
        &'static self,
        device: &str,
        seq: u64,
        answer: Result<MeshDelivery, SmallFailure>,
    ) {
        Mesh::mailbox_settled(self, device, seq, answer);
    }

    fn phone_item_settled(&'static self, item: &str, how: Settled) {
        Mesh::phone_item_settled(self, item, how);
    }

    fn headless_folder(&'static self) -> Option<PathBuf> {
        Mesh::headless_folder(self)
    }
}

impl<N: MailNames + 'static> MailPort for MailSlot<N> {
    fn start(
        &self,
        mesh: Arc<SyncMesh>,
        trust: Arc<dyn PeerTrust>,
        keys: Arc<dyn KeyStore>,
        root: &Path,
    ) {
        self.set(Some(Arc::new(Mail::new(mesh, trust, keys, root))));
    }

    fn stop(&self) {
        self.set(None);
    }

    fn current(&self) -> Option<Arc<dyn MailRun>> {
        MailSlot::current(self).map(|mail| mail as Arc<dyn MailRun>)
    }

    fn forget(&self, peer: &[u8; 32]) {
        MailSlot::forget(self, peer);
    }
}

impl<N: MailNames + 'static> MailRun for Mail<N> {
    fn deposit(&self, to: &[u8; 32], item: &MailItem) -> Result<u64, MeshError> {
        Mail::deposit(self, to, item)
    }

    fn deposit_unless(
        &self,
        to: &[u8; 32],
        item: &MailItem,
        done: &mut dyn FnMut() -> bool,
    ) -> Result<Option<u64>, MeshError> {
        Mail::deposit_unless(self, to, item, done)
    }

    fn woke(&self) {
        Mail::woke(self);
    }

    fn round(&self, handle: &dyn Fn(&PeerInfo, MailItem) -> Taken) -> bool {
        Mail::round(self, handle)
    }
}
