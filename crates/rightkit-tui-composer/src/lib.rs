//! The multi-line prompt composer: textarea, Vim keymap, history and drafts,
//! paste handling and completion popups.
//!
//! Applications use these modules through `rightkit_terminal_ui`.
pub use rightkit_tui_terminal::{component, terminal};

pub mod transcript {
    pub use rightkit_tui_terminal::transcript::{line_truncation, width, wrap, wrapping};
}

pub mod command_effects;
pub mod composer;
pub mod layout_mode;
