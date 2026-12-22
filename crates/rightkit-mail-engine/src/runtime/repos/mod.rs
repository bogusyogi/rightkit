// Runtime repository boundary.
//
// SQLite is the only backend today, so keep this concrete. If a second
// backend appears, add the abstraction then.

// Built over the shared database-state handle, not a window app handle (split
// plan, Move 5).
pub mod sqlite;

pub use sqlite::{build_repos, SqliteRepos};
