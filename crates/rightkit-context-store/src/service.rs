//! Console-free Windows entrypoint for the installed resident service. No shell wrapper or
//! visible console host sits between its lifecycle owner and the resident service.

use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::sync::Mutex;
use std::sync::OnceLock;
use std::sync::RwLock;
use std::time::{Duration, Instant};

use rightkit_repo_graph::{CancellationToken, NativeService, Operation, ServiceConfig};

mod resident_blueprint;
pub use resident_blueprint::{
    release_resident_store, replace_resident_store, resident_service_id, resident_store,
};

pub static RESIDENT_STORE: RwLock<Option<crate::MemoryStore>> = RwLock::new(None);
pub static RESIDENT_SERVICE_ID: OnceLock<String> = OnceLock::new();
