#![forbid(unsafe_code)]
#![allow(clippy::result_large_err)] // errors carry structured diagnostic context (field, unit, evidence) by design
//! The base layer of `rightkit-agent-orchestration`'s `coding` module. Hosts normally take it
//! through that crate, which re-exports everything here under `coding::`.

pub mod coding;
