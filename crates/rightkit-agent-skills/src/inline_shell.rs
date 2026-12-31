//! Inline shell expansion for custom commands and prompts (A208).
//!
//! Claude Code semantics: a custom command body may embed shell commands that
//! run before the prompt is sent and whose output replaces the marker. Claude
//! Code spells it !`cmd` (<https://code.claude.com/docs/en/slash-commands>,
//! "Bash command execution"); the host also accepts `!{cmd}` (pi inline-bash).
//!
//! This module only parses and splices. Running a command is delegated to a
//! caller-supplied [`ShellRunner`] that MUST route through the normal shell
//! permission policy; nothing here approves a command. A runner that cannot
//! obtain approval returns [`ShellOutcome::Denied`], and the marker is replaced
//! by a visible placeholder (the command is never run and never silently
//! dropped).

/// Result of asking the permission-gated runner to execute one command.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ShellOutcome {
    /// Command ran; stdout (already size-bounded by the runner).
    Output(String),
    /// Policy denied or approval was not granted; command did not run.
    Denied(String),
    /// Command was approved but failed to run or exited non-zero.
    Failed(String),
}

/// Executes a command under the normal shell permission policy.
pub trait ShellRunner {
    fn run(&mut self, command: &str) -> ShellOutcome;
}

impl<F: FnMut(&str) -> ShellOutcome> ShellRunner for F {
    fn run(&mut self, command: &str) -> ShellOutcome {
        self(command)
    }
}

/// One marker found in a template.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InlineShellMarker {
    pub start: usize,
    pub end: usize,
    pub command: String,
}

/// Find `!{cmd}` (brace-balanced) and backtick-form markers, left to right. A marker starts the
/// text or follows whitespace, so the `!` that ends a macro name in prose is not one.
pub fn find_markers(template: &str) -> Vec<InlineShellMarker> {
    let bytes = template.as_bytes();
    let mut out = Vec::new();
    let mut i = 0;
    while i + 1 < bytes.len() {
        let starts_word = |at: usize| {
            template[..at]
                .chars()
                .next_back()
                .is_none_or(char::is_whitespace)
        };
        if bytes[i] == b'!' && (bytes[i + 1] == b'{' || bytes[i + 1] == b'`') && starts_word(i) {
            let open = bytes[i + 1];
            let body = i + 2;
            let end = if open == b'`' {
                template[body..].find('`').map(|p| body + p)
            } else {
                let mut depth = 1usize;
                let mut found = None;
                for (off, b) in bytes[body..].iter().enumerate() {
                    match b {
                        b'{' => depth += 1,
                        b'}' => {
                            depth -= 1;
                            if depth == 0 {
                                found = Some(body + off);
                                break;
                            }
                        }
                        _ => {}
                    }
                }
                found
            };
            if let Some(close) = end {
                let command = template[body..close].trim().to_string();
                if !command.is_empty() {
                    out.push(InlineShellMarker {
                        start: i,
                        end: close + 1,
                        command,
                    });
                    i = close + 1;
                    continue;
                }
            }
        }
        i += 1;
    }
    out
}

/// A command's output without its last line end, `\n` or the `\r\n` of a Windows shell.
pub fn without_line_end(text: &str) -> &str {
    let text = text.strip_suffix('\n').unwrap_or(text);
    text.strip_suffix('\r').unwrap_or(text)
}

/// Expand every marker through `runner`. Output loses one trailing newline.
/// Denied/failed commands become bracketed placeholders.
pub fn expand(template: &str, runner: &mut dyn ShellRunner) -> String {
    let markers = find_markers(template);
    let mut out = String::with_capacity(template.len());
    let mut cursor = 0;
    for m in markers {
        out.push_str(&template[cursor..m.start]);
        match runner.run(&m.command) {
            ShellOutcome::Output(text) => {
                out.push_str(without_line_end(&text));
            }
            ShellOutcome::Denied(reason) => {
                out.push_str(&format!("[command not run: {reason}: {}]", m.command));
            }
            ShellOutcome::Failed(reason) => {
                out.push_str(&format!("[command failed: {reason}: {}]", m.command));
            }
        }
        cursor = m.end;
    }
    out.push_str(&template[cursor..]);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn expands_brace_and_backtick_markers() {
        let mut seen = Vec::new();
        let mut runner = |c: &str| {
            seen.push(c.to_string());
            ShellOutcome::Output(format!("<{c}>\n"))
        };
        let out = expand("a !{git status} b !`ls -la` c", &mut runner);
        assert_eq!(out, "a <git status> b <ls -la> c");
        assert_eq!(seen, vec!["git status", "ls -la"]);
    }

    #[test]
    fn only_the_last_line_end_goes_on_every_system() {
        for (text, kept) in [
            ("a\n", "a"),
            ("a\r\n", "a"),
            ("a\r\nb\n\n", "a\r\nb\n"),
            ("a", "a"),
            ("", ""),
        ] {
            assert_eq!(without_line_end(text), kept, "{text:?}");
        }
    }

    #[test]
    fn a_macro_name_in_backticks_is_prose() {
        assert!(find_markers("Replace `println!` with `tracing::info!` here").is_empty());
        assert!(find_markers("use `!` to negate, or vec!{1}").is_empty());
        assert_eq!(find_markers("!`ls`\nthen !`pwd`").len(), 2);
    }

    #[test]
    fn nested_braces_stay_in_command() {
        let m = find_markers("x !{echo ${HOME} {a}} y");
        assert_eq!(m.len(), 1);
        assert_eq!(m[0].command, "echo ${HOME} {a}");
    }

    #[test]
    fn denied_command_is_never_expanded_and_is_visible() {
        let mut runner = |_: &str| ShellOutcome::Denied("approval required".into());
        let out = expand("run !{rm -rf x} now", &mut runner);
        assert_eq!(
            out,
            "run [command not run: approval required: rm -rf x] now"
        );
    }

    #[test]
    fn failed_command_is_visible() {
        let mut runner = |_: &str| ShellOutcome::Failed("exit 2".into());
        assert!(expand("!{false}", &mut runner).contains("command failed: exit 2"));
    }

    #[test]
    fn unterminated_and_empty_markers_are_literal() {
        let mut runner = |_: &str| ShellOutcome::Output("X".into());
        assert_eq!(expand("a !{oops", &mut runner), "a !{oops");
        assert_eq!(expand("a !{} b", &mut runner), "a !{} b");
        assert_eq!(expand("wow! {x}", &mut runner), "wow! {x}");
    }
}
