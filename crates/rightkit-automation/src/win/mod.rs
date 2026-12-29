//! Windows backend: the primitives of `rightkit-automation-core`, plus the modules that drive
//! them through [`crate::Automation`].
pub use rightkit_automation_core::win::*;

pub mod chat_send;
pub mod shown_chat;
