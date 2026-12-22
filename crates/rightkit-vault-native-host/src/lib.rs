//! Browser native-messaging host for the Right Suite password vault (RightPass work order W2-06).
//!
//! The browser extension is thin: it holds no key and no vault. It asks this host, which the browser starts per port
//! and which asks the app's engine over the vault broker. Everything that decides whether a credential leaves is
//! either here (the matcher) or in the engine (lock state, approval); never in the extension and never in a page.
//!
//! * [`frame`]: the browser's framing, a 4-byte native-endian length then UTF-8 JSON. Inbound frames are capped at
//!   [`frame::MAX_INBOUND_BYTES`]; a frame that is empty, over the cap or cut short ends the process, because the
//!   stream can no longer be trusted to be on a frame boundary.
//! * [`identity`]: who started the host. The browser names the calling extension in the command line (Chromium: its
//!   origin; Firefox: its id). That is checked against the allowlist in the host manifests next to the executable.
//!   The command line is an assertion by whoever launched the process, not a credential: the allowlist keeps a
//!   misconfigured browser or another extension out, and the vault's real gate is the engine (see the README).
//! * [`protocol`]: the requests. `hello`, `status`, `matches`, `fill`, `capture` and `lockdown`, nothing else. There
//!   is no method that lists the vault, reveals by id, saves, deletes, locks or unlocks. `lockdown` asks the engine,
//!   on a service the host manifests name, whether an agent session is active, and answers locked when it cannot know.
//! * [`register`]: per-user registration of the host with each browser (macOS, Linux, Windows). It writes the
//!   host manifest for each browser from the bundled ones, with only `path` replaced, and reports what it did.
//! * [`upstream`]: the broker connection, as the `rp-extension` app, with the engine's executable verified before the
//!   first byte is written.
//!
//! **The fill decision.** A fill needs an origin the browser gave the extension, the top frame (`frame_id` 0, with
//! `origin` equal to `top_origin`), and an item the matcher ([`rightkit_password_vault::WebBinding`]) offers for that
//! exact origin. The host asks the engine for its matches, then decides again itself with the strict matcher from
//! the item's saved origins, and reveals only the `password` of an item that passed both. An item id alone reveals
//! nothing.
//!
//! **What an error says.** Every error is one of the fixed codes of [`protocol::Code`]. Nothing the engine said, and
//! nothing about which item exists, is echoed.
#![forbid(unsafe_code)]

pub mod frame;
pub mod identity;
pub mod protocol;
pub mod register;
pub mod upstream;

/// The native messaging host name the browsers connect to (`connectNative`, and `name` in the host manifests).
pub const HOST_NAME: &str = "com.rightpass.vault";

/// The wire protocol version in every request and reply.
pub const PROTOCOL_VERSION: u32 = 1;

/// The `hello` app label this host presents to the vault broker. The broker must give it the extension method list
/// (`upstream::ALLOWED_METHODS`) and nothing more.
pub const BROKER_APP: &str = "rp-extension";
