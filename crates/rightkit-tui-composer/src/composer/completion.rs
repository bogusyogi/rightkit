//! Completion candidates for the composer's slash-command popup.
//! The popup state itself lives in `command_popup`.

/// One row the popup can show. `disabled_reason` is `Some` when
/// [`crate::component::CommandSource::valid_mid_turn`] says this command
/// cannot run right now (e.g. mid-turn-only or turn-only restrictions) --
/// shown, not hidden, per docs/canon/daemon-master-canon-atoms.md's "disabled reasons" requirement.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CompletionCandidate {
    pub name: String,
    pub description: String,
    pub aliases: Vec<String>,
    pub disabled_reason: Option<String>,
}

impl CompletionCandidate {
    pub fn new(name: impl Into<String>, description: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            description: description.into(),
            aliases: Vec::new(),
            disabled_reason: None,
        }
    }

    pub fn with_aliases(mut self, aliases: impl IntoIterator<Item = impl Into<String>>) -> Self {
        self.aliases = aliases.into_iter().map(Into::into).collect();
        self
    }

    pub fn disabled(mut self, reason: impl Into<String>) -> Self {
        self.disabled_reason = Some(reason.into());
        self
    }
}
