//! The host's limits, waits, wire method names and state file names.

use std::time::Duration;

pub(crate) const SLOW_REQUEST_MS: u64 = 1_000;
pub(crate) const SMALL_MAX: usize = 64 * 1024;
pub(crate) const OWNER_RUN_FRAME_MAX: usize = 4 * 1024 * 1024;
pub(crate) const SSH_PORT: u16 = 22;
pub(crate) const SSH_LOCAL_CONNECT_WAIT: Duration = Duration::from_secs(5);
pub(crate) const SSH_STATUS_WAIT: Duration = Duration::from_secs(10);
pub(crate) const SSH_CLI_WAIT: Duration = Duration::from_secs(15);
pub(crate) const SSH_READ_WAIT: Duration = Duration::from_secs(7 * 24 * 60 * 60);
pub(crate) const SSH_WRITE_WAIT: Duration = Duration::from_secs(120);
pub(crate) const SSH_BUF: usize = 32 * 1024;
pub(crate) const SMALL_ANSWER_WAIT: Duration = Duration::from_secs(75);
pub(crate) const MESH_PAIR_PORT: u16 = 1;
pub(crate) const MESH_LINE_MAX: u64 = 256 * 1024;
pub(crate) const LAN_ADDRS_MAX: usize = 245;

pub(crate) const PATH_FRESH_MS: u64 = 600_000;
pub(crate) const MESH_DIAL_WAIT: Duration = Duration::from_secs(15);
pub(crate) const MESH_CALL_WAIT: Duration = Duration::from_secs(30);
pub(crate) const MAIL_EVERY: Duration = Duration::from_secs(60);
pub(crate) const MAIL_RETRY: Duration = Duration::from_secs(20);
pub(crate) const SSH_PROBE_WAIT: Duration = Duration::from_secs(8);

pub(crate) const LINK_REQUEST: &str = "device.link.request";
pub(crate) const REVOKE_NOTICE: &str = "device.revoke.notice";
pub(crate) const CIRCLE_MEMBERS: &str = "device.circle.members";
pub(crate) const CIRCLE_INTRODUCE: &str = "device.circle.introduce";
pub(crate) const CIRCLE_REVOKE: &str = "device.circle.revoke";
pub(crate) const CIRCLE_CHECKKEY: &str = "device.circle.checkkey";
pub(crate) const CIRCLE_WIPE: &str = "device.circle.wipe";
pub(crate) const RELAY_ADMIT: &str = "device.relay.admit";
/// The changes this computer signed for the relay's access list (`relay_access.rs`).
pub(crate) const RELAY_ACCESS_FILE: &str = "relay-access.json";
/// The most changes one request may carry; the relay refuses more.
pub(crate) const RELAY_ACCESS_BATCH: usize = 256;
pub(crate) const RELAY_ACCESS_WAIT: Duration = Duration::from_secs(10);
pub(crate) const RELAY_ACCESS_RETRY_MIN: Duration = Duration::from_secs(5);
pub(crate) const RELAY_ACCESS_RETRY_MAX: Duration = Duration::from_secs(600);
/// How long a relay that keeps no list is left alone.
pub(crate) const RELAY_ACCESS_ABSENT: Duration = Duration::from_secs(3600);
pub(crate) const RELAY_ADMIT_STATE_FILE: &str = "relay-admit-state.json";
pub(crate) const RELAY_ADMIT_PER_MINTER: usize = 16;
pub(crate) const RELAY_ADMIT_TOTAL: usize = 64;
pub(crate) const ENROL_BUDGET: Duration = Duration::from_secs(40);
pub(crate) const ENROL_DIAL_WAIT: Duration = Duration::from_secs(10);
pub(crate) const ENROL_RETRY_GAP: Duration = Duration::from_secs(3);
pub(crate) const ENROL_STREAM_WAIT: Duration = Duration::from_secs(15);
pub(crate) const ENROL_LINE_MAX: usize = 4096;
pub(crate) const ENROL_DELIVERY_WAIT: Duration = Duration::from_secs(10);
pub(crate) const ENROL_BUDGET_FILE: &str = "mesh-budget-bootstrap.json";
pub(crate) const ENROL_TRUST_NONE: &str = "relay-bootstrap-trusts-nobody.json";
pub(crate) const TICK: Duration = Duration::from_secs(5);
pub(crate) const CORE_RETRY: Duration = Duration::from_secs(60);
pub(crate) const PEER_RETRY: Duration = Duration::from_secs(30);
pub(crate) const CODE_VERDICT_WAIT: Duration = Duration::from_secs(3);
pub(crate) const NOTICE_WAIT: Duration = Duration::from_secs(3);
pub(crate) const MESH_JOIN_PROMPT_WAIT: Duration = Duration::from_secs(25);

/// The methods [`crate::DeviceLinkHost::call`] serves.
pub const METHODS: &[&str] = &[
    "device.identity",
    "device.pair.start",
    "device.pair.join",
    "device.pair.code",
    "device.pair.pending",
    "device.pair.approve",
    "device.pair.reject",
    "device.owner.challenge",
    "device.admit.set",
    "device.join.create",
    "device.join.cancel",
    "device.join.request",
    "device.join.request.status",
    "device.join.request.pending",
    "device.join.request.deny",
    "device.join",
    "device.list",
    "device.claude_usage",
    "device.revoke",
    "device.circle.wipes",
    "device.household.set",
    "device.capability.lease",
    "device.tool.place",
    "device.guest.list",
    "device.guest.approve",
    "device.guest.stop_all",
    "device.role.set",
    "device.chat.confirm",
    "device.chat.confirm.status",
    "device.approvals.request",
    "device.approvals.status",
    "device.google.carry",
    "device.push.key.set",
    "device.push.key.clear",
    "device.push.key.status",
    "device.grants.set",
    "device.phone.access",
    "device.phone.access.set",
    "device.phone.asks",
    "device.phone.answer",
    "device.phone.typing.next",
    "device.phone.typing.done",
    "device.chat.links",
    "device.chat.call",
    "device.mesh.connect",
    "device.peer_run.grants",
    "device.peer_run.revoke",
    "browser.status",
    "browser.request",
    "browser.open",
    "browser.observe",
    "browser.act",
    "browser.login",
    "browser.end",
    "browser.remote.pending",
    "browser.remote.challenge",
    "browser.remote.approve",
    "browser.remote.deny",
    "browser.remote.sessions",
    "browser.remote.frame",
    "browser.remote.input",
    "browser.remote.done",
];

/// The events the host sends to the app.
pub const TOPICS: &[&str] = &[
    "device.pairing.pending",
    "device.pairing.ended",
    "device.pair.joined",
    "device.link.up",
    "device.link.down",
    "device.request.accepted",
    "device.request.refused",
    "device.revoked",
    "device.phone.request",
    "device.phone.stop_unconfirmed",
    "chat.confirm",
];
