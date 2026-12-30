//! The integration tests, one binary. The programs they start are in `tests/programs/`.

mod support;

mod chunked;
mod connection_table;
mod contract;
mod e2e;
mod event_log;
mod host_metrics_e2e;
mod instance_mutex_e2e;
mod lifecycle;
mod lock_spawn;
#[cfg(feature = "remote-loopback")]
mod loopback;
mod oversize_and_peer;
mod private_roots_windows;
mod private_service;
mod registration;
mod roots_old_paths;
mod supervisor;
mod unreadable_record;
mod verify_host;
mod write_bound;
