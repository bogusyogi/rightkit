//! Sync engine, cipher and HTTP/Drive backend tests in one binary, so the shared fixtures are
//! compiled once and each has a user.

mod common;
mod memory;

mod consent;
mod convergence;
mod paged_pass;
mod two_engines;

#[cfg(feature = "cipher")]
mod cipher;

#[cfg(any(feature = "drive", feature = "http"))]
mod mock_server;

#[cfg(feature = "drive")]
mod drive_backend;
#[cfg(feature = "drive")]
mod drive_two_engines;
#[cfg(feature = "drive")]
mod fake_drive;

#[cfg(feature = "http")]
mod fake_server;
#[cfg(feature = "http")]
mod http_backend;
#[cfg(all(feature = "http", feature = "cipher"))]
mod http_encrypted;
