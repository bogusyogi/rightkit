// `services/` — runtime service adapters.
//
// Each module under `services/` owns live state that is registered with
// `RuntimeHost`:
//   - `sync`             — background sync scheduler
//   - `outbox`           — scheduled + retryable + quit-drain outbox paths
//   - `app_lock`         — Windows Hello / Touch ID DB-open gate

pub mod app_lock;
pub mod outbox;
pub mod sync;
