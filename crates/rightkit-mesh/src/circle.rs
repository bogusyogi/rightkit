//! The owner circle (D4): introductions and revoke-only third-party revocation.
//!
//! Pairing a new device with ANY member makes it a member of the owner's circle. That member
//! sends every other member an [`Introduction`], and sends the new device one for each member, so
//! nobody pairs N(N-1)/2 times. Rules, from Adrian's D4 answer (2026-10-17):
//!
//! * An introduction adds the device everywhere with NO grants. Grants stay a local, per-device
//!   choice made in the hub.
//! * A member may revoke a third device. Revocation only removes trust; the worst a stolen
//!   member can do is revoke the others, which forces a re-pair. It can never add trust or a
//!   grant.
//! * Messages travel over a live stream or through the sealed mailbox, so the sender is the
//!   paired device the channel authenticated. A message is refused when it is older than the
//!   mailbox TTL or issued in the future beyond clock skew.
//!
//! Revoke and wipe (Prana MSH-1, ruling C41) add, without changing the messages above: a revoke
//! record a computer that was off reads at its next start, a sealed wipe notice, the wipe
//! acknowledgement, the membership revision and the owner-only deadman policy. A household link
//! (two people's circles) is a separate record that carries share-grant views and nothing else.
//!
//! This module holds the messages, their checks and the fan-out plan. The registry change itself
//! is the [`PeerTrust`] implementation's, so the mesh keeps no second device list.

use serde::{Deserialize, Serialize};

use crate::error::MeshError;
use crate::identity::{IntroOutcome, PeerInfo, PeerTrust};
use crate::util::unhex;
use rightkit_fs::digest::hex;

/// A circle message older than this is ignored (the mailbox TTL).
pub const CIRCLE_MESSAGE_MAX_AGE_MS: u64 = 7 * 24 * 60 * 60 * 1000;
/// A circle message issued further in the future than this is refused.
pub const CIRCLE_CLOCK_SKEW_MS: u64 = 30_000;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Introduction {
    /// The introduced device's public key, 64 hex characters.
    pub endpoint: String,
    /// Its device-link id. The [`PeerTrust`] implementation checks that it derives from `endpoint`.
    pub device_id: String,
    pub platform: String,
    pub display_name: Option<String>,
    /// The device id of the member introducing it; must be the sender of this message.
    pub introduced_by: String,
    /// The pairing during which the circle grew, for the "added by" notice.
    pub pairing_id: String,
    pub issued_ms: u64,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum CircleMessage {
    Introduction(Introduction),
    /// "Stop trusting `target_device_id`". Removes trust only.
    Revoke {
        target_device_id: String,
        issued_ms: u64,
    },
}

/// What a circle message did on this device.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum CircleOutcome {
    Introduced(IntroOutcome),
    Revoked { target_device_id: String },
}

fn check_age(issued_ms: u64, now_ms: u64) -> Result<(), MeshError> {
    if issued_ms.saturating_add(CIRCLE_MESSAGE_MAX_AGE_MS) < now_ms {
        return Err(MeshError::Malformed("circle message expired"));
    }
    check_not_future(issued_ms, now_ms)
}

fn check_not_future(issued_ms: u64, now_ms: u64) -> Result<(), MeshError> {
    if issued_ms > now_ms.saturating_add(CIRCLE_CLOCK_SKEW_MS) {
        return Err(MeshError::Malformed("circle message from the future"));
    }
    Ok(())
}

/// Apply a circle message that arrived from the device with key `from_endpoint`.
pub fn handle_circle_message(
    trust: &dyn PeerTrust,
    from_endpoint: &[u8; 32],
    message: &CircleMessage,
    now_ms: u64,
) -> Result<CircleOutcome, MeshError> {
    // A cloud agent (Pulse #492) adds and removes no devices.
    let from = trust
        .peer(from_endpoint)?
        .filter(|peer| !peer.guest)
        .ok_or(MeshError::NotPaired)?;
    match message {
        CircleMessage::Introduction(intro) => {
            check_age(intro.issued_ms, now_ms)?;
            if intro.introduced_by != from.device_id {
                return Err(MeshError::Malformed("introduction not from its introducer"));
            }
            unhex::<32>(&intro.endpoint)?;
            let outcome = trust.apply_introduction(&from, intro)?;
            Ok(CircleOutcome::Introduced(outcome))
        }
        CircleMessage::Revoke {
            target_device_id,
            issued_ms,
        } => {
            check_age(*issued_ms, now_ms)?;
            trust.apply_revoke(&from, target_device_id, now_ms)?;
            Ok(CircleOutcome::Revoked {
                target_device_id: target_device_id.clone(),
            })
        }
    }
}

/// The messages to send after this device paired with `new`: each existing member learns of `new`,
/// and `new` learns of each existing member. Returns `(recipient endpoint, message)` pairs for the
/// caller to deliver live or through the mailbox.
pub fn plan_introductions(
    local_device_id: &str,
    new: &PeerInfo,
    others: &[PeerInfo],
    pairing_id: &str,
    now_ms: u64,
) -> Vec<([u8; 32], CircleMessage)> {
    let intro = |about: &PeerInfo| {
        CircleMessage::Introduction(Introduction {
            endpoint: hex(&about.endpoint),
            device_id: about.device_id.clone(),
            platform: about.platform.clone(),
            display_name: about.display_name.clone(),
            introduced_by: local_device_id.to_string(),
            pairing_id: pairing_id.to_string(),
            issued_ms: now_ms,
        })
    };
    let mut plan = Vec::new();
    for member in others.iter().filter(|m| m.endpoint != new.endpoint) {
        plan.push((member.endpoint, intro(new)));
        plan.push((new.endpoint, intro(member)));
    }
    plan
}

/// Revoke messages to send every other member after this device revoked `target_device_id`.
pub fn plan_revokes(
    target_device_id: &str,
    others: &[PeerInfo],
    now_ms: u64,
) -> Vec<([u8; 32], CircleMessage)> {
    others
        .iter()
        .filter(|m| m.device_id != target_device_id)
        .map(|m| {
            (
                m.endpoint,
                CircleMessage::Revoke {
                    target_device_id: target_device_id.to_string(),
                    issued_ms: now_ms,
                },
            )
        })
        .collect()
}

/// Days without reaching the owner sync after which an enabled deadman erases a computer's synced
/// copies and the circle key (never the computer's own data).
pub const DEADMAN_DEFAULT_DAYS: u32 = 30;

const DAY_MS: u64 = 24 * 60 * 60 * 1000;

/// The circle's membership revision. It only rises: each added or revoked member raises it, and
/// claims carry the value they were granted under (`rightkit-agent-task-contract::Claim`).
#[derive(
    Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize,
)]
#[serde(transparent)]
pub struct MembershipRevision(pub u64);

impl MembershipRevision {
    /// The revision after one more membership change.
    pub const fn next(self) -> Self {
        Self(self.0.saturating_add(1))
    }

    /// Whether a revision seen from a peer may replace this one: it never goes backwards.
    pub const fn accepts(self, incoming: Self) -> bool {
        incoming.0 >= self.0
    }
}

/// What a revoked computer erases: the synced copies and the circle key, never anything the
/// computer made or held on its own.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WipeTarget {
    SyncedCopies,
    CircleKey,
}

/// Every wipe erases exactly these.
pub const WIPE_TARGETS: [WipeTarget; 2] = [WipeTarget::SyncedCopies, WipeTarget::CircleKey];

/// The record a revoke leaves in collection `revocation` (id = `target_device_id`), so a computer
/// that was off learns of the revoke at its next start. It does not expire with the mailbox
/// lifetime. `membership_revision` is the revision after the revoke; `key_epoch` is the circle key
/// epoch the revoke rotated to.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RevokeRecord {
    pub target_device_id: String,
    /// The revoked device public key, 64 hex characters.
    pub target_endpoint: String,
    /// The device id of the member that revoked it.
    pub revoked_by: String,
    pub issued_ms: u64,
    pub membership_revision: MembershipRevision,
    pub key_epoch: u64,
}

impl RevokeRecord {
    /// The record id in collection `revocation`.
    pub fn record_id(&self) -> &str {
        &self.target_device_id
    }
}

/// What reading a revoke record did on this device.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RevokeRecordOutcome {
    /// Another device was revoked here (idempotent).
    Applied { target_device_id: String },
    /// This device is the one revoked: erase [`WIPE_TARGETS`] and acknowledge.
    WipeSelf,
}

/// Apply a revoke record read from the trusted peer with key `from_endpoint`. Unlike a live circle
/// message it is not refused for age, because a computer that was off reads it late; it is refused
/// only when from the future, from a guest or an unpaired device, or malformed.
pub fn apply_revoke_record(
    trust: &dyn PeerTrust,
    local_device_id: &str,
    from_endpoint: &[u8; 32],
    record: &RevokeRecord,
    now_ms: u64,
) -> Result<RevokeRecordOutcome, MeshError> {
    let from = trust
        .peer(from_endpoint)?
        .filter(|peer| !peer.guest)
        .ok_or(MeshError::NotPaired)?;
    check_not_future(record.issued_ms, now_ms)?;
    unhex::<32>(&record.target_endpoint)?;
    if record.target_device_id == local_device_id {
        return Ok(RevokeRecordOutcome::WipeSelf);
    }
    trust.apply_revoke(&from, &record.target_device_id, now_ms)?;
    Ok(RevokeRecordOutcome::Applied {
        target_device_id: record.target_device_id.clone(),
    })
}

/// The sealed notice that tells a revoked computer to erase its synced copies and the circle key.
/// Delivered live or through the sealed mailbox.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct WipeNotice {
    pub target_device_id: String,
    /// The revoked device public key, 64 hex characters; its acknowledgement must come from it.
    pub target_endpoint: String,
    pub issued_by: String,
    pub issued_ms: u64,
    pub membership_revision: MembershipRevision,
    pub key_epoch: u64,
    pub targets: Vec<WipeTarget>,
}

impl WipeNotice {
    /// The notice for a revoke record, naming exactly [`WIPE_TARGETS`].
    pub fn for_record(record: &RevokeRecord) -> Self {
        Self {
            target_device_id: record.target_device_id.clone(),
            target_endpoint: record.target_endpoint.clone(),
            issued_by: record.revoked_by.clone(),
            issued_ms: record.issued_ms,
            membership_revision: record.membership_revision,
            key_epoch: record.key_epoch,
            targets: WIPE_TARGETS.to_vec(),
        }
    }
}

/// A wipe this device has been ordered to do.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WipeOrder {
    pub target_device_id: String,
    pub target_endpoint: String,
    pub issued_ms: u64,
    pub targets: Vec<WipeTarget>,
}

impl WipeOrder {
    /// The acknowledgement to send once `erased` were erased.
    pub fn acknowledge(&self, erased: &[WipeTarget], completed_ms: u64) -> WipeAck {
        WipeAck {
            target_device_id: self.target_device_id.clone(),
            target_endpoint: self.target_endpoint.clone(),
            notice_issued_ms: self.issued_ms,
            completed_ms,
            erased: erased.to_vec(),
        }
    }
}

/// Accept a wipe notice that arrived from the device with key `from_endpoint`. The issuer must be
/// that active non-guest member, the notice must name this device and be unexpired, and its targets
/// must be exactly [`WIPE_TARGETS`]: a notice naming anything else is refused, so a wipe can never
/// reach a computer's own data.
pub fn handle_wipe_notice(
    trust: &dyn PeerTrust,
    local_device_id: &str,
    from_endpoint: &[u8; 32],
    notice: &WipeNotice,
    now_ms: u64,
) -> Result<WipeOrder, MeshError> {
    let from = trust
        .peer(from_endpoint)?
        .filter(|peer| !peer.guest)
        .ok_or(MeshError::NotPaired)?;
    check_age(notice.issued_ms, now_ms)?;
    if notice.issued_by != from.device_id {
        return Err(MeshError::Malformed("wipe notice not from its issuer"));
    }
    if notice.target_device_id != local_device_id {
        return Err(MeshError::Malformed("wipe notice is for another device"));
    }
    unhex::<32>(&notice.target_endpoint)?;
    if notice.targets != WIPE_TARGETS {
        return Err(MeshError::Malformed("wipe notice names unexpected targets"));
    }
    Ok(WipeOrder {
        target_device_id: notice.target_device_id.clone(),
        target_endpoint: notice.target_endpoint.clone(),
        issued_ms: notice.issued_ms,
        targets: notice.targets.clone(),
    })
}

/// The revoked computer acknowledgement that it erased what the notice named.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct WipeAck {
    pub target_device_id: String,
    pub target_endpoint: String,
    /// The `issued_ms` of the notice it answers.
    pub notice_issued_ms: u64,
    pub completed_ms: u64,
    pub erased: Vec<WipeTarget>,
}

/// Where a wipe stands, as the owner device list shows it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum WipeStatus {
    /// No acknowledgement yet (the computer cannot be reached, or erased only part).
    #[default]
    Pending,
    Acknowledged {
        completed_ms: u64,
    },
}

/// Judge an acknowledgement against the notice it answers. It must come from the revoked device
/// own key (that device is no longer trusted, so trust cannot vouch for it) and name the same
/// device and notice; an acknowledgement that erased less than the notice named stays `Pending`.
pub fn check_wipe_ack(
    notice: &WipeNotice,
    from_endpoint: &[u8; 32],
    ack: &WipeAck,
) -> Result<WipeStatus, MeshError> {
    if unhex::<32>(&notice.target_endpoint)? != *from_endpoint
        || ack.target_endpoint != notice.target_endpoint
        || ack.target_device_id != notice.target_device_id
        || ack.notice_issued_ms != notice.issued_ms
    {
        return Err(MeshError::Malformed("wipe acknowledgement does not match"));
    }
    if notice.targets.iter().all(|t| ack.erased.contains(t)) {
        Ok(WipeStatus::Acknowledged {
            completed_ms: ack.completed_ms,
        })
    } else {
        Ok(WipeStatus::Pending)
    }
}

/// The 30-day deadman: an owner-only switch, off by default. When on, a computer that has not
/// reached the owner sync for `days` erases its synced copies and the circle key, never its own
/// data.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct DeadmanPolicy {
    enabled: bool,
    days: u32,
}

impl Default for DeadmanPolicy {
    fn default() -> Self {
        Self {
            enabled: false,
            days: DEADMAN_DEFAULT_DAYS,
        }
    }
}

/// What a computer knows about how long it has been out of reach.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct DeadmanClock {
    /// When the policy first looked at this computer; the clock never starts before it.
    pub first_looked_ms: Option<u64>,
    /// When a round last reached the owner sync.
    pub last_reached_ms: Option<u64>,
}

impl DeadmanPolicy {
    pub const fn enabled(&self) -> bool {
        self.enabled
    }

    pub const fn days(&self) -> u32 {
        self.days
    }

    /// Switch the deadman on or off. `owner` is the host owner check; any other requester is
    /// refused.
    pub fn set_enabled(&mut self, owner: bool, on: bool) -> Result<(), MeshError> {
        if !owner {
            return Err(MeshError::Malformed("the deadman is an owner-only switch"));
        }
        self.enabled = on;
        Ok(())
    }

    /// Whether the erase is due. Off: never. A computer not yet looked at is not due (the host
    /// records the first look). Otherwise the clock runs from the later of the last reach and the
    /// first look.
    pub fn due(&self, clock: DeadmanClock, now_ms: u64) -> bool {
        if !self.enabled {
            return false;
        }
        let Some(first) = clock.first_looked_ms else {
            return false;
        };
        let since = clock
            .last_reached_ms
            .map_or(first, |reached| reached.max(first));
        now_ms.saturating_sub(since) >= u64::from(self.days.max(1)).saturating_mul(DAY_MS)
    }
}

/// A household link between two circles of two people. It carries share-grant views
/// (`sync::collections::SHARE_GRANT_VIEW`) and nothing else: no circle message, no introduction, no
/// revoke and no other collection crosses it. The host registers the other person device as a
/// guest in its `PeerTrust` (so [`handle_circle_message`] refuses it) and wraps its store in
/// `sync::CollectionGate` with `sync::collections::HOUSEHOLD`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct HouseholdLink {
    /// The device on this side that holds the link.
    pub local_device_id: String,
    /// The other person device.
    pub peer_device_id: String,
    /// The other person device public key, 64 hex characters.
    pub peer_endpoint: String,
    pub created_ms: u64,
    pub revoked: bool,
}

impl HouseholdLink {
    /// Whether this link carries `collection`: only share-grant views, and nothing once revoked.
    pub fn carries(&self, collection: &str) -> bool {
        !self.revoked && crate::sync::collections::HOUSEHOLD.contains(&collection)
    }
}

/// A window on one computer's own clock. Remote capabilities and access to shared data end when
/// it closes, with no message needed; a clock that jumps back before `granted_ms` by more than
/// [`CIRCLE_CLOCK_SKEW_MS`] reads as not live.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ExpiryWindow {
    pub granted_ms: u64,
    pub expires_ms: u64,
}

impl ExpiryWindow {
    /// A window of `ttl_ms` from `granted_ms`, never shorter than one millisecond and never longer
    /// than `max_ttl_ms`.
    pub fn new(granted_ms: u64, ttl_ms: u64, max_ttl_ms: u64) -> Self {
        let ttl = ttl_ms.clamp(1, max_ttl_ms.max(1));
        Self {
            granted_ms,
            expires_ms: granted_ms.saturating_add(ttl),
        }
    }

    /// Whether the window is open at `now_ms`.
    pub const fn live_at(&self, now_ms: u64) -> bool {
        now_ms < self.expires_ms && now_ms.saturating_add(CIRCLE_CLOCK_SKEW_MS) >= self.granted_ms
    }

    /// Milliseconds left at `now_ms`; zero once closed.
    pub const fn remaining_ms(&self, now_ms: u64) -> u64 {
        self.expires_ms.saturating_sub(now_ms)
    }
}

/// A remote capability one device holds for one other device, on its own clock.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RemoteCapabilityLease {
    pub capability: String,
    pub device_id: String,
    pub window: ExpiryWindow,
}

impl RemoteCapabilityLease {
    /// Whether `device_id` may use `capability` at `now_ms`.
    pub fn allows(&self, capability: &str, device_id: &str, now_ms: u64) -> bool {
        self.capability == capability && self.device_id == device_id && self.window.live_at(now_ms)
    }
}

/// A household link with the window its access to shared data lasts.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct HouseholdAccess {
    pub link: HouseholdLink,
    pub window: ExpiryWindow,
}

impl HouseholdAccess {
    /// Whether the link carries `collection` at `now_ms`: the link's own rule, and an open window.
    pub fn carries_at(&self, collection: &str, now_ms: u64) -> bool {
        self.window.live_at(now_ms) && self.link.carries(collection)
    }
}

/// Everything one revoke produces: the record left for a computer that was off, the sealed wipe
/// notice, the live circle messages to the other members, and the revision and key epoch after it.
/// Rotating the circle key to `key_epoch` is the host's key store's work.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RevokePlan {
    pub record: RevokeRecord,
    pub notice: WipeNotice,
    pub messages: Vec<([u8; 32], CircleMessage)>,
    pub membership_revision: MembershipRevision,
    pub key_epoch: u64,
}

/// Plan the revoke of `target` by this device. The revision rises by one and the key epoch moves to
/// `current_key_epoch + 1`. A device cannot revoke itself.
pub fn plan_revoke(
    local_device_id: &str,
    target: &PeerInfo,
    others: &[PeerInfo],
    current_revision: MembershipRevision,
    current_key_epoch: u64,
    now_ms: u64,
) -> Result<RevokePlan, MeshError> {
    if target.device_id == local_device_id {
        return Err(MeshError::Malformed("a device cannot revoke itself"));
    }
    let membership_revision = current_revision.next();
    let key_epoch = current_key_epoch.saturating_add(1);
    let record = RevokeRecord {
        target_device_id: target.device_id.clone(),
        target_endpoint: hex(&target.endpoint),
        revoked_by: local_device_id.to_string(),
        issued_ms: now_ms,
        membership_revision,
        key_epoch,
    };
    let notice = WipeNotice::for_record(&record);
    let messages = plan_revokes(&target.device_id, others, now_ms);
    Ok(RevokePlan {
        record,
        notice,
        messages,
        membership_revision,
        key_epoch,
    })
}

/// The owner's view of one wipe: the notice sent and where it stands. It shows pending until the
/// revoked computer acknowledges, and an acknowledgement is never undone.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WipeLedgerEntry {
    notice: WipeNotice,
    status: WipeStatus,
}

impl WipeLedgerEntry {
    /// A wipe just ordered: pending.
    pub fn issued(notice: WipeNotice) -> Self {
        Self {
            notice,
            status: WipeStatus::Pending,
        }
    }

    pub fn notice(&self) -> &WipeNotice {
        &self.notice
    }

    pub const fn status(&self) -> WipeStatus {
        self.status
    }

    pub const fn is_pending(&self) -> bool {
        matches!(self.status, WipeStatus::Pending)
    }

    /// Record an acknowledgement that arrived from the device with key `from_endpoint`.
    pub fn record_ack(
        &mut self,
        from_endpoint: &[u8; 32],
        ack: &WipeAck,
    ) -> Result<WipeStatus, MeshError> {
        let judged = check_wipe_ack(&self.notice, from_endpoint, ack)?;
        if self.is_pending() {
            self.status = judged;
        }
        Ok(self.status)
    }
}
