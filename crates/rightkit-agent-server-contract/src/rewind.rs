//! The data a rewind to an earlier user message passes between the server and its terminal UI.

/// One prior user prompt of a session, as offered by the rewind picker.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RewindPoint {
    pub text: String,
    /// Which occurrence of this exact text, counting from the newest (0 = the
    /// latest), so repeated identical prompts stay addressable.
    pub nth_from_end: usize,
    pub created_at: String,
    /// The prompt's message id. A client sends back what the points list gave;
    /// without it, `text` and `created_at` must match exactly one prompt.
    pub message_id: Option<String>,
    /// The prompt list this point was read from (the server's `history_revision`). When
    /// sent, a list that has changed since refuses the rewind.
    pub history_revision: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RewindMode {
    Conversation,
    Files,
    Both,
}

impl RewindMode {
    #[doc(hidden)]
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Conversation => "conversation",
            Self::Files => "files",
            Self::Both => "both",
        }
    }
}

#[derive(Debug, Clone, Default)]
pub struct RewindReport {
    /// The chosen prompt, for the composer.
    pub text: String,
    pub conversation_rewound: bool,
    /// Workspace paths restored (create undone, edit reverted, delete recreated).
    pub files_restored: Vec<String>,
    /// `(path, reason)` for files left untouched because they changed since
    /// the agent wrote them (or could not be restored).
    pub file_conflicts: Vec<(String, String)>,
    /// `(shell id, command)` of background commands still running at a file rewind: they are left
    /// alone and what they change is not covered by it.
    pub background_shells_running: Vec<(String, String)>,
    /// The folder that keeps what a file rewind replaced or removed, once it can no longer be
    /// redone.
    pub kept_dir: Option<String>,
}
