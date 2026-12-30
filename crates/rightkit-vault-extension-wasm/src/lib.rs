//! The decisions of `@rightkit/vault-extension-core`. TypeScript hands this crate browser events, port messages and
//! facts read from a page, and carries out what it says.
//!
//! [`rules`] is plain Rust with no browser type: every rule, testable natively. `js` (wasm32 only) is the binding: the
//! exports TypeScript calls, the host client, the signer and its key storage, the fill transaction, the background
//! controller and the popup.

pub mod rules;

#[cfg(target_arch = "wasm32")]
mod js;
