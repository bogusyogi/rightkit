//! Shell sessions that outlive the connection showing them.
//!
//! The host program [`serve`]s the keeper in the user's own process. Each session is a
//! [`rightkit_pty`] child (ConPTY on Windows) with bounded scrollback; it ends when its shell
//! exits, when the owner closes it, or with the keeper. `new` and `resume` are separate requests
//! and `resume` never starts a shell. The permission is its own and off until [`allow`]ed.

mod cli;
mod keeper;
mod rules;
pub mod wire;

pub use cli::cli;
pub use keeper::{Server, allow, allowed, native_shell, serve};
pub use rules::{MAX_SESSIONS, Refusal, SCROLLBACK, Scrollback, Table};
