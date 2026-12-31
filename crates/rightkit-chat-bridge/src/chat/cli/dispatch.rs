use super::*;

pub(super) fn host() -> &'static dyn CliHost {
    *HOST.get().expect("chat cli host is set by run")
}

/// `text` with the brand's command, display name and launcher program filled in.
pub(super) fn t(text: &str) -> String {
    super::super::brand::branded(text).replace("@launcher@", &brand().launcher)
}

/// Removes `flag VALUE` from `args` and returns the value; `Err` for a missing or repeated value.
pub(super) fn take_option(args: &mut Vec<String>, flag: &str) -> Result<Option<String>, String> {
    if let Some(index) = args.iter().position(|s| s == flag) {
        args.remove(index);
        if index >= args.len() || args[index].starts_with('-') {
            return Err(format!("{flag} requires a value"));
        }
        let value = args.remove(index);
        if args.iter().any(|s| s == flag) {
            return Err(format!("duplicate {flag}"));
        }
        Ok(Some(value))
    } else {
        Ok(None)
    }
}

/// `args` without `--as-chat <chat>` (looked for before a literal `--` only), and its value.
pub(super) fn take_as_chat(args: Vec<String>) -> Result<(Vec<String>, Option<String>), String> {
    let literal = args.iter().position(|a| a == "--").unwrap_or(args.len());
    let mut head: Vec<String> = args[..literal].to_vec();
    let tail: Vec<String> = args[literal..].to_vec();
    let chat = take_option(&mut head, "--as-chat")?;
    head.extend(tail);
    Ok((head, chat))
}

/// What the `peers` column says of a live chat: whether it is working now and what a message
/// does to it (`roster::reach_word`). `live` says only that its process runs (#625). A chat
/// whose listing gives no word (an older linked computer) says so rather than claim either.
fn live_shown(state: &str, word: &str) -> String {
    let does = match word {
        "wake" => "wakes when idle".to_string(),
        "queue" => "read at its next turn".to_string(),
        "hold" => "held for its user's approval".to_string(),
        _ => match word.split_once(':') {
            Some(("none", why)) => format!("not reachable: {why}"),
            Some(("hold", why)) => format!("held: {why}"),
            Some(("wait", why)) => format!("not pushed: {why}"),
            _ => "wake unknown (its computer does not say)".to_string(),
        },
    };
    format!("live, {state}, {does}")
}

pub fn run(args: Vec<String>, machine: bool, cli_host: &'static dyn CliHost) -> Result<(), String> {
    let _ = HOST.set(cli_host);
    // Register the app host on every command, including sends before the first hook.
    if args.first().is_none_or(|arg| arg != "hook")
        && let Err(error) = super::super::antigravity::register_host()
    {
        eprintln!(
            "{}: this Antigravity chat could not be recorded: {error}",
            cli_host.program()
        );
    }
    dispatch(args, machine).map_err(|e| t(&e))
}

pub(super) fn dispatch(mut args: Vec<String>, machine: bool) -> Result<(), String> {
    if args.is_empty() || matches!(args[0].as_str(), "help" | "--help" | "-h") {
        println!("{}", t(HELP));
        return Ok(());
    }
    let command = args.remove(0);
    let before_literal = args.iter().position(|a| a == "--").unwrap_or(args.len());
    let wants_help = args[..before_literal]
        .iter()
        .any(|a| a == "--help" || a == "-h");
    if wants_help && let Some(text) = subcommand_help(&command) {
        println!("{}", t(&text));
        return Ok(());
    }
    // The commands that route to other computers reach the paired ones through the engine's
    // device link (`chat::mesh`); a command that stays on this computer never asks.
    if matches!(
        command.as_str(),
        "peers"
            | "send"
            | "reply"
            | "said"
            | "status"
            | "receipts"
            | "receipt"
            | "trace"
            | "bridge-serve"
    ) && !args.iter().any(|a| a == "--local")
    {
        mesh::set_provider(std::sync::Arc::new(EngineMesh::default()));
    }
    match command.as_str() {
        "bridge-capabilities" if args.is_empty() => {
            println!("{}", json!({ "chatBridgeProtocol": 1 }));
            Ok(())
        }
        #[cfg(target_os = "linux")]
        "bridge-serve" if args.is_empty() => chat::cross_user::serve(),
        #[cfg(target_os = "linux")]
        "bridge-engine" if args.is_empty() => {
            let (method, params) = chat::cross_user::broker_request()?;
            let result = host().engine_call_waiting(&method, params, Duration::from_secs(75));
            let response = match result {
                Ok(value) => json!({ "ok": true, "result": value }),
                Err(error) => json!({ "ok": false, "error": format!("{error:?}") }),
            };
            println!("{response}");
            Ok(())
        }
        "peers" => {
            let local = args.iter().any(|a| a == "--local");
            let proof = args.iter().any(|a| a == "--proof");
            if proof && (machine || args.iter().any(|a| a == "--json")) {
                return Err("Use peers --proof in plain text mode.".into());
            }
            peers(local, machine)?;
            if proof {
                let (store, _) = open()?;
                let caller = sender(&store, None)?;
                println!("{}", chat::thread_proof::issue(&store, &caller)?);
            }
            Ok(())
        }
        "send" | "reply" if args.first().is_some_and(|a| a == "--proof") => {
            let (nonce, to, text) = match args.as_slice() {
                [_, nonce, to, separator, text] if separator == "--" => (nonce, to, text.clone()),
                [_, nonce, to, stdin] if stdin == "--stdin" => (nonce, to, stdin_text()?),
                _ => return Err(PROOF_HELP.into()),
            };
            let text = &text;
            if to.starts_with('-') {
                return Err(PROOF_HELP.into());
            }
            if command == "send" {
                send(to, text, None, machine, false, false, Some(nonce))
            } else {
                reply(to, text, &[], machine, Some(nonce))
            }
        }
        "send" => {
            let (args, as_chat) = take_as_chat(args)?;
            if let Some(chat) = as_chat {
                let _ = AS_CHAT.set(chat);
            }
            send_command(args, machine)
        }
        "trace" => chat::trace_view::run(args, machine),
        "trace-local" => chat::trace_view::local(args, machine),
        "receipts" => {
            let p = Parsed::new(
                args,
                &["--from", "--session", "--since"],
                &["--all", "--ack", "--json"],
            )?;
            let machine = machine || p.flag("--json");
            if !p.positional.is_empty() {
                return Err("receipts takes options only".into());
            }
            receipts_cmd(&p, machine)
        }
        "receipt" => {
            let p = Parsed::new(args, &[], &["--json"])?;
            let machine = machine || p.flag("--json");
            match p.positional.as_slice() {
                [id] => receipt_cmd(id, machine),
                _ => {
                    eprintln!("{}", t("usage: @cli@ chat receipt <message-id> [--json]"));
                    std::process::exit(2);
                }
            }
        }
        "receipt-post" => match args.as_slice() {
            [encoded] => receipt_post(encoded),
            _ => Err("receipt-post needs one base64 receipt".into()),
        },
        "reply" => {
            let mut p = Parsed::new(args, &["--file"], &["--stdin", "--json"])?;
            let machine = machine || p.flag("--json");
            let id = p
                .positional
                .first()
                .cloned()
                .ok_or_else(|| t(REPLY_USAGE))?;
            p.positional.remove(0);
            let files = p.files();
            let text = p.text_or_files(!files.is_empty())?;
            reply(&id, &text, &files, machine, None)
        }
        "said" => {
            let p = Parsed::new(args, &["--limit", "--local"], &["--json"])?;
            let machine = machine || p.flag("--json");
            let limit = match p.value("--limit") {
                Some(text) => text
                    .parse::<usize>()
                    .ok()
                    .filter(|n| *n > 0)
                    .ok_or("--limit needs a number of 1 or more")?,
                None => said::DEFAULT_LIMIT,
            };
            match (p.value("--local"), p.positional.as_slice()) {
                (Some(chat), []) => said_local(&chat, limit),
                (None, [target]) => said_cmd(target, limit, machine),
                _ => Err(SAID_USAGE.into()),
            }
        }
        "confirm" => {
            let p = Parsed::new(args, &["--summary"], &["--json"])?;
            if !p.literal.is_empty() {
                return Err("confirm only approves; run work separately after exit 0".into());
            }
            let machine = machine || p.flag("--json");
            match p.positional.as_slice() {
                [id] => confirm_cmd(id, p.value("--summary").as_deref(), machine),
                _ => Err(CONFIRM_USAGE.into()),
            }
        }
        "link" => {
            let option = format!("--{}", brand().cli);
            let cli = take_option(&mut args, &option)?;
            match args.as_slice() {
                [device, ssh] => link(device, ssh, cli.as_deref(), machine),
                _ => Err(format!("link needs <device> <ssh-host> [{option} PATH]")),
            }
        }
        "unlink" => match args.as_slice() {
            [device] => unlink(device),
            _ => Err("unlink needs one <device>".into()),
        },
        "status" => status(machine),
        "whoami" => {
            let p = Parsed::new(args, &[], &["--json"])?;
            if !p.positional.is_empty() {
                return Err("whoami takes --json only".into());
            }
            whoami(machine || p.flag("--json"))
        }
        "inbox" => {
            let p = Parsed::new(
                args,
                &["--from", "--session", "--refuse", "--reason", "--id"],
                &["--all", "--ack", "--json", "--self"],
            )?;
            let machine = machine || p.flag("--json");
            if !p.positional.is_empty() {
                return Err("inbox takes options only".into());
            }
            if p.flag("--self") && (p.value("--from").is_some() || p.value("--session").is_some()) {
                return Err("--self is the QA inbox: give no --from or --session".into());
            }
            match p.value("--id") {
                Some(id) => {
                    let other = ["--from", "--session", "--refuse", "--reason"]
                        .iter()
                        .any(|name| p.value(name).is_some())
                        || ["--self", "--all"].iter().any(|name| p.flag(name));
                    if other {
                        return Err(
                            "--id reads one message of the chat this command runs in: give no other option but --ack or --json"
                                .into(),
                        );
                    }
                    inbox_by_id(id.trim(), p.flag("--ack"), machine)
                }
                None => inbox(&p, machine),
            }
        }
        "codex-hook" => std::process::exit(chat::codex_hook::run_hook()),
        "claude-hook" => std::process::exit(chat::codex_hook::run_claude_hook()),
        // Run by a harness's @product@ plugin from its hooks (Muse): `@cli@ chat hook --harness muse`.
        "hook" => match take_option(&mut args, "--harness")? {
            Some(harness) if args.is_empty() => {
                std::process::exit(chat::codex_hook::run_harness_hook(&harness))
            }
            _ => Err("hook needs --harness <name>".into()),
        },
        "install" | "uninstall" => install::run(&command, args, machine),
        "hook-delivery" => hook_delivery(args, machine),
        "policy" => policy(args, machine),
        "plugins" => {
            let json = args.iter().any(|a| a == "--json");
            args.retain(|a| a != "--json");
            install::run_plugins(args, machine || json)
        }
        "post" => match args.as_slice() {
            [encoded] => post(encoded),
            _ => Err("post needs one base64 envelope".into()),
        },
        other => Err(format!("unknown chat command: {other}; use {COMMANDS}")),
    }
}

pub(super) fn subcommand_help(command: &str) -> Option<std::borrow::Cow<'static, str>> {
    // The trace help names the brand's command, so RightKit builds it at run time.
    if command == "trace" {
        return Some(chat::trace_view::help().into());
    }
    Some(match command {
        "peers" => {
            "usage: @cli@ chat peers [--local] [--json | --proof]

List every chat that can be messaged, here and on linked computers.
  --local  only chats on this computer
  --proof  print a one-use challenge for a Codex or Antigravity send or reply
           In a separate tool call use @cli@ chat send --proof ID 'recipient' -- 'text'
           or @cli@ chat reply --proof ID 'message-id' -- 'text'. No variables or files.
           Several lines or an apostrophe, in bash or zsh:
             @cli@ chat send --proof ID 'recipient' --stdin <<'PROOF'
             text
             PROOF
           and in PowerShell:
             @'
             text
             '@ | @cli@ chat send --proof ID 'recipient' --stdin
  --json   print JSON

example: @cli@ chat peers"
        }
        "send" => {
            "usage: @cli@ chat send <chat> [<text>...] [--file PATH]... [--from CHAT] [--even-if-stale] [--notify] [--stdin] [--json] [--]
       @cli@ chat send --to <chat> [--to <chat>...] [--device NAME] [--kind claude|codex|muse] [--all] [<text>...] [--from CHAT] [--notify] [--stdin] [--json] [--]
       @cli@ chat send --self [<text>...] [--from CHAT] [--stdin] [--json] [--]

Send text to a chat and print the receipt. Write agent to agent, machine-minimal: facts, ids, paths, commands, results; no greetings, recaps or human-style explanation.
<chat> is \"<chat> on <device>\"
exactly as `@cli@ chat peers` prints it, or <device>:<session-id> (<kind>:<session-id> for a chat on this computer).
@product@ chat is the only channel for messaging another agent chat, on this computer too: run `@cli@ chat peers` first and never take a recipient from a native agent list.
A name that matches more than one chat is refused (exit 2, code ambiguous_recipient) with every candidate listed (chat id, machine, harness, liveness, last activity); send to \"<chat> on <device>\" or the chat id. If exactly one candidate is live and the rest are stale, it goes to the live one and the receipt says so.
An idle Codex chat can receive messages within 6 hours of its last activity. An older or otherwise stale chat is refused (exit 2, code stale_recipient) unless --even-if-stale.
The receipt names the chat it went to (name, machine, id, harness, liveness, last activity).
  --even-if-stale  send to a chat that is stale or last active more than 6 hours ago
  --notify     no reply expected: the chat is told so and `@cli@ chat reply` to the message is
               refused. A linked computer must run a @product@ that says it takes these, else
               unsupported (nothing sent). Not with --file, --self or --proof
  --to CHAT      a chat to send to; repeat it for several
  --device NAME  every chat on that computer (a link's name, or this one's)
  --kind KIND    every chat of that kind (claude, codex, antigravity or muse)
  --all          every chat on every linked computer and here
  --self         this computer's own QA inbox, for QA that must send a real message and reach no
                 chat. It is the only recipient: no chat, --to, --device, --kind, --all, --file or
                 --even-if-stale with it, and every word is text. The send takes the path a send to
                 a chat takes (limits, sender proof and stamp, receipt, trace, Chat off refuses);
                 only the last step differs: the message is written to the QA inbox, the receipt is
                 `delivered`, and `@cli@ chat inbox --self` reads it. `--all` never reaches it and
                 `peers` never lists it.
  Selectors count only before the chat or the first word of text; after that they
  are text (`send \"<chat>\" use --all here` sends that text to one chat).
  Groups skip stale chats and this chat. Each chat gets its own message id and
  receipt; at most 50 chats per send. With any selector, --json prints an array of
  receipts, even for one chat; a single positional chat prints one object.
  --file PATH  send this file with the message; repeat it for several (at most 20, 2 GiB
               in all, no folders, no two with the same name). One chat on another
               computer reached over the device link, never a group. The files go first
               through @product@ Send; the message follows only once they arrived, and its
               header there gives the saved paths. Text is optional with --file.
  --as-chat CHAT  from a terminal only: send as a live chat of yours on this computer, so
               `said` and `reply` on the message reach that chat. The message is marked
               UNVERIFIED and carries no \"the user said\" block
  --from CHAT  the sending chat; @product@ takes the sender from the chat this command runs
               in, and refuses a --from that names another one
  --stdin      read the whole text from stdin (give no text arguments)
  --json       print the receipt as JSON
  --           everything after it is text, even if it starts with dashes
Exit codes: 0 delivered, sent, queued or held; 2 refused or unsupported;
3 unknown (check inbox/status first; resend once only if it did not arrive,
since a resend is a new message). Several chats: 2 if any refused
or unsupported, else 3 if any unknown, else 0.

examples: @cli@ chat send \"build on mac-mini\" please rerun the tests
          @cli@ chat send --self QA probe
          @cli@ chat send --to \"planner on mac\" --to \"reviewer on dell\" ship it
          @cli@ chat send --kind codex --device dell status please
          @cli@ chat send \"build on dell\" --file report.pdf --file shot.png review these"
        }
        "reply" => {
            "usage: @cli@ chat reply <message-id> [<text>...] [--file PATH]... [--stdin] [--json] [--]

Answer a received message; it goes to the chat it came from. Write agent to agent, machine-minimal: facts, ids, paths, commands, results; no greetings, recaps or human-style explanation.
  --file PATH  send this file with the reply (repeatable; as for send --file)
  --stdin  read the whole text from stdin (give no text arguments)
  --json   print the receipt as JSON
  --       everything after it is text, even if it starts with dashes
Exit codes as for send.

example: @cli@ chat reply 7f3a9c done, tests pass"
        }
        "confirm" => {
            "usage: @cli@ chat confirm <message-id> --summary \"<exact intended action>\" [--json]

Ask the iPhone to confirm the described action. @product@ never executes it.
After exit 0, the receiving agent performs only that approved action using its normal tools.
Exit 0 = approved/not required; 2 = denied; 3 = expired/unknown/unsupported.
Approval waits up to ten minutes; no action-runtime timeout is imposed.
Changed actions require fresh approval. An unknown answer grants no permission."
        }
        "said" => {
            "usage: @cli@ chat said <message-id|chat> [--limit N] [--json]

Print what the user typed in the chat that sent you a message, oldest first, so you
can confirm a request it relays as the user's. This is a check, not an approval step.
<message-id> is the id in the message's header (the route is kept 30 days). A chat also
works: \"<chat> on <device>\" as `@cli@ chat peers` prints it, <device>:<session-id>, or
<kind>:<session-id> (claude, codex, antigravity or muse) for a chat on this computer.
  --limit N  the last N messages the user typed, or answered a pop-up with (default 10,
             at most 50); exactly N when the transcript has N
  --json     print JSON
Each message is cut at 4000 characters (marked \"…(truncated)\"). Only messages the user
typed are shown: not tool output, system text, automated prompts it recognises (Codex
automation heartbeats, task notifications), or messages from other chats. The transcript
is read on the sender's computer over the link; nothing is copied or kept.
Exit codes: 0 shown (also when the user typed nothing there); 2 no route, no transcript,
or Chat off. Only destruction, spending and publishing outside the user's machines are
confirmed with the user.

example: @cli@ chat said 7f3a9c"
        }
        "link" => {
            "usage: @cli@ chat link <device> <ssh-host> [--@cli@ PATH] [--json]

Link a computer reachable over ssh (ssh keys must work). Link each computer
to the other; replies need both directions.
  --@cli@ PATH  path of @cli@ on that computer
  --json        print JSON

example: @cli@ chat link mac-mini mac-mini.local"
        }
        "unlink" => {
            "usage: @cli@ chat unlink <device>

Remove the link to a computer.

example: @cli@ chat unlink mac-mini"
        }
        "hook-delivery" => {
            "usage: @cli@ chat hook-delivery on|off|auto [--json]

Set how messages reach a busy Claude chat (the setting chatClaudeHookDelivery, the same key the
notch writes). on: through the @product@ plugin's hook. off: through the session socket. auto (the
default): the hook once a @product@ Claude plugin hook ran on this computer within 7 days.
  --json  print JSON

example: @cli@ chat hook-delivery auto"
        }
        "policy" => {
            "usage: @cli@ chat policy [list] [--json]
       @cli@ chat policy get <key> [--json]
       @cli@ chat policy set <key> on|off [--json]

Read or set the chat switches the notch does not publish, so `@cli@ settings` cannot reach them:
enabled, terminalChats, claudeProfiles, codexWakeIdle, claudeWakeIdle, museWakeIdle,
codexAppDelivery, codexHiddenDelivery, chatReceiptNotices, chatSocketFallback (all in policy.json).
set writes the switch at once, with no dry run, as hook-delivery does. Chat reads the file when it
needs the switch. claudeHookDelivery is set with hook-delivery.
  --json  print JSON

example: @cli@ chat policy set chatSocketFallback off"
        }
        "status" => {
            "usage: @cli@ chat status [--json]

Show the hub, chats on this computer and linked computers with their errors.
  --json  print JSON

example: @cli@ chat status"
        }
        "whoami" => {
            "usage: @cli@ chat whoami [--json]

Read-only. Show the processes above this command, whether each is a chat (and, if not, why
not: no registry file, wrong pid, start identity false, @product@'s own registration), the Claude
registry folders searched, whether CLAUDE_CODE_MESSAGING_SOCKET is set (never its value: only
its last six characters), and what the sender would be. Run it from the shell that fails to
send to show where the proof breaks. Prints no secret; session ids are cut to eight characters.
  --json  print JSON

example: @cli@ chat whoami"
        }
        "install" => {
            "usage: @cli@ chat install [--claude] [--codex] [--muse] [--antigravity] [--dry-run] [--json]

Install the @product@ skill for Claude and Codex (both when neither is named), register the @product@
plugin and its hooks in Claude Code and Codex with the shared installer, and install the @product@
plugin for Muse and native hooks for Antigravity when installed. Codex runs the hooks only after you approve them (open
Codex, run /hooks). For Muse it installs and approves the plugin (`muse plugins install`,
`muse plugins approve`).
  --claude   Claude only
  --codex    Codex only
  --muse     Muse only
  --antigravity   Antigravity hooks only
  --dry-run  show what would change
  --json     print JSON

example: @cli@ chat install --dry-run"
        }
        "plugins" => {
            "usage: @cli@ chat plugins [--status] [--dry-run] [--allow <harness>] [--decline <harness>] [--reset-declined] [--json]

Find the chat harnesses on this computer (Claude Code, Codex, Muse; other Claude profiles while
chatClaudeProfiles is on) and put @product@'s integration in each one that lacks it, the same steps
as `@cli@ chat install`. Nothing changes where it is already installed. Muse is installed only
after a yes: `--allow muse` records it and installs, `--decline muse` records a no that is not
asked again until `--reset-declined`. The notch runs this at start and now and then.
  --status          show what is found and installed, change nothing
  --allow <h>       the person said yes for <h> (muse), then install
  --decline <h>     the person said no for <h> (muse)
  --reset-declined  forget every no, so the next pass asks again
  --dry-run         show what would change
  --json            print JSON: harnesses (state: notFound, found, installed, approvalPending, declined, failed)

example: @cli@ chat plugins --status"
        }
        "uninstall" => {
            "usage: @cli@ chat uninstall [--claude] [--codex] [--muse] [--antigravity] [--dry-run] [--json]

Remove the @product@ skill and plugin for Claude Code and Codex and the @product@ plugin for Muse
(all when none is named).
  --claude   Claude only
  --codex    Codex only
  --muse     Muse only
  --antigravity   Antigravity hooks only
  --dry-run  show what would change
  --json     print JSON

example: @cli@ chat uninstall --dry-run"
        }
        "inbox" => {
            "usage: @cli@ chat inbox [--from CHAT|--session ID|--self] [--all] [--ack] [--refuse ID [--reason TEXT]] [--json]
       @cli@ chat inbox --id ID [--ack] [--json]

Show messages kept for a chat, and receipts for messages it sent. Unread ones only,
without marking them read. Acknowledged messages are released: their senders get a
receipt. Receipt lines are shown too (see `@cli@ chat receipts`). A Codex chat's hook output
the chat never showed in its transcript (the harness dropped it) is listed too, with its text;
--ack stops it being handed over again.
  --from CHAT    the chat whose inbox to show
  --session ID   an exact session id (also for chats no longer listed)
  --self         this computer's QA inbox, where `@cli@ chat send --self` delivers; not with
                 --from or --session; the output has the same shape
  --all          include read messages
  --ack          mark what was printed as read (and the receipts shown as read; a listed hook
                 body is not handed over again)
  --id ID        print one message this chat's hook claimed or handed over, kept for 24 hours;
                 only from inside that chat and changes nothing without --ack; with no other
                 option but --ack and --json
  --refuse ID    refuse one held message: it is no longer shown, and its sender
                 gets a refused receipt (with --reason TEXT, else a default reason)
  --json         print JSON

example: @cli@ chat inbox --ack"
        }
        "receipts" => {
            "usage: @cli@ chat receipts [--from CHAT|--session ID] [--since N] [--all] [--ack] [--json]

What happened to messages this chat sent, after their send receipt: delivered (it arrived
after a slow send that may have been reported unknown; do not send it again), seen (the chat's
hook wrote it for the model; Codex may have dropped it), picked-up (the message is in the chat's
transcript, or Codex took it from its queue), released (its owner read it
from the inbox), refused (its owner refused it, or the chat did, with the reason) or
expired (dropped unread, or not taken within 24 hours). Unread ones only, by default.
  --from CHAT    the sending chat
  --session ID   an exact session id
  --since N      receipts numbered after N (each line shows its number)
  --all          include read receipts
  --ack          mark what was printed as read
  --json         print JSON

example: @cli@ chat receipts --ack"
        }
        "receipt" => {
            "usage: @cli@ chat receipt <message-id> [--json]

One message's receipt state and reason, then any later receipt updates for it.
  --json   print JSON

example: @cli@ chat receipt 7f3a9c"
        }
        _ => return None,
    }
    .into())
}

pub(super) fn open() -> Result<(Store, chat::Identity), String> {
    let store = Store::open_default().map_err(|e| e.to_string())?;
    let me = local_identity(&store).map_err(|e| e.to_string())?;
    Ok((store, me))
}

/// The chat whose inbox or receipts a command reads: the one `--from` names, else the chat this
/// command runs in (`chat::identify`).
pub(super) fn caller(store: &Store, from: Option<&str>) -> Result<Caller, String> {
    let env = |name: &str| std::env::var(name).ok();
    identify(&roster::local_sessions(store), &env, from).map_err(|e| e.to_string())
}

/// Who a message from this command is from: the chat proven from this process
/// (`chat::identify`), else a plain terminal. `--from` cannot change it (#191): it is
/// accepted only when it names that same chat, and refused otherwise.
pub(super) fn sender(store: &Store, from: Option<&str>) -> Result<Caller, String> {
    sender_from_sessions(&roster::local_sessions(store), from)
}

pub(super) fn sender_from_sessions(
    sessions: &[chat::LocalSession],
    from: Option<&str>,
) -> Result<Caller, String> {
    let env = |name: &str| std::env::var(name).ok();
    let proven = identify(sessions, &env, None).map_err(|e| e.to_string())?;
    if let Some(wanted) = AS_CHAT.get() {
        if from.is_some() {
            return Err("give --from or --as-chat, not both; nothing was sent".to_string());
        }
        return as_chat_sender(sessions, &proven, wanted);
    }
    if let Some(named) = from {
        let named = identify(sessions, &env, Some(named)).map_err(|e| e.to_string())?;
        if named.id != proven.id {
            let runs_in = if proven.id == chat::CLI_CALLER_ID {
                "a terminal, not in a chat".to_string()
            } else {
                format!("the chat \"{}\"", proven.name)
            };
            return Err(format!(
                "--from names the chat \"{}\", but this command runs in {runs_in}; @product@ takes \
                 the sender from the calling process and refuses another chat's name, so \
                 nothing was sent",
                named.name
            ));
        }
    }
    Ok(proven)
}

/// The sender of a send that passes `--as-chat <chat>` (#795): a terminal speaking for a chat on
/// this computer. The chat must be one of this user's chats the roster lists (the same account
/// that runs this command) and live. The result is never `detected`: the envelope is not marked
/// verified and carries no stamped user words, so the receiver shows it UNVERIFIED. `said` and
/// `reply` on the message then use that chat's id. A command that runs inside a chat may name only
/// its own chat.
pub(super) fn as_chat_sender(
    sessions: &[chat::LocalSession],
    proven: &Caller,
    wanted: &str,
) -> Result<Caller, String> {
    let env = |name: &str| std::env::var(name).ok();
    let named = identify(sessions, &env, Some(wanted)).map_err(|e| e.to_string())?;
    if proven.id != chat::CLI_CALLER_ID {
        if proven.id == named.id {
            return Ok(proven.clone());
        }
        return Err(format!(
            "--as-chat is for a terminal; this command runs in the chat \"{}\", which cannot \
             speak for the chat \"{}\", so nothing was sent",
            proven.name, named.name
        ));
    }
    let live = sessions
        .iter()
        .find(|s| s.id == named.id)
        .is_some_and(|s| s.liveness == "live");
    if !live {
        return Err(format!(
            "--as-chat names the chat \"{}\", which is not live on this computer, so a \
             terminal cannot speak for it; nothing was sent",
            named.name
        ));
    }
    Ok(Caller {
        detected: false,
        ..named
    })
}

/// Each link's last poll result, read from `links::link_status`.
pub(super) fn link_states(store: &Store) -> Vec<links::LinkStatus> {
    links::link_status(store)
}

/// Device name to role (`computer`, `server`, `guest`) for every member this computer holds, from
/// the engine's `device.list` and `device.guest.list` (#503). Empty when it does not answer.
pub(super) fn member_roles() -> std::collections::HashMap<String, String> {
    let mut roles = std::collections::HashMap::new();
    for (method, key, fixed) in [
        ("device.list", "devices", None),
        ("device.guest.list", "guests", Some("guest")),
    ] {
        let Ok(answer) = host().engine_call_bounded(method, json!({}), mesh::PEERS_WAIT) else {
            continue;
        };
        for row in answer[key].as_array().into_iter().flatten() {
            if let Some(name) = row["name"].as_str() {
                let role = fixed.or(row["role"].as_str()).unwrap_or("computer");
                roles.insert(name.to_string(), role.to_string());
            }
        }
    }
    roles
}

pub(super) fn peers(local: bool, machine: bool) -> Result<(), String> {
    let (store, me) = open()?;
    // One sweep of the local chat folders for the whole answer (#560: this listing swept them up to
    // three times, and a linked computer asks for it about once a minute).
    let sessions = roster::local_sessions(&store);
    let mut list = if local {
        chat::local_peers_from(&store, &me, &sessions)
    } else {
        chat::listed_peers(&store, &me, mesh::PEERS_WAIT)
    };
    // App-owned threads, only those whose scope shows them to the chat this command runs in.
    let viewer = chat::identify(&sessions, &|name| std::env::var(name).ok(), None)
        .ok()
        .filter(|caller| caller.detected);
    list.extend(chat::return_address::listed(
        &store,
        &me,
        viewer.as_ref().map(|caller| caller.id.as_str()),
    ));
    if !(local && machine && viewer.is_none()) {
        say_for_sender(
            &mut list,
            &sessions,
            viewer.as_ref().map(|caller| caller.id.as_str()),
        );
    }
    let liveness = |id: &str| {
        sessions
            .iter()
            .find(|s| s.id == id)
            .map_or("unknown", |s| s.liveness.as_str())
            .to_string()
    };
    // The liveness a row carries: this computer's sweep for a local chat, the linked computer's
    // own report for a remote one (#621 kept `unknown` for a row with no report).
    let live_of = |peer: &chat::Peer| -> String {
        if peer.local && peer.kind != chat::return_address::KIND {
            liveness(&peer.session)
        } else if peer.liveness.is_empty() {
            "unknown".to_string()
        } else {
            peer.liveness.clone()
        }
    };
    // `unknown` is never printed bare (#621): the column says why @product@ cannot tell, in words
    // that name only what the code looked at.
    let liveness_shown = |peer: &chat::Peer, live: String| -> String {
        if live == "live" {
            let state = if peer.status == "busy" {
                "busy"
            } else {
                "idle"
            };
            return live_shown(state, &peer.wake);
        }
        if live != "unknown" {
            return live;
        }
        let why = if !peer.local {
            format!(
                "the listing from {} carries no process proof for this chat",
                peer.device_alias
            )
        } else if peer.kind == "codex" {
            "no Codex hook run recorded for this chat and its rollout was not read or not readable; Codex keeps no registry of open chats".to_string()
        } else if sessions.iter().any(|s| s.id == peer.session) {
            "the chat's process was found but its identity could not be verified".to_string()
        } else {
            "this computer's chat sweep did not list the chat".to_string()
        };
        format!("unknown ({why})")
    };
    // What each other computer is to the user (#503): "computer", "server" or "guest". Empty when
    // the engine does not answer, in which case no role is shown.
    let roles = if local {
        std::collections::HashMap::new()
    } else {
        member_roles()
    };
    // The lead chat of each folder (#627): per computer and folder, the live chat with the latest
    // activity. An agent picks it when the user names a project; ids, not names, identify it.
    let leads: std::collections::HashSet<String> = {
        let mut best: std::collections::HashMap<(String, String), &chat::Peer> =
            std::collections::HashMap::new();
        for peer in list
            .iter()
            .filter(|p| !p.cwd.is_empty() && live_of(p) == "live")
        {
            let key = (peer.device_alias.clone(), peer.cwd.clone());
            let newer = best
                .get(&key)
                .is_none_or(|cur| peer.updated_ms.unwrap_or(0) > cur.updated_ms.unwrap_or(0));
            if newer {
                best.insert(key, peer);
            }
        }
        best.values().map(|p| p.id.clone()).collect()
    };
    if machine {
        // `chats` in it is what a linked computer reads (links::RemoteListing).
        let mut listing = chat::mesh::listing_json_from(&store, &me, &list, &sessions);
        if let Some(rows) = listing["peers"].as_array_mut() {
            for row in rows.iter_mut() {
                let lead = row["id"].as_str().is_some_and(|id| leads.contains(id));
                row["lead"] = json!(lead);
            }
            for row in rows.iter_mut().filter(|r| r["local"] == false) {
                if let Some(role) = row["device"].as_str().and_then(|d| roles.get(d)) {
                    row["role"] = json!(role);
                }
            }
        }
        println!("{listing}");
        return Ok(());
    }
    // A link that did not answer in time (#582) is unknown, not empty: "No chats found." is only
    // said when every linked computer answered.
    let unanswered = !local
        && link_states(&store)
            .iter()
            .any(|s| !s.online() && s.last_error.is_some());
    if list.is_empty() {
        println!(
            "{}",
            if unanswered {
                "No chats found from the computers that answered; a linked computer did not answer in time, so its chats are unknown (see below)."
            } else {
                "No chats found."
            }
        );
    }
    for peer in &list {
        let folder = std::path::Path::new(&peer.cwd)
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default();
        // The lead chat of its folder carries "(lead)" after the folder name (#627).
        let folder = if leads.contains(&peer.id) {
            format!("{folder} (lead)")
        } else {
            folder
        };
        let age = peer
            .updated_ms
            .map(|ms| format!("{} ago", age_text(ms)))
            .unwrap_or_default();
        // A chat on another computer carries the liveness that computer reported for it; the line
        // always said "unknown" instead (#621).
        let live = liveness_shown(peer, live_of(peer));
        let shown = if peer.account.is_empty() {
            peer.display.clone()
        } else {
            format!("{} [{}]", peer.display, peer.account)
        };
        let shown = match roles.get(&peer.device_alias).filter(|r| *r != "computer") {
            Some(role) if !peer.local => format!("{shown} ({role})"),
            _ => shown,
        };
        println!(
            "{}\t{}\t{}\t{}\t{}\t{}",
            shown, peer.kind, peer.status, live, folder, age
        );
    }
    if !local {
        let now = chat::envelope::now_ms();
        for state in link_states(&store) {
            if !state.online() && state.last_error.is_some() {
                let since = state
                    .age_ms(now)
                    .map_or("never reached".to_string(), |age| {
                        format!("offline {}", since_text(age))
                    });
                println!("{}\t{since}", state.device);
            }
        }
    }
    if !local && let Some(note) = mesh::peers_state().note() {
        eprintln!("{note}");
    }
    if cfg!(target_os = "linux") {
        // Linux has no @product@ app: a server runs the chat service headless as `@cli@ chat
        // bridge-serve` (`chat::hub::headless`), which is the hub here. While it runs, a message
        // is posted to the chat's live messaging socket and this warning does not show. When it
        // is not running (the unit is stopped or failed, or this is not the server), a Claude chat
        // here takes a message only through its plugin hook, and only while a turn is running:
        // warn for each such chat that would hold one.
        let held: Vec<&str> = list
            .iter()
            .filter(|p| {
                p.local
                    && p.kind == "claude"
                    && !chat::deliver_claude::hook_route_open(&p.session, &p.status)
            })
            .map(|p| p.display.as_str())
            .collect();
        if !store.relay_alive() && !held.is_empty() {
            eprintln!(
                "{}",
                t("The @product@ chat service is not running here (on the server it is the `@cli@-chat` unit, `@cli@ chat bridge-serve`; there is no @product@ app on Linux): a message to @held@ is held (read it with `@cli@ chat inbox`) because the chat has no turn running, hook delivery is off, or its @product@ hook has not run in 6 hours.")
                    .replace("@held@", &held.join(", "))
            );
        }
    } else if cfg!(unix) && !store.relay_alive() {
        eprintln!(
            "{}",
            t("@product@ is not running: messages to Claude chats here may be held until it is.")
        );
    }
    Ok(())
}

fn say_for_sender(
    list: &mut [chat::Peer],
    sessions: &[roster::LocalSession],
    sender: Option<&str>,
) {
    let mode = sender
        .filter(|id| sessions.iter().any(|s| s.id == *id && s.kind == "claude"))
        .and_then(chat::codex_hook::claude_mode);
    for peer in list
        .iter_mut()
        .filter(|p| p.local && matches!(p.wake.as_str(), "wake" | "queue"))
    {
        let Some(session) = sessions.iter().find(|s| s.id == peer.session) else {
            continue;
        };
        let Some(word) = chat::deliver_claude::sender_reach(session, mode) else {
            continue;
        };
        if let Some(capability) = peer.capability.as_mut() {
            let why = word.split_once(':').map_or(word.as_str(), |(_, why)| why);
            capability.held = Some(why.to_string());
            capability.resume = chat::capability::Access::link_only(why);
        }
        peer.wake = word;
    }
}

/// Print the receipt, then exit 0 (delivered/queued/held/sent), 2 (refused/unsupported) or 3.
pub(super) fn finish(outcome: &SendOutcome, machine: bool) -> Result<(), String> {
    if machine {
        println!(
            "{}",
            json!({"msgId": outcome.msg_id, "state": outcome.status,
                   "detail": outcome.detail, "to": outcome.to.display})
        );
    } else {
        println!(
            "{}: {} ({}) [{}]",
            outcome.to.display, outcome.status, outcome.detail, outcome.msg_id
        );
    }
    let code = match outcome.status.as_str() {
        "delivered" | "queued" | "held" | "sent" => 0,
        "refused" | "unsupported" => 2,
        _ => 3,
    };
    if code != 0 {
        let _ = std::io::stdout().flush();
        std::process::exit(code);
    }
    Ok(())
}

pub(super) fn trace_cli_error(error: &impl std::fmt::Display, id: &str, machine: bool) -> String {
    if machine {
        json!({"error": {"code": "chat_error", "detail": error.to_string()}, "msgId": id})
            .to_string()
    } else {
        format!("{error} [trace {id}]")
    }
}

/// The whole of stdin, without the one line end a here-document or a pipe adds.
pub(super) fn stdin_text() -> Result<String, String> {
    let mut body = String::new();
    std::io::stdin()
        .read_to_string(&mut body)
        .map_err(|e| format!("couldn't read stdin: {e}"))?;
    if body.ends_with('\n') {
        body.pop();
        if body.ends_with('\r') {
            body.pop();
        }
    }
    Ok(body)
}

pub(super) fn send(
    to: &str,
    text: &str,
    from: Option<&str>,
    machine: bool,
    even_if_stale: bool,
    notify: bool,
    proof: Option<&str>,
) -> Result<(), String> {
    let (store, me) = open()?;
    let id = chat::new_trace_id();
    chat::trace::begin(&store, &id);
    let sessions = chat::trace_result(&store, &id, "sender.discovery", || {
        Ok::<_, String>(roster::local_sessions(&store))
    })?;
    let from = chat::trace_result(&store, &id, "sender.identify", || {
        sender_from_sessions(&sessions, from)
    })
    .map_err(|e| trace_cli_error(&e, &id, machine))?;
    chat::trace_sender_proof(&store, &id);
    if let Some(nonce) = proof {
        chat::thread_proof::verify(&store, &from, &id, "send", nonce, to, text)?;
    }
    let sent = if notify {
        chat::send_notify_from_roster_traced(
            &store,
            &me,
            &from,
            to,
            chat::Notice {
                text,
                id: &id,
                even_if_stale,
            },
            &sessions,
        )
    } else {
        chat::send_text_checked_from_roster_traced(
            &store,
            &me,
            &from,
            to,
            text,
            even_if_stale,
            &sessions,
            &id,
        )
    };
    match sent {
        Ok(outcome) => finish(&outcome, machine),
        // A name that matches no chat is refused with the chats near it listed (exit 2).
        Err(e @ (chat::ChatError::NotFound(_) | chat::ChatError::Invalid(_))) => {
            finish(&chat::failed_traced(to, &me.alias, &e, &id), machine)
        }
        // More than one chat answers to the name, or the chat is stale (#627): exit 2 with a
        // coded error; never a guess between chats.
        Err(e @ (chat::ChatError::Ambiguous { .. } | chat::ChatError::Stale(_))) => {
            refuse_routing_traced(&e, machine, &id)
        }
        Err(e) => Err(trace_cli_error(&e, &id, machine)),
    }
}

/// Print an `ambiguous_recipient` or `stale_recipient` refusal and exit 2 (#627).
pub(super) fn refuse_routing_traced(
    error: &chat::ChatError,
    machine: bool,
    id: &str,
) -> Result<(), String> {
    let (code, candidates) = match error {
        chat::ChatError::Ambiguous { candidates, .. } => {
            ("ambiguous_recipient", candidates.clone())
        }
        _ => ("stale_recipient", Vec::new()),
    };
    if machine {
        println!(
            "{}",
            json!({"error": {"code": code, "detail": error.to_string(),
                             "candidates": candidates}, "msgId": id})
        );
    } else {
        println!("refused ({code}): {error} [trace {id}]");
    }
    let _ = std::io::stdout().flush();
    std::process::exit(2);
}

/// `send --self`: the text goes to this computer's QA inbox by the path a send to a chat takes.
pub(super) fn send_self(text: &str, from: Option<&str>, machine: bool) -> Result<(), String> {
    let (store, me) = open()?;
    let id = chat::new_trace_id();
    chat::trace::begin(&store, &id);
    let sessions = chat::trace_result(&store, &id, "sender.discovery", || {
        Ok::<_, String>(roster::local_sessions(&store))
    })?;
    let from = chat::trace_result(&store, &id, "sender.identify", || {
        sender_from_sessions(&sessions, from)
    })
    .map_err(|e| trace_cli_error(&e, &id, machine))?;
    chat::trace_sender_proof(&store, &id);
    match chat::send_self_traced(&store, &me, &from, text, &id) {
        Ok(outcome) => finish(&outcome, machine),
        Err(e @ chat::ChatError::Invalid(_)) => finish(
            &chat::failed_traced("the QA inbox", &me.alias, &e, &id),
            machine,
        ),
        Err(e) => Err(trace_cli_error(&e, &id, machine)),
    }
}

/// `send`: one chat as before, or several when a selector is given (see `parse_send`).
pub(super) fn send_command(args: Vec<String>, machine: bool) -> Result<(), String> {
    let (picks, mut p) = parse_send(args)?;
    let machine = machine || p.flag("--json");
    let from = p.value("--from");
    let even_if_stale = p.flag("--even-if-stale");
    let notify = p.flag("--notify");
    if notify && (p.flag("--self") || !p.files().is_empty()) {
        return Err(
            "--notify goes with a text send to a chat: not with --file or --self".to_string(),
        );
    }
    let files = p.files();
    if p.flag("--self") {
        if !picks.is_empty() {
            return Err(
                "--self is the only recipient: give no --to, --device, --kind or --all".to_string(),
            );
        }
        if !files.is_empty() {
            return Err("--self takes text only: --file goes to a chat".to_string());
        }
        if even_if_stale {
            return Err("--self is never stale: drop --even-if-stale".to_string());
        }
        let text = p.text()?;
        return send_self(&text, from.as_deref(), machine);
    }
    if !files.is_empty() {
        // One chat only (#592): a positional chat or a single --to.
        let to = match picks.as_slice() {
            [] => {
                let to = p.positional.first().cloned().ok_or_else(|| t(SEND_USAGE))?;
                p.positional.remove(0);
                to
            }
            [Pick::Chat(to)] => to.clone(),
            _ => {
                return Err(
                    "--file goes to one chat: name it, or give one --to (not --device, --kind or --all)"
                        .to_string(),
                );
            }
        };
        let text = p.text_or_files(true)?;
        let (store, me) = open()?;
        let id = chat::new_trace_id();
        chat::trace::begin(&store, &id);
        let from = chat::trace_result(&store, &id, "sender.discovery", || {
            sender(&store, from.as_deref())
        })
        .map_err(|e| trace_cli_error(&e, &id, machine))?;
        chat::trace_sender_proof(&store, &id);
        return finish_files(
            chat::send_with_files_traced(
                &store,
                &me,
                &from,
                chat::FileTarget::Named(&to),
                &text,
                &files,
                &hand_off_files,
                &id,
            ),
            &to,
            &me.alias,
            machine,
            &id,
        );
    }
    if picks.is_empty() {
        let to = p.positional.first().cloned().ok_or_else(|| t(SEND_USAGE))?;
        p.positional.remove(0);
        let text = p.text()?;
        return send(
            &to,
            &text,
            from.as_deref(),
            machine,
            even_if_stale,
            notify,
            None,
        );
    }
    let text = p.text()?;
    broadcast_to(picks, &text, from.as_deref(), machine, notify)
}

/// `send`'s arguments. `--to`, `--device`, `--kind` and `--all` are selectors only among the
/// leading options, before the first non-option word (the chat, or the first word of text).
/// After that they are text: `send "x on y" use --all here` sends "use --all here" to that
/// chat and broadcasts nothing. `--from`, `--json` and `--stdin` are options before a lone `--`,
/// wherever they stand. Everything after a lone `--` is text.
pub(super) fn parse_send(args: Vec<String>) -> Result<(Vec<Pick>, Parsed), String> {
    let mut picks = Vec::new();
    let mut p = Parsed {
        values: Vec::new(),
        flags: Vec::new(),
        positional: Vec::new(),
        literal: Vec::new(),
    };
    let mut leading = true;
    let mut words = args.into_iter();
    while let Some(arg) = words.next() {
        if arg == "--" {
            p.literal = words.collect();
            break;
        }
        if leading && arg == "--self" {
            p.flags.push(arg);
            continue;
        }
        let selector = matches!(arg.as_str(), "--to" | "--device" | "--kind" | "--all");
        if leading && selector {
            if arg == "--all" {
                picks.push(Pick::All);
                continue;
            }
            let value = words.next().ok_or(format!("{arg} requires a value"))?;
            let pick = if arg == "--to" {
                Pick::Chat(value)
            } else if arg == "--device" {
                Pick::Device(value)
            } else {
                if !(matches!(value.as_str(), "claude" | "codex")
                    || chat::codex_hook::valid_hook_harness(&value))
                {
                    return Err(
                        "--kind takes claude, codex or the name of a hook harness such as muse"
                            .to_string(),
                    );
                }
                Pick::Kind(value)
            };
            picks.push(pick);
            continue;
        }
        if arg == "--from" {
            let value = words.next().ok_or("--from requires a value")?;
            if p.values.iter().any(|(k, _)| k == "--from") {
                return Err("duplicate --from".to_string());
            }
            p.values.push((arg, value));
            continue;
        }
        if matches!(
            arg.as_str(),
            "--json" | "--stdin" | "--even-if-stale" | "--notify"
        ) {
            p.flags.push(arg);
            continue;
        }
        // Repeatable, wherever it stands before a lone `--` (#592).
        if arg == "--file" {
            let value = words.next().ok_or("--file requires a value")?;
            p.values.push((arg, value));
            continue;
        }
        if arg.starts_with("--") && !selector {
            return Err(format!(
                "unknown option {arg} (put text that starts with -- after a lone --)"
            ));
        }
        leading = false;
        p.positional.push(arg);
    }
    Ok((picks, p))
}

/// Send to several chats at once: one receipt per chat, then a summary (or a JSON array).
pub(super) fn broadcast_to(
    picks: Vec<Pick>,
    text: &str,
    from: Option<&str>,
    machine: bool,
    notify: bool,
) -> Result<(), String> {
    let (store, me) = open()?;
    let id = chat::new_trace_id();
    chat::trace::begin(&store, &id);
    // One read of this computer's chats proves the sender and picks the chats, as `send` does.
    let sessions = chat::trace_result(&store, &id, "sender.discovery", || {
        Ok::<_, String>(roster::local_sessions(&store))
    })?;
    let from = chat::trace_result(&store, &id, "sender.identify", || {
        sender_from_sessions(&sessions, from)
    })
    .map_err(|e| trace_cli_error(&e, &id, machine))?;
    chat::trace_sender_proof(&store, &id);
    let broadcast = if notify {
        chat::broadcast_notify_from_roster_traced
    } else {
        chat::broadcast_from_roster_traced
    };
    let outcomes = broadcast(
        &store,
        &me,
        &from,
        &picks,
        text,
        Some(sessions.as_slice()),
        &id,
    )
    .map_err(|e| trace_cli_error(&e, &id, machine))?;
    finish_all(&outcomes, machine)
}

/// Print every receipt of a broadcast, then exit 0 (all delivered, queued, held or sent), 2 (any
/// refused or unsupported) or 3 (any unknown).
pub(super) fn finish_all(outcomes: &[SendOutcome], machine: bool) -> Result<(), String> {
    if machine {
        let rows: Vec<Value> = outcomes
            .iter()
            .map(|o| {
                json!({"msgId": o.msg_id, "state": o.status, "detail": o.detail,
                       "to": o.to.display})
            })
            .collect();
        println!("{}", Value::Array(rows));
    } else {
        for o in outcomes {
            println!(
                "{}: {} ({}) [{}]",
                o.to.display, o.status, o.detail, o.msg_id
            );
        }
        println!("{}", summary(outcomes));
    }
    let code = broadcast_exit_code(outcomes);
    if code != 0 {
        let _ = std::io::stdout().flush();
        std::process::exit(code);
    }
    Ok(())
}

pub(super) fn broadcast_exit_code(outcomes: &[SendOutcome]) -> i32 {
    let states: Vec<&str> = outcomes.iter().map(|o| o.status.as_str()).collect();
    if states
        .iter()
        .any(|s| matches!(*s, "refused" | "unsupported"))
    {
        2
    } else if states
        .iter()
        .any(|s| !matches!(*s, "delivered" | "queued" | "held" | "sent"))
    {
        3
    } else {
        0
    }
}

/// "3 chats: 2 delivered, 1 refused".
pub(super) fn summary(outcomes: &[SendOutcome]) -> String {
    let mut counts: std::collections::BTreeMap<&str, usize> = std::collections::BTreeMap::new();
    for o in outcomes {
        *counts.entry(o.status.as_str()).or_insert(0) += 1;
    }
    let parts: Vec<String> = counts
        .iter()
        .map(|(state, n)| format!("{n} {state}"))
        .collect();
    let chats = if outcomes.len() == 1 { "chat" } else { "chats" };
    format!("{} {chats}: {}", outcomes.len(), parts.join(", "))
}

/// Hand a `--file` send to this computer's engine and wait for the files to arrive (#592).
pub(super) fn hand_off_files(ask: &chat::FileSendAsk<'_>) -> Result<(), chat::FileSendFailure> {
    host()
        .send_agent_files(ask.device_id, ask.chat, ask.reference, ask.paths)
        .map_err(|(uncertain, message)| chat::FileSendFailure { uncertain, message })
}

/// Print a `--file` send's receipt; a name that resolves to no chat, or a refusal before anything
/// was sent, is a `refused` receipt (exit 2), as for a plain send.
pub(super) fn finish_files(
    result: Result<SendOutcome, chat::ChatError>,
    to: &str,
    alias: &str,
    machine: bool,
    id: &str,
) -> Result<(), String> {
    match result {
        Ok(outcome) => finish(&outcome, machine),
        Err(e @ (chat::ChatError::NotFound(_) | chat::ChatError::Invalid(_))) => {
            finish(&chat::failed_traced(to, alias, &e, id), machine)
        }
        Err(e @ (chat::ChatError::Ambiguous { .. } | chat::ChatError::Stale(_))) => {
            refuse_routing_traced(&e, machine, id)
        }
        Err(e) => Err(trace_cli_error(&e, id, machine)),
    }
}

/// A session id cut to its first eight characters, for an error that must tell two chats apart.
pub(super) fn short_id(id: &str) -> String {
    id.chars().take(8).collect()
}

#[cfg(test)]
mod live_shown_tests {
    #[test]
    fn a_live_row_says_what_a_message_does() {
        let shown = |word| super::live_shown("idle", word);
        assert_eq!(shown("wake"), "live, idle, wakes when idle");
        assert_eq!(shown("queue"), "live, idle, read at its next turn");
        assert_eq!(shown("hold"), "live, idle, held for its user's approval");
        assert_eq!(
            shown("none:no socket"),
            "live, idle, not reachable: no socket"
        );
        assert_eq!(
            shown(""),
            "live, idle, wake unknown (its computer does not say)"
        );
    }
}

#[cfg(test)]
#[path = "../../../tests/private/dispatch.rs"]
mod regressions;
