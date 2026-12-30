//! The device link: the qualified outbound link between paired devices. Transport-agnostic protocol
//! core only.
//!
//! This module has no socket, no relay and no IPC command. It holds the pairing protocol, the
//! paired-device registry, the device circle, revocation, resume tickets and the per-request
//! capability check. A transport carries the messages defined here as JSON; `transport` has the
//! one that runs the pairing over a stream.
//!
//! Modules
//! * `identity`: Ed25519 device identity, seed held in the OS credential store.
//! * `pairing`: short-code pairing (commit-then-reveal authentication string, signed
//!   confirmations, then the host owner's explicit approval).
//! * `join_token`: the one-line join token, a single-use secret the host keeps only a hash of,
//!   proven inside the pairing transcript instead of a typed code.
//! * `admin_keys`: choosing and confirming the phone approval key to enrol or revoke.
//! * `linux_install`: the Linux digest manifest and the guest's verified install command.
//! * `chat_confirm`: phone confirmation of reserved chat actions and structured operation
//!   approvals (digests, one-shot approval, audit).
//! * `circle`: the device circle: a signed member list for a new device, signed introductions and
//!   removals for the other members ("added once, trusted everywhere").
//! * `registry`: paired-device records (re-exported from `rightkit-device-link-types`) and their
//!   file.
//! * `link`: the service: registry mutations, revocation, resume tickets, per-request check,
//!   and the [`ReplayStore`] seam that makes request redelivery idempotent.
//! * `policy`: whether a paired computer may use chat here, and by which rule.
//! * `phone_attachment`: the one image held beside a pending approval, read in chunks.
//! * `phone_outbox`: items an owner sent to a paired phone, waiting for the phone to pick them up.
//! * `phone_policy`: what a paired phone may do (per-device modes, held sends, uploads, send
//!   de-duplication), independent of the host's method table.
//! * `phone_typing`: the queue through which a local helper types a phone's message into a chat.
//! * `host`: the circle host role's entry point: the host field, the status shape, the circle
//!   state root and the trait an app implements to host the one circle (SERVICE-HOSTING H-1).
//! * `host_support`: wiping secrets, refusal codes, relay files, admission state and the other
//!   helpers a host needs around the protocol core.
//! * `relay_admit`: relay admission for a guest with no direct path: bootstrap key, key proof,
//!   admission file.
//! * `wire`: canonical byte encoding, hex and randomness helpers.
//!
//! Owner approvals (`rightkit-owner-approvals`) and the record types (`rightkit-device-link-types`) are
//! separate crates.

pub use rightkit_device_link_protocol::*;

pub mod admin_cli;
pub mod admin_keys;
#[cfg(windows)]
pub mod admin_win;
pub mod chat_confirm;
pub mod phone_admin;
pub mod phone_attachment;
pub mod phone_outbox;
pub mod phone_policy;
pub mod phone_service;
pub mod phone_typing;
