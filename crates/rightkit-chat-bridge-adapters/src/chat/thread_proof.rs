//! A multiplexed process proves the harness, never its thread. For one plain
//! send, require a fresh roster challenge in that thread's tool output followed
//! by its exact, still open tool call. A receipt never grants transcript access,
//! approval, offline reply authority, or a user's words. As for the Claude
//! registry, the account's own on-disk harness records must be trustworthy.

use super::Caller;
use super::Store;
use super::said;
use serde_json::Value;
use serde_json::json;
use std::io::Read;
use std::io::Seek;
use std::io::SeekFrom;
use std::time::Duration;
use std::time::Instant;

pub const FOLDER: &str = "thread-proofs";

pub const REFUSED: &str = "No fresh matching tool call in this thread. Nothing sent. Run @cli@ chat peers --proof again, then alone in the next tool call, every quote kept: @cli@ chat reply --proof ID 'message-id' -- 'text' (or send --proof ID 'recipient' -- 'text'). For several lines or an apostrophe replace -- 'text' with --stdin <<'PROOF', the text, and a last line PROOF; in PowerShell pipe @' text '@ into --stdin.";

pub fn now() -> i64 {
    rightkit_time::unix_millis_now() / 1000
}

pub fn fresh(at: i64, now: i64, ttl: i64) -> bool {
    (0..=ttl).contains(&now.saturating_sub(at))
}

pub fn has_line(text: &str, mark: &str) -> bool {
    text.lines().any(|line| line == mark)
}

/// Whether `text`, a tool's own output, shows `mark` as a word of its own: alone on a line, or
/// quoted in a list or a JSON string, as a call that filters or prints its result shows it.
pub fn shows_mark(text: &str, mark: &str) -> bool {
    let word = |c: char| c.is_ascii_alphanumeric() || matches!(c, '-' | '_');
    !mark.is_empty()
        && text.match_indices(mark).any(|(at, _)| {
            let before = &text[..at];
            (before.ends_with("\\n") || !before.ends_with(word))
                && !text[at + mark.len()..].starts_with(word)
        })
}

/// The whole commands that send exactly `body`: nothing in them is expanded by the shell, so the
/// call in the transcript shows the text that was sent.
pub fn commands(cli: &str, verb: &str, nonce: &str, to: &str, body: &str) -> Vec<String> {
    let head = format!("{cli} chat {verb} --proof {nonce} '{to}'");
    if body.is_empty() || to.is_empty() || to.contains(['\'', '\r', '\n']) {
        return Vec::new();
    }
    let mut all = Vec::new();
    if !body.contains(['\'', '\r', '\n']) {
        all.push(format!("{head} -- '{body}'"));
    }
    let body = body.replace("\r\n", "\n");
    if !body.contains('\r') {
        // The text may not close its own quoting: the rest of it would be run as commands.
        if !has_line(&body, "PROOF") {
            all.push(format!("{head} --stdin <<'PROOF'\n{body}\nPROOF"));
        }
        if !body.lines().any(|line| line.trim_start().starts_with("'@")) {
            all.push(format!("@'\n{body}\n'@ | {head} --stdin"));
        }
    }
    all
}

/// How a call may name the program that is checking it: the bare name, or this executable's own
/// absolute path as `sh` or PowerShell runs it. A path the shell would read another way has no
/// spelling, and neither has any other program.
pub fn spellings(cli: &str, exe: Option<&std::path::Path>) -> Vec<String> {
    let mut all = vec![cli.to_owned()];
    let named =
        exe.filter(|p| p.is_absolute() && p.file_stem().and_then(|s| s.to_str()) == Some(cli));
    let Some(path) = named.and_then(|p| p.to_str()) else {
        return all;
    };
    if path
        .bytes()
        .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'/' | b'\\' | b':' | b'.' | b'_' | b'-'))
    {
        all.push(path.to_owned());
    }
    if path.chars().any(char::is_control) {
        return all;
    }
    // PowerShell runs a quoted path only after `&`.
    if !path.contains('\'') {
        all.push(format!("'{path}'"));
        all.push(format!("& '{path}'"));
    }
    if !path.contains(['"', '$', '`', '!']) {
        all.push(format!("\"{path}\""));
        all.push(format!("& \"{path}\""));
    }
    all
}

/// Whether the call `said` in a transcript is one of `cmds`, whatever its line ends.
pub fn is_command(said: &str, cmds: &[String]) -> bool {
    let said = said.replace("\r\n", "\n");
    let said = said.strip_suffix('\n').unwrap_or(&said);
    cmds.iter().any(|cmd| cmd == said)
}

pub fn codex_command(p: &Value, cmds: &[String]) -> bool {
    match (p["type"].as_str(), p["name"].as_str()) {
        (Some("function_call"), Some("exec_command")) => p["arguments"]
            .as_str()
            .and_then(|s| serde_json::from_str::<Value>(s).ok())
            .is_some_and(|args| args["cmd"].as_str().is_some_and(|s| is_command(s, cmds))),
        (Some("custom_tool_call"), Some("exec")) => {
            // Recognize complete direct calls only. Do not search snippets,
            // quoted examples or arbitrary programs for a command substring.
            let Some(input) = p["input"].as_str() else {
                return false;
            };
            let input = input.trim().trim_end_matches(';');
            cmds.iter().any(|cmd| {
                let literal = json!(cmd);
                let invocation = format!("await tools.exec_command({{cmd:{literal}}})");
                input == format!("text(({invocation}).output)")
                    || input == format!("text({invocation})")
            })
        }
        _ => false,
    }
}

pub fn matches_send(kind: &str, rows: &[Value], mark: &str, cmds: &[String], now: i64) -> bool {
    let mut receipt = false;
    let mut active = false;
    for row in rows {
        if active
            && (row["type"] == "USER_INPUT"
                || row["type"] == "turn_context"
                || row["type"] == "event_msg"
                    && matches!(
                        row["payload"]["type"].as_str(),
                        Some("turn_aborted" | "task_complete" | "turn_complete" | "user_message")
                    ))
        {
            return false;
        }
        let (is_result, is_call, time) = match kind {
            "codex" if row["type"] == "response_item" => {
                let p = &row["payload"];
                let result = matches!(
                    p["type"].as_str(),
                    Some("custom_tool_call_output" | "function_call_output")
                );
                let call = matches!(
                    p["type"].as_str(),
                    Some("custom_tool_call" | "function_call")
                );
                if active && (call || result) {
                    return false;
                }
                let output = &p["output"];
                let marked = output.as_str().is_some_and(|s| shows_mark(s, mark))
                    || output.as_array().is_some_and(|a| {
                        a.iter().any(|v| {
                            v["type"] == "input_text"
                                && v["text"].as_str().is_some_and(|s| shows_mark(s, mark))
                        })
                    });
                (
                    result && marked,
                    call && codex_command(p, cmds),
                    &row["timestamp"],
                )
            }
            "antigravity" if row["source"] == "MODEL" => {
                if active {
                    return false;
                }
                let output = row["type"] == "GENERIC"
                    && row["status"] == "DONE"
                    && row["exit_code"] == 0
                    && row["content"].as_str().is_some_and(|s| shows_mark(s, mark));
                let call = row["type"] == "PLANNER_RESPONSE"
                    && row["tool_calls"].as_array().is_some_and(|a| {
                        let [tool] = a.as_slice() else { return false };
                        tool["name"] == "run_command"
                            && tool["args"]["CommandLine"].as_str().is_some_and(|s| {
                                is_command(s, cmds)
                                    || serde_json::from_str::<String>(s)
                                        .is_ok_and(|c| is_command(&c, cmds))
                            })
                    });
                (output, call, &row["created_at"])
            }
            _ => continue,
        };
        if is_result {
            if receipt {
                return false;
            }
            receipt = true;
        }
        if is_call {
            if !receipt
                || active
                || !time
                    .as_str()
                    .and_then(rightkit_time::DateTime::parse_rfc3339)
                    .is_some_and(|at| fresh(at.unix_seconds(), now, 30))
            {
                return false;
            }
            active = true;
        }
    }
    active
}

pub fn transcript(kind: &str, session: &str) -> Option<Vec<Value>> {
    if !said::valid_id(session) {
        return None;
    }
    let home = super::account_home();
    let (path, root) = match kind {
        "codex" => {
            let path = said::codex_rollout(session)?;
            if !path
                .file_name()?
                .to_str()?
                .ends_with(&format!("-{session}.jsonl"))
            {
                return None;
            }
            (path, home.join(".codex/sessions"))
        }
        "antigravity" => (said::antigravity_transcript(session)?, home.join(".gemini")),
        _ => return None,
    };
    let canonical = path.canonicalize().ok()?;
    let relative = path.strip_prefix(&root).ok()?;
    if !relative
        .components()
        .all(|c| matches!(c, std::path::Component::Normal(_)))
        || canonical != root.canonicalize().ok()?.join(relative)
    {
        return None;
    }
    let mut file = std::fs::File::open(canonical).ok()?;
    let meta = file.metadata().ok()?;
    if !meta.is_file() {
        return None;
    }
    let start = meta.len().saturating_sub(1024 * 1024);
    file.seek(SeekFrom::Start(start)).ok()?;
    let mut bytes = Vec::new();
    // The chat may add rows meanwhile: only what the file held when it was measured is read.
    file.take(meta.len() - start).read_to_end(&mut bytes).ok()?;
    bytes
        .split(|b| *b == b'\n')
        .skip(usize::from(start != 0))
        .filter(|line| !line.is_empty())
        .map(|line| serde_json::from_slice(line).ok())
        .collect()
}

thread_local! {
    // Only identify() can set the nearest harness. The send trace is unique
    // per command. It never changes Caller.detected, even inside this scope.
    pub static HARNESS: std::cell::RefCell<Option<(String,String)>> = const { std::cell::RefCell::new(None) };
    pub static SEND: std::cell::RefCell<Option<(String,String,String)>> = const { std::cell::RefCell::new(None) };
}

pub fn remember(entry: Option<(&str, &str)>) {
    HARNESS
        .with(|slot| *slot.borrow_mut() = entry.map(|(id, kind)| (id.to_owned(), kind.to_owned())));
}

pub fn harness(id: &str) -> Option<String> {
    HARNESS.with(|slot| {
        slot.borrow()
            .as_ref()
            .filter(|(session, _)| session == id)
            .map(|(_, kind)| kind.clone())
    })
}

pub fn sender(caller: &Caller) -> Result<String, String> {
    harness(&caller.id)
        .filter(|kind| {
            matches!(kind.as_str(), "codex" | "antigravity")
                && !caller.detected
                && caller.id != super::CLI_CALLER_ID
                && said::valid_id(&caller.id)
        })
        .ok_or_else(|| "This proof needs a Codex or Antigravity tool call.".into())
}

pub fn issue(store: &Store, caller: &Caller) -> Result<String, String> {
    let kind = sender(caller)?;
    let nonce = super::new_trace_id();
    let path = store.record_path(FOLDER, &caller.id);
    store
        .save_thread_proof(
            &path,
            &json!({"nonce":nonce,"at":now(),"session":caller.id,"kind":kind}),
        )
        .map_err(|_| "Could not save a one-use chat proof.")?;
    Ok(format!("chat-proof {nonce}"))
}

pub fn verify(
    store: &Store,
    caller: &Caller,
    trace: &str,
    verb: &str,
    nonce: &str,
    to: &str,
    body: &str,
) -> Result<(), String> {
    let kind = sender(caller)?;
    let path = store.record_path(FOLDER, &caller.id);
    let at = now();
    let record: Value = store.read_record(&path).ok_or(REFUSED)?;
    if nonce.len() != 36
        || !nonce.bytes().all(|c| c.is_ascii_hexdigit() || c == b'-')
        || record["session"] != caller.id
        || record["kind"] != kind
        || record["nonce"] != nonce
        || !record["at"].as_i64().is_some_and(|ts| fresh(ts, at, 120))
    {
        return Err(REFUSED.into());
    }
    let cli = &super::brand::brand().cli;
    let exe = std::env::current_exe().ok();
    let cmds: Vec<String> = spellings(cli, exe.as_deref())
        .iter()
        .flat_map(|name| commands(name, verb, nonce, to, body))
        .collect();
    if cmds.is_empty() {
        return Err(REFUSED.into());
    }
    let mark = format!("chat-proof {nonce}");
    // The chat's program may still be writing the row of this very call.
    rightkit_wait::named("chat proof row")
        .poll_until(
            Instant::now() + Duration::from_millis(1500),
            Duration::from_millis(100),
            || {
                transcript(&kind, &caller.id)
                    .is_some_and(|rows| matches_send(&kind, &rows, &mark, &cmds, now()))
                    .then_some(())
            },
        )
        .ok_or(REFUSED)?;
    store
        .consume_thread_proof(&path, &record)
        .map_err(|_| REFUSED)?;
    SEND.with(|slot| *slot.borrow_mut() = Some((trace.to_owned(), caller.id.clone(), kind)));
    super::trace::mark(store, trace, "sender.proof", "live_thread_call");
    Ok(())
}

pub fn take(trace: &str, session: &str) -> Option<String> {
    SEND.with(|slot| {
        slot.borrow_mut()
            .take()
            .filter(|(id, s, _)| id == trace && s == session)
            .map(|(_, _, kind)| kind)
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    const MARK: &str = "chat-proof 11fda3b0-3a41-40b6-8a15-51c053159b5e";
    const CMD: &str =
        "pulse chat send --proof 11fda3b0-3a41-40b6-8a15-51c053159b5e 'prana' -- 'report'";

    #[test]
    fn codex_requires_the_actual_open_send_after_its_own_tool_result() {
        let output = json!({"type":"response_item","payload":{"type":"custom_tool_call_output",
            "call_id":"prev","output":[{"type":"input_text","text":format!("peers\n{MARK}\n")}]}});
        let input = format!(
            "text((await tools.exec_command({{cmd:{}}})).output)",
            json!(CMD)
        );
        let call = json!({"type":"response_item","timestamp":"2026-01-01T00:00:00Z",
            "payload":{"type":"custom_tool_call","name":"exec","call_id":"send1","input":input}});
        let end = json!({"type":"response_item","payload":{"type":"custom_tool_call_output","call_id":"send1"}});
        let live = [output.clone(), call.clone()];
        assert!(matches_send(
            "codex",
            &live,
            MARK,
            &[CMD.into()],
            1767225600
        ));
        assert!(!matches_send(
            "codex",
            &live,
            MARK,
            &[CMD.into()],
            1767225660
        ));
        assert!(!matches_send(
            "codex",
            &live,
            MARK,
            &["other".into()],
            1767225600
        ));
        assert!(!matches_send(
            "codex",
            &live,
            "other thread",
            &[CMD.into()],
            1767225600
        ));
        assert!(!matches_send(
            "codex",
            std::slice::from_ref(&call),
            MARK,
            &[CMD.into()],
            1767225600
        ));
        assert!(!matches_send(
            "codex",
            &[output.clone(), call.clone(), call.clone()],
            MARK,
            &[CMD.into()],
            1767225600
        ));
        assert!(!matches_send(
            "codex",
            &[output, call, end],
            MARK,
            &[CMD.into()],
            1767225600
        ));
    }

    #[test]
    fn a_mark_quoted_in_a_calls_output_counts_and_a_longer_word_does_not() {
        for shown in [
            MARK.to_owned(),
            format!("peers\n{MARK}\nend"),
            json!([MARK]).to_string(),
            json!(["prana\tcodex\tbusy", MARK]).to_string(),
            json!({"exit_code":0,"output":format!("peers\n{MARK}\nend")}).to_string(),
        ] {
            assert!(shows_mark(&shown, MARK), "{shown}");
        }
        for shown in [
            format!("{MARK}0"),
            format!("{MARK}-1"),
            format!("no{MARK}"),
            MARK[..MARK.len() - 1].to_owned(),
            String::new(),
        ] {
            assert!(!shows_mark(&shown, MARK), "{shown}");
        }
        // The shape a Codex chat's filtered peers call leaves in its transcript.
        let output = json!({"type":"response_item","payload":{"type":"custom_tool_call_output",
            "call_id":"prev","output":[
                {"type":"input_text","text":"Script completed\nWall time 1.2 seconds\nOutput:\n"},
                {"type":"input_text","text":json!([MARK]).to_string()}]}});
        let input = format!(
            "text((await tools.exec_command({{cmd:{}}})).output)\n",
            json!(CMD)
        );
        let call = json!({"type":"response_item","timestamp":"2026-01-01T00:00:00Z",
            "payload":{"type":"custom_tool_call","name":"exec","input":input}});
        let cmds = [CMD.to_owned()];
        assert!(matches_send(
            "codex",
            &[output, call.clone()],
            MARK,
            &cmds,
            1767225600
        ));
        assert!(!matches_send("codex", &[call], MARK, &cmds, 1767225600));
    }
    #[test]
    fn agy_requires_one_live_model_command_and_a_prior_tool_receipt() {
        let output = json!({"type":"GENERIC","source":"MODEL","status":"DONE","exit_code":0,
            "content":format!("Command output:\n{MARK}\n")});
        let call = json!({"type":"PLANNER_RESPONSE","source":"MODEL","created_at":"2026-01-01T00:00:00Z",
            "tool_calls":[{"name":"run_command","args":{"CommandLine":json!(CMD).to_string()}}]});
        assert!(matches_send(
            "antigravity",
            &[output.clone(), call.clone()],
            MARK,
            &[CMD.into()],
            1767225600
        ));
        assert!(!matches_send(
            "antigravity",
            &[output.clone(), call.clone(), output.clone()],
            MARK,
            &[CMD.into()],
            1767225600
        ));
        let mut wrong = call.clone();
        wrong["source"] = json!("USER");
        assert!(!matches_send(
            "antigravity",
            &[output, wrong],
            MARK,
            &[CMD.into()],
            1767225600
        ));
    }

    #[test]
    fn a_long_text_is_proven_only_by_the_whole_quoted_command() {
        const NONCE: &str = "11fda3b0-3a41-40b6-8a15-51c053159b5e";
        let body = "it's two\nlines, $HOME and `date` stay text";
        let cmds = commands("pulse", "send", NONCE, "prana", body);
        let bash =
            format!("pulse chat send --proof {NONCE} 'prana' --stdin <<'PROOF'\n{body}\nPROOF");
        let shell = format!("@'\n{body}\n'@ | pulse chat send --proof {NONCE} 'prana' --stdin");
        assert_eq!(cmds, [bash.clone(), shell.clone()]);
        let agy = |line: &str| {
            [
                json!({"type":"GENERIC","source":"MODEL","status":"DONE","exit_code":0,"content":MARK}),
                json!({"type":"PLANNER_RESPONSE","source":"MODEL","created_at":"2026-01-01T00:00:00Z",
                    "tool_calls":[{"name":"run_command","args":{"CommandLine":line}}]}),
            ]
        };
        let proven = |line: &str| matches_send("antigravity", &agy(line), MARK, &cmds, 1767225600);
        assert!(proven(&bash));
        assert!(proven(&shell.replace('\n', "\r\n")));
        assert!(proven(&json!(bash).to_string()));
        assert!(!proven(&bash.replace("two", "three")));
        assert!(!proven(&bash.replace("<<'PROOF'", "<<PROOF")));
        assert!(!proven(&format!("{bash}\necho more")));
        assert!(!proven(&format!(
            "cat note | pulse chat send --proof {NONCE} 'prana' --stdin"
        )));
    }

    #[test]
    fn a_text_that_would_close_its_own_quoting_has_no_such_command() {
        let of = |body: &str| commands("pulse", "send", "n", "prana", body);
        assert!(!of("a\nPROOF\nrm x").iter().any(|c| c.contains("<<")));
        assert!(!of("a\n'@ ; rm x").iter().any(|c| c.starts_with("@'")));
        assert!(of("a\rb").is_empty());
        assert!(commands("pulse", "send", "n", "a'b", "text").is_empty());
    }

    #[cfg(windows)]
    const EXE: &str = r"C:\Users\a\AppData\Local\Programs\Pulse\Helpers\pulse.exe";
    #[cfg(not(windows))]
    const EXE: &str = "/Applications/Pulse.app/Contents/Helpers/pulse";

    #[test]
    fn this_executables_own_literal_path_proves_a_send_and_no_other_path_does() {
        const NONCE: &str = "11fda3b0-3a41-40b6-8a15-51c053159b5e";
        let body = "it's two\nlines";
        let cmds: Vec<String> = spellings("pulse", Some(std::path::Path::new(EXE)))
            .iter()
            .flat_map(|name| commands(name, "send", NONCE, "prana", body))
            .collect();
        let proven = |line: &str| {
            let output = json!({"type":"response_item","payload":{"type":"function_call_output",
                "call_id":"prev","output":format!("peers\n{MARK}\n")}});
            let args = json!({"cmd":line}).to_string();
            let call = json!({"type":"response_item","timestamp":"2026-01-01T00:00:00Z",
                "payload":{"type":"function_call","name":"exec_command","arguments":args}});
            matches_send("codex", &[output, call], MARK, &cmds, 1767225600)
        };
        let sh = |name: &str| {
            format!("{name} chat send --proof {NONCE} 'prana' --stdin <<'PROOF'\n{body}\nPROOF")
        };
        let shell = |name: &str| {
            format!("@'\n{body}\n'@ | {name} chat send --proof {NONCE} 'prana' --stdin")
        };
        for name in ["pulse", EXE, &format!("'{EXE}'"), &format!("\"{EXE}\"")] {
            assert!(proven(&sh(name)), "{name}");
        }
        for name in [EXE, &format!("& '{EXE}'"), &format!("& \"{EXE}\"")] {
            assert!(proven(&shell(name)), "{name}");
        }
        for name in [
            "/tmp/pulse",
            r"C:\Temp\pulse.exe",
            "./pulse",
            "$PULSE",
            "Helpers/pulse",
            &format!("{EXE}x"),
            &format!("/tmp{EXE}"),
            &format!("env {EXE}"),
            &format!("cd /tmp && {EXE}"),
            &format!("'{EXE}"),
        ] {
            assert!(!proven(&sh(name)), "{name}");
        }
        assert!(!proven(&sh(EXE).replace("two", "three")));
        assert!(!proven(&format!("{}\necho more", sh(EXE))));
    }

    #[test]
    fn a_path_a_shell_would_change_or_another_program_has_no_spelling() {
        let of = |path: &str| spellings("pulse", Some(std::path::Path::new(path)));
        let root = if cfg!(windows) { r"C:\" } else { "/" };
        let spaced = format!("{root}My Apps{}pulse", std::path::MAIN_SEPARATOR);
        let all = of(&spaced);
        assert!(!all.contains(&spaced));
        assert!(all.contains(&format!("'{spaced}'")));
        let expanded = of(&format!("{root}$HOME{}pulse", std::path::MAIN_SEPARATOR));
        assert!(!expanded.iter().any(|name| name.contains('"')));
        assert!(expanded.iter().any(|name| name.contains('\'')));
        for other in [
            format!("{root}pulse-engine"),
            format!("{root}bash"),
            "pulse".into(),
            "bin/pulse".into(),
        ] {
            assert_eq!(of(&other), ["pulse"], "{other}");
        }
        assert_eq!(spellings("pulse", None), ["pulse"]);
    }

    #[test]
    fn a_message_header_shows_a_reply_this_check_accepts() {
        let origin = super::super::envelope::Origin {
            harness: "Claude".into(),
            chat: "peer".into(),
            machine: None,
            unverified: false,
            sender_verified: true,
            terminal: false,
            role: String::new(),
            said: Vec::new(),
            attachment: String::new(),
            notify: false,
        };
        let text = super::super::envelope::proven_header(&origin, "m-1", false, false);
        let cmds = commands(&super::super::envelope::cli(), "reply", "ID", "m-1", "text");
        let shown = cmds
            .iter()
            .filter(|cmd| text.contains(cmd.as_str()))
            .count();
        assert_eq!(shown, 2, "{text}");
        assert!(REFUSED.contains("chat reply --proof ID 'message-id' -- 'text'"));
    }

    #[test]
    fn terminal_and_cross_thread_claims_have_no_proof() {
        let mut caller = Caller {
            id: "worker".into(),
            name: "worker".into(),
            reply_socket: None,
            detected: false,
        };
        remember(None);
        assert!(sender(&caller).is_err());
        remember(Some(("parent", "codex")));
        assert!(sender(&caller).is_err());
        caller.id = "parent".into();
        assert_eq!(sender(&caller).unwrap(), "codex");
        assert!(take("other", "parent").is_none());
        remember(None);
    }

    #[test]
    fn a_second_thread_cannot_consume_the_first_threads_challenge() {
        let root = std::env::temp_dir().join(super::super::new_trace_id());
        let store = Store::new(&root);
        let mut caller = Caller {
            id: "first".into(),
            name: "worker".into(),
            reply_socket: None,
            detected: false,
        };
        remember(Some(("first", "codex")));
        let first = issue(&store, &caller).unwrap();
        let nonce = first.strip_prefix("chat-proof ").unwrap();
        caller.id = "second".into();
        remember(Some(("second", "codex")));
        let second = issue(&store, &caller).unwrap();
        assert_ne!(first, second);
        assert!(verify(&store, &caller, "trace", "send", nonce, "peer", "text").is_err());
        assert!(take("trace", "second").is_none());
        for (thread, mark) in [("first", first), ("second", second)] {
            let record: Value = store
                .read_record(&store.record_path(FOLDER, thread))
                .unwrap();
            assert_eq!(record["nonce"], mark.strip_prefix("chat-proof ").unwrap());
        }
        remember(None);
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn new_challenge_replaces_the_previous_one_and_consumption_is_exclusive() {
        let root = std::env::temp_dir().join(super::super::new_trace_id());
        let store = Store::new(&root);
        let path = store.record_path(FOLDER, "worker");
        let old = json!({"nonce":"first"});
        let current = json!({"nonce":"next"});
        store.save_thread_proof(&path, &old).unwrap();
        store.save_thread_proof(&path, &current).unwrap();
        assert!(store.consume_thread_proof(&path, &old).is_err());
        let consumed = std::thread::scope(|scope| {
            let other = scope.spawn(|| store.consume_thread_proof(&path, &current).is_ok());
            let one = store.consume_thread_proof(&path, &current).is_ok();
            (one, other.join().unwrap())
        });
        assert_ne!(consumed.0, consumed.1);
        assert!(store.consume_thread_proof(&path, &current).is_err());
        std::fs::remove_dir_all(root).unwrap();
    }
}
