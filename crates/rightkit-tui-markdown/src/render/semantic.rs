//! Frontend-neutral semantic content produced by the Markdown renderer.

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DiffKind {
    Context,
    Addition,
    Deletion,
}

/// Frontend-neutral semantic content. Ratatui and plain CLI consumers can
/// project this same value without sharing widget or terminal types.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SemanticBlock {
    Heading(String),
    Paragraph(String),
    Code(String),
    Link { label: String, target: String },
    Diff { kind: DiffKind, text: String },
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct SemanticDocument {
    blocks: Vec<SemanticBlock>,
}

impl SemanticDocument {
    pub fn new(blocks: impl IntoIterator<Item = SemanticBlock>) -> Self {
        Self {
            blocks: blocks.into_iter().collect(),
        }
    }

    pub fn blocks(&self) -> &[SemanticBlock] {
        &self.blocks
    }

    /// Plain projection used by CLI/non-Ratatui consumers.
    pub fn plain_lines(&self) -> Vec<String> {
        self.blocks
            .iter()
            .map(|block| match block {
                SemanticBlock::Heading(text)
                | SemanticBlock::Paragraph(text)
                | SemanticBlock::Code(text) => text.clone(),
                SemanticBlock::Diff { kind, text } => {
                    let marker = match kind {
                        DiffKind::Context => " ",
                        DiffKind::Addition => "+",
                        DiffKind::Deletion => "-",
                    };
                    format!("{marker}{text}")
                }
                SemanticBlock::Link { label, target } => format!("{label} ({target})"),
            })
            .collect()
    }
}
