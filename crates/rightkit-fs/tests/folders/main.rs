//! Approved folders: containment, opening inside them, and holding one.

mod contain_roots;
mod contain_within;
#[cfg(any(unix, windows))]
mod pinned;
