// Engine runtime.
//
// Goal: keep background services, repository access, shell events, and health
// diagnostics explicit. Sync now runs through `runtime::services::sync`; shell
// owned subsystems expose top-level health without duplicate service adapters.
//
// Boundary rules:
//   - No fully-cut-over module under `runtime/services/*` may call
//     `app.emit`, `app.get_webview_window`, or read shell-owned state.
//   - Services depend on typed repositories, config, event sink, clock, and
//     credentials — not on a window handle.
//   - Only `runtime/repos/sqlite.rs` may acquire `state.inner.lock()` or
//     `state.reader.lock()` for migrated repository paths.
//
// The runtime_health snapshot keeps a stable contract for Settings →
// Diagnostics. Only live registered services appear in the services list.

pub mod event_map;
pub mod events;
pub mod health;
pub mod host;
pub mod lock_budget;
pub mod repos;
pub mod service;
pub mod services;
pub mod state_health;
pub mod timing;
