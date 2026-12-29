//! Terminal substrate under `rightkit-terminal-ui`: host terminal control,
//! the component contract, scheduling, navigation pickers and text wrapping.
//!
//! Applications use these modules through `rightkit_terminal_ui`.
pub mod app;
pub mod component;
pub mod nav;
pub mod scheduler;
pub mod terminal;

pub mod render {
    pub mod sanitize;
    pub use sanitize::{display_path_str, sanitize};
}

pub mod transcript {
    pub mod inline_viz;
    pub mod line_truncation;
    #[cfg(test)]
    mod line_truncation_tests;
    pub mod markdown_copy;
    pub mod width;
    pub mod wrap;
    pub mod wrapping;
    #[cfg(test)]
    mod wrapping_reuse_tests;
}

pub use component::{Component, Event, Outcome, Role, Theme};
