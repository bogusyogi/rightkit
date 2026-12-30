//! The Windows glue of a passkey plugin authenticator. Everything with a decision in it lives in the portable modules;
//! this only moves bytes between the OS and them. All `unsafe` in the crate is under this module (every other file
//! forbids it), each block is a pointer read, a COM call, a CNG call or a call into the run-time bound plugin API, and
//! each has a SAFETY comment. `hello` and `register` hold none.

#![deny(unsafe_op_in_unsafe_fn, clippy::undocumented_unsafe_blocks)]

mod bcrypt;
mod com;
mod ffi;
mod hello;
mod provider;
mod register;
mod server;

pub use ffi::{build_floor_diagnostic, detected_windows_build, show_notice};
pub use provider::{run_provider, Provider};
pub use register::{register, status, sync_passkeys, unregister};
pub use server::{serve, ServeError, ServerOptions};
