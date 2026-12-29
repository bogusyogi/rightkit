use super::*;

/// Answer a received message: send to the chat it came from, as the chat that received it.
pub(super) fn reply(
    id: &str,
    text: &str,
    files: &[std::path::PathBuf],
    machine: bool,
    proof: Option<&str>,
) -> Result<(), String> {
    let (store, me) = open()?;
    let trace_id = chat::new_trace_id();
    chat::trace::begin(&store, &trace_id);
    let (from, to, answered) = chat::trace_result(&store, &trace_id, "reply.lookup", || {
        let route = chat::answerable_route(&store, id.trim())?;
        let sessions = roster::local_sessions(&store);
        // A Codex chat is not always in the local roster; look it up by its thread id.
        let known = sessions
            .iter()
            .find(|s| s.id == route.to_session)
            .cloned()
            .or_else(|| {
                roster::resolve_exact_codex(&route.to_session)
                    .ok()
                    .flatten()
            })
            .or_else(|| roster::resolve_exact_hook(&store, &route.to_session));
        // A reply goes out as the chat the message went to, so it must run inside that chat (#191):
        // anything else would answer in another chat's name. Its words are stamped only when that
        // chat is proven from this process.
        let proven = chat::identify(&sessions, &|name| std::env::var(name).ok(), None)
            .map_err(|e| trace_cli_error(&e, &trace_id, machine))?;
        chat::trace_sender_proof(&store, &trace_id);
        // Identity is the chat's session id, never its display name, so two chats sharing a name stay
        // distinct (#506). A process id is not proof of the same chat (one app can host several
        // sessions, and pids are reused), so a chat whose session id changed (compaction, resume) is
        // refused until the harness reports a proven session successor.
        let is_same_chat = proven.id == route.to_session;
        // The same live Claude process after its session id changed (compaction, resume): the same
        // chat, so the reply is allowed and comes from its current session (#506).
        let claude_dirs: Vec<std::path::PathBuf> = chat::deliver_claude::sessions_dirs()
            .into_iter()
            .map(|(dir, _)| dir)
            .collect();
        // The whole Claude process restarted (a resume after a quit) and the chat's session id
        // changed with it: the same chat when its registry file carries the route's chat name and
        // folder and the process that received the message is gone (#793).
        let successor = !is_same_chat
            && (chat::route_successor(
                &claude_dirs,
                &proven,
                route.to_pid,
                route.to_start.as_deref(),
            ) || chat::route_restarted(&claude_dirs, &proven, &route));
        if !is_same_chat && !successor {
            let runs_in = if proven.id == chat::CLI_CALLER_ID {
                "a terminal, not in a chat".to_string()
            } else {
                format!(
                    "the chat \"{}\" (session {})",
                    proven.name,
                    short_id(&proven.id)
                )
            };
            // Two chats can share a name; the session ids are what tell them apart, so say which
            // differs (#506).
            let same_name = if proven.name == route.to_name {
                format!(
                    "; both are named \"{}\", so the names do not tell them apart: the session id \
                     {} changed or this is a different chat",
                    route.to_name,
                    short_id(&route.to_session)
                )
            } else {
                String::new()
            };
            return Err(format!(
                "that message went to the chat \"{}\" (session {}), but this command runs in \
                 {runs_in}; a reply is sent only from inside the chat that received the message{same_name}",
                route.to_name,
                short_id(&route.to_session)
            ));
        }
        if successor {
            // One line in the send log: the reply came from the same process under a new session id.
            super::super::sendlog::event(
                rightkit_logs::Level::Info,
                "chat.reply.successor",
                json!({
                    "pid": route.to_pid,
                    "sameName": proven.name == route.to_name,
                    "msgId": route.msg_id,
                }),
            );
        }
        let detected = proven.detected;
        let from = if successor {
            proven.clone()
        } else {
            match known.as_ref() {
                Some(s) => Caller {
                    id: s.id.clone(),
                    name: chat::sender_name_of(s),
                    reply_socket: if s.kind == "claude" {
                        s.messaging_socket.clone()
                    } else {
                        None
                    },
                    detected,
                },
                None => Caller {
                    id: route.to_session.clone(),
                    name: route.to_session.clone(),
                    reply_socket: None,
                    detected,
                },
            }
        };
        // A send from a plain terminal (a script, a scheduled wake) has no chat to answer.
        if route.from_session == chat::CLI_CALLER_ID {
            return Err(format!(
                "that message was sent from a terminal on {}, not from a chat, so it takes no reply \
                 and `@cli@ chat said` cannot confirm it (a terminal carries no user words); use \
                 `@cli@ chat send` to reach a chat, and ask the sender to resend with \
                 `--as-chat <chat>` if it speaks for one",
                route.from_device
            ));
        }
        // The sender's own device name may differ from this computer's name for the link.
        // The reply goes to the exact chat id the message came from, never to a chat found by title.
        let to = chat::reply_address(&store, &me, &route.from_device, &route.from_session)?;
        // The message this reply answers, verified above: the id the local send path re-checks.
        Ok::<_, String>((from, to, route.msg_id.clone()))
    }).map_err(|e| trace_cli_error(&e, &trace_id, machine))?;
    if let Some(nonce) = proof {
        chat::thread_proof::verify(&store, &from, &trace_id, "reply", nonce, id, text)?;
    }
    if !files.is_empty() {
        // The files go to the exact chat the message came from, by its id (#592).
        let target = match to.split_once(':') {
            Some((device, session)) => chat::FileTarget::Reply { device, session },
            None => chat::FileTarget::Named(&to),
        };
        return finish_files(
            chat::send_with_files_traced(
                &store,
                &me,
                &from,
                target,
                text,
                files,
                &hand_off_files,
                &trace_id,
            ),
            &to,
            &me.alias,
            machine,
            &trace_id,
        );
    }
    let outcome = match to.split_once(':') {
        Some((device, session)) => {
            chat::send_reply_traced(&store, &me, &from, device, session, text, &trace_id)
        }
        None => chat::send_local_reply_traced(&store, &me, &from, &to, text, &trace_id, &answered),
    }
    .map_err(|e| e.to_string())?;
    finish(&outcome, machine)
}

/// Print the typed messages of `said`, for a person or as JSON.
pub(super) fn print_found(found: &said::Found, machine: bool) {
    if machine {
        println!("{}", found.to_json());
        return;
    }
    let from = found
        .message_id
        .as_ref()
        .map(|id| format!(" (sent message {id})"))
        .unwrap_or_default();
    if found.messages.is_empty() {
        println!(
            "Your user typed nothing in {} chat {} on {}{from}: no typed messages or pop-up answers found in its transcript.",
            found.kind, found.session, found.device
        );
    } else {
        println!(
            "Your user's last {} message{} (typed, or an answer to a pop-up question) in {} chat {} on {}{from}, oldest first:",
            found.messages.len(),
            if found.messages.len() == 1 { "" } else { "s" },
            found.kind,
            found.session,
            found.device
        );
    }
    for message in &found.messages {
        println!(
            "\n[{}]\n{}",
            message.ts.as_deref().unwrap_or("no time"),
            message.text
        );
    }
    if found.omitted > 0 {
        println!(
            "\n{} non-text user turn{} omitted (attachments or other non-text content, which `said` cannot show).",
            found.omitted,
            if found.omitted == 1 { "" } else { "s" }
        );
    }
    if found.scan_cut {
        println!(
            "\n(Only the newest part of the transcript was searched; older messages may exist.)"
        );
    }
}

/// `said <message-id|chat>`: the typed messages of the chat that sent a message.
pub(super) fn said_cmd(target: &str, limit: usize, machine: bool) -> Result<(), String> {
    let (store, me) = open()?;
    match said::said(&store, &me, target, limit) {
        Ok(found) => {
            print_found(&found, machine);
            Ok(())
        }
        Err(SaidError::Refused(why)) => {
            if machine {
                println!("{}", json!({"ok": false, "refused": true, "error": why}));
            } else {
                eprintln!("{why}");
            }
            let _ = std::io::stdout().flush();
            std::process::exit(2);
        }
        Err(SaidError::Failed(why)) => Err(why),
    }
}

/// `confirm <message-id>`: the engine decides by the sender's role whether the owner's phone must
/// confirm, and this waits for it (`chat::confirm`). Exits with the outcome's code.
pub(super) fn confirm_cmd(
    message_id: &str,
    summary: Option<&str>,
    machine: bool,
) -> Result<(), String> {
    let summary = Some(
        summary
            .filter(|s| !s.trim().is_empty())
            .ok_or("--summary is required")?,
    );
    use EngineFailure as Failure;
    let (store, _me) = open()?;
    let call = |method: &str, params: Value| {
        // Each call is bounded: an engine that never answers ends as an unknown outcome (#582).
        host()
            .engine_call_bounded(method, params, CONFIRM_CALL_WAIT)
            .map_err(|failure| match failure {
                Failure::Unreachable(message) | Failure::Unknown(message) => confirm::CallError {
                    code: "engine".to_string(),
                    message,
                },
                Failure::Refused { code, message } => confirm::CallError { code, message },
            })
    };
    let waiting = |id: &str| {
        if !machine {
            eprintln!("Waiting for your iPhone to answer (challenge {id}, up to 10 minutes).");
        }
    };
    let outcome = confirm::confirm(&store, message_id, summary, &call, &waiting);
    if machine {
        println!("{}", outcome.to_json());
    } else {
        println!("{}", outcome.line());
    }
    let _ = std::io::stdout().flush();
    match outcome.exit_code() {
        0 => Ok(()),
        code => std::process::exit(code),
    }
}

/// `said --local <kind:id|id>` (run over ssh by a linked computer): this computer's
/// transcript as one JSON line, exit 0 even when refused so the answer says why.
pub(super) fn said_local(chat: &str, limit: usize) -> Result<(), String> {
    let (store, me) = open()?;
    let (kind, session) = match chat.split_once(':') {
        Some((kind, id))
            if matches!(kind, "claude" | "codex") || chat::codex_hook::valid_hook_harness(kind) =>
        {
            (Some(kind), id)
        }
        _ => (None, chat),
    };
    let line = match said::read_local(&store, &me, kind, session, limit) {
        Ok(found) => {
            let mut value = found.to_json();
            value["ok"] = json!(true);
            value
        }
        Err(SaidError::Refused(why)) => json!({"ok": false, "refused": true, "error": why}),
        Err(SaidError::Failed(why)) => json!({"ok": false, "refused": false, "error": why}),
    };
    println!("{line}");
    Ok(())
}

pub(super) fn link(
    device: &str,
    ssh: &str,
    cli: Option<&str>,
    machine: bool,
) -> Result<(), String> {
    let store = Store::open_default().map_err(|e| e.to_string())?;
    let link = Link {
        device: device.trim().to_string(),
        ssh: ssh.trim().to_string(),
        cli: cli
            .map(str::trim)
            .filter(|p| !p.is_empty())
            .unwrap_or(&brand().cli)
            .to_string(),
        ..Link::default()
    };
    let listing = links::add(&store, link.clone())?;
    if machine {
        println!("{}", {
            // The key is the brand's command name (`pulse` for Pulse), as it always was.
            let mut row = serde_json::Map::new();
            row.insert("device".into(), json!(link.device));
            row.insert("ssh".into(), json!(link.ssh));
            row.insert(brand().cli.clone(), json!(link.cli));
            row.insert("chats".into(), json!(listing.chats.len()));
            row.insert("theirName".into(), json!(listing.device));
            Value::Object(row)
        });
    } else {
        println!(
            "Linked {} ({}): {} chats there now.",
            link.device,
            link.ssh,
            listing.chats.len()
        );
    }
    Ok(())
}

pub(super) fn unlink(device: &str) -> Result<(), String> {
    let store = Store::open_default().map_err(|e| e.to_string())?;
    if links::remove(&store, device)? {
        println!("Unlinked {device}.");
        Ok(())
    } else {
        Err(format!("no link named {device}"))
    }
}

/// The discovery line of `status`, per harness: not found, found, plugin installed, approval
/// pending (Muse waits for a yes in the notch, or `@cli@ chat plugins --allow muse`) or declined.
pub(super) fn plugins_line() -> String {
    let words = |state: &str| match state {
        "notFound" => "not found",
        "found" => "found, plugin not installed",
        "installed" => "plugin installed",
        "approvalPending" => "approval pending (@cli@ chat plugins --allow muse)",
        "declined" => "declined (turn Chat plugin auto-install off and on to ask again)",
        _ => "failed (@cli@ chat plugins)",
    };
    let parts: Vec<String> = install::view()
        .iter()
        .filter(|r| r.found || r.state != "notFound")
        .map(|r| {
            let name = r.profile.as_deref().map_or_else(
                || r.harness.clone(),
                |profile| format!("{} ({profile})", r.harness),
            );
            // A Claude profile without a working plugin: say plainly that hook delivery cannot
            // reach its chats, and why (the profile's own installed_plugins.json / settings
            // enabledPlugins, #581).
            let no_plugin = r.harness == "claude" && matches!(r.state.as_str(), "found" | "failed");
            if no_plugin {
                let why = if r.note.is_empty() {
                    String::new()
                } else {
                    format!(" ({})", r.note)
                };
                return format!(
                    "{name} no working plugin: hook delivery cannot reach this profile's chats{why}"
                );
            }
            format!("{name} {}", t(words(&r.state)))
        })
        .collect();
    format!(
        "Chat plugins: {}",
        if parts.is_empty() {
            "no harness found".to_string()
        } else {
            parts.join("; ")
        }
    )
}

/// The Muse plugin hook line of `status`.
pub(super) fn muse_hook_line() -> String {
    let last = match chat::codex_hook::newest_hook_heartbeat("muse") {
        Some(secs) => {
            let age = chat::envelope::now_ms().saturating_sub(secs.saturating_mul(1000));
            format!("last run {} ago", since_text(age))
        }
        None => t("never run (@cli@ chat install --muse, then approve the plugin in Muse)"),
    };
    format!("Muse hooks: {last}")
}

/// The Claude plugin hook line of `status`.
pub(super) fn claude_hook_line() -> String {
    let last = match chat::codex_hook::newest_claude_heartbeat() {
        Some(secs) => {
            let age = chat::envelope::now_ms().saturating_sub(secs.saturating_mul(1000));
            format!("last run {} ago", since_text(age))
        }
        None => "never run (plugin not installed or hooks not active)".to_string(),
    };
    // Which profile cannot run the hook, and why (listed, enabled, marketplace present).
    let problems = install::claude_plugin_problems();
    let why = if problems.is_empty() {
        String::new()
    } else {
        t(&format!(
            "; not ready: {} (@cli@ chat plugins registers it again)",
            problems.join(" | ")
        ))
    };
    format!("Claude plugin hook: {last}{why}")
}

/// The Codex hook line of `status`.
pub(super) fn codex_hook_line() -> String {
    let present = match install::codex_hooks() {
        install::CodexHooks::Approved => "installed".to_string(),
        install::CodexHooks::AwaitingApproval => {
            "registered, awaiting approval in Codex /hooks".to_string()
        }
        install::CodexHooks::AwaitingWithEarlierWorking => {
            "the earlier hooks are working; the plugin is awaiting approval in Codex /hooks"
                .to_string()
        }
        install::CodexHooks::EarlierOnly => {
            t("the earlier hooks are working (@cli@ chat install --codex registers the plugin)")
        }
        install::CodexHooks::Absent => t("not installed (@cli@ chat install --codex)"),
    };
    let heartbeat = chat::codex_hook::newest_heartbeat();
    let last = match heartbeat {
        Some(secs) => {
            let age = chat::envelope::now_ms().saturating_sub(secs.saturating_mul(1000));
            format!("last run {} ago", since_text(age))
        }
        None => "never run (not trusted yet?)".to_string(),
    };
    let feature = if install::hooks_present() && !install::hooks_feature_on() {
        t("; Codex hooks feature is off (@cli@ chat install --codex)")
    } else {
        String::new()
    };
    let trouble = match chat::codex_health::hook_trouble() {
        Some(trouble) => codex_trouble_text(trouble, chat::envelope::now_ms()),
        None => String::new(),
    };
    format!("Codex hooks: {present}; {last}{feature}{trouble}")
}

pub(super) fn codex_trouble_text(trouble: chat::codex_health::HookTrouble, now_ms: u64) -> String {
    let ago = since_text(now_ms.saturating_sub(trouble.last_secs.saturating_mul(1000)));
    let what = if trouble.failed_calls == 0 {
        format!("a Codex chat ran {ago} ago without them")
    } else {
        format!(
            "{} calls failed since, the last {ago} ago",
            trouble.failed_calls
        )
    };
    format!("; NOT RUNNING: {what}; {}", chat::codex_health::advice())
}

/// `@cli@ chat whoami`: the proof trace of this command's sender (`chat::whoami`).
pub(super) fn whoami(machine: bool) -> Result<(), String> {
    let (store, _) = open()?;
    let env = |name: &str| std::env::var(name).ok();
    let report = chat::whoami::report(&roster::local_sessions(&store), &env);
    if machine {
        println!("{report}");
    } else {
        print!("{}", chat::whoami::render(&report));
    }
    Ok(())
}

/// `@cli@ chat hook-delivery on|off|auto`: writes or removes `chatClaudeHookDelivery` in policy.json.
pub(super) fn hook_delivery(args: Vec<String>, machine: bool) -> Result<(), String> {
    let p = Parsed::new(args, &[], &["--json"])?;
    let machine = machine || p.flag("--json");
    let mode = match p.positional.as_slice() {
        [mode] if matches!(mode.as_str(), "on" | "off" | "auto") => mode.clone(),
        _ => return Err("hook-delivery takes one of: on, off, auto".into()),
    };
    let (store, _me) = open()?;
    store
        .set_claude_hook_delivery_mode(&mode)
        .map_err(|e| format!("could not write chatClaudeHookDelivery: {e}"))?;
    if machine {
        println!(
            "{}",
            json!({"chatClaudeHookDeliveryMode": mode,
                   "chatClaudeHookDelivery": store.claude_hook_delivery()})
        );
    } else {
        println!("{}", install::claude_hook_delivery_line(&store));
    }
    Ok(())
}

/// The name as a `POLICY_SWITCHES` entry, or the reason it is not one this command sets.
pub(super) fn policy_key(key: &str) -> Result<&'static str, String> {
    if key == "claudeHookDelivery" {
        return Err("claudeHookDelivery is set with @cli@ chat hook-delivery on|off|auto".into());
    }
    POLICY_SWITCHES
        .iter()
        .copied()
        .find(|known| *known == key)
        .ok_or_else(|| {
            format!(
                "{key} is not a chat switch this command sets; chat switches: {}",
                POLICY_SWITCHES.join(", ")
            )
        })
}

pub(super) fn on_off(on: bool) -> &'static str {
    if on { "on" } else { "off" }
}

/// `@cli@ chat policy [list | get <key> | set <key> on|off]`: reads or sets the chat switches in
/// `policy.json` that the notch does not publish. `set` writes the file at once, with no dry run,
/// as `hook-delivery` does; Chat reads the file when it needs a switch.
pub(super) fn policy(args: Vec<String>, machine: bool) -> Result<(), String> {
    let p = Parsed::new(args, &[], &["--json"])?;
    let machine = machine || p.flag("--json");
    let store = Store::open_default().map_err(|e| e.to_string())?;
    let words: Vec<&str> = p.positional.iter().map(String::as_str).collect();
    match words.as_slice() {
        [] | ["list"] => {
            let rows: Vec<(&str, bool)> = POLICY_SWITCHES
                .iter()
                .filter_map(|key| Switch::of(key).map(|switch| (*key, (switch.read)(&store))))
                .collect();
            if machine {
                let map: serde_json::Map<String, Value> = rows
                    .iter()
                    .map(|(key, on)| (key.to_string(), json!(on)))
                    .collect();
                println!("{}", json!({ "policy": map }));
            } else {
                for (key, on) in rows {
                    println!("{key} = {}", on_off(on));
                }
            }
            Ok(())
        }
        ["get", key] => {
            let key = policy_key(key)?;
            let on = Switch::of(key)
                .map(|switch| (switch.read)(&store))
                .ok_or_else(|| format!("{key} could not be read"))?;
            if machine {
                println!("{}", json!({ "key": key, "value": on }));
            } else {
                println!("{}", on_off(on));
            }
            Ok(())
        }
        ["set", key, value] => {
            let key = policy_key(key)?;
            let on = match value.to_lowercase().as_str() {
                "on" => true,
                "off" => false,
                _ => return Err(format!("{key} takes on or off, not \"{value}\"")),
            };
            Switch::of(key)
                .map(|switch| (switch.write)(&store, on))
                .ok_or_else(|| format!("{key} could not be written"))?
                .map_err(|e| format!("could not write {key} to policy.json: {e}"))?;
            if machine {
                println!("{}", json!({ "key": key, "value": on }));
            } else {
                println!("{key} is now {}", on_off(on));
            }
            Ok(())
        }
        _ => Err(POLICY_USAGE.into()),
    }
}

/// How a link reaches its computer, for `status`.
pub(super) fn link_transport(link: &Link) -> &'static str {
    if mesh::mesh_id(link).is_some() {
        "device link"
    } else {
        "ssh"
    }
}

/// Where a link goes, for `status`: "device link" or the ssh destination.
pub(super) fn link_label(link: &Link) -> String {
    match mesh::mesh_id(link) {
        Some(_) => "device link".to_string(),
        None => link.ssh.clone(),
    }
}

/// Claude's setting for messages from the user's other chats, for one `sessions` folder.
pub(super) fn claude_inbound(sessions: &std::path::Path) -> Inbound {
    sessions
        .parent()
        .map_or(Inbound::Unset, chat::claude_inbound::of_config)
}

pub(super) fn status(machine: bool) -> Result<(), String> {
    let (store, me) = open()?;
    let here = roster::local_sessions(&store).len();
    // Where Claude chats are looked for, and any running Claude whose chat @product@ cannot list:
    // silence never means "no chat" (#352).
    let claude_folders = chat::deliver_claude::sessions_dirs();
    let scan = chat::deliver_claude::running_claude_scan();
    let hub = control::hub_running(&store);
    let remotes = links::list_all_listing(&store, mesh::PEERS_WAIT);
    let lookup = mesh::peers_state();
    if machine {
        let rows: Vec<Value> = remotes
            .iter()
            .map(|r| match &r.listing {
                Ok(l) => json!({"device": r.link.device, "ssh": r.link.ssh,
                                "transport": link_transport(&r.link),
                                "chats": l.chats.len(), "error": Value::Null}),
                Err(e) => json!({"device": r.link.device, "ssh": r.link.ssh,
                                 "transport": link_transport(&r.link),
                                 "chats": Value::Null, "error": e}),
            })
            .collect();
        println!(
            "{}",
            json!({"hubRunning": hub, "device": me.alias, "chatsHere": here, "links": rows,
                   "deviceLinkLookup": {
                       "error": lookup.error,
                       "savedListAgeMs": lookup.list_age_ms,
                       "note": lookup.note()},
                   "chatEnabled": store.chat_enabled(),
                   "chatReceiptNotices": store.receipt_notices(),
                   "codexHooksInstalled": install::hooks_present(),
                   "codexHookLastRunSecs": chat::codex_hook::newest_heartbeat(),
                   "codexHookTrouble": chat::codex_health::hook_trouble(),
                   "claudeHookLastRunSecs": chat::codex_hook::newest_claude_heartbeat(),
                   "museHookLastRunSecs": chat::codex_hook::newest_hook_heartbeat("muse"),
                   "chatMuse": store.muse_chats(),
                   "stampUserWords": store.stamp_user_words(),
                   "chatPlugins": install::view(),
                   "chatClaudeHookDelivery": store.claude_hook_delivery(),
                   "chatClaudeHookDeliveryMode": store.claude_hook_delivery_mode(),
                   "chatTerminalChats": store.terminal_chats(),
                   "chatSocketFallback": store.socket_fallback(),
                   "chatClaudeProfiles": store.claude_profiles(),
                   "chatCodexWakeIdle": store.codex_wake_idle(),
                   "chatCodexWakeIdleUsed": store.codex_wake_idle() && !cfg!(windows),
                   "chatClaudeWakeIdle": store.claude_wake_idle(),
                   "chatMuseWakeIdle": store.muse_wake_idle(),
                   "chatCodexAppDelivery": store.codex_app_delivery(),
                   "chatCodexHiddenDelivery": store.codex_hidden_delivery(),
                   "claudeConfigFolders": claude_folders.iter().map(|(dir, label)| json!({
                       "sessions": dir.to_string_lossy(), "profile": label,
                       "crossSessionInbound": claude_inbound(dir).as_str()})).collect::<Vec<_>>(),
                   "claudeUnreadable": scan.unreadable.iter().map(|(pid, why)| json!({
                       "pid": pid, "reason": why})).collect::<Vec<_>>()})
        );
        return Ok(());
    }
    let hub_line = if hub && cfg!(target_os = "linux") {
        "running (the chat service, `@cli@ chat bridge-serve`: registered with Claude, posts to a chat's live messaging socket; there is no @product@ app on Linux)"
    } else if hub && lookup.error.is_some() {
        "local Chat running; device-link lookup unavailable"
    } else if hub {
        "running"
    } else if cfg!(target_os = "linux") {
        "not running (the chat service, the `@cli@-chat` unit running `@cli@ chat bridge-serve`, is not running; there is no @product@ app on Linux. Until it runs, a busy Claude chat takes messages through its plugin hook, an idle one holds them for `@cli@ chat inbox`)"
    } else {
        "not running (open @product@)"
    };
    println!("{}: {}", brand().product, t(hub_line));
    if !store.chat_enabled() {
        println!(
            "{}",
            t("Chat off: sends are refused (turn it on in @product@).")
        );
    }
    println!("{here} chats on {}", me.alias);
    if let Some(note) = lookup.note() {
        println!("{note}");
    }
    println!(
        "Claude chat folders read: {}",
        claude_folders
            .iter()
            .map(|(dir, label)| match label {
                Some(label) => format!("{} ({label})", dir.display()),
                None => dir.display().to_string(),
            })
            .collect::<Vec<_>>()
            .join(", ")
    );
    for (dir, _) in &claude_folders {
        let inbound = claude_inbound(dir);
        if inbound != Inbound::Accept {
            println!(
                "{}",
                t("Claude's `crossSessionInbound` is @value@ in @dir@: messages from a chat with another permission mode can be held or dropped. `accept` (`/config`, \"Messages from your other sessions\") lets them in.")
                    .replace("@value@", inbound.as_str())
                    .replace("@dir@", &dir.parent().unwrap_or(dir).display().to_string())
            );
        }
    }
    for (pid, why) in &scan.unreadable {
        println!(
            "{}",
            t("Warning: a running Claude (pid @pid@) has a chat @product@ cannot list: @why@. It is not shown in peers and cannot be messaged.")
                .replace("@pid@", &pid.to_string())
                .replace("@why@", &why.to_string())
        );
    }
    println!("{}", codex_hook_line());
    println!("{}", claude_hook_line());
    println!("{}", muse_hook_line());
    println!("{}", plugins_line());
    println!("{}", install::claude_hook_delivery_line(&store));
    println!(
        "List terminal chats active in the last 6 hours (chatTerminalChats): {}",
        if store.terminal_chats() { "on" } else { "off" }
    );
    println!(
        "Deliver to a Claude chat's live socket when its key file is unusable (chatSocketFallback): {}",
        if store.socket_fallback() { "on" } else { "off" }
    );
    println!(
        "List and reach Claude chats in other Claude profiles, ~/ClaudeProfiles (chatClaudeProfiles): {}",
        if store.claude_profiles() { "on" } else { "off" }
    );
    println!(
        "List, read and reach Muse chats (chatMuse): {}",
        if store.muse_chats() { "on" } else { "off" }
    );
    println!(
        "Stamp my last three typed turns into messages (stampUserWords): {}",
        if store.stamp_user_words() {
            "on"
        } else {
            "off"
        }
    );
    println!(
        "Start a turn in an idle Codex chat when a message arrives (chatCodexWakeIdle): {}{}",
        if store.codex_wake_idle() { "on" } else { "off" },
        if cfg!(windows) {
            " (not used on Windows: the Codex app's ownership check is not implemented there, so \
             an idle chat only reads the message with its owner's next prompt)"
        } else {
            ""
        }
    );
    println!(
        "Start a turn in an idle Claude chat (Claude Desktop) when a message arrives (chatClaudeWakeIdle): {}",
        if store.claude_wake_idle() {
            "on"
        } else {
            "off"
        }
    );
    println!(
        "Start a turn in an idle Muse chat when a message arrives (chatMuseWakeIdle; Muse has no supported wake entry yet, so it only holds): {}",
        if store.muse_wake_idle() { "on" } else { "off" }
    );
    println!(
        "Hand messages to a Codex chat the Codex app has loaded (chatCodexAppDelivery): {}",
        if store.codex_app_delivery() {
            "on"
        } else {
            "off"
        }
    );
    println!(
        "Hand a Codex chat messages as hidden context, waking it with one line (chatCodexHiddenDelivery): {}",
        if store.codex_hidden_delivery() {
            "on"
        } else {
            "off"
        }
    );
    println!(
        "Show receipts of your sent messages in chat hooks (chatReceiptNotices): {}",
        if store.receipt_notices() { "on" } else { "off" }
    );
    if remotes.is_empty() {
        println!(
            "{}",
            t(
                "No linked computers (pair one with `@cli@ device`, or link one with `@cli@ chat link <device> <ssh-host>`)."
            )
        );
    }
    for r in &remotes {
        match &r.listing {
            Ok(l) => println!(
                "{} chats on {} ({})",
                l.chats.len(),
                r.link.device,
                link_label(&r.link)
            ),
            // Unknown, never "0 chats": an unanswered link (a slow one included, #582) says so.
            Err(e) => println!(
                "{} ({}): chats unknown, no answer ({e})",
                r.link.device,
                link_label(&r.link)
            ),
        }
    }
    let now = chat::envelope::now_ms();
    for state in link_states(&store) {
        if let Some(error) = &state.last_error {
            let seen = state
                .age_ms(now)
                .map_or("never reached".to_string(), |age| {
                    format!("last reached {} ago", since_text(age))
                });
            println!("{}: {seen}; last error: {error}", state.device);
        }
    }
    Ok(())
}

pub(super) fn inbox(p: &Parsed, machine: bool) -> Result<(), String> {
    let store = Store::open_default().map_err(|e| e.to_string())?;
    let session = if p.flag("--self") {
        chat::SELF_SESSION.to_string()
    } else {
        match p.value("--session") {
            Some(id) => id,
            None => caller(&store, p.value("--from").as_deref())?.id,
        }
    };
    if let Some(id) = p.value("--refuse") {
        return refuse_held(
            &store,
            &session,
            id.trim(),
            p.value("--reason").as_deref(),
            machine,
        );
    }
    let all = p.flag("--all");
    let acked = p.flag("--ack");
    let unread_entries = store
        .take_unread_ack(&session, None, false)
        .map_err(|e| e.to_string())?;
    // Only messages unread before this call are released by `--ack` (with `--all` read ones are not).
    let unread: Vec<String> = unread_entries.iter().map(|e| e.env.id.clone()).collect();
    let entries = if all {
        store.read_inbox(&session)
    } else {
        unread_entries
    };
    let newest = entries.iter().map(|e| e.seq).max();
    if let (true, Some(seq)) = (acked, newest) {
        store.ack_inbox(&session, seq).map_err(|e| e.to_string())?;
    }
    let refused = store.refused_inbox(&session);
    let shown: Vec<_> = entries
        .into_iter()
        .filter(|e| !refused.contains(&e.env.id))
        .collect();
    if acked {
        for entry in shown.iter().filter(|e| unread.contains(&e.env.id)) {
            receipts::released(&store, &session, &entry.env);
        }
    }
    let after = if all {
        0
    } else {
        store.receipt_read_seq(&session)
    };
    let updates = store.receipts_after(&session, after);
    if let (true, Some(seq)) = (acked, updates.iter().map(|u| u.seq).max()) {
        store
            .ack_receipts(&session, seq)
            .map_err(|e| e.to_string())?;
    }
    let evicted = store.inbox_evicted(&session);
    let damaged = store.inbox_damaged(&session).map_err(|e| e.to_string())?;
    // A Codex hook's output the harness may have dropped: the body is still here to read.
    let dropped = chat::codex_hook::unconfirmed(&session);
    if acked {
        for body in &dropped {
            chat::codex_hook::retrieved(&session, &body.id);
        }
    }
    if machine {
        let rows: Vec<Value> = shown
            .iter()
            .map(|e| {
                let mut row = json!({"id": e.env.id, "seq": e.seq, "from": e.env.from.name,
                                     "body": e.env.body});
                if e.env.notify {
                    row["notify"] = json!(true);
                }
                row
            })
            .collect();
        let receipt_rows: Vec<Value> = updates.iter().map(receipt_row).collect();
        let unconfirmed: Vec<Value> = dropped
            .iter()
            .map(|u| json!({"id": u.id, "emittedSecs": u.emitted_secs, "body": u.text}))
            .collect();
        println!(
            "{}",
            json!({"messages": rows, "receipts": receipt_rows, "unconfirmed": unconfirmed,
                   "evicted": evicted, "damaged": damaged, "acknowledged": acked && newest.is_some()})
        );
        return Ok(());
    }
    if shown.is_empty() && updates.is_empty() && dropped.is_empty() {
        println!("No unread messages.");
    }
    for entry in &shown {
        let mark = if entry.env.notify {
            " (notify only: no reply expected)"
        } else {
            ""
        };
        println!("{}{mark}\n{}\n", entry.env.from.name, entry.env.body);
    }
    for body in &dropped {
        println!(
            "Handed over by this chat's hook, not seen in its transcript (message {}):\n{}\n",
            body.id, body.text
        );
    }
    for update in &updates {
        println!("{}", receipts::describe(update));
    }
    if evicted > 0 {
        println!("{evicted} older messages were dropped to keep the inbox small.");
    }
    if damaged > 0 {
        println!(
            "{damaged} stored message(s) in this inbox are damaged and cannot be shown; the damaged text is kept."
        );
    }
    if (!shown.is_empty() || !updates.is_empty() || !dropped.is_empty()) && !acked {
        println!("Shown again next time; add --ack to mark these read.");
    }
    Ok(())
}

/// `inbox --id ID`: the text the calling chat's hook kept for one message. It reads only that
/// chat's own inbox and, without `--ack`, changes nothing.
pub(super) fn inbox_by_id(id: &str, acked: bool, machine: bool) -> Result<(), String> {
    let store = Store::open_default().map_err(|e| e.to_string())?;
    let caller = caller(&store, None)?;
    let session = caller.id;
    if session == chat::CLI_CALLER_ID {
        return Err("--id reads the inbox of the chat it runs in; run it inside that chat".into());
    }
    let body = chat::codex_hook::kept_body(&session, id, caller.detected)
        .ok_or_else(|| "no kept message with that id in this chat".to_string())?;
    if acked {
        chat::codex_hook::retrieved(&session, id);
    }
    if machine {
        println!("{}", json!({"id": id, "body": body}));
    } else {
        println!("{body}");
    }
    Ok(())
}

/// `inbox --refuse ID`: refuse one held message. It stops being shown, and its sender gets a
/// `refused` receipt with the reason.
pub(super) fn refuse_held(
    store: &Store,
    session: &str,
    id: &str,
    reason: Option<&str>,
    machine: bool,
) -> Result<(), String> {
    let entry = store
        .read_inbox(session)
        .into_iter()
        .find(|e| e.env.id == id)
        .ok_or_else(|| format!("no held message {id} in this chat's inbox"))?;
    store.refuse_inbox(session, id).map_err(|e| e.to_string())?;
    let why = reason
        .map(str::trim)
        .filter(|r| !r.is_empty())
        .unwrap_or("the chat's owner refused it in the chat inbox");
    receipts::refused_by_owner(store, session, &entry.env, why);
    if machine {
        println!(
            "{}",
            json!({"msgId": id, "state": "refused", "detail": why})
        );
    } else {
        println!("Refused {id}; its sender gets a receipt saying so.");
    }
    Ok(())
}

/// `receipts`: what happened to messages this chat sent (unread ones, after `--since N`, or all).
pub(super) fn receipts_cmd(p: &Parsed, machine: bool) -> Result<(), String> {
    let store = Store::open_default().map_err(|e| e.to_string())?;
    let session = match p.value("--session") {
        Some(id) => id,
        None => caller(&store, p.value("--from").as_deref())?.id,
    };
    let after = match p.value("--since") {
        Some(text) => text
            .trim()
            .parse::<u64>()
            .map_err(|_| "--since takes a receipt number".to_string())?,
        None if p.flag("--all") => 0,
        None => store.receipt_read_seq(&session),
    };
    let updates = store.receipts_after(&session, after);
    if p.flag("--ack")
        && let Some(seq) = updates.iter().map(|u| u.seq).max()
    {
        store
            .ack_receipts(&session, seq)
            .map_err(|e| e.to_string())?;
    }
    if machine {
        let rows: Vec<Value> = updates.iter().map(receipt_row).collect();
        println!("{}", Value::Array(rows));
        return Ok(());
    }
    if updates.is_empty() {
        println!("No receipts.");
    }
    for update in &updates {
        println!("[{}] {}", update.seq, receipts::describe(update));
    }
    Ok(())
}

/// `receipt <message-id>`: the receipt state of one message and its one-line reason, from this
/// computer's delivery records (messages sent here) and stored receipt updates.
pub(super) fn receipt_cmd(id: &str, machine: bool) -> Result<(), String> {
    #[derive(serde::Deserialize)]
    struct Rec {
        id: String,
        #[serde(default)]
        state: String,
        #[serde(default)]
        detail: String,
    }
    let store = Store::open_default().map_err(|e| e.to_string())?;
    let id = id.trim();
    let mut state = String::new();
    let mut detail = String::new();
    for (_, records) in store.list_records::<Vec<Rec>>("delivered") {
        if let Some(r) = records.iter().find(|r| r.id == id && !r.state.is_empty()) {
            state = r.state.clone();
            detail = r.detail.clone();
            break;
        }
    }
    let mut updates: Vec<receipts::Update> = Vec::new();
    if let Ok(dir) = std::fs::read_dir(store.root().join("receipts")) {
        for path in dir.flatten().map(|e| e.path()) {
            if path.extension().is_none_or(|x| x != "jsonl") {
                continue;
            }
            if let Ok(text) = std::fs::read_to_string(&path) {
                updates.extend(
                    text.lines()
                        .filter_map(|l| serde_json::from_str::<receipts::Update>(l).ok())
                        .filter(|u| u.msg_id == id),
                );
            }
        }
    }
    updates.sort_by_key(|u| u.ts);
    // The sending computer has no delivery record (that is the receiver's); what it learned is
    // the receipt updates the receiver posted back (a late `delivered`, `seen`, ...). The
    // newest one is the message's state here (#620): `unknown` only when nothing came back.
    if state.is_empty()
        && let Some(last) = updates.last()
    {
        state = last.state.clone();
        detail = format!("reported by {}: {}", last.by, last.detail);
    }
    if state.is_empty() {
        state = "unknown".into();
        detail = "no delivery record for this message on this computer; ask on the computer it was sent to".into();
    }
    if machine {
        let rows: Vec<Value> = updates.iter().map(receipt_row).collect();
        println!(
            "{}",
            json!({"msgId": id, "state": state, "detail": detail, "updates": rows})
        );
        return Ok(());
    }
    println!("receipt: {id} {state} ({detail})");
    for update in &updates {
        println!("  later: {}", receipts::describe(update));
    }
    Ok(())
}

/// A receipt update as JSON, as `receipts --json` and `inbox --json` list it.
pub(super) fn receipt_row(update: &receipts::Update) -> Value {
    json!({"seq": update.seq, "msgId": update.msg_id, "state": update.state,
           "detail": update.detail, "by": update.by, "ts": update.ts})
}

/// A linked computer's receipt update, arriving over ssh (`@cli@ chat receipt-post`): stored
/// for the sending chat here. Prints one JSON line.
pub(super) fn receipt_post(encoded: &str) -> Result<(), String> {
    let store = Store::open_default().map_err(|e| e.to_string())?;
    let bytes = links::unb64(encoded.trim()).ok_or("not base64")?;
    let update: receipts::SignedUpdate =
        serde_json::from_slice(&bytes).map_err(|e| e.to_string())?;
    match receipts::apply_remote(&store, update) {
        Ok(stored) => println!("{}", json!({"ok": true, "stored": stored})),
        Err(refusal) => println!(
            "{}",
            json!({"ok": false, "code": refusal.code, "error": refusal.error})
        ),
    }
    Ok(())
}

/// A linked computer's `send`, arriving over ssh: deliver here and print the
/// receipt as one JSON line. The running hub receives it when there is one
/// (`chat::receive_posted`).
pub(super) fn post(encoded: &str) -> Result<(), String> {
    let store = Store::open_default().map_err(|e| e.to_string())?;
    let mut env = links::decode_envelope(encoded)?;
    // Only the device link's engine may say an envelope came over the mesh (`mesh::serve`).
    env.mesh.clear();
    let receipt = chat::receive_posted(&store, &env);
    println!(
        "{}",
        json!({"msg_id": receipt.msg_id, "status": receipt.state.as_str(),
               "detail": receipt.detail})
    );
    Ok(())
}

/// "42s", "5min", "3h" or "2d" since `ms` (milliseconds since the epoch).
pub(super) fn age_text(ms: u64) -> String {
    since_text(chat::envelope::now_ms().saturating_sub(ms))
}

/// `age_text` for an age already in milliseconds.
pub(super) fn since_text(age_ms: u64) -> String {
    let secs = age_ms / 1000;
    match secs {
        0..=59 => format!("{secs}s"),
        60..=3599 => format!("{}min", secs / 60),
        3600..=86_399 => format!("{}h", secs / 3600),
        _ => format!("{}d", secs / 86_400),
    }
}
