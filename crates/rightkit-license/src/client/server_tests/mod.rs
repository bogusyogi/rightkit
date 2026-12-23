//! The server-dependent tests of the native client, against a local server on 127.0.0.1. Unit
//! tests on purpose: only the crate's own test build can point a client anywhere but its compiled
//! HTTPS host.

#[cfg(test)]
mod account;
#[cfg(test)]
mod activation;
#[cfg(test)]
mod bridge;
#[cfg(test)]
mod lease;
#[cfg(test)]
mod link;
#[cfg(test)]
mod race;
#[cfg(test)]
mod refresh;
#[cfg(test)]
mod support;
