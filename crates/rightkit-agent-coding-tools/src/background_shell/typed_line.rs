// What has been typed into a process and not yet run. A guard that judges one call's bytes can be
// passed a command in two calls, so the unfinished command is kept per process and judged with the
// new bytes. This only adds refusals: each call's own bytes are still judged by themselves.

/// The most bytes of one unfinished command; input that would pass it cannot be checked.
const MAX_UNFINISHED_BYTES: usize = 128 * 1024;

#[derive(Default)]
struct TypedInput {
    /// Held by agent input from its judgement to its delivery (or queueing), and by the delivery
    /// of queued input, so nothing is judged while other agent bytes are on the way.
    gate: tokio::sync::Mutex<()>,
    /// Delivered bytes of the command the process has not run yet, human input included.
    unfinished: Mutex<Vec<u8>>,
}

impl BgShell {
    fn reads_terminal(&self) -> bool {
        matches!(
            self.execution_channel(),
            rightkit_sandbox::execution::ExecutionChannel::Pty(_)
        )
    }

    fn record_typed_input(&self, input: &[u8]) {
        let terminal = self.reads_terminal();
        let mut kept = lock_recover(&self.typed.unfinished, "background_shell.typed");
        kept.extend_from_slice(input);
        let run = kept.len() - unfinished_command(&kept, terminal).len();
        kept.drain(..run);
        kept.truncate(MAX_UNFINISHED_BYTES + 1);
    }

    /// The command that new agent input would continue: what was delivered, then what is held for
    /// a typing human under the current lease (a stale write is dropped, not delivered).
    async fn unfinished_input(&self) -> Vec<u8> {
        let epoch = self.lease.lock().await.epoch;
        let mut typed = lock_recover(&self.typed.unfinished, "background_shell.typed").clone();
        for queued in &lock_recover(&self.human, "background_shell.human").queue {
            if queued.epoch == epoch {
                typed.extend_from_slice(&queued.bytes);
            }
        }
        unfinished_command(&typed, self.reads_terminal()).to_vec()
    }
}

/// The end of `typed` that is a command not yet run: after the last line end that neither follows
/// a continuation backslash nor falls inside a quote. A terminal also ends a line on Return,
/// applies the editing keys and drops the command on Ctrl-C; a pipe takes those as bytes.
fn unfinished_command(typed: &[u8], terminal: bool) -> &[u8] {
    let (mut start, mut line_start, mut quote) = (0, 0, None);
    for (at, &byte) in typed.iter().enumerate() {
        if !(byte == b'\n' || (terminal && byte == b'\r')) {
            continue;
        }
        let segment = &typed[line_start..at];
        if terminal && segment.contains(&3) {
            start = line_start;
            quote = None;
        }
        let line = String::from_utf8_lossy(segment);
        let continued = if terminal {
            line_stays_open(&edited_text(&line, true), &mut quote)
        } else {
            line_stays_open(&line, &mut quote)
        };
        line_start = at + 1;
        if !continued && quote.is_none() {
            start = line_start;
        }
    }
    &typed[start..]
}

/// Follows the quotes of one line into `quote`; true when it ends in a continuation backslash.
fn line_stays_open(line: &str, quote: &mut Option<char>) -> bool {
    let mut chars = line.chars();
    let mut previous = ' ';
    while let Some(c) = chars.next() {
        match (*quote, c) {
            (Some('\''), '\'') => *quote = None,
            (Some('\''), _) => {}
            (_, '\\') => {
                if chars.next().is_none() {
                    return true;
                }
            }
            (Some(open), c) if c == open => *quote = None,
            (Some(_), _) => {}
            (None, '\'' | '"' | '`') => *quote = Some(c),
            (None, '#') if previous.is_whitespace() => break,
            (None, _) => {}
        }
        previous = c;
    }
    false
}

/// The text a terminal hands on after its editing keys: Backspace and DEL erase a character,
/// Ctrl-U the line, Ctrl-W a word, and Ctrl-C drops the line with the lines it continues. A line
/// already ended is not erased. Escape sequences are left out. Ctrl-W stops at a space when
/// `word_is_spaced` (bash, macOS), and otherwise at punctuation too (a Linux terminal).
fn edited_text(text: &str, word_is_spaced: bool) -> String {
    fn drop_line(out: &mut String) {
        out.truncate(out.rfind('\n').map_or(0, |at| at + 1));
    }
    let in_word = |c: char| {
        if word_is_spaced {
            !c.is_whitespace()
        } else {
            c.is_alphanumeric() || c == '_'
        }
    };
    let mut out = String::with_capacity(text.len());
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '\u{1b}' => match chars.peek() {
                Some('[' | 'O') => {
                    chars.next();
                    while let Some(&next) = chars.peek() {
                        if next.is_control() {
                            break;
                        }
                        chars.next();
                        if ('\u{40}'..='\u{7e}').contains(&next) {
                            break;
                        }
                    }
                }
                Some(next) if !next.is_control() => {
                    chars.next();
                }
                _ => {}
            },
            '\u{8}' | '\u{7f}' => {
                if !out.ends_with('\n') {
                    out.pop();
                }
            }
            '\u{15}' => drop_line(&mut out),
            '\u{3}' => {
                drop_line(&mut out);
                while out.ends_with("\\\n") {
                    out.pop();
                    drop_line(&mut out);
                }
            }
            '\u{17}' => {
                while out
                    .chars()
                    .next_back()
                    .is_some_and(|c| c != '\n' && !in_word(c))
                {
                    out.pop();
                }
                while out
                    .chars()
                    .next_back()
                    .is_some_and(|c| c != '\n' && in_word(c))
                {
                    out.pop();
                }
            }
            c => out.push(c),
        }
    }
    out
}

/// `text` with each backslash-newline taken out, as a shell reads it.
fn joined_lines(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut backslashes = 0usize;
    for c in text.chars() {
        if c == '\n' && backslashes % 2 == 1 {
            out.pop();
            backslashes = 0;
            continue;
        }
        backslashes = if c == '\\' { backslashes + 1 } else { 0 };
        out.push(c);
    }
    out
}

/// Why typed input is refused once it is read with `prior`, the unfinished command already typed
/// into the process.
fn pending_input_refusal(
    prior: &[u8],
    input: &[u8],
    terminal: bool,
    workspace_root: &Path,
) -> Option<String> {
    const NOTE: &str = "It was read together with the unfinished line already typed into this process; nothing from this call was sent.";
    if prior.len() + input.len() > MAX_UNFINISHED_BYTES {
        return Some(format!(
            "Blocked by destructive guard (the unfinished command is too long to check). {NOTE}"
        ));
    }
    let line_start = |to: usize| {
        prior[..to]
            .iter()
            .rposition(|&b| b == b'\n' || (terminal && b == b'\r'))
            .map_or(0, |at| at + 1)
    };
    let last_line = line_start(prior.len());
    let mut continued_from = last_line;
    while continued_from > 0
        && prior[..continued_from - 1]
            .iter()
            .rev()
            .take_while(|&&b| b == b'\\')
            .count()
            % 2
            == 1
    {
        continued_from = line_start(continued_from - 1);
    }
    let note = |refusal: String| {
        if prior.is_empty() {
            refusal
        } else {
            format!("{refusal} {NOTE}")
        }
    };
    // The whole unfinished command, and its last line alone: an earlier quote or backslash that
    // the process does not take as open must not hide the line being typed.
    let mut starts = vec![0, continued_from, last_line];
    starts.dedup();
    for start in starts {
        let sent = [&prior[start..], input].concat();
        let mut text = String::from_utf8_lossy(&sent).replace("\r\n", "\n");
        if terminal {
            text = text.replace('\r', "\n");
        }
        let mut commands = vec![edited_text(&text, true), edited_text(&text, false)];
        if !terminal {
            commands.push(text.clone());
        }
        commands.dedup();
        for command in commands {
            if let Some(refusal) = typed_command_refusal(&joined_lines(&command), workspace_root) {
                return Some(note(refusal));
            }
        }
        if start == 0 && joined_lines(&text).split('\n').any(keys_rewrite_unapplied) {
            return Some(note(
                "Blocked by destructive guard (line-editing keys change the typed text, so it cannot be checked): send the finished line without them.".to_string(),
            ));
        }
    }
    None
}

#[cfg(test)]
mod typed_line_tests {
    use super::*;

    #[test]
    fn a_terminal_ends_a_line_on_return_and_a_pipe_does_not() {
        assert_eq!(unfinished_command(b"ls\rrm ", true), b"rm ");
        assert_eq!(unfinished_command(b"ls\rrm ", false), b"ls\rrm ");
    }

    #[test]
    fn continuation_and_open_quote_keep_the_command() {
        for typed in [&b"rm -rf \\\n"[..], b"echo \"a\n", b"echo 'a\nb"] {
            assert_eq!(unfinished_command(typed, false), typed);
        }
        assert_eq!(unfinished_command(b"echo \"a\"\nls", false), b"ls");
        assert_eq!(unfinished_command(b"echo \\\\\n", false), b"");
    }

    #[test]
    fn editing_keys_are_applied_within_a_line() {
        assert_eq!(edited_text("rm -rf /x\u{7f}", true), "rm -rf /");
        assert_eq!(edited_text("echo a\u{15}ls", true), "ls");
        assert_eq!(edited_text("rm -rf /tmp\u{17}", true), "rm -rf ");
        assert_eq!(edited_text("rm -rf /tmp\u{17}", false), "rm -rf /");
        assert_eq!(edited_text("a\n\u{7f}\u{15}b", true), "a\nb");
    }
}
