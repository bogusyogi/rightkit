use super::*;

// The destructive guard for what the agent types into a running process. It judges text, it does
// not emulate a line editor or a shell. The rule and what it never covers are in the crate
// README, "Typed input guard".

/// How much of what the agent typed is kept for the next judgement.
pub const KEPT_TYPED_BYTES: usize = 4 * 1024;

/// Adds one written call to what is kept. A line end starts afresh, unless backslashes continue
/// the line past it, as does Ctrl-C, which drops the unfinished line in the program; only the last
/// [`KEPT_TYPED_BYTES`] stay.
pub fn keep_typed(kept: &mut Vec<u8>, input: &[u8]) {
    kept.extend_from_slice(input);
    let finished = (0..kept.len())
        .rev()
        .find(|&at| match kept[at] {
            3 => true,
            end @ (b'\r' | b'\n') => !continues(&kept[..at], end),
            _ => false,
        })
        .map_or(0, |at| at + 1);
    let dropped = finished.max(kept.len().saturating_sub(KEPT_TYPED_BYTES));
    kept.drain(..dropped);
}

/// Whether the line end `end`, typed after `before`, continues the line: it follows an odd number
/// of backslashes. CR LF is one line end.
pub fn continues(before: &[u8], end: u8) -> bool {
    let before = if end == b'\n' && before.ends_with(b"\r") {
        &before[..before.len() - 1]
    } else {
        before
    };
    before
        .iter()
        .rev()
        .take_while(|&&byte| byte == b'\\')
        .count()
        % 2
        == 1
}

impl BgShell {
    /// Why `input` may not be written after what the agent already typed into the process and
    /// after `held`, its input still waiting for a person.
    pub fn typed_refusal(&self, held: Vec<u8>, input: &[u8], eof: bool) -> Option<String> {
        let mut before = lock_recover(&self.typed.kept, "background_shell.typed").clone();
        before.extend(held);
        let root = lock_recover(&self.typed.workspace_root, "background_shell.typed").clone();
        (self.typed.judge)(&before, input, eof, &root)
    }

    /// Keeps agent input that was written. A person's input is not kept.
    pub fn record_agent_input(&self, input: &[u8]) {
        keep_typed(
            &mut lock_recover(&self.typed.kept, "background_shell.typed"),
            input,
        );
    }

    /// Agent input waiting for a person to go idle, under the lease it would be written with.
    pub fn held_agent_input(&self, epoch: u64) -> Vec<u8> {
        lock_recover(&self.human, "background_shell.human")
            .queue
            .iter()
            .filter(|queued| queued.epoch == epoch)
            .flat_map(|queued| queued.bytes.iter().copied())
            .collect()
    }
}
