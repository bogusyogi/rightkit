//! Files Chat keeps under `<the host app state dir>/chat`: per-chat inboxes
//! (JSON lines with a read cursor), linked computers (`links.json`),
//! registered chats, the hub's heartbeat, the last send/receive times
//! (`activity.json`, which owner app rings pulse on), the duplicate journal
//! (`journal.jsonl`), the per-chat delivery record (`delivered/`), persisted reply routes and
//! the outbound retry queue.
//!
//! Every replacement is a temporary file renamed into place; appends and
//! read-modify-write cycles happen under a lock. The lock is RightKit's `FileLock` on a
//! per-target lock file: an operating-system advisory lock (a POSIX record lock on unix,
//! `LockFileEx` on Windows) that the kernel drops when the holder dies, so nothing is ever
//! stolen and the lock file is never deleted. Folders are created 0o700 and files 0o600 on unix, files are opened
//! without following links, and on Windows a link or reparse point is refused.

#[cfg(test)]
use super::envelope::Envelope;
#[cfg(test)]
use super::envelope::now_ms;
pub use rightkit_chat_bridge_core::chat::store::*;
#[cfg(test)]
use std::fs;
#[cfg(test)]
use std::path::Path;
#[cfg(test)]
use std::path::PathBuf;

#[cfg(any(test, feature = "test-support"))]
#[doc(hidden)]
pub mod read_fault_fixtures;
#[cfg(test)]
mod read_fault_tests;
