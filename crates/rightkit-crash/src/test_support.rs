//! Shared by the crate's tests.

/// Recording is process-wide; every test that records or toggles it takes this.
pub(crate) static SERIAL: std::sync::Mutex<()> = std::sync::Mutex::new(());
