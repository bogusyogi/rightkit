//! Command-line verbs over this crate: the cleanup plan, apply, restore and history commands and
//! the mounted-drive listing. The app names its command and product, reaches its engine and prints.

pub use rightkit_app_cli::args::{CliFailure, require_empty, take_flag, take_option};

pub mod browse;
pub mod cleanup;
pub mod duplicates;
pub mod history;
pub mod requests;
pub mod scan;
pub mod storage;
pub mod volumes;
