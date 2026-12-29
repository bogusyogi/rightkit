//! Markdown, syntax highlighting, math and Mermaid rendering for terminal
//! transcripts.
//!
//! Applications use these modules through `rightkit_terminal_ui`.
pub use rightkit_tui_terminal::{component, terminal};

pub mod render {
    pub use rightkit_tui_terminal::render::{display_path_str, sanitize};

    mod semantic;
    pub use semantic::{DiffKind, SemanticBlock, SemanticDocument};
}

pub mod transcript {
    pub use rightkit_tui_terminal::transcript::{
        inline_viz, line_truncation, markdown_copy, width, wrap, wrapping,
    };

    pub mod assistant_directives;
    pub mod color;
    pub mod highlight;
    pub mod live_wrap;
    pub mod markdown;
    pub mod markdown_render;
    #[cfg(test)]
    mod markdown_render_tests;
    pub mod markdown_stream;
    pub mod markdown_text_merge;
    pub mod model_themes;
    pub mod style;
    pub mod table_detect;
    pub mod terminal_palette;
}
