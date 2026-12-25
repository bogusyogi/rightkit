// The destructive guard for what the agent types into a running process. It judges text, it does
// not emulate a line editor or a shell. The rule and what it never covers are in the crate
// README, "Typed input guard".

/// How much of what the agent typed is kept for the next judgement.
const KEPT_TYPED_BYTES: usize = 4 * 1024;
/// How far a reading that starts inside the text runs before it ends at the next blank, so that a
/// large paste is judged quickly.
const PART_BYTES: usize = 256;
const TYPED_NOTE: &str = "Nothing from this call was sent; send the command as one line.";

#[derive(Default)]
struct TypedInput {
    /// Held by agent input from its judgement to its delivery (or queueing), and by the delivery
    /// of held input, so nothing is judged while other agent bytes are on the way.
    gate: tokio::sync::Mutex<()>,
    /// Where a script file named by typed input is looked up.
    workspace_root: Mutex<std::path::PathBuf>,
    /// What the agent typed and had written since its last line end, one entry per call.
    calls: Mutex<Vec<Vec<u8>>>,
}

impl BgShell {
    /// Why `input` may not be written after what the agent already typed into the process and
    /// after `held`, its input still waiting for a person. Only input that ends a line or the
    /// input is judged: CR, LF, Ctrl-D, or the `eof` operation.
    fn typed_refusal(&self, held: Vec<Vec<u8>>, input: &[u8], eof: bool) -> Option<String> {
        if !eof && !input.iter().any(|&b| matches!(b, b'\r' | b'\n' | 4)) {
            return None;
        }
        let mut calls = lock_recover(&self.typed.calls, "background_shell.typed").clone();
        calls.extend(held);
        calls.push(input.to_vec());
        let root = lock_recover(&self.typed.workspace_root, "background_shell.typed").clone();
        typed_text_refusal(&calls, &root)
    }

    /// Keeps agent input that was written. A person's input is not kept.
    fn record_agent_input(&self, input: &[u8]) {
        keep_typed(
            &mut lock_recover(&self.typed.calls, "background_shell.typed"),
            input,
        );
    }

    /// Agent input waiting for a person to go idle, under the lease it would be written with.
    fn held_agent_input(&self, epoch: u64) -> Vec<Vec<u8>> {
        lock_recover(&self.human, "background_shell.human")
            .queue
            .iter()
            .filter(|queued| queued.epoch == epoch)
            .map(|queued| queued.bytes.clone())
            .collect()
    }
}

/// Adds one written call to what is kept: a line end starts afresh, as does Ctrl-C, which drops
/// the unfinished line in the program; only the last [`KEPT_TYPED_BYTES`] stay.
fn keep_typed(calls: &mut Vec<Vec<u8>>, input: &[u8]) {
    let rest = match input.iter().rposition(|&b| matches!(b, b'\r' | b'\n' | 3)) {
        Some(at) => {
            calls.clear();
            &input[at + 1..]
        }
        None => input,
    };
    if !rest.is_empty() {
        calls.push(rest.to_vec());
    }
    let mut excess = calls
        .iter()
        .map(Vec::len)
        .sum::<usize>()
        .saturating_sub(KEPT_TYPED_BYTES);
    while excess > 0 {
        if calls[0].len() <= excess {
            excess -= calls.remove(0).len();
        } else {
            calls[0].drain(..excess);
            excess = 0;
        }
    }
}

/// Why typed text, given as the calls it was typed in, is refused: any reading of it is
/// catastrophic. The whole text gets every refusal of the shell tool, a part of it the
/// catastrophic commands only.
fn typed_text_refusal(calls: &[Vec<u8>], workspace_root: &Path) -> Option<String> {
    let text = calls.concat();
    let whole = typed_forms(&String::from_utf8_lossy(&text));
    if let Some(refusal) = whole
        .iter()
        .find_map(|form| typed_command_refusal(form, workspace_root))
    {
        return Some(format!("{refusal} {TYPED_NOTE}"));
    }
    part_starts(calls, &text)
        .into_iter()
        .find_map(|start| {
            typed_forms(&String::from_utf8_lossy(part_from(&text, start)))
                .iter()
                .flat_map(|form| typed_readings(form))
                .find_map(|command| rightkit_agent_policy::catastrophic_reason(&command))
        })
        .map(|reason| {
            format!(
                "Blocked by destructive guard ({reason}): this input is refused in any mode. {TYPED_NOTE}"
            )
        })
}

/// The text as typed and, when it holds erase keys, with them applied. [`typed_readings`] takes
/// the control keys out of each.
fn typed_forms(text: &str) -> Vec<String> {
    let mut forms = vec![text.to_string()];
    if text.contains(['\u{8}', '\u{7f}', '\u{15}', '\u{17}']) {
        forms.push(erased(text, true));
        forms.push(erased(text, false));
        forms.dedup();
    }
    forms
}

/// `text` with Backspace, Ctrl-U and Ctrl-W applied within its line. Ctrl-W takes a word back to
/// a blank when `to_blank` (bash, macOS), and to punctuation otherwise (a Linux terminal).
fn erased(text: &str, to_blank: bool) -> String {
    let ends_line = |c: char| c == '\r' || c == '\n';
    let in_word = |c: char| {
        if to_blank {
            !c.is_whitespace()
        } else {
            c.is_alphanumeric() || c == '_'
        }
    };
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
        match c {
            '\u{8}' | '\u{7f}' => {
                if !out.ends_with(ends_line) {
                    out.pop();
                }
            }
            '\u{15}' => out.truncate(out.rfind(ends_line).map_or(0, |at| at + 1)),
            '\u{17}' => {
                for word in [false, true] {
                    while out
                        .chars()
                        .next_back()
                        .is_some_and(|c| !ends_line(c) && in_word(c) == word)
                    {
                        out.pop();
                    }
                }
            }
            c => out.push(c),
        }
    }
    out
}

/// Where a further reading of `text` starts: at each word (also after a control key), at each
/// call, and after the first one or two keys of a line, which a program may have taken without a
/// line end.
fn part_starts(calls: &[Vec<u8>], text: &[u8]) -> std::collections::BTreeSet<usize> {
    let mut starts = std::collections::BTreeSet::new();
    let mut call_start = 0;
    for call in calls {
        starts.insert(call_start);
        call_start += call.len();
    }
    let blank = |b: u8| b.is_ascii_whitespace() || b.is_ascii_control();
    let mut line_head = true;
    for (at, &byte) in text.iter().enumerate() {
        if blank(byte) {
            line_head |= byte.is_ascii_control() && byte != b'\t';
        } else if at == 0 || blank(text[at - 1]) {
            starts.insert(at);
            if line_head {
                let keys = text[at..]
                    .iter()
                    .take(2)
                    .take_while(|&&key| key.is_ascii_alphabetic() || key == b':')
                    .count();
                starts.extend(at + 1..=at + keys);
                line_head = false;
            }
        }
    }
    starts
}

/// The part of `text` from `start`: [`PART_BYTES`], then on to the next blank or control key, so
/// that no word is cut short.
fn part_from(text: &[u8], start: usize) -> &[u8] {
    let after = text.len().min(start + PART_BYTES);
    let end = text[after..]
        .iter()
        .position(|&b| b.is_ascii_whitespace() || b.is_ascii_control())
        .map_or(text.len(), |more| after + more);
    &text[start..end]
}

#[cfg(test)]
mod typed_line_tests {
    use super::*;

    fn refused(calls: &[&str]) -> bool {
        let calls: Vec<Vec<u8>> = calls.iter().map(|call| call.as_bytes().to_vec()).collect();
        typed_text_refusal(&calls, Path::new("")).is_some()
    }

    #[test]
    fn a_line_end_starts_afresh_and_the_last_four_kilobytes_stay() {
        let mut calls = Vec::new();
        keep_typed(&mut calls, b"ls\rrm ");
        keep_typed(&mut calls, b"-rf ");
        assert_eq!(calls.concat(), b"rm -rf ");
        keep_typed(&mut calls, b"x\n");
        assert!(calls.is_empty());
        keep_typed(&mut calls, b"ab");
        keep_typed(&mut calls, &[b'c'; KEPT_TYPED_BYTES - 1]);
        assert_eq!(calls.concat().len(), KEPT_TYPED_BYTES);
        assert_eq!(calls[0], b"b");
    }

    #[test]
    fn erase_keys_are_applied_within_a_line() {
        assert_eq!(erased("rm -rf /x\u{7f}", true), "rm -rf /");
        assert_eq!(erased("echo a\u{15}ls", true), "ls");
        assert_eq!(erased("rm -rf /tmp\u{17}", true), "rm -rf ");
        assert_eq!(erased("rm -rf /tmp\u{17}", false), "rm -rf /");
        assert_eq!(erased("a\n\u{7f}\u{15}b", true), "a\nb");
    }

    #[test]
    fn any_catastrophic_reading_is_refused() {
        assert!(refused(&["rm -rf ", "~\r"]));
        assert!(refused(&["q", "rm -rf ", "~\r"]));
        assert!(refused(&["qrm -rf ~\r"]));
        assert!(refused(&["rm -rf \u{16}", "\u{15} ~\r"]));
        assert!(refused(&["j", "j", " ", "q", "rm -rf ~\r"]));
    }

    #[test]
    fn ordinary_typed_text_is_not_refused() {
        assert!(!refused(&["i", "hello world", "\u{1b}", ":wq\r"]));
        assert!(!refused(&["\u{1b}[B", "\u{1b}[A", "j", "\u{4}"]));
        assert!(!refused(&["s.shutdown()\r"]));
        assert!(!refused(&["rm -rf build\n"]));
    }
}

#[cfg(test)]
mod kept_line_tests {
    use super::keep_typed;

    #[test]
    fn an_interrupted_line_is_not_kept() {
        let mut calls = Vec::new();
        keep_typed(&mut calls, b"unfinished");
        keep_typed(&mut calls, b"\x03");
        assert!(calls.is_empty());
        keep_typed(&mut calls, b"\x03next");
        assert_eq!(calls, [b"next".to_vec()]);
    }
}
