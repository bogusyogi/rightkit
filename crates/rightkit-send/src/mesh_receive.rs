//! Receiving over the device link: the accept card, small items, and file sinks. A card that is
//! accepted is checked against trust and pairing again before anything is taken.

use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::Instant;

use rightkit_device_link_core::pair_session::joiner_platform_word;
use serde_json::{Value, json};

use crate::headless::HeadlessEnd;
use crate::inbound::{InboundSession, LegacySenders, Receipts, Sessions};
use crate::intake::{
    self, Announce, BeginRefusal, Begun, FileHost, FileSink, OfferedFile, Screened, SinkRefusal,
    SmallHost,
};
use crate::manifest_store::ManifestStore;
use crate::mesh::{AgentTag, Mesh, MeshDevice, MeshHost, MeshOffer, MeshSink, SmallVerdict, Words};
use crate::mesh_phone::is_phone;
use crate::mesh_table::Transfer;
use crate::proto::{random_hex, sanitize_relative};
use crate::transport::ManifestEntry;
use crate::{Incoming, IncomingFile, TrustState, lock, now_ms};
pub(crate) struct Card {
    pub(crate) incoming: Incoming,
    pub(crate) decision: Option<bool>,
}
type Session = InboundSession<Option<AgentTag>>;

pub enum MeshBegin {
    Sink(Box<dyn MeshSink>),
    AlreadyCommitted,
}

/// The platform as a log line names it.
fn platform_code(platform: &str) -> &'static str {
    match joiner_platform_word(platform) {
        "" if platform == "android" => "android",
        "" => "other",
        word => word,
    }
}

impl<H: MeshHost> Mesh<H> {
    pub(crate) fn sink_words(&self, refusal: SinkRefusal) -> String {
        self.say(Words::Sink(refusal))
    }

    pub(crate) fn decide(
        &'static self,
        from: &MeshDevice,
        count: usize,
        bytes: u64,
        names: &[(String, u64)],
        is_message: bool,
    ) -> Option<bool> {
        match self.trust_of(&from.device_id) {
            TrustState::Deny => return Some(false),
            TrustState::Allow => return Some(true),
            TrustState::Ask => {}
        }
        let id = random_hex(8);
        let incoming = Incoming {
            id: id.clone(),
            from: from
                .name
                .chars()
                .filter(|c| !c.is_control())
                .take(80)
                .collect(),
            device_model: Some(from.platform.clone()),
            fingerprint: from.device_id.clone(),
            ip: String::new(),
            file_count: count,
            total_bytes: bytes,
            is_message,
            preview: None,
            files: if is_message {
                Vec::new()
            } else {
                names
                    .iter()
                    .take(8)
                    .map(|(n, size)| IncomingFile {
                        name: sanitize_relative(n).join("/"),
                        size: *size,
                    })
                    .collect()
            },
            verified: true,
        };
        lock(&self.cards).push(Card {
            incoming: incoming.clone(),
            decision: None,
        });
        self.host.lan().mesh_changed(
            self.rules.events.incoming,
            serde_json::to_value(&incoming).unwrap_or(Value::Null),
        );
        let shown = Instant::now();
        self.host.log(
            false,
            "share.card",
            json!({ "peer": from.device_id, "phase": "shown", "message": is_message }),
        );
        let answer = {
            let mut cards = lock(&self.cards);
            let deadline = Instant::now() + self.rules.answer_wait;
            loop {
                if let Some(card) = cards.iter().find(|c| c.incoming.id == id)
                    && card.decision.is_some()
                {
                    break card.decision;
                }
                let left = deadline.saturating_duration_since(Instant::now());
                if left.is_zero() {
                    break None;
                }
                cards = self
                    .card_wake
                    .wait_timeout(cards, left)
                    .unwrap_or_else(|e| e.into_inner())
                    .0;
            }
        };
        lock(&self.cards).retain(|c| c.incoming.id != id);
        self.host.log(
            false,
            "share.card",
            json!({
                "peer": from.device_id,
                "phase": "ended",
                "outcome": match answer {
                    Some(true) => "accepted",
                    Some(false) => "declined",
                    None => "timed_out",
                },
                "waited_ms": u64::try_from(shown.elapsed().as_millis()).unwrap_or(u64::MAX),
                "message": is_message,
            }),
        );
        self.host
            .lan()
            .mesh_changed(self.rules.events.incoming_resolved, json!(id));
        answer.map(|a| {
            a && self.trust_of(&from.device_id) != TrustState::Deny
                && self.device(&from.device_id).is_some()
        })
    }

    pub fn respond(&'static self, id: &str, accept: bool, always: bool) -> bool {
        let device_id = {
            let mut cards = lock(&self.cards);
            let Some(card) = cards
                .iter_mut()
                .find(|c| c.incoming.id == id && c.decision.is_none())
            else {
                return false;
            };
            card.decision = Some(accept);
            card.incoming.fingerprint.clone()
        };
        if accept
            && always
            && let Err(error) = self.set_trust_checked(&device_id, TrustState::Allow)
        {
            self.host.failed("share.trust_save_failed", error);
        }
        self.card_wake.notify_all();
        true
    }

    pub(crate) fn receipts(&'static self) -> Receipts {
        Receipts::new(
            self.host.state_dir().join(self.rules.receipts_dir),
            self.rules.receipt_life,
        )
    }

    pub fn receive_small(&'static self, from: &MeshDevice, plaintext: &[u8]) -> SmallVerdict {
        let started = Instant::now();
        let verdict = self.receive_small_inner(from, plaintext);
        let kind = serde_json::from_slice::<Value>(plaintext)
            .ok()
            .and_then(|v| v.get("t").and_then(Value::as_str).map(str::to_string))
            .map(|t| match t.as_str() {
                "text" => "text",
                "batch" => "batch",
                "manifest" => "manifest",
                "share_identity" => "identity",
                _ => "other",
            })
            .unwrap_or("unreadable");
        let (code, reason) = match &verdict {
            SmallVerdict::Handled => ("handled", None),
            SmallVerdict::Dropped(reason) => ("dropped", Some(*reason)),
            SmallVerdict::Held => ("held", None),
            SmallVerdict::Headless(kind, reason) => (kind.code(), Some(*reason)),
            SmallVerdict::Unsupported => ("unsupported", None),
        };
        let fields = json!({
            "peer": from.device_id,
            "platform": platform_code(&from.platform),
            "kind": kind,
            "bytes": plaintext.len(),
            "verdict": code,
            "reason": reason,
            "ms": u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX),
        });
        if verdict == SmallVerdict::Handled {
            self.host.log(false, "share.small.received", fields);
        } else {
            self.host.log(true, "share.small.received", fields);
        }
        verdict
    }

    pub(crate) fn note_legacy_sender(&'static self, from: &MeshDevice) {
        if self.legacy_senders.note(&from.device_id) {
            self.host.log(
                true,
                "share.legacy_sender",
                json!({ "peer": from.device_id }),
            );
        }
    }

    pub(crate) fn receive_small_inner(
        &'static self,
        from: &MeshDevice,
        plaintext: &[u8],
    ) -> SmallVerdict {
        if let Some(sent) = crate::mesh_identity::read_item(plaintext) {
            return self.take_share_fingerprint(from, sent);
        }
        let inbox = SmallInbox { mesh: self, from };
        match intake::receive_small(&inbox, &from.device_id, is_phone(&from.platform), plaintext) {
            Screened::Handled => SmallVerdict::Handled,
            Screened::Dropped(reason) => SmallVerdict::Dropped(reason),
            Screened::Held => SmallVerdict::Held,
            Screened::Ended((kind, reason)) => SmallVerdict::Headless(kind, reason),
            Screened::Unsupported => SmallVerdict::Unsupported,
        }
    }

    pub fn abandon(&'static self, device_id: &str, batch: &str) {
        let transfer = self.table().sessions(|s| match s.get(batch) {
            Some(x) if x.peer == device_id => s.remove(batch).map(|x| x.transfer_id),
            _ => None,
        });
        if let Some(id) = transfer {
            self.table()
                .end(&id, "failed", Some(self.say(Words::SenderStopped)));
        }
    }

    pub fn receive_begin(
        &'static self,
        from: &MeshDevice,
        offer: &MeshOffer,
    ) -> Result<MeshBegin, BeginRefusal> {
        let offered = OfferedFile {
            id: &offer.id,
            name: &offer.name,
            size: offer.size,
        };
        match intake::begin(Arc::new(Files(self)), &from.device_id, offered)? {
            Begun::Sink(sink) => Ok(MeshBegin::Sink(sink)),
            Begun::AlreadyCommitted => Ok(MeshBegin::AlreadyCommitted),
        }
    }
}
struct SmallInbox<'a, H: MeshHost> {
    mesh: &'static Mesh<H>,
    from: &'a MeshDevice,
}

impl<H: MeshHost> SmallHost<AgentTag> for SmallInbox<'_, H> {
    type End = HeadlessEnd;

    fn enabled(&self) -> bool {
        self.mesh.enabled()
    }

    fn seen(&self, id: &str) -> bool {
        self.mesh.table().has_seen(id)
    }

    fn decide(
        &self,
        count: usize,
        bytes: u64,
        names: &[(String, u64)],
        is_message: bool,
        tagged: bool,
    ) -> Result<Option<bool>, HeadlessEnd> {
        self.mesh
            .decide_here(self.from, count, bytes, names, is_message, tagged)
    }

    fn take_text(&self, id: &str, text: String, clipboard: bool) -> Result<(), HeadlessEnd> {
        self.mesh.save_inbox_text(&text)?;
        self.mesh.table().remember(id);
        let allow = self.mesh.trust_of(&self.from.device_id) == TrustState::Allow;
        let mut transfer = Transfer::new(
            "receive",
            &self.from.name,
            &self.from.device_id,
            1,
            text.len() as u64,
            clipboard && allow,
        );
        transfer.message = Some(text);
        transfer.done_bytes = transfer.total_bytes;
        transfer.files_done = 1;
        let transfer_id = transfer.id.clone();
        self.mesh.table().add(transfer);
        self.mesh.table().end(&transfer_id, "done", None);
        Ok(())
    }

    fn manifests(&self) -> &Mutex<ManifestStore<String>> {
        &self.mesh.manifests
    }

    fn legacy(&self) -> &LegacySenders {
        &self.mesh.legacy_senders
    }

    fn note_legacy(&self) {
        self.mesh.note_legacy_sender(self.from);
    }

    fn check_tag(
        &self,
        tag: &AgentTag,
        count: usize,
        bytes: u64,
        manifest: Option<&[ManifestEntry]>,
    ) -> Result<(), &'static str> {
        self.mesh
            .agent_check(self.from, tag, count, bytes, manifest)
    }

    fn auto_eligible(&self) -> bool {
        self.mesh.agent_auto_eligible(self.from)
    }

    fn auto_take(&self, bytes: u64) -> Result<(), &'static str> {
        if self.mesh.agent_disk_ok(bytes) {
            self.mesh.agent_quota_take(bytes)
        } else {
            Err("agent_disk_reserve")
        }
    }

    fn auto_accepted(&self, count: usize, bytes: u64) {
        self.mesh.agent_accepted(self.from, count, bytes);
    }

    fn tag_refused(&self, reason: &'static str, auto: bool) {
        self.mesh.agent_refused(self.from, reason, auto);
    }

    fn tag_dir(&self, tag: &AgentTag, bytes: u64) -> Result<PathBuf, &'static str> {
        self.mesh.agent_accept_dir(tag, bytes)
    }

    fn open(&self, id: String, announce: Announce<AgentTag>) {
        let allow = self.mesh.trust_of(&self.from.device_id) == TrustState::Allow;
        let clipboard = announce.clipboard && allow && announce.tagged.is_none();
        let transfer = Transfer::new(
            "receive",
            &self.from.name,
            &self.from.device_id,
            announce.count,
            announce.bytes,
            clipboard,
        );
        let transfer_id = transfer.id.clone();
        self.mesh.table().add(transfer);
        self.mesh.table().sessions(|s| {
            s.insert(
                id,
                Session {
                    peer: self.from.device_id.clone(),
                    transfer_id,
                    remaining: announce.count,
                    bytes_left: announce.bytes,
                    save_dir: match &announce.tagged {
                        Some((_, dir)) => dir.clone(),
                        None => self.mesh.plain_save_dir(),
                    },
                    saved: Vec::new(),
                    born: Instant::now(),
                    started: false,
                    manifest: announce.manifest,
                    meta: announce.tagged.map(|(tag, _)| tag),
                },
            )
        });
    }
}

struct Files<H: MeshHost>(&'static Mesh<H>);

impl<H: MeshHost> MeshSink for FileSink<Files<H>> {
    fn saved_path(&self) -> Option<String> {
        Some(self.path().to_string_lossy().into_owned())
    }

    fn write(&mut self, chunk: &[u8]) -> Result<(), String> {
        let words = self.host();
        FileSink::write(self, chunk).map_err(|r| words.0.sink_words(r))
    }

    fn finish(self: Box<Self>) -> Result<(), String> {
        let words = self.host();
        FileSink::finish(*self)
            .map(|_| ())
            .map_err(|r| words.0.sink_words(r))
    }

    fn finish_receipt(self: Box<Self>) -> Result<bool, String> {
        let words = self.host();
        FileSink::finish(*self).map_err(|r| words.0.sink_words(r))
    }

    fn finish_at(self: Box<Self>) -> Result<String, String> {
        let words = self.host();
        FileSink::finish_at(*self)
            .map(|(_, path)| path.to_string_lossy().into_owned())
            .map_err(|r| words.0.sink_words(r))
    }

    fn abort(self: Box<Self>) {
        FileSink::abort(*self);
    }
}

impl<H: MeshHost> FileHost for Files<H> {
    type Meta = Option<AgentTag>;

    fn enabled(&self) -> bool {
        self.0.enabled()
    }

    fn blocked(&self, device_id: &str) -> bool {
        self.0.trust_of(device_id) == TrustState::Deny
    }

    fn paired(&self, device_id: &str) -> bool {
        self.0.device(device_id).is_some()
    }

    fn sessions<R>(&self, f: impl FnOnce(&mut Sessions<Option<AgentTag>>) -> R) -> R {
        self.0.table().sessions(f)
    }

    fn receipts(&self) -> Receipts {
        self.0.receipts()
    }

    fn cancelled(&self, batch: &str) -> bool {
        self.0.table().is_cancelled(batch)
    }

    fn now_ms(&self) -> u64 {
        now_ms()
    }

    fn shared_folder(&self, file: &std::path::Path) -> bool {
        self.0.in_shared_inbox(file)
    }

    fn discard(&self, file: &std::path::Path) {
        self.0
            .host
            .removed("remove_file", std::fs::remove_file(file));
    }

    fn progress(&self, transfer: &str, delta: u64, name: String) {
        self.0.table().update(transfer, |t| {
            t.done_bytes += delta;
            t.current = Some(name);
        });
    }

    fn repeated(&self, transfer: &str, size: u64, folder: Option<String>, saved: &[String]) {
        self.0.table().update(transfer, |t| {
            t.files_done += 1;
            t.done_bytes += size;
            t.saved_to = folder;
            t.saved_files = saved.to_vec();
        });
    }

    fn stored(&self, transfer: &str, folder: Option<String>, saved: &[String]) {
        self.0.table().update(transfer, |t| {
            t.files_done += 1;
            t.saved_to = folder;
            t.saved_files = saved.to_vec();
        });
    }

    fn completed(
        &self,
        transfer: &str,
        meta: Option<&Option<AgentTag>>,
        device_id: &str,
        saved: &[String],
    ) {
        if let Some(Some(tag)) = meta {
            self.0.agent_batch_done(tag, device_id, saved);
        }
        self.0.table().end(transfer, "done", None);
    }

    fn stopped(&self, transfer: &str) {
        self.0.table().end(
            transfer,
            "failed",
            Some(self.0.say(Words::StoppedBeforeFile)),
        );
    }

    fn removed(&self, transfer: &str) {
        self.0.table().end(
            transfer,
            "cancelled",
            Some(self.0.say(Words::DeviceRemoved)),
        );
    }

    fn saved_shared(&self, device_id: &str, size: u64) {
        self.0.host.log(
            false,
            "share.inbox.saved",
            json!({ "peer": device_id, "bytes": size }),
        );
    }

    fn receipt_failed(&self, batch: &str, attempt: &str) {
        self.0.host.log(
            true,
            "share.receipt_failed",
            json!({"batch": batch, "attempt": attempt, "error": "io"}),
        );
    }
}
