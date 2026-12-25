// The destructive guard for what the agent types into a running process. It judges text, it does
// not emulate a line editor or a shell. The rule and what it never covers are in the crate
// README, "Typed input guard".

/// How much of what the agent typed is kept for the next judgement.
const KEPT_TYPED_BYTES: usize = 4 * 1024;
/// How far a reading that starts inside the text runs before it ends at the next blank, so that a
/// large paste is judged quickly.
const PART_BYTES: usize = 256;
/// The characters at the start of a line from which a further reading starts: a program may have
/// taken the ones before as its keys.
const HEAD_BYTES: usize = 3;
/// Commands that are one bare word. A reading from inside a line does not put one in command
/// position, because prose and code name them.
const BARE_WORDS: [&str; 4] = ["reboot", "shutdown", "halt", "poweroff"];
/// First words that are commands: the programs that only print or search their arguments, and
/// the words that run another command. A line that begins with one is not read from inside that
/// word, where its arguments would stop being its data.
const KNOWN_FIRST_WORDS: &[&str] = &[
    "echo", "printf", "grep", "egrep", "fgrep", "rg", "git", "!", "{", "if", "then", "elif",
    "else", "while", "until", "do", "sudo", "doas", "env", "exec", "nohup", "command", "time",
    "nice", "xargs", "timeout",
];
const TYPED_NOTE: &str = "Nothing from this call was sent; send the command as one line.";

#[derive(Default)]
struct TypedInput {
    /// Held by agent input from its judgement to its delivery (or queueing), and by the delivery
    /// of held input, so nothing is judged while other agent bytes are on the way.
    gate: tokio::sync::Mutex<()>,
    /// Where a script file named by typed input is looked up.
    workspace_root: Mutex<std::path::PathBuf>,
    /// What the agent typed and had written that no line end or Ctrl-C has finished.
    kept: Mutex<Vec<u8>>,
}

impl BgShell {
    /// Why `input` may not be written after what the agent already typed into the process and
    /// after `held`, its input still waiting for a person.
    fn typed_refusal(&self, held: Vec<u8>, input: &[u8], eof: bool) -> Option<String> {
        let mut before = lock_recover(&self.typed.kept, "background_shell.typed").clone();
        before.extend(held);
        let root = lock_recover(&self.typed.workspace_root, "background_shell.typed").clone();
        call_refusal(&before, input, eof, &root)
    }

    /// Keeps agent input that was written. A person's input is not kept.
    fn record_agent_input(&self, input: &[u8]) {
        keep_typed(
            &mut lock_recover(&self.typed.kept, "background_shell.typed"),
            input,
        );
    }

    /// Agent input waiting for a person to go idle, under the lease it would be written with.
    fn held_agent_input(&self, epoch: u64) -> Vec<u8> {
        lock_recover(&self.human, "background_shell.human")
            .queue
            .iter()
            .filter(|queued| queued.epoch == epoch)
            .flat_map(|queued| queued.bytes.iter().copied())
            .collect()
    }
}

/// Adds one written call to what is kept. A line end starts afresh, unless backslashes continue
/// the line past it, as does Ctrl-C, which drops the unfinished line in the program; only the last
/// [`KEPT_TYPED_BYTES`] stay.
fn keep_typed(kept: &mut Vec<u8>, input: &[u8]) {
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
fn continues(before: &[u8], end: u8) -> bool {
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

/// Why a call's `input` is refused after `before`, the agent text it follows. Its own bytes are
/// judged on every call. With `before` they are judged when they end a line or the input: CR, LF,
/// Ctrl-D, or the `eof` operation.
fn call_refusal(before: &[u8], input: &[u8], eof: bool, workspace_root: &Path) -> Option<String> {
    let alone = without_power_names(&String::from_utf8_lossy(input));
    if let Some(refusal) = typed_command_refusal(&alone, workspace_root) {
        return Some(format!("{refusal} {TYPED_NOTE}"));
    }
    if !eof && !input.iter().any(|&b| matches!(b, b'\r' | b'\n' | 4)) {
        return None;
    }
    typed_text_refusal(&[before, input].concat(), workspace_root)
}

/// Why typed text is refused: any reading of it is catastrophic. The whole text gets every refusal
/// of the shell tool, a part of it the catastrophic commands only.
fn typed_text_refusal(text: &[u8], workspace_root: &Path) -> Option<String> {
    let whole = typed_forms(&String::from_utf8_lossy(text));
    if let Some(refusal) = whole
        .iter()
        .find_map(|form| typed_command_refusal(form, workspace_root))
    {
        return Some(format!("{refusal} {TYPED_NOTE}"));
    }
    part_starts(text)
        .into_iter()
        .find_map(|start| {
            typed_forms(&String::from_utf8_lossy(part_from(text, start)))
                .iter()
                .flat_map(|form| typed_readings(form))
                .filter(|command| !leads_with_bare_word(command))
                .find_map(|command| rightkit_agent_policy::catastrophic_reason(&command))
        })
        .map(|reason| {
            format!(
                "Blocked by destructive guard ({reason}): this input is refused in any mode. {TYPED_NOTE}"
            )
        })
}

fn leads_with_bare_word(command: &str) -> bool {
    let word = command
        .trim_start()
        .split(|c: char| !c.is_ascii_alphabetic())
        .next()
        .unwrap_or_default();
    BARE_WORDS
        .iter()
        .any(|bare| word.eq_ignore_ascii_case(bare))
}

/// The text as typed; when it holds erase keys, with them applied; and each of those with what
/// follows Ctrl-A or Home at the front of its line. [`typed_readings`] takes the control keys out
/// of each.
fn typed_forms(text: &str) -> Vec<String> {
    let mut forms = vec![text.to_string()];
    if text.contains(['\u{8}', '\u{7f}', '\u{15}', '\u{17}']) {
        forms.push(erased(text, true));
        forms.push(erased(text, false));
        forms.dedup();
    }
    let moved: Vec<String> = forms
        .iter()
        .map(|form| fronted(form))
        .filter(|moved| !forms.contains(moved))
        .collect();
    forms.extend(moved);
    forms.iter().map(|form| without_power_names(form)).collect()
}

/// `text` with each bare power word that is a name there, not a command, replaced by `_`: one
/// that no other word precedes and that has `(` before it, or `(`, `)` or `=` after it.
fn without_power_names(text: &str) -> String {
    let in_word = |c: char| c.is_ascii_alphanumeric() || c == '_';
    let blank = [' ', '\t'];
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(first) = rest.chars().next() {
        let length = if in_word(first) {
            rest.find(|c: char| !in_word(c)).unwrap_or(rest.len())
        } else {
            first.len_utf8()
        };
        let (word, after) = rest.split_at(length);
        let named = BARE_WORDS
            .iter()
            .any(|bare| word.eq_ignore_ascii_case(bare))
            && {
                let before = out.trim_end_matches(blank);
                !before.ends_with(in_word)
                    && (before.ends_with('(')
                        || after.trim_start_matches(blank).starts_with(['(', ')', '=']))
            };
        out.push_str(if named { "_" } else { word });
        rest = after;
    }
    out
}

/// `text` with what is typed after Ctrl-A or Home moved to the front of its line.
fn fronted(text: &str) -> String {
    let mut marked = text.to_string();
    for home in ["\u{1b}[H", "\u{1b}OH", "\u{1b}[1~"] {
        marked = marked.replace(home, "\u{1}");
    }
    marked
        .split_inclusive(['\r', '\n'])
        .map(|line| {
            let (typed, end) = line.split_at(line.trim_end_matches(['\r', '\n']).len());
            typed.split('\u{1}').rev().collect::<String>() + end
        })
        .collect()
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

/// Where a further reading of `text` starts: right after a control key, at the start of a line,
/// and, unless the line begins with a known command, at the rest of its first [`HEAD_BYTES`]
/// characters.
fn part_starts(text: &[u8]) -> Vec<usize> {
    let mut starts = Vec::new();
    let (mut in_line, mut head, mut after_control) = (0, HEAD_BYTES, false);
    for (at, &byte) in text.iter().enumerate() {
        if in_line == 0 {
            head = if begins_with_known_word(&text[at..]) {
                1
            } else {
                HEAD_BYTES
            };
        }
        if in_line < head || after_control {
            starts.push(at);
        }
        after_control = byte.is_ascii_control() && byte != b'\t';
        in_line = if matches!(byte, b'\r' | b'\n') {
            0
        } else {
            in_line + 1
        };
    }
    starts
}

fn begins_with_known_word(line: &[u8]) -> bool {
    // A "(" directly before the word opens a group and does not change which command it is.
    let from = line
        .iter()
        .position(|&b| b != b' ' && b != b'\t' && b != b'(')
        .unwrap_or(line.len());
    let word = line[from..]
        .split(|&b| b.is_ascii_whitespace() || b.is_ascii_control())
        .next()
        .unwrap_or_default();
    KNOWN_FIRST_WORDS
        .iter()
        .any(|known| known.as_bytes() == word)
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

    /// Types the calls in turn, each judged after what is kept of those before it.
    fn refused(calls: &[&str]) -> bool {
        let mut kept: Vec<u8> = Vec::new();
        calls.iter().any(|call| {
            let refusal = call_refusal(&kept, call.as_bytes(), false, Path::new(""));
            keep_typed(&mut kept, call.as_bytes());
            refusal.is_some()
        })
    }

    #[test]
    fn a_line_end_starts_afresh_and_the_last_four_kilobytes_stay() {
        let mut kept = Vec::new();
        keep_typed(&mut kept, b"ls\rrm ");
        keep_typed(&mut kept, b"-rf ");
        assert_eq!(kept, b"rm -rf ");
        keep_typed(&mut kept, b"x\n");
        assert!(kept.is_empty());
        keep_typed(&mut kept, b"ab");
        keep_typed(&mut kept, &[b'c'; KEPT_TYPED_BYTES - 1]);
        assert_eq!(kept.len(), KEPT_TYPED_BYTES);
        assert_eq!(kept[0], b'b');
    }

    #[test]
    fn a_continued_line_is_kept() {
        let mut kept = Vec::new();
        keep_typed(&mut kept, b"ls\nrm -rf \\\r\n");
        assert_eq!(kept, b"rm -rf \\\r\n");
        keep_typed(&mut kept, b"a\\\\\n");
        assert!(kept.is_empty());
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
    fn text_after_home_goes_to_the_front_of_its_line() {
        assert_eq!(fronted("m -rf /\u{1}r\r"), "rm -rf /\r");
        assert_eq!(fronted("ls\nm x\u{1b}[Hr"), "ls\nrm x");
    }

    #[test]
    fn any_catastrophic_reading_is_refused() {
        for calls in [
            &["rm -rf ", "~\r"][..],
            &["q", "rm -rf ", "~\r"],
            &["qrm -rf ~\r"],
            &["rm -rf \u{16}", "\u{15} ~\r"],
            &["rm -rf \\\n", "/\n"],
            &["rm -rf \\", "\r", "~\r"],
            &["m -rf /", "\u{1}", "r\r"],
            &["m -rf /\u{1b}[1~r\r"],
            &["sudo reboot\r"],
            &["qsudo reboot\r"],
            &["ls; reboot\r"],
            &["shutdown -h now\r"],
            &["(systemctl reboot)\r"],
            &["sudo reboot)\r"],
        ] {
            assert!(refused(calls), "{calls:?}");
        }
    }

    #[test]
    fn ordinary_typed_text_is_not_refused() {
        for calls in [
            &["i", "hello world", "\u{1b}", ":wq\r"][..],
            &["\u{1b}[B", "\u{1b}[A", "j", "\u{4}"],
            &[
                "i",
                "We reboot the server on Monday.\r",
                "fn shutdown() {\r",
            ],
            &["We reboot the server on Monday.\r"],
            &["a reboot is due\r"],
            &["fn shutdown() {\r"],
            &["s.shutdown()\r"],
            &["register(shutdown)\r"],
            &["shutdown = True\r"],
            &["rm -rf build\n"],
            &["grep \"rm -rf /\" docs\r"],
            &["sudo grep \"rm -rf /\" docs\r"],
            &["echo \"done & reboot\"\r"],
            &["git commit -m \"remove rm -rf / example\"\r"],
        ] {
            assert!(!refused(calls), "{calls:?}");
        }
    }
}

#[cfg(test)]
mod kept_line_tests {
    use super::keep_typed;

    #[test]
    fn an_interrupted_line_is_not_kept() {
        let mut kept = Vec::new();
        keep_typed(&mut kept, b"unfinished");
        keep_typed(&mut kept, b"\x03");
        assert!(kept.is_empty());
        keep_typed(&mut kept, b"\x03next");
        assert_eq!(kept, b"next");
    }
}
