//! Pull owns evidence acquisition, admission, fusion, publication, and the
//! final faithful reduction/recovery path used for context delivery.
//!
//! The implementation files remain independently testable, but their public
//! runtime namespace is deliberately `rightkit_context_runtime::pull`.  There is no
//! root-level compatibility export: callers must name the semantic axis they
//! depend on.

#[path = "../push/secret_check.rs"]
pub mod secret_check;
