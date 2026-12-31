use super::*;

/// S:I5 — carry out one of the six truthfully-distinct command effects.
///
/// Each arm changes a *different* piece of session state and reports exactly
/// what it did, so no two of them can collapse into the same behaviour:
///
/// - `New`    — a new daemon session (refused while a turn is in flight); also `/clear`, `/cls`.
/// - `Reset`  — turn state: in-flight turn, queued directives, unsent text.
/// - `Undo` / `Redo` — the composer's edit ledger, the only reversible
///   ledger this host can reach (Ctrl+Z's).
/// - `Rewind` — refused outright: the durable turn ledger is readable from
///   here (`TurnHost::fetch_older_history_page`) but not truncatable, so
///   there is nothing honest to do. Says so instead of clearing the view
///   and calling that a rewind.
pub(super) async fn apply_command_effect(
    host: &impl TurnHost,
    effect: CommandEffect,
    view: TuiView<'_>,
    interjections: &InterjectionBuffer,
    turn: &mut Option<JoinHandle<i32>>,
    requester: &FrameRequester,
) {
    let TuiView {
        composer,
        nav,
        session,
        transcript,
        viewed_agent,
        paging,
    } = view;
    match effect {
        CommandEffect::New => {
            if turn.is_some() {
                session.notice(
                    transcript,
                    "Cannot start a new session while a turn is in flight; cancel it first. Nothing was changed.",
                );
            } else {
                match host.new_session().await {
                    Ok(id) => {
                        // A brand-new session: the old one keeps running, but
                        // this view belongs to the new one, so every piece of
                        // per-session state starts over.
                        let from = view_key(session, viewed_agent.as_ref());
                        interjections.clear();
                        transcript.clear();
                        session.reset_view(&id.0);
                        *viewed_agent = None;
                        // P2-5: `/new` moves the view to a different durable
                        // ledger exactly like a session switch — the old
                        // session's paging cursor/exhaustion must not carry
                        // into the new session's first page fetch.
                        paging.rebind_session();
                        session.active_session = id.0.clone();
                        let to = view_key(session, viewed_agent.as_ref());
                        switch_view(composer, &from, &to);
                        // S:I6 — re-read the feed for the session we are now
                        // on, so the strip's attribution (recorded by
                        // `sync_route` once this returns) names the new one.
                        host.refresh_nav(nav, false).await;
                        session.notice(
                            transcript,
                            format!(
                                "Started a new session {id}. The previous session keeps running."
                            ),
                        );
                    }
                    Err(reason) => session.notice(transcript, reason),
                }
            }
        }
        CommandEffect::Reset => {
            // Turn state only: cancel anything in flight, discard the queued
            // directives and the unsent composer text. Session identity,
            // history, and the visible transcript all survive — that is what
            // makes this distinct from New (drops the view) and Rewind
            // (drops history after a boundary).
            let mut parts: Vec<String> = Vec::new();
            if turn.is_some() {
                // Settle the engine before dropping its presentation handle.
                // A refusal must leave both the handle and busy presentation
                // state intact so reset does not claim work was cancelled.
                if let Err(error) = cancel_active_turn(host, turn).await {
                    session.notice(transcript, error);
                    requester.schedule_frame();
                    return;
                }
                composer.set_streaming(false);
                session.working_started = None;
                session.working_signal = None;
                session.clear_interaction();
                session.approval_input_safe = true;
                parts.push("cancelled the in-flight turn".to_string());
            }
            let dropped = interjections.drain().len();
            if dropped > 0 {
                parts.push(format!("discarded {dropped} queued message(s)"));
            }
            composer.set_text("");
            parts.push("dropped the unsent composer text".to_string());
            session.notice(
                transcript,
                format!(
                    "Reset: {}. Session identity and history are unchanged.",
                    parts.join(", ")
                ),
            );
        }
        CommandEffect::Rewind => {
            if turn.is_some() {
                session.notice(
                    transcript,
                    "A turn is running; stop it before rewinding. Nothing was changed.",
                );
            } else {
                rewind::open(host, session, transcript, requester).await;
            }
        }
        CommandEffect::Undo => {
            if turn.is_some() {
                session.notice(
                    transcript,
                    "A turn is running; stop it before undoing. Nothing was changed.",
                );
            } else {
                rewind::undo(host, composer, session, transcript).await;
            }
        }
        CommandEffect::Redo => {
            if turn.is_some() {
                session.notice(
                    transcript,
                    "A turn is running; stop it before redoing. Nothing was changed.",
                );
            } else {
                rewind::redo(host, composer, session, transcript).await;
            }
        }
    }
    requester.schedule_frame();
}

/// Fold one polled timeline event into the session, suppressing the durable
/// `userMessageSubmitted` echo of a submission the composer already rendered
/// locally. FIFO matching on the exact echoed text keeps remote/other-client
/// user messages visible — only the head echo is consumed.
/// Send every queued message, oldest first, as ONE next turn. Each raw message
/// is echoed to the transcript now (queued messages stay out of it until
/// sent). Returns the spawned turn, or `None` when nothing was queued.
pub(super) fn send_queued(
    host: &impl TurnHost,
    interjections: &InterjectionBuffer,
    session: &mut SessionState,
    transcript: &mut Transcript,
    pending_echoes: &mut std::collections::VecDeque<String>,
    composer: &mut Composer,
) -> Option<JoinHandle<i32>> {
    let mut texts = Vec::new();
    while let Some(text) = interjections.pop_first() {
        texts.push(text);
    }
    if texts.is_empty() {
        return None;
    }
    for text in &texts {
        session.record(transcript, DaemonEvent::UserMessage { text: text.clone() });
    }
    let framed = InterjectionBuffer::frame_steer(&texts.join(
        "

",
    ));
    pending_echoes.push_back(framed.clone());
    composer.set_streaming(true);
    session.working_started = Some(Instant::now());
    session.working_signal = None;
    session.begin_turn_status();
    match spawn_target_turn(host, session, framed) {
        Ok(turn) => Some(turn),
        Err(error) => {
            composer.set_streaming(false);
            session.working_started = None;
            session.notice(transcript, error);
            None
        }
    }
}

pub(super) fn spawn_target_turn(
    host: &impl TurnHost,
    session: &SessionState,
    prompt: String,
) -> Result<JoinHandle<i32>, String> {
    match session.active_agent.as_ref() {
        Some(agent) => host.spawn_agent_turn(agent, prompt),
        None => Ok(host.spawn_turn(prompt)),
    }
}

/// Prompt for the `/init` turn, spawned through the TUI so it shows a working
/// row and Ctrl-C can cancel it.
pub(super) fn init_workspace_prompt(root: &str) -> String {
    format!(
        "Initialize this workspace for {app}. Inspect the repository, then create or update its project guidance file using the normal FileService tools available to this turn. Keep instructions specific to this repository, preserve existing useful guidance, and report what changed. Workspace: {root}",
        app = rightkit_agent_config::app_name()
    )
}

/// Whether a system line is the bare label of an internal wire event: a
/// bracketed camelCase identifier (`[selfReviewProposalReceived]`), optionally
/// followed by clipped payload text. Human notices (`[exit 3]`,
/// `[post-edit verification] ...`) never match: the label must be one
/// alphanumeric word that starts lowercase and contains an uppercase letter.
pub(super) fn is_internal_wire_label(text: &str) -> bool {
    let Some(rest) = text.strip_prefix('[') else {
        return false;
    };
    let Some((label, tail)) = rest.split_once(']') else {
        return false;
    };
    (tail.is_empty() || tail.starts_with(' '))
        && label.chars().next().is_some_and(|c| c.is_ascii_lowercase())
        && label.chars().all(|c| c.is_ascii_alphanumeric())
        && label.chars().any(|c| c.is_ascii_uppercase())
}

/// Latest non-"allowed" vendor rate-limit telemetry, kept for the footer.
#[derive(Debug, Clone)]
pub(super) struct RateLimitState {
    pub(super) status: String,
    pub(super) account: Option<String>,
    pub(super) window: Option<String>,
    pub(super) resets_at: Option<u64>,
    pub(super) utilization_permille: Option<u32>,
}

/// Current unix seconds for rate-limit staleness checks.
pub(super) fn rate_limit_now() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |elapsed| elapsed.as_secs())
}

/// `HH:MM UTC` for a unix-seconds instant. No local-time helper exists in
/// this host and no time dependency is added, so the clock is UTC.
pub(super) fn rate_limit_clock(unix_secs: u64) -> String {
    let day_secs = unix_secs % 86_400;
    format!("{:02}:{:02} UTC", day_secs / 3600, day_secs % 3600 / 60)
}

/// The one-time transcript notice for a rate-limit status change. Names the
/// account when reported, so a user with several accounts knows which one.
pub(super) fn rate_limit_notice(state: &RateLimitState) -> String {
    let window = state.window.as_deref().unwrap_or("usage");
    let who = state
        .account
        .as_deref()
        .map(|account| format!(" for {account}"))
        .unwrap_or_default();
    if state.status == "rejected" {
        match state.resets_at {
            Some(at) => format!(
                "Rate limit reached{who} ({window} limit); resets {}. Continue on another account to keep working.",
                rate_limit_clock(at)
            ),
            None => format!(
                "Rate limit reached{who} ({window} limit). Continue on another account to keep working."
            ),
        }
    } else if let Some(permille) = state.utilization_permille {
        format!(
            "Rate limit warning{who}: {window} limit {} ({}% used)",
            state.status,
            (permille + 5) / 10
        )
    } else {
        format!("Rate limit warning{who}: {window} limit {}", state.status)
    }
}

/// Footer warning for the current rate-limit state. A state whose reset
/// time has passed is stale (durable events replay on resume) and shows
/// nothing.
pub(super) fn rate_limit_footer(state: Option<&RateLimitState>, now_secs: u64) -> Option<String> {
    let state = state?;
    if state.resets_at.is_some_and(|at| at <= now_secs) {
        return None;
    }
    let window = state.window.as_deref().unwrap_or("usage");
    match state.status.as_str() {
        "rejected" => Some(match state.resets_at {
            Some(at) => format!(
                "⚠ rate limit reached ({window}), resets {}",
                rate_limit_clock(at)
            ),
            None => format!("⚠ rate limit reached ({window})"),
        }),
        "allowed_warning" => Some(match state.utilization_permille {
            Some(permille) => format!("⚠ rate limit: {window} {}% used", (permille + 5) / 10),
            None => format!("⚠ rate limit: {window} near limit"),
        }),
        _ => None,
    }
}

/// The real exit code of a failed shell result. The runtime puts the
/// `[exit N]` header at the very start of the output; a `[exit N]` string
/// printed later by the command itself must not override it. Only when no
/// leading header survives does the first line-start marker count, and a
/// failure with no recoverable code is reported as 1.
pub(super) fn tool_exit_code(output: &str) -> i32 {
    fn parse(at: &str) -> Option<i32> {
        let digits: String = at
            .strip_prefix("[exit ")?
            .chars()
            .take_while(|c| c.is_ascii_digit() || *c == '-')
            .collect();
        digits.parse::<i32>().ok().filter(|code| *code != 0)
    }
    parse(output.trim_start())
        .or_else(|| output.lines().find_map(|line| parse(line.trim_start())))
        .unwrap_or(1)
}

/// Whether a polled event reports a subagent/roster change (typed, or the daemon's unmapped
/// `[subAgent*]` / `[agentRoster*]` diagnostic lines).
pub(super) fn is_roster_event(event: &DaemonEvent) -> bool {
    match event {
        DaemonEvent::SubagentUpdated { .. } => true,
        DaemonEvent::System { text } => {
            text.starts_with("[subAgent") || text.starts_with("[agentRoster")
        }
        _ => false,
    }
}

pub(super) fn record_polled_event(
    session: &mut SessionState,
    transcript: &mut Transcript,
    pending_echoes: &mut std::collections::VecDeque<String>,
    event: DaemonEvent,
) {
    if let DaemonEvent::UserMessage { text } = &event {
        // Durable events arrive in submission order, so a match deeper in the
        // list means everything before it never got an echo (a stop or a
        // discarded draft): drop those rather than let one stale head block
        // every later suppression and paint each prompt twice.
        if let Some(index) = pending_echoes.iter().position(|pending| pending == text) {
            pending_echoes.drain(..=index);
            return;
        }
    }
    // The daemon's unmapped `[subAgent*]` / `[agentRoster*]` diagnostics only
    // signal an agent-tree change (handled by `refresh_nav`); their bracketed
    // internal names are never transcript content.
    if matches!(&event, DaemonEvent::System { .. }) && is_roster_event(&event) {
        return;
    }
    session.record(transcript, event);
}

/// Record a locally submitted prompt: echo it now for immediate feedback and
/// remember the text so its durable `userMessageSubmitted` event is dropped
/// on arrival instead of painting a second identical `You` block.
pub(super) fn record_local_submission(
    session: &mut SessionState,
    transcript: &mut Transcript,
    pending_echoes: &mut std::collections::VecDeque<String>,
    text: &str,
) {
    session.record(
        transcript,
        DaemonEvent::UserMessage {
            text: text.to_string(),
        },
    );
    pending_echoes.push_back(text.to_string());
}

/// What a `/export` argument list resolves to.
#[derive(Debug, PartialEq, Eq)]
pub(super) enum ExportTarget {
    Current(&'static str),
    Other(String, &'static str),
}

pub(super) fn export_format(word: &str) -> Option<&'static str> {
    match word.to_ascii_lowercase().as_str() {
        "md" | "markdown" => Some("md"),
        "html" => Some("html"),
        _ => None,
    }
}

/// Parse `/export [session-id] [md|html]`.
pub(super) fn parse_export_args(rest: &str) -> Result<ExportTarget, ()> {
    let words: Vec<&str> = rest.split_whitespace().collect();
    match words.as_slice() {
        [] => Ok(ExportTarget::Current("md")),
        [one] => Ok(match export_format(one) {
            Some(format) => ExportTarget::Current(format),
            None => ExportTarget::Other((*one).to_string(), "md"),
        }),
        [id, format] => export_format(format)
            .map(|format| ExportTarget::Other((*id).to_string(), format))
            .ok_or(()),
        _ => Err(()),
    }
}

/// `{app}-session-<first 8 id chars>.<ext>`, filesystem-safe.
pub(super) fn export_file_name(session_id: &str, format: &str) -> String {
    let short: String = session_id
        .chars()
        .filter(|c| c.is_ascii_alphanumeric())
        .take(8)
        .collect();
    let short = if short.is_empty() {
        "export".to_string()
    } else {
        short
    };
    format!(
        "{}-{short}.{format}",
        crate::host_identity::prefixed("session")
    )
}

/// Write the exported content into `dir` and return the full path.
pub(super) fn write_session_export(
    dir: &std::path::Path,
    session_id: &str,
    format: &str,
    content: &str,
) -> Result<std::path::PathBuf, String> {
    let path = dir.join(export_file_name(session_id, format));
    std::fs::write(&path, content)
        .map_err(|error| format!("Could not write {}: {error}", path.display()))?;
    Ok(path)
}

/// Pull the new id out of the host's "Forked session <id>" confirmation (a host
/// that still words it "Cloned session <id>" is read the same way).
pub(super) fn parse_forked_session_id(output: &str) -> Option<String> {
    output
        .strip_prefix("Forked session ")
        .or_else(|| output.strip_prefix("Cloned session "))
        .map(|id| id.trim().to_string())
        .filter(|id| !id.is_empty())
}

/// `/delete` is destructive: it needs an explicit `--yes`. Returns the
/// optional explicit session id and whether it was confirmed.
pub(super) fn parse_delete_args(rest: &str) -> (Option<String>, bool) {
    let mut confirmed = false;
    let mut id = None;
    for word in rest.split_whitespace() {
        if matches!(word, "--yes" | "-y") {
            confirmed = true;
        } else if id.is_none() {
            id = Some(word.to_string());
        }
    }
    (id, confirmed)
}

/// `/copy`, `/rename`, `/fork`, `/export`, `/archive`, `/delete` (STATUS P-5).
pub(super) async fn run_session_command(
    host: &impl TurnHost,
    name: &str,
    rest: &str,
    view: TuiView<'_>,
    surface: &mut Surface,
    interjections: &InterjectionBuffer,
    turn: &Option<JoinHandle<i32>>,
) {
    let TuiView {
        composer,
        nav,
        session,
        transcript,
        viewed_agent,
        paging,
    } = view;
    let current = host
        .current_session()
        .unwrap_or_else(|| session.active_session.clone());
    let rest = rest.trim();
    match name {
        "/copy" => {
            // Codex/Claude Code: copy the latest assistant response.
            let payload = if !rest.is_empty() {
                rest.to_string()
            } else if let Some(text) = transcript.latest_assistant_markdown() {
                text.to_string()
            } else {
                session.notice(transcript, "Nothing to copy yet: no assistant response.");
                return;
            };
            session.notice(transcript, clipboard_copy_notice(&payload));
        }
        "/rename" => {
            if rest.is_empty() {
                session.notice(transcript, "usage: /rename <new title>");
                return;
            }
            match host.session_action("rename", &current, Some(rest)).await {
                Ok(_) => session.notice(transcript, format!("Renamed session to \"{rest}\"")),
                Err(error) => session.notice(transcript, error),
            }
        }
        "/export" | "export" => {
            let (id, format) = match parse_export_args(rest) {
                Ok(ExportTarget::Current(format)) => (current, format),
                Ok(ExportTarget::Other(id, format)) => (id, format),
                Err(()) => {
                    session.notice(transcript, "usage: /export [session-id] [md|html]");
                    return;
                }
            };
            match host.session_action("export", &id, Some(format)).await {
                Ok(content) => {
                    let dir = host
                        .active_directory()
                        .map(std::path::PathBuf::from)
                        .filter(|dir| dir.is_dir())
                        .or_else(|| std::env::current_dir().ok())
                        .unwrap_or_else(|| std::path::PathBuf::from("."));
                    match write_session_export(&dir, &id, format, &content) {
                        Ok(path) => session.notice(
                            transcript,
                            format!(
                                "Exported session {id} ({format}) to {}",
                                rightkit_terminal_ui::render::display_path_str(
                                    &path.display().to_string()
                                )
                            ),
                        ),
                        Err(error) => session.notice(transcript, error),
                    }
                }
                Err(error) => session.notice(transcript, error),
            }
        }
        "/tree" => match host.session_tree_rows().await {
            Ok(rows) => session.notice(transcript, render_session_tree(&rows, &current)),
            Err(error) => session.notice(transcript, error),
        },
        "/fork" | "/clone" => {
            // `/clone` is `/fork` of this chat with no argument: it never takes a session id or `back`.
            let rest = if name == "/clone" { "" } else { rest };
            // `/fork back N`: branch this chat from just before its Nth-last message.
            let back =
                rest.strip_prefix("back")
                    .map(str::trim)
                    .map(|n| if n.is_empty() { "1" } else { n });
            if let Some(n) = back {
                if n.parse::<usize>().map_or(true, |n| n == 0) {
                    session.notice(
                        transcript,
                        "Usage: /fork back N (N >= 1: fork before your Nth-last message)",
                    );
                    return;
                }
            }
            let (action, source, value) = match back {
                Some(n) => ("fork_back", current.clone(), Some(n)),
                None if rest.is_empty() => ("fork", current, None),
                None => ("fork", rest.to_string(), None),
            };
            match host.session_action(action, &source, value).await {
                Ok(output) => match parse_forked_session_id(&output) {
                    Some(id) if turn.is_none() => {
                        switch_to_session(
                            host,
                            SessionId(id),
                            TuiView {
                                composer: &mut *composer,
                                nav: &mut *nav,
                                session: &mut *session,
                                transcript: &mut *transcript,
                                viewed_agent: &mut *viewed_agent,
                                paging: &mut *paging,
                            },
                            surface,
                            false,
                        )
                        .await;
                    }
                    _ => session.notice(transcript, output),
                },
                Err(error) => session.notice(transcript, error),
            }
        }
        "/archive" | "/delete" => {
            let action = name.trim_start_matches('/');
            let (explicit, confirmed) = if action == "delete" {
                parse_delete_args(rest)
            } else {
                (Some(rest.to_string()).filter(|id| !id.is_empty()), true)
            };
            let target = explicit.unwrap_or_else(|| current.clone());
            if !confirmed {
                session.notice(
                    transcript,
                    format!(
                        "This permanently deletes session {target}. Re-run `/delete {target} --yes` to confirm."
                    ),
                );
                return;
            }
            let is_current = target == current;
            if is_current && turn.is_some() {
                session.notice(
                    transcript,
                    format!("Cannot {action} the active session while a turn is in flight; cancel it first."),
                );
                return;
            }
            match host.session_action(action, &target, None).await {
                Ok(output) => {
                    session.notice(transcript, output);
                    if is_current {
                        // The viewed session left the active list: land on a
                        // fresh one rather than a dead id.
                        match host.new_session().await {
                            Ok(id) => {
                                let from = view_key(session, viewed_agent.as_ref());
                                interjections.clear();
                                transcript.clear();
                                session.reset_view(&id.0);
                                *viewed_agent = None;
                                paging.rebind_session();
                                session.active_session = id.0.clone();
                                let to = view_key(session, viewed_agent.as_ref());
                                switch_view(composer, &from, &to);
                                host.refresh_nav(nav, false).await;
                                session.notice(
                                    transcript,
                                    format!("Session {action}d. Started a new session {id}."),
                                );
                            }
                            Err(reason) => session.notice(transcript, reason),
                        }
                    }
                }
                Err(error) => session.notice(transcript, error),
            }
        }
        _ => {}
    }
}

/// `/word` (letters, digits, `-`, `_`, `:`): a slash-command spelling, as
/// opposed to a prompt that starts with a path such as `/tmp/out.log`.
pub(super) fn is_command_shaped(head: &str) -> bool {
    head.strip_prefix('/').is_some_and(|name| {
        !name.is_empty()
            && name
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | ':'))
    })
}

/// The turn directives `handle_submit` interprets itself (exact `/cancel`,
/// `/stop`, `/abort`; `/reprompt` or `/replace` with a payload).
pub(super) fn is_turn_directive(lower_head: &str, rest: &str) -> bool {
    match lower_head {
        "/cancel" | "/stop" | "/abort" => rest.is_empty(),
        "/reprompt" | "/replace" => !rest.is_empty(),
        _ => false,
    }
}

pub(super) async fn handle_submit(
    host: &impl TurnHost,
    text: String,
    view: TuiView<'_>,
    surface: &mut Surface,
    interjections: &InterjectionBuffer,
    slots: TurnSlots<'_>,
    requester: &FrameRequester,
) -> bool {
    let TuiView {
        composer,
        nav,
        session,
        transcript,
        viewed_agent,
        paging,
    } = view;
    let TurnSlots {
        pending_echoes,
        turn,
    } = slots;
    // #140: while an agent view is open (picker Enter), a plain message goes
    // to that running subagent through the live followup/steer channel.
    if let Some(agent) = viewed_agent.clone() {
        if session.pending_rename.is_none() && !text.trim_start().starts_with('/') {
            let body = text.trim();
            if !body.is_empty() {
                session.notice(
                    transcript,
                    subagent_message_notice(&agent, host.message_remote_agent(&agent, body).await),
                );
                requester.schedule_frame();
            }
            return false;
        }
    }
    if let Some(session_id) = session.pending_rename.take() {
        let title = text.trim();
        if title.is_empty() {
            session.notice(transcript, "Session rename cancelled: title is empty.");
        } else {
            match host
                .session_action("rename", &session_id, Some(title))
                .await
            {
                Ok(message) => {
                    session.notice(transcript, message);
                }
                Err(error) => session.notice(transcript, error),
            }
        }
        composer.set_placeholder_override(None);
        session.session_action_id = None;
        session.session_action_kinds.clear();
        requester.schedule_frame();
        return false;
    }
    if let Some(command) = rightkit_terminal_ui::pty_attach::parse_command(&text) {
        run_pty_command(
            host, command, composer, session, transcript, surface, requester,
        )
        .await;
        return false;
    }
    // `!cmd` / `!!cmd`: user-initiated shell command, not a prompt.
    // `!{cmd}` opens an inline shell marker inside a prompt, not a `!cmd` of its own.
    if let Some(shell) = rightkit_terminal_ui::user_shell::parse(&text)
        .filter(|_| !text.trim_start().starts_with("!{"))
    {
        run_user_shell(host, shell, session, transcript, surface, requester).await;
        composer.set_shell_running(rightkit_terminal_ui::user_shell::is_active());
        return false;
    }
    // #132: a custom command submits its expanded prompt instead.
    let custom = host.custom_command_prompt(&text);
    let expanded_custom = custom.is_some();
    let text = custom.unwrap_or(text);
    let mid_turn = turn.is_some();
    let command_text = text.trim_start();
    let head = command_text.split_whitespace().next().unwrap_or("");
    let rest = command_text[head.len()..].trim().to_string();

    // TUI commands are explicit slash inputs. Bare words are prompts even
    // when they happen to equal a registered command name (for example
    // `quit`, `help`, or `run`).
    if head.starts_with('/') {
        if head.eq_ignore_ascii_case("/tui") && rest.eq_ignore_ascii_case("fullscreen") {
            let enabled = surface.modal() != Some(ModalKind::Fullscreen);
            match host
                .set_tui_setting("fullscreen", if enabled { "on" } else { "off" })
                .await
            {
                Ok(_) => {
                    if enabled {
                        surface.enter_modal(ModalKind::Fullscreen);
                    } else {
                        surface.leave_modal();
                    }
                    session.proj.settings = host.tui_settings();
                }
                Err(error) => session.notice(transcript, error),
            }
            requester.schedule_frame();
            return false;
        }
        if let Some(name) = host.resolve_command(head) {
            match host.check_command(&name, mid_turn) {
                Ok(()) => {
                    if name == "/goal" {
                        match goal_command(host, &rest).await {
                            Ok(line) => session.notice(transcript, line),
                            Err(reason) => session.notice(transcript, reason),
                        }
                        // The follow-up is model input, never a command line: it must
                        // not re-enter `handle_submit`, where `/quit` or `!cmd` would act.
                        if let Some(prompt) = host.take_followup_prompt() {
                            if mid_turn {
                                interjections.push(prompt, InterjectKind::Steer);
                                session.notice(
                                    transcript,
                                    "Goal set; its first prompt is queued and goes out after the running turn ends.",
                                );
                            } else {
                                start_prompt_turn(
                                    host,
                                    TuiView {
                                        composer: &mut *composer,
                                        nav: &mut *nav,
                                        session: &mut *session,
                                        transcript: &mut *transcript,
                                        viewed_agent: &mut *viewed_agent,
                                        paging: &mut *paging,
                                    },
                                    surface,
                                    TurnSlots {
                                        pending_echoes: &mut *pending_echoes,
                                        turn: &mut *turn,
                                    },
                                    requester,
                                    prompt,
                                )
                                .await;
                            }
                        }
                        requester.schedule_frame();
                        return false;
                    }
                    if name == "/changes"
                        && (rest.trim() == "send" || rest.trim_start().starts_with("comment "))
                    {
                        let words = rest.trim_start().strip_prefix("comment ");
                        match words {
                            Some(words) => {
                                let (line, text) =
                                    words.trim_start().split_once(' ').unwrap_or((words, ""));
                                let action = match line.parse::<usize>() {
                                    Ok(n) => session.panes.add_comment(n, text),
                                    Err(_) => crate::tui_panes::PaneAction::Notice(
                                        "usage: /changes comment <line> <text>".into(),
                                    ),
                                };
                                show_pane_action(action, session, transcript, surface, requester);
                            }
                            None => match session.panes.take_feedback_prompt() {
                                None => session.notice(transcript, "No review comments to send."),
                                // Like a goal's first prompt: queued behind a running turn, else started now.
                                Some(prompt) if mid_turn => {
                                    interjections.push(prompt, InterjectKind::Steer);
                                    session.notice(transcript, "Review comments queued; they go out after the running turn ends.");
                                }
                                Some(prompt) => {
                                    start_prompt_turn(
                                        host,
                                        TuiView {
                                            composer: &mut *composer,
                                            nav: &mut *nav,
                                            session: &mut *session,
                                            transcript: &mut *transcript,
                                            viewed_agent: &mut *viewed_agent,
                                            paging: &mut *paging,
                                        },
                                        surface,
                                        TurnSlots {
                                            pending_echoes: &mut *pending_echoes,
                                            turn: &mut *turn,
                                        },
                                        requester,
                                        prompt,
                                    )
                                    .await;
                                }
                            },
                        }
                        requester.schedule_frame();
                        return false;
                    }
                    if name == "/raw" {
                        session.raw_toggle = true;
                        requester.schedule_immediate();
                        return false;
                    }
                    if name == "/projects" {
                        open_project_picker(host, session, crate::tui_projects::PickKind::Home)
                            .await;
                        requester.schedule_immediate();
                        return false;
                    }
                    if name == "/plan" {
                        // The plan the model keeps with its todo tool (bogusyogi/coderight#259:
                        // this was Alt+P, which now opens the model picker).
                        let lines = session.todo_overlay.lines();
                        if lines.is_empty() {
                            session.notice(transcript, "No plan yet.");
                        } else {
                            transcript.push_cell(
                                Box::new(rightkit_terminal_ui::render::cell::PlainCell::new(lines)),
                                &session.theme,
                            );
                        }
                        flush_history(transcript, surface, requester);
                        requester.schedule_immediate();
                        return false;
                    }
                    if matches!(name.as_str(), "/observability" | "/ci" | "/changes") {
                        // Same handlers as the Alt chords, for terminals that never send Alt.
                        use crate::tui_panes::PaneKey;
                        let pane = match (name.as_str(), rest.trim()) {
                            ("/observability", "") => Some(PaneKey::Observability),
                            ("/ci", "") => Some(PaneKey::CiBand),
                            ("/changes", "") => Some(PaneKey::DiffOpen),
                            ("/changes", "next") => Some(PaneKey::HunkNext),
                            ("/changes", "prev") => Some(PaneKey::HunkPrev),
                            ("/changes", "accept") => Some(PaneKey::HunkAccept),
                            ("/changes", "revert") => Some(PaneKey::HunkRevert),
                            _ => None,
                        };
                        match pane {
                            None => session.notice(
                                transcript,
                                if name == "/changes" {
                                    "usage: /changes [next|prev|accept|revert|comment <line> <text>|send]"
                                } else {
                                    "usage: /observability, /ci"
                                },
                            ),
                            Some(pane) => {
                                let cwd = host
                                    .active_directory()
                                    .map(std::path::PathBuf::from)
                                    .unwrap_or_default();
                                match session.panes.run(pane, &cwd) {
                                    Some(action) => {
                                        show_pane_action(action, session, transcript, surface, requester)
                                    }
                                    None => session.notice(transcript, "Run /changes first to load the changes."),
                                }
                            }
                        }
                        requester.schedule_immediate();
                        return false;
                    }
                    if name == "/diff" {
                        let turn_only = match rest.trim() {
                            "" => false,
                            "turn" => true,
                            _ => {
                                session.notice(transcript, "usage: /diff [turn]");
                                requester.schedule_immediate();
                                return false;
                            }
                        };
                        match host.workspace_diff(turn_only).await {
                            Ok(diff) => {
                                session.inspection =
                                    Some(crate::tui_inspection::InspectionState::diff(&diff));
                                surface.enter_modal(ModalKind::DiffViewer);
                            }
                            Err(reason) => session.notice(transcript, reason),
                        }
                        requester.schedule_immediate();
                        return false;
                    }
                    if name == "/logs" {
                        if !rest.is_empty() {
                            session.notice(transcript, "usage: /logs");
                        } else {
                            let session_id = host
                                .current_session()
                                .unwrap_or_else(|| session.active_session.clone());
                            match host.session_log(&session_id).await {
                                Ok(logs) => {
                                    session.inspection =
                                        Some(crate::tui_inspection::InspectionState::diff(&logs));
                                    surface.enter_modal(ModalKind::DiffViewer);
                                }
                                Err(reason) => session.notice(transcript, reason),
                            }
                        }
                        requester.schedule_immediate();
                        return false;
                    }
                    if name == "/hooks" {
                        if !rest.is_empty() {
                            session.notice(transcript, "usage: /hooks");
                        } else {
                            match host.hooks_status().await {
                                Ok(status) => session.notice(
                                    transcript,
                                    format!("Hook readiness (redacted):\n{status}"),
                                ),
                                Err(reason) => session.notice(transcript, reason),
                            }
                        }
                        requester.schedule_frame();
                        return false;
                    }
                    if name == "/insights" {
                        match host.insights().await {
                            Ok(text) if !text.trim().is_empty() => session.notice(transcript, text),
                            Ok(_) => {
                                session.notice(transcript, "No session insights are available.")
                            }
                            Err(reason) => session.notice(transcript, reason),
                        }
                        requester.schedule_frame();
                        return false;
                    }
                    if name == "/init" {
                        if !rest.trim().is_empty() {
                            session.notice(transcript, "usage: /init");
                        } else if session.active_agent.is_some() {
                            // spawn_target_turn would route the prompt to the child agent.
                            session.notice(
                                transcript,
                                "Return to the main session before running /init.",
                            );
                        } else if let Some(root) = host.active_directory() {
                            start_prompt_turn(
                                host,
                                TuiView {
                                    composer: &mut *composer,
                                    nav: &mut *nav,
                                    session: &mut *session,
                                    transcript: &mut *transcript,
                                    viewed_agent: &mut *viewed_agent,
                                    paging: &mut *paging,
                                },
                                surface,
                                TurnSlots {
                                    pending_echoes: &mut *pending_echoes,
                                    turn: &mut *turn,
                                },
                                requester,
                                init_workspace_prompt(&root),
                            )
                            .await;
                        } else {
                            session.notice(transcript, "Select a workspace before running /init");
                        }
                        requester.schedule_frame();
                        return false;
                    }
                    if name == "/cd" && !rest.trim().is_empty() {
                        match host.select_repository(rest.trim()).await {
                            Ok(()) => {
                                rebind_view_to_active(
                                    host,
                                    TuiView {
                                        composer: &mut *composer,
                                        nav: &mut *nav,
                                        session: &mut *session,
                                        transcript: &mut *transcript,
                                        viewed_agent: &mut *viewed_agent,
                                        paging: &mut *paging,
                                    },
                                    interjections,
                                    format!("Switched workspace to {}", rest.trim()),
                                )
                                .await;
                            }
                            Err(error) => session.notice(transcript, error),
                        }
                        requester.schedule_frame();
                        return false;
                    }
                    if name == "/session" && !rest.trim().is_empty() && rest.trim() != "list" {
                        session.notice(
                            transcript,
                            format!(
                                "Session {} · workspace {}",
                                host.current_session()
                                    .unwrap_or_else(|| session.active_session.clone()),
                                host.active_directory().unwrap_or_else(|| "unknown".into())
                            ),
                        );
                        requester.schedule_frame();
                        return false;
                    }
                    if name == "/worktree" {
                        let mut args = rest.split_whitespace();
                        let action = args.next().unwrap_or("list");
                        let values: Vec<&str> = args.collect();
                        // A088 worktree menu: list renders a numbered menu;
                        // switch/remove accept a menu number, path or branch.
                        use rightkit_terminal_ui::nav::worktree_menu as wtm;
                        let entries = match host.worktree_action("list", &[]).await {
                            Ok(raw) => wtm::parse_porcelain(&wtm::porcelain_from_result(&raw)),
                            Err(_) => Vec::new(),
                        };
                        match wtm::parse_request(action, &values, &entries) {
                            Ok(wtm::WorktreeRequest::List) => {
                                let active = host.active_directory();
                                session.notice(
                                    transcript,
                                    wtm::render_menu(&entries, active.as_deref()),
                                );
                            }
                            Ok(wtm::WorktreeRequest::Create { branch, base, path }) => {
                                let mut a: Vec<&str> = vec![branch.as_str()];
                                if let Some(b) = base.as_deref() {
                                    a.push(b);
                                }
                                if let Some(p) = path.as_deref() {
                                    a.push(p);
                                }
                                match host.worktree_action("add", &a).await {
                                    Ok(output) | Err(output) => session.notice(transcript, output),
                                }
                            }
                            Ok(wtm::WorktreeRequest::Remove { path }) => {
                                match host.worktree_action("remove", &[path.as_str()]).await {
                                    Ok(output) | Err(output) => session.notice(transcript, output),
                                }
                            }
                            Ok(wtm::WorktreeRequest::Switch { path }) => {
                                match host.select_repository(&path).await {
                                    Ok(()) => {
                                        rebind_view_to_active(
                                            host,
                                            TuiView {
                                                composer: &mut *composer,
                                                nav: &mut *nav,
                                                session: &mut *session,
                                                transcript: &mut *transcript,
                                                viewed_agent: &mut *viewed_agent,
                                                paging: &mut *paging,
                                            },
                                            interjections,
                                            format!("Switched workspace to worktree {path}"),
                                        )
                                        .await;
                                    }
                                    Err(error) => session.notice(transcript, error),
                                }
                            }
                            Err(reason) => session.notice(transcript, reason),
                        }
                        requester.schedule_frame();
                        return false;
                    }
                    if matches!(
                        name.as_str(),
                        "/copy"
                            | "/rename"
                            | "/fork"
                            | "/clone"
                            | "/tree"
                            | "/export"
                            | "export"
                            | "/archive"
                            | "/delete"
                    ) {
                        run_session_command(
                            host,
                            &name,
                            &rest,
                            TuiView {
                                composer: &mut *composer,
                                nav: &mut *nav,
                                session: &mut *session,
                                transcript: &mut *transcript,
                                viewed_agent: &mut *viewed_agent,
                                paging: &mut *paging,
                            },
                            surface,
                            interjections,
                            turn,
                        )
                        .await;
                        requester.schedule_frame();
                        return false;
                    }
                    let should_stop = host.execute_command(&name, &rest).await;
                    if name == "/theme" || name == "/vim" || name == "/statusline" {
                        session.proj.settings_dirty = true;
                    }
                    if should_stop {
                        if let Err(error) = cancel_active_turn(host, turn).await {
                            session.notice(transcript, error);
                            requester.schedule_frame();
                            return false;
                        }
                    }
                    requester.schedule_frame();
                    return should_stop;
                }
                Err(reason) => session.notice(transcript, reason),
            }
            requester.schedule_frame();
            return false;
        }
        // L1: a command-shaped head (`/word`, not a path like `/tmp/x`) that
        // no registry, custom command or turn directive knows is a typo:
        // say so instead of spending a turn on it or steering it into the
        // running one.
        if !expanded_custom
            && is_command_shaped(head)
            && !is_turn_directive(&head.to_ascii_lowercase(), &rest)
        {
            session.notice(
                transcript,
                format!("Unknown command: {head}. Type /help for the list of commands."),
            );
            requester.schedule_frame();
            return false;
        }
    }

    if mid_turn {
        // P1-7: typed FIFO directives with immediate-interrupt semantics.
        // Steer stays queued and runs after the current turn ends; Cancel and
        // Reprompt take effect IMMEDIATELY on the in-flight turn — aborting
        // it at enqueue time instead of waiting for a drain that would only
        // run once the turn finished naturally (the old defect: a queued
        // cancel did nothing until the turn completed on its own, and the
        // abort then operated on an already-finished turn).
        let lower = text.trim().to_ascii_lowercase();
        let kind = if lower == "/cancel" || lower == "/stop" || lower == "/abort" {
            InterjectKind::Cancel
        } else if lower.starts_with("/reprompt ") || lower.starts_with("/replace ") {
            InterjectKind::Reprompt
        } else {
            InterjectKind::Steer
        };
        // Queue text is visible now; only an admitted follow-up has a durable
        // framed echo. Cancelled/discarded entries must not poison echo FIFO.
        if kind != InterjectKind::Steer {
            session.record(transcript, DaemonEvent::UserMessage { text: text.clone() });
        }
        match plan_immediate_interrupt(kind, &rest, interjections.len()) {
            ImmediateInterrupt::None => {
                // Queued messages stay out of the transcript until sent; the
                // live queue list above the composer shows them.
                interjections.push(text.clone(), InterjectKind::Steer);
            }
            ImmediateInterrupt::AbortAndDiscardAll { notice } => {
                // A stop discards everything queued around it: after "stop",
                // nothing else in the FIFO is a request the user still wants
                // carried out. The stop itself never enters the buffer.
                // Clear only once the cancel succeeded: a failed cancel leaves
                // the turn running and the queue intact.
                if let Err(error) = cancel_active_turn(host, turn).await {
                    session.notice(transcript, error);
                    return false;
                }
                interjections.clear();
                composer.set_streaming(false);
                session.working_started = None;
                session.working_signal = None;
                session.notice(transcript, notice);
            }
            ImmediateInterrupt::AbortAndReplace { framed, notice } => {
                // Discard everything queued, abort the in-flight turn, and
                // spawn the replacement immediately. The payload carries the
                // re-prompt envelope (note + <user_query> + unfinished-work
                // reminder) with UTF-8-boundary truncation already applied by
                // `frame_reprompt`.
                // Clear only once the cancel succeeded: a failed cancel leaves
                // the turn running and the queue intact.
                if let Err(error) = cancel_active_turn(host, turn).await {
                    session.notice(transcript, error);
                    return false;
                }
                interjections.clear();
                composer.set_streaming(true);
                session.working_started = Some(Instant::now());
                session.working_signal = None;
                session.begin_turn_status();
                pending_echoes.push_back(framed.clone());
                *turn = match spawn_target_turn(host, session, framed) {
                    Ok(turn) => Some(turn),
                    Err(error) => {
                        composer.set_streaming(false);
                        session.notice(transcript, error);
                        None
                    }
                };
                session.notice(transcript, notice);
            }
        }
        return false;
    }

    // A prompt the user typed may carry `!{cmd}` markers; the turn expands them (a custom
    // command's markers were expanded already, and its output is never scanned again).
    if !expanded_custom && session.active_agent.is_none() {
        host.stage_inline_shell(&text);
    }
    start_prompt_turn(
        host,
        TuiView {
            composer: &mut *composer,
            nav: &mut *nav,
            session: &mut *session,
            transcript: &mut *transcript,
            viewed_agent: &mut *viewed_agent,
            paging: &mut *paging,
        },
        surface,
        TurnSlots {
            pending_echoes: &mut *pending_echoes,
            turn: &mut *turn,
        },
        requester,
        text,
    )
    .await;
    false
}

/// Echo `text` as the session's next prompt and spawn its turn (on the viewed
/// agent when one is active). Callers guarantee no turn is in flight.
pub(super) async fn start_prompt_turn(
    host: &impl TurnHost,
    view: TuiView<'_>,
    surface: &mut Surface,
    slots: TurnSlots<'_>,
    requester: &FrameRequester,
    text: String,
) {
    let TuiView {
        composer,
        session,
        transcript,
        ..
    } = view;
    let TurnSlots {
        pending_echoes,
        turn,
    } = slots;
    // A turn that ended through Ctrl-C/cancel_active_turn never ran the
    // `wait_turn` branch's tail drain, so its already-queued canonical
    // events (final deltas, tool results, the interrupted notice) can still
    // sit behind the host's cursor with no turn in flight to tick the
    // maintenance poll. Fold them through the same reducer + echo dedup the
    // tick uses BEFORE the local echo lands — otherwise the cancelled
    // turn's tail paints after this prompt's `You` block.
    for event in host.poll_timeline_events().await {
        record_polled_event(session, transcript, pending_echoes, event);
    }
    flush_history(transcript, surface, requester);

    // S:I3 — the submitted prompt is the session's next typed event.
    let echo_deferred = host.inline_shell_staged(&text);
    if !echo_deferred {
        record_local_submission(session, transcript, pending_echoes, &text);
    }
    // The turn uploads any image file the prompt names; say so.
    if let Some(note) = crate::tui_image_input::attachment_notice(
        &text,
        host.active_directory().as_deref().map(std::path::Path::new),
    ) {
        session.notice(transcript, note);
    }
    // `!cmd` output queued since the last prompt rides in front of it; the
    // durable echo then carries the framed text, so suppress that instead.
    let prompt = rightkit_terminal_ui::user_shell::frame_with_pending_context(&text);
    if prompt != text && !echo_deferred {
        if let Some(echo) = pending_echoes.back_mut() {
            *echo = prompt.clone();
        }
    }
    composer.set_streaming(true);
    session.working_started = Some(Instant::now());
    session.working_signal = None;
    session.begin_turn_status();
    *turn = match spawn_target_turn(host, session, prompt) {
        Ok(turn) => Some(turn),
        Err(error) => {
            composer.set_streaming(false);
            session.notice(transcript, error);
            None
        }
    };
}

/// Process-wide handle to the TUI input reader's pause, set once by `drive`.
/// Ctrl+G needs exclusive use of the tty while the editor runs.
pub(super) static EDITOR_INPUT_PAUSE: std::sync::OnceLock<Arc<InputPause>> =
    std::sync::OnceLock::new();

/// Ctrl+G: hand the tty to `$VISUAL`/`$EDITOR` on the draft and load the
/// edited text back. The editor must not race the crossterm reader.
pub(super) fn run_external_editor(
    composer: &mut Composer,
    session: &mut SessionState,
    transcript: &mut Transcript,
    surface: &mut Surface,
    requester: &FrameRequester,
    text: &str,
) {
    let Some(pause) = EDITOR_INPUT_PAUSE.get() else {
        session.notice(
            transcript,
            "External editor is unavailable: no input reader.",
        );
        return;
    };
    pause.request();
    let _resume = InputPauseGuard::new(|| pause.resume());
    match rightkit_terminal_ui::terminal::external_editor::edit_text(text) {
        Ok(edited) => composer.set_text(&edited),
        Err(error) => session.notice(transcript, format!("External editor failed: {error}")),
    }
    // The editor painted over the viewport; keystrokes typed meanwhile went to
    // the editor, not the composer.
    if let Ok((w, h)) = ct_terminal::size() {
        surface.resize(w, h);
    }
    requester.record_reflow();
    requester.schedule_immediate();
}

/// A070/P-16: `/pty attach <id>`. Detach and kill act on the attached process
/// (Ctrl+] detaches); outside an attach they explain themselves.
pub(super) async fn run_pty_command(
    host: &impl TurnHost,
    command: rightkit_terminal_ui::pty_attach::PtyCommand,
    composer: &mut Composer,
    session: &mut SessionState,
    transcript: &mut Transcript,
    surface: &Surface,
    requester: &FrameRequester,
) {
    use rightkit_terminal_ui::pty_attach::{PtyAttach, PtyCommand};
    match command {
        PtyCommand::Attach(id) => match host.pty_attach(&id).await {
            Ok(lease) => {
                let (width, height) = surface.screen_size();
                let mut pty = PtyAttach::new(id.clone(), lease, width, height);
                // Replay the retained tail so the user sees where it is.
                // The retained tail feeds the terminal-grid pane, not the transcript.
                if let Ok(snapshot) = host.running_output(&id).await {
                    let _ = pty.ingest_snapshot(&snapshot);
                }
                session.notice(
                    transcript,
                    format!("Attached to {id}. Keys go to the process; Ctrl+] detaches."),
                );
                session.pty = Some(pty);
                pty_apply_intents(host, session, transcript).await;
                pty_show_partial(composer, session);
            }
            Err(error) => session.notice(transcript, format!("Cannot attach to {id}: {error}")),
        },
        PtyCommand::Detach => session.notice(transcript, "Not attached to a PTY process."),
        PtyCommand::Kill => session.notice(
            transcript,
            "Not attached to a PTY process. Stop a shell from the Running panel.",
        ),
    }
    requester.schedule_immediate();
}

/// Route one event to the attached PTY and execute what it asks for.
pub(super) async fn pty_attached_event(
    host: &impl TurnHost,
    event: &TuiEvent,
    composer: &mut Composer,
    session: &mut SessionState,
    transcript: &mut Transcript,
    requester: &FrameRequester,
) {
    if let Some(pty) = session.pty.as_mut() {
        pty.handle(event);
    }
    pty_apply_intents(host, session, transcript).await;
    pty_poll(host, session, transcript).await;
    pty_show_partial(composer, session);
    requester.schedule_immediate();
}

/// Execute queued PTY intents in order; a failed write ends the attach so
/// input is never silently dropped or reordered.
pub(super) async fn pty_apply_intents(
    host: &impl TurnHost,
    session: &mut SessionState,
    transcript: &mut Transcript,
) {
    use rightkit_terminal_ui::pty_attach::PtyIntent;
    let Some(pty) = session.pty.as_mut() else {
        return;
    };
    let id = pty.id().to_string();
    let mut detach = false;
    let mut failure: Option<String> = None;
    for intent in pty.drain_intents() {
        match intent {
            PtyIntent::Write {
                bytes,
                epoch,
                sequence,
            } => match host.pty_write(&id, &bytes, epoch, sequence).await {
                Ok(()) => pty.write_accepted(),
                Err(error) => {
                    failure = Some(error);
                    break;
                }
            },
            PtyIntent::Resize { rows, cols } => {
                if let Err(error) = host.pty_resize(&id, rows, cols).await {
                    failure = Some(error);
                    break;
                }
            }
            PtyIntent::Detach => {
                detach = true;
                break;
            }
        }
    }
    if detach || failure.is_some() {
        if let Some(mut pty) = session.pty.take() {
            if let Some(line) = pty.flush_partial() {
                session.notice(transcript, line);
            }
        }
        let _ = host.pty_detach(&id).await;
        session.notice(
            transcript,
            match failure {
                Some(error) => format!("Detached from {id}: {error}"),
                None => format!("Detached from {id}."),
            },
        );
    }
}

/// Pull new output for the attached process into the transcript.
pub(super) async fn pty_poll(
    host: &impl TurnHost,
    session: &mut SessionState,
    transcript: &mut Transcript,
) {
    let Some(pty) = session.pty.as_mut() else {
        return;
    };
    let id = pty.id().to_string();
    match host.running_output(&id).await {
        Ok(snapshot) => {
            // Output renders in the terminal-grid pane, not the transcript.
            let _ = pty.ingest_snapshot(&snapshot);
        }
        Err(error) => {
            if let Some(mut pty) = session.pty.take() {
                if let Some(line) = pty.flush_partial() {
                    session.notice(transcript, line);
                }
            }
            session.notice(transcript, format!("PTY process {id} ended: {error}"));
        }
    }
}

/// Show the child's unfinished line (its prompt) in the composer.
pub(super) fn pty_show_partial(composer: &mut Composer, session: &SessionState) {
    composer.set_placeholder_override(
        session
            .pty
            .as_ref()
            .map(|pty| format!("[{}] {}", pty.id(), pty.partial_line())),
    );
}

/// `!cmd` / `!!cmd`: run in the session directory, show the output in the
/// transcript, and (for `!cmd`) queue it as context for the model's next
/// prompt. Runs asynchronously: output streams to the transcript from
/// `drain_user_shell` on the UI tick, and Esc / Ctrl+C kills it.
pub(super) async fn run_user_shell(
    host: &impl TurnHost,
    shell: rightkit_terminal_ui::user_shell::UserShell,
    session: &mut SessionState,
    transcript: &mut Transcript,
    surface: &mut Surface,
    requester: &FrameRequester,
) {
    let cwd = host
        .active_directory()
        .map(std::path::PathBuf::from)
        .or_else(|| std::env::current_dir().ok())
        .unwrap_or_default();
    session.record(
        transcript,
        DaemonEvent::UserMessage {
            text: format!(
                "!{}{}",
                if shell.exclude_from_context { "!" } else { "" },
                shell.command
            ),
        },
    );
    flush_history(transcript, surface, requester);
    requester.schedule_immediate();
    if rightkit_terminal_ui::user_shell::is_active() {
        session.notice(
            transcript,
            "A shell command is still running (Esc or Ctrl+C stops it).",
        );
    } else {
        let job = rightkit_terminal_ui::user_shell::spawn(&shell.command, &cwd);
        rightkit_terminal_ui::user_shell::set_active(job, shell, cwd);
    }
    requester.schedule_frame();
}

/// Stream the active `!cmd`'s new output into the transcript and settle it
/// when it ends. Returns true while a shell is still running.
pub(super) fn drain_user_shell(
    composer: &mut Composer,
    session: &mut SessionState,
    transcript: &mut Transcript,
    surface: &mut Surface,
    requester: &FrameRequester,
) -> bool {
    let Some(poll) = rightkit_terminal_ui::user_shell::poll_active() else {
        composer.set_shell_running(false);
        return false;
    };
    if !poll.new_output.trim().is_empty() {
        session.notice(transcript, poll.new_output.trim_end().to_string());
    }
    let running = poll.finished.is_none();
    if let Some((command, cwd, exclude, run)) = poll.finished {
        session.notice(transcript, run.display(&command));
        if !exclude {
            rightkit_terminal_ui::user_shell::push_context(run.context_block(&command, &cwd));
        }
    }
    composer.set_shell_running(running);
    flush_history(transcript, surface, requester);
    requester.schedule_frame();
    running
}

/// What a mid-turn directive must do to the IN-FLIGHT turn right now (P1-7
/// immediate-interrupt semantics). Pure so the semantics are unit-testable
/// without a running loop.
///
/// - `Steer` interrupts nothing; it stays queued (`None`).
/// - `Cancel` aborts the turn and discards the whole queue.
/// - `Reprompt` aborts the turn and spawns its framed replacement now,
///   discarding the queue behind it. `queued` is how many messages were
///   waiting when this directive arrived (for the dropped-count notice).
pub(super) enum ImmediateInterrupt {
    None,
    AbortAndDiscardAll { notice: String },
    AbortAndReplace { framed: String, notice: String },
}

pub(super) fn dropped_suffix(queued: usize) -> String {
    match queued {
        0 => String::new(),
        1 => " 1 queued message was discarded.".to_string(),
        n => format!(" {n} queued messages were discarded."),
    }
}

pub(super) fn plan_immediate_interrupt(
    kind: InterjectKind,
    reprompt_payload: &str,
    queued: usize,
) -> ImmediateInterrupt {
    match kind {
        InterjectKind::Steer => ImmediateInterrupt::None,
        InterjectKind::Cancel => ImmediateInterrupt::AbortAndDiscardAll {
            notice: format!("Turn cancelled.{}", dropped_suffix(queued)),
        },
        InterjectKind::Reprompt => ImmediateInterrupt::AbortAndReplace {
            framed: InterjectionBuffer::frame_reprompt(reprompt_payload),
            notice: format!(
                "Re-prompted -- the previous turn was stopped and its replacement started.{}",
                dropped_suffix(queued)
            ),
        },
    }
}

/// Put a pane's answer in the transcript: its lines as a cell, or a one-line notice.
pub(super) fn show_pane_action(
    action: crate::tui_panes::PaneAction,
    session: &mut SessionState,
    transcript: &mut Transcript,
    surface: &mut Surface,
    requester: &FrameRequester,
) {
    match action {
        crate::tui_panes::PaneAction::Show(lines) => {
            transcript.push_cell(
                Box::new(rightkit_terminal_ui::render::cell::PlainCell::new(lines)),
                &session.theme,
            );
            flush_history(transcript, surface, requester);
        }
        crate::tui_panes::PaneAction::Notice(text) => session.notice(transcript, text),
    }
}

pub(super) fn flush_history(
    transcript: &mut Transcript,
    surface: &mut Surface,
    requester: &FrameRequester,
) {
    if !surface.can_insert_history() {
        requester.schedule_frame();
        return;
    }
    let (width, _) = surface.screen_size();
    let lines = transcript.drain_finalized(width);
    if !lines.is_empty() {
        // Codex queues history until the next draw has settled its viewport.
        // Inserting while finalized cells still reserve rows leaves blank
        // bands when that oversized viewport then shrinks.
        surface.queue_history(lines);
    }
    requester.schedule_frame();
}

/// Insert display-ready lines into the terminal's own scrollback above the
/// composer (`Surface::insert_history`). Shared by transcript flushing,
/// P2-5 eviction salvage, and P2-5 durable-history paging. `&mut` because a
/// slide-down insertion moves the viewport's top and records the released
/// band for the next frame's erase pass.
/// Paint a `.png` a tool read as a Kitty-graphics picture in the scrollback (B-cximages): blank
/// rows are inserted above the live area and the picture is placed over them, so it scrolls with the
/// chat. Anything that is not a small valid PNG inside the workspace is skipped silently.
pub(super) fn show_kitty_image(surface: &mut Surface, root: Option<&std::path::Path>, path: &str) {
    use rightkit_terminal_ui::terminal::kitty_image::{
        cell_box, display_png, png_size, MAX_PNG_BYTES,
    };
    let path = std::path::Path::new(path);
    let full = match (path.is_absolute(), root) {
        (true, _) => path.to_path_buf(),
        (false, Some(root)) => root.join(path),
        (false, None) => return,
    };
    let Ok(meta) = std::fs::metadata(&full) else {
        return;
    };
    if !meta.is_file() || meta.len() as usize > MAX_PNG_BYTES {
        return;
    }
    let Ok(bytes) = std::fs::read(&full) else {
        return;
    };
    let Some(size) = png_size(&bytes) else { return };
    let (screen_cols, _) = surface.screen_size();
    let (cols, rows) = cell_box(size, (screen_cols / 2).max(1));
    let Some(sequence) = display_png(&bytes, cols, rows) else {
        return;
    };
    if !surface.can_insert_history() {
        return;
    }
    let blanks: Vec<HyperlinkLine> = (0..rows)
        .map(|_| HyperlinkLine::from(rightkit_terminal_ui::ratatui::text::Line::from("")))
        .collect();
    insert_scrollback_lines(surface, &blanks);
    let top = surface.viewport().top.saturating_sub(rows);
    let mut out = io::stdout();
    // Save the cursor, go to the first reserved row, draw (the picture does not move the cursor), restore.
    let _ = out.write_all(format!("\x1b7\x1b[{};1H", top + 1).as_bytes());
    let _ = out.write_all(&sequence);
    let _ = out.write_all(b"\x1b8");
    let _ = out.flush();
}

pub(super) fn insert_scrollback_lines(surface: &mut Surface, lines: &[HyperlinkLine]) {
    if lines.is_empty() || !surface.can_insert_history() {
        return;
    }
    let mut out = io::stdout();
    // The exact pre-call cursor position is whatever the composer last
    // drew it at; any transient mismatch self-heals on the very next
    // `render`, which repositions the real cursor unconditionally.
    let cursor = (0, surface.viewport().top);
    let _ = surface.insert_history(&mut out, lines, HistoryLineWrapPolicy::PreWrap, cursor);
}

/// One rule above the input plus the one persistent footer row. The footer
/// sits directly under the composer: dim text separates them, so a second
/// rule only cost a row.
pub(super) const COMPOSER_CHROME_ROWS: u16 = 2;

/// Row geometry of the input frame inside the inline viewport.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct ChromeLayout {
    pub(super) status: Rect,
    pub(super) queue: Rect,
    pub(super) working: Rect,
    pub(super) rule_top: Rect,
    pub(super) composer: Rect,
    pub(super) subagents: Rect,
    pub(super) rule_bottom: Rect,
    pub(super) footer: Rect,
}

/// Pack the input frame from the bottom up so the footer is always the last
/// row of `area`; the transcript tail takes whatever is left above. Rows
/// degrade (footer, rule, working) when `area` is too short.
pub(super) fn chrome_layout(
    area: Rect,
    composer_rows: u16,
    subagent_rows: u16,
    working: bool,
    queue_rows: u16,
) -> ChromeLayout {
    let mut bottom = area.bottom();
    let mut take = |want: u16, floor: u16| -> Rect {
        let rows = want.min(bottom.saturating_sub(floor.max(area.y)));
        bottom -= rows;
        Rect {
            x: area.x,
            y: bottom,
            width: area.width,
            height: rows,
        }
    };
    let footer = take(1, area.y);
    // No rule between the composer and the footer (design revision 3).
    let rule_bottom = take(0, area.y);
    let subagents = take(subagent_rows, area.y);
    let composer = take(composer_rows, area.y);
    let rule_top = take(1, area.y);
    let working = take(u16::from(working), area.y);
    let queue = take(queue_rows, area.y);
    let status = Rect {
        x: area.x,
        y: area.y,
        width: area.width,
        height: bottom - area.y,
    };
    ChromeLayout {
        status,
        queue,
        working,
        rule_top,
        composer,
        subagents,
        rule_bottom,
        footer,
    }
}

/// A hairline above the composer.
pub(super) fn composer_rule(
    width: u16,
    theme: &Theme,
) -> rightkit_terminal_ui::ratatui::text::Line<'static> {
    use rightkit_terminal_ui::ratatui::style::Style;
    rightkit_terminal_ui::ratatui::text::Line::from(
        rightkit_terminal_ui::ratatui::text::Span::styled(
            "\u{2500}".repeat(width as usize),
            Style::default().fg(theme.color(rightkit_terminal_ui::component::Role::Border)),
        ),
    )
}

/// First complete bold `**heading**` in a reasoning summary (Codex status
/// header). Single-line, bounded.
pub(super) fn reasoning_heading_of(text: &str) -> Option<String> {
    let start = text.find("**")? + 2;
    let end = text[start..].find("**")? + start;
    let heading = text[start..end].trim();
    if heading.is_empty() || heading.contains('\n') {
        return None;
    }
    Some(heading.chars().take(80).collect())
}

/// Working-line activity for a running tool call: "Running <cmd>",
/// "Reading <file>", "Editing <file>", else "Running <tool>".
pub(super) fn tool_activity_label(name: &str, args_json: &str) -> String {
    let args: serde_json::Value = serde_json::from_str(args_json).unwrap_or_default();
    let field = |keys: &[&str]| {
        keys.iter()
            .find_map(|k| args.get(*k).and_then(serde_json::Value::as_str))
            .map(|v| {
                // First line only, clipped with a visible ellipsis.
                let line = v.lines().next().unwrap_or("").trim();
                if line.chars().count() > 60 {
                    let mut cut: String = line.chars().take(59).collect();
                    cut.push('…');
                    cut
                } else {
                    line.to_string()
                }
            })
    };
    // By the tool's true name: any other tool is named, not summed up by keys it may not read.
    let label = match name {
        "read_file" | "view_image" => field(&["path"]).map(|f| format!("Reading {f}")),
        "Read" => field(&["file_path"]).map(|f| format!("Reading {f}")),
        _ => match previewed_tool(name) {
            Some(PreviewedTool::Shell) => field(&["command"]).map(|c| format!("Running {c}")),
            Some(
                PreviewedTool::Write { path_key }
                | PreviewedTool::Edit { path_key }
                | PreviewedTool::MultiEdit { path_key },
            ) => field(&[path_key]).map(|f| format!("Editing {f}")),
            Some(PreviewedTool::ApplyPatch) | None => None,
        },
    };
    label.unwrap_or_else(|| format!("Running {name}"))
}

/// Row the inline viewport starts at: never above the launch cursor row, and
/// never so high that the viewport would not end on the screen's last row.
pub(super) fn bottom_anchored_launch_row(launch_row: u16, rows: u16, viewport_height: u16) -> u16 {
    launch_row.max(rows.saturating_sub(viewport_height.max(1)))
}

/// Composer placeholder after an approval Esc: the user is expected to
/// redirect the model.
pub(super) fn reject_placeholder(model: &str) -> String {
    let model = model.split(" \u{b7} ").next().unwrap_or("").trim();
    if model.is_empty() {
        "Tell the model what to do instead".to_string()
    } else {
        format!("Tell {model} what to do instead")
    }
}

/// The model label the chrome shows: the committed route's model (with its
/// effort), else the identity projection's model.
pub(super) fn footer_model(host: &impl TurnHost, session: &SessionState) -> String {
    let committed = host.committed_route();
    let model = committed
        .model
        .filter(|m| !m.trim().is_empty())
        .or_else(|| session.identity.attribution().map(|a| a.model.clone()))
        .unwrap_or_default();
    match committed.effort.filter(|e| !e.trim().is_empty()) {
        Some(effort) if !model.is_empty() => format!("{model} \u{b7} {effort}"),
        _ => model,
    }
}

/// The footer's two halves that come from the session: who answers (`gpt-6.1-sol · high`) and
/// the figures, context first (`14% ctx`, `$0.0123`, `cache 92%`, then what is running).
pub(super) fn footer_right(host: &impl TurnHost, session: &SessionState) -> (String, Vec<String>) {
    let settings = host.tui_settings();
    let show_model = settings.shows("model");
    let mut label = footer_model(host, session);
    // More than one model in use: `N models` stands in for the model name.
    if let Some(root) = &session.cast {
        let models = rightkit_terminal_ui::render::cast::distinct_models(root);
        if models > 1 && !label.is_empty() {
            let effort = label.split_once(" \u{b7} ").map(|(_, e)| e.to_string());
            label = match effort {
                Some(e) => format!("{models} models \u{b7} {e}"),
                None => format!("{models} models"),
            };
        }
    }
    if !show_model {
        label.clear();
    }
    let mut parts = Vec::new();
    if settings.shows("ctx") {
        if let Some(fraction) = session.context_fraction {
            // Never show a hollow 0%; round up so a started window reads >= 1%.
            let percent = ((fraction * 100.0).ceil() as u32).clamp(1, 100);
            parts.push(format!("{percent}% ctx"));
        }
        // Usage arrived but the model's window is unknown.
        else if session.last_prompt.is_some() {
            parts.push("? ctx".to_string());
        }
    }
    if host.keeps_warm() {
        parts.push("warm".to_string());
    }
    if settings.shows("cost") {
        // Nothing to report before the first priced request: say nothing
        // rather than "cost unavailable" on every idle frame.
        if let Some(cost) = session.cost_usd {
            let figure = if cost >= 1.0 {
                format!("${cost:.2}")
            } else {
                format!("${cost:.4}")
            };
            // A figure the provider charged is marked apart from a price-table estimate.
            parts.push(if session.cost_billed {
                format!("{figure} billed")
            } else {
                figure
            });
        }
    }
    if settings.shows("cache") {
        if let Some(part) = cache_footer_part(session.last_prompt) {
            parts.push(part);
        }
    }
    if let Some(tools) = session.running_tools.chip() {
        parts.push(tools);
    }
    if let Some(running) = session.subagents.footer_summary() {
        parts.push(running);
    }
    if let Some(chip) = session.panes.footer_chip() {
        parts.push(chip);
    }
    if settings.shows("script") && !settings.statusline_command.is_empty() {
        if let Some(line) = session.status_script.line() {
            parts.push(line);
        }
    }
    if settings.shows("plugin") {
        if let Some(part) = session.plugin_slots.footer_part() {
            parts.push(part);
        }
    }
    (label, parts)
}

/// `cache 92%`: the provider cache hit rate of the latest usage report.
/// `prompt` is every input bucket (uncached + cache read + cache write), so
/// the ratio is the hit rate. A visible 0% on a later turn is the cheapest
/// signal that the cache broke.
pub(super) fn cache_footer_part(last_prompt: Option<(i64, i64)>) -> Option<String> {
    let (prompt, cached) = last_prompt?;
    if prompt <= 0 {
        return None;
    }
    let hit = (cached.max(0).saturating_mul(100) / prompt).clamp(0, 100);
    Some(format!("cache {hit}%"))
}

/// One footer row: hints (or startup progress, or the agent breadcrumb once
/// descended) on the left, the model on the right.
/// The footer's left-edge permission-mode marker. `None` for `Ask` (the
/// default shows nothing), like Claude Code's mode line.
pub(super) fn permission_mode_footer_label(
    mode: rightkit_agent_policy::PermissionMode,
) -> &'static str {
    use rightkit_agent_policy::PermissionMode;
    match mode {
        PermissionMode::Ask => "Ask",
        PermissionMode::AcceptEdits => "⏵⏵ Accept edits",
        PermissionMode::AutoSafe => "⏵⏵ Auto",
        PermissionMode::Bypass => "⚠ Yolo",
        PermissionMode::Plan => "⏸ Plan",
    }
}

/// Current git branch (or short detached sha) for `dir`, read from `.git/HEAD`.
pub(super) fn git_branch(dir: &str) -> Option<String> {
    let mut path = std::path::PathBuf::from(dir);
    loop {
        let head = path.join(".git").join("HEAD");
        if let Ok(text) = std::fs::read_to_string(&head) {
            let text = text.trim();
            return Some(match text.strip_prefix("ref: refs/heads/") {
                Some(branch) => branch.to_string(),
                None => text.chars().take(7).collect(),
            });
        }
        if !path.pop() {
            return None;
        }
    }
}

/// Keep the right-hand end of `text` within `max` display columns, marking
/// the cut with a leading `…`.
pub(super) fn left_truncate(text: &str, max: usize) -> String {
    use rightkit_terminal_ui::transcript::wrap::display_width;
    if display_width(text) <= max {
        return text.to_string();
    }
    if max == 0 {
        return String::new();
    }
    let mut tail: Vec<char> = Vec::new();
    let mut used = 1;
    for ch in text.chars().rev() {
        let w = display_width(&ch.to_string());
        if used + w > max {
            break;
        }
        used += w;
        tail.push(ch);
    }
    tail.reverse();
    format!("…{}", tail.into_iter().collect::<String>())
}

/// `~/src/app` for a path under the user's home directory: the home prefix is
/// noise that pushes the part that identifies the project off the row.
pub(super) fn home_relative(path: &str) -> String {
    let home = std::env::var("HOME")
        .or_else(|_| std::env::var("USERPROFILE"))
        .unwrap_or_default();
    let home = home.trim_end_matches(['/', '\\']);
    if home.is_empty() {
        return path.to_string();
    }
    match path.strip_prefix(home) {
        Some("") => "~".to_string(),
        Some(rest) if rest.starts_with(['/', '\\']) => format!("~{rest}"),
        _ => path.to_string(),
    }
}

/// Static marker for startup progress in the footer.
pub(super) const STARTUP_GLYPH: &str = "•";

/// Seconds a startup phase must run before the footer shows a clock for it.
pub(super) const STARTUP_CLOCK_AFTER_SECS: u64 = 5;

/// What the footer row shows: the directory, branch, model and permission mode, the host's
/// startup state, the agent breadcrumb, a warning and the goal chip.
pub(super) struct FooterContent<'a> {
    pub(super) cwd: &'a str,
    pub(super) branch: Option<&'a str>,
    pub(super) model: &'a str,
    pub(super) figures: &'a [String],
    pub(super) mode: rightkit_agent_policy::PermissionMode,
    pub(super) readiness: Option<&'a HostReadiness>,
    pub(super) crumb: Option<&'a str>,
    pub(super) warning: Option<&'a str>,
    pub(super) goal: Option<&'a str>,
    /// R26: who hosts Membrane's resident. Shown last, when nothing else claims the slot.
    pub(super) context_host: Option<&'a str>,
}
