//! The browser sessions a tool context shares; only the browser crate knows their type.

use std::any::Any;
use std::collections::HashMap;
use std::sync::Arc;
use tokio::sync::Mutex;

pub type BrowserStore = Arc<Mutex<HashMap<String, Arc<dyn Any + Send + Sync>>>>;
