use super::*;

/// The calling chat, proven from the calling process rather than taken from its environment
///. `ancestors` are this command's ancestor processes, nearest first (`None`: they could
/// not be read); `chat_process` says what each one is. The nearest one that is a chat decides:
/// * a Claude chat's own process: that chat, proven (`detected`). A
///   `CLAUDE_CODE_MESSAGING_SOCKET` naming another chat's socket is refused.
/// * a harness process (Codex, Muse): the chat its variable (`CODEX_THREAD_ID`,
///   `MUSE_SESSION_ID`) names, not proven, because one such process runs several chats: its
///   messages are marked unverified and carry no user words. A variable naming a chat of
///   another harness is refused; no variable is a plain terminal.
/// * no chat above it: a plain terminal (`the host app CLI`), and any chat variable in the
///   environment is refused, since nothing shows this command runs in that chat. So is a
///   chat variable when the processes could not be read.
///
/// Every variable is only checked against the process, never trusted alone.
///
/// Before it settles on any ancestor, or on no chat, it looks once more at the nearer ancestors
/// it passed over: a Claude chat's registry file read while Claude rewrote it fails its check,
/// and the chat that launched it (a farther Claude chat) must not stand in for it. Only a
/// verified registry file counts then too.
pub fn prove_caller(
    sessions: &[LocalSession],
    env: &dyn Fn(&str) -> Option<String>,
    ancestors: Option<&[Ancestor]>,
    chat_process: &dyn Fn(&Ancestor) -> Option<ChatProcess>,
) -> Result<Caller, ChatError> {
    prove_caller_noting(sessions, env, ancestors, chat_process).map(|(caller, _)| caller)
}

/// `prove_caller`, plus a trace note (a token) when the proof took the second look or ended at a
/// harness without its variable.
pub(super) fn prove_caller_noting(
    sessions: &[LocalSession],
    env: &dyn Fn(&str) -> Option<String>,
    ancestors: Option<&[Ancestor]>,
    chat_process: &dyn Fn(&Ancestor) -> Option<ChatProcess>,
) -> Result<(Caller, Option<String>), ChatError> {
    let var = |name: &str| {
        env(name)
            .map(|v| v.trim().to_string())
            .filter(|v| !v.is_empty())
    };
    let refuse = |name: &str, value: &str, why: &str| {
        ChatError::Invalid(brand::branded(&format!(
            "{name} names the chat \"{value}\", but {why}. @product@ takes the sender from the \
             calling process, not from the environment, so nothing was sent as that chat"
        )))
    };
    let mut claims: Vec<String> = [
        "CLAUDE_CODE_MESSAGING_SOCKET",
        "CLAUDE_SESSION_ID",
        "CLAUDE_CODE_SESSION_ID",
    ]
    .iter()
    .map(|name| name.to_string())
    .collect();
    claims.extend(
        std::iter::once(&"codex")
            .chain(codex_hook::HOOK_HARNESSES)
            .map(|kind| harness_variable(kind)),
    );
    claims.push(harness_variable(antigravity::KIND));
    // A harness registered through the plugin's hook names its chat the same way.
    for kind in sessions
        .iter()
        .map(|s| s.kind.as_str())
        .filter(|kind| codex_hook::valid_hook_harness(kind))
    {
        let name = harness_variable(kind);
        if !claims.contains(&name) {
            claims.push(name);
        }
    }
    let unproven = |why: &str| match claims
        .iter()
        .find_map(|name| var(name.as_str()).map(|value| (name.as_str(), value)))
    {
        Some((name, value)) => Err(refuse(name, value.as_str(), why)),
        None => Ok(cli_caller()),
    };
    let Some(ancestors) = ancestors else {
        return unproven("this computer's process list could not be read to check it")
            .map(|caller| (caller, None));
    };
    let accept = |caller: Caller| {
        if let Some(socket) = var("CLAUDE_CODE_MESSAGING_SOCKET")
            && caller
                .reply_socket
                .as_deref()
                .is_some_and(|own| own != socket)
        {
            return Err(refuse(
                "CLAUDE_CODE_MESSAGING_SOCKET",
                socket.as_str(),
                format!("this command runs in the Claude chat \"{}\"", caller.name).as_str(),
            ));
        }
        Ok(caller)
    };
    let second_look = |passed: &[&Ancestor]| {
        passed
            .iter()
            .copied()
            .find_map(|ancestor| match chat_process(ancestor) {
                Some(ChatProcess::One(caller)) => Some((ancestor.pid, caller)),
                _ => None,
            })
    };
    let mut passed: Vec<&Ancestor> = Vec::new();
    for ancestor in ancestors {
        let found = match chat_process(ancestor) {
            None => {
                passed.push(ancestor);
                continue;
            }
            Some(found) => {
                if let Some((pid, caller)) = second_look(passed.as_slice()) {
                    let note = format!("proven_on_second_look_pid_{pid}");
                    return accept(caller).map(|caller| (caller, Some(note)));
                }
                found
            }
        };
        match found {
            ChatProcess::One(caller) => return accept(caller).map(|caller| (caller, None)),
            ChatProcess::Harness(kind) => {
                let variable = harness_variable(&kind);
                let Some(id) = var(variable.as_str()) else {
                    let note = format!("harness_{kind}_pid_{}_without_variable", ancestor.pid);
                    return Ok((cli_caller(), Some(note)));
                };
                let listed = sessions.iter().find(|s| s.id == id);
                if let Some(other) = listed.filter(|s| s.kind != kind) {
                    return Err(refuse(
                        variable.as_str(),
                        id.as_str(),
                        format!(
                            "that is a {} chat and this command runs in {kind}",
                            other.kind
                        )
                        .as_str(),
                    ));
                }
                if CAPTURING_SENDER.get() {
                    thread_proof::remember(Some((&id, &kind)));
                }
                let word: String = kind
                    .chars()
                    .take(1)
                    .flat_map(char::to_uppercase)
                    .chain(kind.chars().skip(1))
                    .collect();
                return Ok((
                    Caller {
                        name: listed.map_or_else(
                            || format!("{word} chat {}", id.chars().take(8).collect::<String>()),
                            sender_name_of,
                        ),
                        id,
                        reply_socket: None,
                        detected: false,
                    },
                    None,
                ));
            }
        }
    }
    if let Some((pid, caller)) = second_look(passed.as_slice()) {
        let note = format!("proven_on_second_look_pid_{pid}");
        return accept(caller).map(|caller| (caller, Some(note)));
    }
    unproven("this command does not run inside any chat").map(|caller| (caller, None))
}

/// Work out the calling chat. With `from` (`--from`, a chat id or title on this computer) it is
/// a lookup by name, for reading that chat's inbox or receipts: it proves nothing (`detected`
/// is false) and a send never takes its sender from it. Without `from`, the chat is proven
/// from this process's ancestors (`prove_caller`), reading Claude's registry folders and the
/// chats the host app registered.
pub fn identify(
    sessions: &[LocalSession],
    env: &dyn Fn(&str) -> Option<String>,
    from: Option<&str>,
) -> Result<Caller, ChatError> {
    thread_proof::remember(None);
    SENDER_PROCESSES.with(|found| found.borrow_mut().clear());
    let caller_of = |s: &LocalSession| Caller {
        id: s.id.clone(),
        name: sender_name_of(s),
        reply_socket: if s.kind == "claude" {
            s.messaging_socket.clone()
        } else {
            None
        },
        detected: false,
    };
    if let Some(wanted) = from {
        let wanted = wanted.trim().to_lowercase();
        let named: Vec<&LocalSession> = sessions
            .iter()
            .filter(|s| s.name.to_lowercase() == wanted)
            .collect();
        let hit = sessions
            .iter()
            .find(|s| s.id.to_lowercase() == wanted)
            .or(if named.len() == 1 {
                Some(named[0])
            } else {
                None
            });
        return hit.map(caller_of).ok_or(ChatError::NotFound(wanted));
    }
    let registered = Store::open_default()
        .map(|store| store.registered_sessions())
        .unwrap_or_default();
    let claude_dirs: Vec<std::path::PathBuf> = deliver_claude::sessions_dirs()
        .into_iter()
        .map(|(dir, _)| dir)
        .collect();
    let ancestry = read_ancestry();
    let ancestors: Option<Vec<Ancestor>> = ancestry.as_ref().map(|found| {
        found
            .ancestors
            .iter()
            .map(|a| Ancestor {
                pid: a.pid,
                name: a.name.clone(),
            })
            .collect()
    });
    PROOF_NOTE.with(|kept| *kept.borrow_mut() = None);
    CAPTURING_SENDER.set(true);
    let proved = prove_caller_noting(sessions, env, ancestors.as_deref(), &|ancestor| {
        chat_process(sessions, &registered, &claude_dirs, ancestor)
    });
    CAPTURING_SENDER.set(false);
    let (caller, note) = proved.map_err(|error| match error {
        ChatError::Invalid(message) => ChatError::Invalid(format!(
            "{message}. Proof trace: {}",
            proof_trace(sessions, ancestry.as_ref(), &claude_dirs)
        )),
        other => other,
    })?;
    // A plain terminal while a Claude chat's variables are set is a proof that failed: keep why
    // for the send trace (`trace_sender_proof`) and the whole proof trace in the log.
    let claude_variables = CLAUDE_VARIABLES
        .iter()
        .any(|name| env(name).is_some_and(|value| !value.trim().is_empty()));
    let note = note
        .or_else(|| thread_proof::harness(&caller.id).map(|kind| format!("{kind}_harness_only")))
        .or_else(|| {
            (caller.id == CLI_CALLER_ID && claude_variables)
                .then(|| "cli_with_claude_variables".to_string())
        });
    if let Some(note) = note {
        if caller.id == CLI_CALLER_ID && claude_variables {
            sendlog::event(
                rightkit_logs::Level::Warn,
                "chat.sender.unproven",
                json!({
                    "reason": note.as_str(),
                    "proofTrace": proof_trace(sessions, ancestry.as_ref(), &claude_dirs),
                }),
            );
        }
        PROOF_NOTE.with(|kept| *kept.borrow_mut() = Some(note));
    }
    Ok(caller)
}

/// The one process the last `identify` on this thread verified the Claude chat `session` runs in;
/// `None` when it verified none, or more than one differing process, for that chat.
pub(super) fn sender_process_of(session: &str) -> Option<store::SenderProcess> {
    SENDER_PROCESSES.with(|found| {
        let found = found.borrow();
        let mut mine = found.iter().filter(|(id, _)| id == session).map(|(_, p)| p);
        let first = mine.next()?;
        mine.all(|p| p == first).then(|| first.clone())
    })
}

/// Mark the send trace `id` with why the sender proof just made (`identify`) fell back to a plain
/// terminal or needed its second look, so `<cli> chat trace` shows it. Nothing otherwise.
pub fn trace_sender_proof(store: &Store, id: &str) {
    if let Some(note) = PROOF_NOTE.with(|kept| kept.borrow_mut().take()) {
        trace::mark(store, id, "sender.proof", &note);
    }
}

/// The process start a Claude registry file records: `procStart` on macOS, `procStartFt` on
/// Windows (the same two keys the key file uses).
pub(super) fn registry_start(value: &serde_json::Value) -> Option<String> {
    deliver_claude::text_of(&value["procStart"])
        .or_else(|| deliver_claude::text_of(&value["procStartFt"]))
}

/// Whether the proven calling chat is the Claude chat a reply route was saved for, after that
/// chat's session id changed while its process did not (compaction or a session switch inside the
/// same live Claude; #506). It holds only when the caller was proven from its own registry file
/// (`detected`) and the registry file of the process the route recorded (`to_pid`, in
/// `claude_dirs`) now names the proven session, still records the start the route saved (macOS
/// `procStart` or Windows `procStartFt`), and that process is live with that start. It reads the
/// registry file itself, not the chat roster, so a chat the roster filters out (terminal chat past
/// its listing window, another entrypoint) is still recognised. A route without a recorded start
/// is never accepted, and a pid reused by another process has another start, so a different chat
/// is never taken for the one that received the message.
pub fn route_successor(
    claude_dirs: &[std::path::PathBuf],
    proven: &Caller,
    to_pid: Option<u32>,
    to_start: Option<&str>,
) -> bool {
    let (Some(pid), Some(start)) = (to_pid, to_start.filter(|s| !s.is_empty())) else {
        return false;
    };
    if !proven.detected {
        return false;
    }
    claude_dirs.iter().any(|dir| {
        let Ok(bytes) = std::fs::read(dir.join(format!("{pid}.json"))) else {
            return false;
        };
        let body = bytes.strip_prefix(&[0xEF, 0xBB, 0xBF]).unwrap_or(&bytes);
        let Ok(value) = serde_json::from_slice::<serde_json::Value>(body) else {
            return false;
        };
        let text = |key: &str| deliver_claude::text_of(&value[key]);
        let own = text("entrypoint").is_some_and(|e| {
            e.starts_with(brand::brand().entrypoint_prefix.as_str()) || e == "cc-post"
        });
        let recorded = registry_start(&value);
        !own && value.get("pid").and_then(serde_json::Value::as_u64) == Some(u64::from(pid))
            && text("sessionId").as_deref() == Some(proven.id.as_str())
            && recorded.as_deref() == Some(start)
            && matches!(
                deliver_claude::start_check(pid, recorded.as_deref(), text("pidDomain").as_deref()),
                Some(Ok(gap)) if gap <= 2.0
            )
    })
}

/// Whether the proven calling chat is the Claude chat a reply route was saved for, after that
/// chat's whole process was restarted (a resume after a quit or crash; #793). `route_successor`
/// needs the old process alive, so it refuses this case. This one holds only when all of these
/// are true: the caller was proven from its own registry file (`detected`); that file (in
/// `claude_dirs`) names the proven session, is not Pulse's own entrypoint, and has the same
/// non-empty listed title (profile label included) and working folder the route recorded; the
/// route recorded the receiving
/// process (`to_pid` and `to_start`) and that process is verifiably gone or is another process
/// (its start no longer matches); and the caller is a different process from it. A chat that
/// shares a name and folder with the addressed one while that one still runs is never accepted.
pub fn route_restarted(
    claude_dirs: &[std::path::PathBuf],
    proven: &Caller,
    route: &store::ReplyRoute,
) -> bool {
    let (Some(pid), Some(start)) = (
        route.to_pid,
        route.to_start.as_deref().filter(|s| !s.is_empty()),
    ) else {
        return false;
    };
    let (Some(cwd), false) = (
        route.to_cwd.as_deref().filter(|c| !c.is_empty()),
        route.to_name.is_empty(),
    ) else {
        return false;
    };
    if !proven.detected {
        return false;
    }
    // The recorded process must be verifiably not the live one it was: a start that cannot be
    // compared on this platform is no proof, so it refuses.
    let old_gone = match deliver_claude::start_check(pid, Some(start), None) {
        Some(Ok(gap)) => gap > 2.0,
        Some(Err(_)) => true,
        None => false,
    };
    if !old_gone {
        return false;
    }
    let labelled = deliver_claude::sessions_dirs();
    claude_dirs.iter().any(|dir| {
        let label = labelled
            .iter()
            .find(|(known, _)| known == dir)
            .and_then(|(_, label)| label.as_deref());
        let Ok(listing) = std::fs::read_dir(dir) else {
            return false;
        };
        listing.flatten().any(|entry| {
            let Ok(bytes) = std::fs::read(entry.path()) else {
                return false;
            };
            let body = bytes.strip_prefix(&[0xEF, 0xBB, 0xBF]).unwrap_or(&bytes);
            let Ok(value) = serde_json::from_slice::<serde_json::Value>(body) else {
                return false;
            };
            let text = |key: &str| deliver_claude::text_of(&value[key]);
            let own = text("entrypoint").is_some_and(|e| {
                e.starts_with(brand::brand().entrypoint_prefix.as_str()) || e == "cc-post"
            });
            let new_pid = value.get("pid").and_then(serde_json::Value::as_u64);
            let named = text("name").map(|name| name.trim().to_string());
            let title = named
                .filter(|name| !name.is_empty())
                .map(|name| match label {
                    Some(label) => format!("{name} ({label})"),
                    None => name,
                });
            !own && text("sessionId").as_deref() == Some(proven.id.as_str())
                && new_pid.is_some_and(|p| p != u64::from(pid))
                && title.as_deref() == Some(route.to_name.as_str())
                && text("cwd").as_deref() == Some(cwd)
        })
    })
}

/// One line saying which step of the sender proof failed, for a refusal and `<cli> chat whoami`:
/// how far the walk went and why it ended, the chain of processes seen, what was expected, and
/// why the registry files of the most likely chat process (a `claude`-named ancestor, else the
/// last one seen) did not count. Names pids, image names and folders only, never a secret.
pub fn proof_trace(
    sessions: &[LocalSession],
    ancestry: Option<&Ancestry>,
    claude_dirs: &[std::path::PathBuf],
) -> String {
    let Some(found) = ancestry else {
        return "this process is not in the process table, so no ancestor could be checked"
            .to_string();
    };
    let chain: Vec<String> = found
        .ancestors
        .iter()
        .map(|a| format!("{}:{}", a.pid, a.name))
        .collect();
    let last = found
        .ancestors
        .last()
        .map_or_else(|| "none".to_string(), |a| format!("{} {}", a.pid, a.name));
    let suspect = found
        .ancestors
        .iter()
        .find(|a| a.name.contains("claude"))
        .or(found.ancestors.last());
    let why = suspect.map_or_else(String::new, |a| {
        let (_, notes) = registry_chat(sessions, claude_dirs, a.pid);
        format!(
            "; registry check of {} {}: {}",
            a.pid,
            a.name,
            notes.join(" | ")
        )
    });
    format!(
        "this command {} {}; walked {} of at most {ANCESTRY_DEPTH} ancestors [{}]; walk ended: {}; \
         last process seen: {last}; expected: an ancestor whose <claude config>/sessions/<pid>.json \
         names that pid with a matching start, in one of {} registry folders, or a Codex/hook \
         harness process{why}",
        found.own.pid,
        found.own.name,
        found.ancestors.len(),
        chain.join(" < "),
        found.ended,
        claude_dirs.len()
    )
}

/// Whether a direct post from this process reaches a Claude chat here. On
/// macOS a chat accepts a peer message only from a process descending from a
/// registered session: a chat's own shell is one; `<cli>` run by sshd is not.
pub(super) fn direct_post_trusted() -> bool {
    !cfg!(unix) || std::env::var("CLAUDE_CODE_MESSAGING_SOCKET").is_ok_and(|v| !v.trim().is_empty())
}

/// Whether `verdict` is a group send's short wait, not a single send's `HUB_VERDICT_WAIT`.
pub(super) fn group_verdict(verdict: Duration) -> bool {
    verdict < HUB_VERDICT_WAIT
}

/// Put `env` into a chat on this computer the way that works here: through
/// the running hub (a registered peer) when a direct post would be dropped,
/// else directly. `reply_socket` as in `deliver_local_via`. Refused while the
/// chat is off.
pub fn deliver_here(
    store: &Store,
    session: &LocalSession,
    env: &Envelope,
    reply_socket: Option<&str>,
) -> Receipt {
    let proof = local_sender_proof(env);
    deliver_here_within(
        store,
        session,
        env,
        reply_socket,
        HUB_VERDICT_WAIT,
        proof.as_ref(),
    )
}

/// `deliver_here`, waiting at most `verdict` for the chat's verdict once the hub has the message.
/// `proof` is the sender process a local send proved (`local_sender_proof`); `None` for a message
/// that is not a local sender's own send (a post received from another computer).
pub(super) fn deliver_here_within(
    store: &Store,
    session: &LocalSession,
    env: &Envelope,
    reply_socket: Option<&str>,
    verdict: Duration,
    proof: Option<&store::SenderProcess>,
) -> Receipt {
    let receipt = deliver_here_by_route(store, session, env, reply_socket, verdict, proof);
    if reached_chat(receipt.state) {
        store.note_chat_met(&session.id);
    }
    receipt
}

/// `deliver_here` without the first-contact record: the route that works here.
pub(super) fn deliver_here_by_route(
    store: &Store,
    session: &LocalSession,
    env: &Envelope,
    reply_socket: Option<&str>,
    verdict: Duration,
    proof: Option<&store::SenderProcess>,
) -> Receipt {
    if let Some(off) = chat_off(store, &env.id, &session.id) {
        return off;
    }
    if session.kind == return_address::KIND {
        return deliver_local_via(store, session, env, reply_socket);
    }
    let needs_hub = session.kind == "claude" && !direct_post_trusted();
    // The hub owns the reply listener on both platforms: a delivery it posts advertises a
    // real reply address. A CLI without one keeps a local message for its target. The hub is preferred
    // whenever it runs; the direct post stays for when it does not (and is trusted). One chat of
    // a group send (`verdict` shorter than `HUB_VERDICT_WAIT`) of any kind also goes through the
    // hub when it runs, so the sender waits at most `verdict`: here a Codex delivery takes up to
    // about 20 s and an Antigravity turn up to 50 s. A single send keeps its own route.
    let prefer_hub =
        (session.kind == "claude" || group_verdict(verdict)) && control::hub_running(store);
    if (needs_hub || prefer_hub) && control::hub_running(store) {
        // A message the chat already has is answered from its delivery record without asking
        // the hub (the hub checks the record again under its lock before it pushes).
        match store.peek_delivery(&session.id, env) {
            store::Delivery::New => {}
            seen => return repeat_receipt(env, &session.id, seen),
        }
        let mut args = json!({"session": session.id, "envelope": links::encode_envelope(env)});
        if let Some(socket) = reply_socket {
            args["reply_socket"] = json!(socket);
        }
        // The hub completes this delivery, possibly after this command has its verdict: it binds
        // the proof itself once the message is kept (`hub::handle_control_inner`).
        if let Some(proof) = proof {
            args[PROOF_ARG] = json!(proof);
        }
        let result = |state: ReceiptState, detail: String| Receipt {
            msg_id: env.id.clone(),
            session: session.id.clone(),
            state,
            detail,
        };
        // The hub posting to itself holds the message before the request can be claimed, so a
        // receive of the same id waits for the worker that claims it, which adopts the hold
        // (pulse#852: the first attempt returns at its verdict, before that worker starts).
        let pending = hub::is_hub_process().then(|| {
            let pending = PendingHold::take(&session.id, &env.id);
            args[HANDED_HOLD] = json!(pending.token);
            pending
        });
        let answer = control::call_settling(store, "deliver", args, HUB_VERDICT_WAIT, verdict);
        // Claimed, or perhaps claimed at the last moment: the worker adopts it. Withdrawn, never
        // published or answered (the worker is done): let go.
        let maybe_claimed = answer.as_ref().is_err_and(|e| {
            control::is_accepted(e) || (control::is_unknown_outcome(e) && !control::is_withdrawn(e))
        });
        if let Some(pending) = pending {
            if maybe_claimed {
                pending.hand_off();
            } else {
                drop(pending);
            }
        }
        return match answer {
            Ok(reply) if reply["ok"].as_bool() == Some(true) => result(
                reply["status"]
                    .as_str()
                    .and_then(ReceiptState::parse)
                    .unwrap_or(ReceiptState::Unknown),
                reply["detail"].as_str().unwrap_or("").to_string(),
            ),
            Ok(reply) => result(
                ReceiptState::Unknown,
                reply["error"]
                    .as_str()
                    .map_or_else(|| brand::branded("@product@ refused"), str::to_string),
            ),
            // The hub took the request and is still pushing it (an idle Desktop chat being
            // woken, a slow chat): the hub delivers it once and, if that fails or it stops
            // first, keeps it in the chat's inbox (`control::settle_unkept`), so the message is
            // queued for the chat, not lost and not yet posted.
            Err(e) if control::is_accepted(&e) => result(ReceiptState::Queued, e),
            Err(e) => result(ReceiptState::Unknown, e),
        };
    }
    if needs_hub {
        let push = || {
            // No hub (the headless server while its chat service, `hub::headless`, is not running,
            // or Chat is off there, which is refused above): a busy chat is reached through the same route a
            // running hub takes, `deliver_claude::deliver_by_hook`: the message goes into the
            // chat's hook inbox of the host app, which the hook hands over at the chat's next prompt, tool
            // call or end of turn, and it is taken back out if the hook has not claimed it
            // within that function's short wait (the roster can say `busy` after the turn ended).
            // The reply route is saved first so the hook's `seen` and `picked-up` receipts
            // reach the sender. A taken-back message falls through to the chat inbox below: one
            // copy only, never also left in the hook inbox, where `<cli> chat inbox` cannot see
            // it and nothing expires it.
            let wanted = deliver_claude::hook_route_wanted(session);
            if wanted
                && save_reply_route_for(store, session, env).is_ok()
                && let Some(r) = deliver_claude::deliver_by_hook(session, env)
            {
                return (
                    Receipt {
                        msg_id: env.id.clone(),
                        session: session.id.clone(),
                        ..r
                    },
                    true,
                );
            }
            let how_read = if env.notify {
                brand::branded(
                    "@product@ isn't running here and the chat's hook did not take the message. Kept in the chat inbox: read it with `@cli@ chat inbox`. Notify only: it takes no reply.",
                )
            } else if wanted {
                brand::branded(
                    "@product@ isn't running here and the chat's hook did not claim the message in time (or could not take it). Kept in the chat inbox: read it with `@cli@ chat inbox`, answer with `@cli@ chat reply <id>`.",
                )
            } else {
                brand::branded(
                    "@product@ isn't running here, and a Claude chat takes a message through its @product@ hook only while a turn is running (hook delivery on, hook seen in the last 6 hours). Kept in the chat inbox: read it with `@cli@ chat inbox`.",
                )
            };
            // A held message is read with `<cli> chat inbox` and answered with `<cli> chat
            // reply <id>`: without its reply route that answer fails with "no route for that
            // message id". Best effort: a message whose route cannot be saved is still
            // kept.
            let _ = save_reply_route_for(store, session, env);
            match store.append_inbox(&session.id, env) {
                Ok(_) => (
                    Receipt {
                        msg_id: env.id.clone(),
                        session: session.id.clone(),
                        state: ReceiptState::Held,
                        detail: how_read,
                    },
                    true,
                ),
                Err(e) => (
                    Receipt {
                        msg_id: env.id.clone(),
                        session: session.id.clone(),
                        state: ReceiptState::Unknown,
                        detail: format!("could not store the message: {e}"),
                    },
                    false,
                ),
            }
        };
        // The proof is granted to the route only once the message was kept (`proven`).
        return deliver_once(store, &session.id, env, || {
            proven(store, session, env, proof, push())
        });
    }
    deliver_local_via_proven(store, session, env, reply_socket, proof)
}

/// Whether `text` names a chat exactly: `<kind>:<id>` or a bare 36-character uuid.
pub(super) fn exact_local_id(text: &str) -> Option<&str> {
    let text = text.trim();
    if let Some((kind, id)) = text.split_once(':')
        && (matches!(kind, "claude" | "codex") || codex_hook::valid_hook_harness(kind))
        && !id.is_empty()
    {
        return Some(id);
    }
    let uuid_shaped = text.len() == 36
        && text.char_indices().all(|(i, c)| {
            if matches!(i, 8 | 13 | 18 | 23) {
                c == '-'
            } else {
                c.is_ascii_hexdigit()
            }
        });
    uuid_shaped.then_some(text)
}

/// The chat `to` names, with its local session when it is on this computer.
/// Exact ids are resolved without asking any link; `<device>:<chat>` and
/// `"<chat> on <device>"` ask only that device's link; everything else (fuzzy
/// titles) falls back to full discovery.
pub(super) fn resolve_target(
    store: &Store,
    me: &Identity,
    to: &str,
) -> Result<(Peer, Option<LocalSession>), ChatError> {
    resolve_target_routed(store, me, to, None, None).map(|(peer, known, _)| (peer, known))
}

/// `all_peers` from `sessions`, this computer's chats as already read; with `listings` from the
/// listings kept for this send.
pub(super) fn peers_in(
    store: &Store,
    me: &Identity,
    listings: Option<&Listings>,
    sessions: &[LocalSession],
) -> Vec<Peer> {
    match listings {
        Some(kept) => kept.peers(store, me, sessions),
        None => roster::merge_with(
            sessions,
            &me.alias,
            &links::list_all_within(store, None),
            &links::live_sessions_elsewhere(store),
        ),
    }
}

/// `resolve_target`, plus the receipt sentence when a name matched several chats and went to the
/// only live one (`roster::resolve_routed`). `listings` keeps what linked computers answered
/// for the next pick of the same send.
pub(super) fn resolve_target_routed(
    store: &Store,
    me: &Identity,
    to: &str,
    supplied: Option<&[LocalSession]>,
    listings: Option<&Listings>,
) -> Result<(Peer, Option<LocalSession>, Option<String>), ChatError> {
    let scanned = std::cell::LazyCell::new(|| roster::local_sessions(store));
    let sessions = || supplied.unwrap_or_else(|| scanned.as_slice());
    let local_peer = |s: &LocalSession| {
        roster::merge(std::slice::from_ref(s), &me.alias, &[])
            .into_iter()
            .next()
    };
    if let Some((peer, session)) = return_address::target(store, me, to) {
        return Ok((peer, Some(session), None));
    }
    if let Some(id) = exact_local_id(to) {
        let mut found = sessions()
            .iter()
            .find(|s| s.id.eq_ignore_ascii_case(id))
            .cloned();
        if found.is_none() {
            found = match roster::resolve_exact_codex(id) {
                Ok(session) => session,
                Err(DiscoveryError::NoSource) => None,
                Err(e) => {
                    return Err(ChatError::Delivery(format!(
                        "couldn't look up the Codex chat \"{id}\": {e}"
                    )));
                }
            };
        }
        if found.is_none() {
            found = roster::resolve_exact_hook(store, id);
        }
        if let Some(session) = found {
            // A Claude Desktop chat whose process runs on another computer has a local row that
            // is not live; when a linked computer lists that session live, the message goes
            // there, never to the dead local row. Decided from the kept listings, which
            // ask no computer; the full listing then finds the live row.
            if session.kind == "claude"
                && session.liveness != "live"
                && links::live_sessions_elsewhere(store).contains(session.id.as_str())
                && let Some(peer) = peers_in(store, me, listings, sessions())
                    .into_iter()
                    .find(|p| !p.local && p.session == session.id)
            {
                return Ok((peer, None, None));
            }
            if let Some(peer) = local_peer(&session) {
                return Ok((peer, Some(session), None));
            }
        }
    }
    // (device as typed, text before it, text after it): the device may be typed as a link's name
    // or as the name that computer reports for itself, and is restated as the link's name.
    let mut devices: Vec<(String, String, String)> = to
        .match_indices(':')
        .map(|(i, _)| (to[..i].to_string(), String::new(), to[i..].to_string()))
        .collect();
    if let Some((head, device)) = to.rsplit_once(" on ") {
        devices.push((
            device.trim().to_string(),
            format!("{head} on "),
            String::new(),
        ));
    }
    // A fully qualified local address needs no remote roster. In particular, an offline
    // link must not delay a send between two chats on this computer.
    let local_query = match to.rsplit_once(" on ") {
        Some((_, device)) if device.trim().eq_ignore_ascii_case(&me.alias) => Some(to),
        Some(_) => None,
        None => to.split_once(':').and_then(|(device, session)| {
            device.eq_ignore_ascii_case(&me.alias).then_some(session)
        }),
    };
    if let Some(query) = local_query {
        let sessions = sessions();
        let peers = local_peers_from(store, me, sessions);
        let (peer, note) = roster::resolve_routed(&peers, query)?;
        let known = sessions
            .iter()
            .find(|session| session.id == peer.session)
            .cloned();
        return Ok((peer, known, note));
    }
    // The link a name pointed at, and the target restated in that link's name. Once a name
    // pointed at a link, nothing on another computer may answer for it.
    let mut named: Option<(String, String)> = None;
    for (device, before, after) in devices {
        let Some(link) = links::find(store, &device) else {
            continue;
        };
        let query = format!("{before}{}{after}", link.device);
        named = Some((link.device.clone(), query.clone()));
        let listing = match listings {
            Some(kept) => kept.chats_of(store, &link),
            None => links::list_chats_or_twin(store, &link),
        };
        if let Err(e) = &listing
            && to.contains(':')
            && !to.contains(" on ")
        {
            return Err(ChatError::Delivery(e.clone()));
        }
        let remote = [links::RemoteChats {
            link,
            listing,
            cached: None,
        }];
        let peers = roster::merge(&[], &me.alias, &remote);
        match roster::resolve_routed(&peers, &query) {
            Ok((peer, note)) => return Ok((peer, None, note)),
            // Two chats answer to the name there: say so, never fall back to a wider search.
            Err(e @ (ChatError::Invalid(_) | ChatError::Ambiguous { .. })) => return Err(e),
            Err(_) => {}
        }
    }
    let sessions = sessions();
    // A bare local title still needs the other rosters for duplicate-name protection. Give
    // that read the peers-listing deadline. Keep full transport waits for remote-only lookups.
    let local_title = named.is_none()
        && sessions
            .iter()
            .any(|s| s.name.eq_ignore_ascii_case(to.trim()));
    let wait = local_title.then_some(mesh::PEERS_WAIT);
    let remotes = match listings {
        Some(kept) => kept.all(store),
        None => links::list_all_within(store, wait),
    };
    let peers = roster::merge_with(
        sessions,
        &me.alias,
        &remotes,
        &links::live_sessions_elsewhere(store),
    );
    let query = named.as_ref().map_or(to, |(_, query)| query.as_str());
    let (peer, note) = roster::resolve_routed(&peers, query)?;
    // The peer must be on the computer the name pointed at, under whichever of its names the
    // listing used (the device link's name, its ssh twin's, or the name it reports, #500).
    if let Some((link, _)) = &named
        && !peer.device.eq_ignore_ascii_case(link)
        && !links::find(store, &peer.device).is_some_and(|l| l.device.eq_ignore_ascii_case(link))
    {
        return Err(ChatError::NotFound(to.to_string()));
    }
    let known = if peer.local {
        sessions.iter().find(|s| s.id == peer.session).cloned()
    } else {
        None
    };
    Ok((peer, known, note))
}

/// The chat `to` names (as `send` resolves it), without its local session.
pub fn resolve_peer(store: &Store, me: &Identity, to: &str) -> Result<Peer, ChatError> {
    resolve_target(store, me, to).map(|(peer, _)| peer)
}

/// The address a reply to a message goes to. A sender on this computer is addressed by
/// its chat id. A sender elsewhere named itself (its own hostname), which can differ from
/// the name this computer's link to it carries, so the link is found by that name (any
/// letter case) and otherwise by asking every link which one reports the sender's chat.
/// Exactly one link must report it; the sender's identity stays unverified either way.
pub fn reply_address(
    store: &Store,
    me: &Identity,
    from_device: &str,
    from_session: &str,
) -> Result<String, String> {
    if from_device == me.alias {
        return Ok(from_session.to_string());
    }
    if let Some(link) = links::find(store, from_device) {
        return Ok(format!("{}:{}", link.device, from_session));
    }
    let mut matches: Vec<String> = Vec::new();
    let mut unreachable: Vec<String> = Vec::new();
    for remote in links::list_all(store) {
        match &remote.listing {
            Ok(listing) if listing.chats.iter().any(|c| c.session == from_session) => {
                matches.push(remote.link.device.clone());
            }
            Ok(_) => {}
            Err(_) => unreachable.push(remote.link.device.clone()),
        }
    }
    match matches.as_slice() {
        [device] => Ok(format!("{device}:{from_session}")),
        [] => {
            let mut text = brand::branded(&format!(
                "no link is named \"{from_device}\" and no linked computer lists chat {from_session}; \
                 check `@cli@ chat peers` and `@cli@ chat link`"
            ));
            if !unreachable.is_empty() {
                text.push_str(&format!(" (not reachable: {})", unreachable.join(", ")));
            }
            Err(text)
        }
        many => Err(format!(
            "more than one link lists chat {from_session} (the sender calls itself \
             \"{from_device}\"): {}; send to \"<chat> on <link>\" instead",
            many.join(", ")
        )),
    }
}

/// A peer that is only a name, for a receipt with no chat behind it.
pub(super) fn placeholder(label: &str, alias: &str) -> Peer {
    Peer {
        id: label.to_string(),
        session: label.to_string(),
        name: label.to_string(),
        display: label.to_string(),
        device: alias.to_string(),
        device_alias: alias.to_string(),
        local: true,
        kind: String::new(),
        cwd: String::new(),
        status: String::new(),
        updated_ms: None,
        liveness: "unknown".to_string(),
        last_seen_ms: None,
        wake: String::new(),
        account: String::new(),
        capability: None,
    }
}

/// The QA inbox as the recipient of a send.
pub(super) fn self_peer(alias: &str) -> Peer {
    Peer {
        id: SELF_SESSION.to_string(),
        session: SELF_SESSION.to_string(),
        kind: SELF_KIND.to_string(),
        status: "idle".to_string(),
        liveness: "live".to_string(),
        ..placeholder(&format!("QA inbox on {alias}"), alias)
    }
}

pub(super) fn is_self_peer(peer: &Peer) -> bool {
    peer.local && peer.session == SELF_SESSION && peer.kind == SELF_KIND
}

/// The last hand-off of a send to the QA inbox: the message is written to it, once per id, and
/// the receipt is `delivered` only when that write succeeded. No chat receives it.
pub(super) fn deliver_self(store: &Store, env: &Envelope) -> Receipt {
    deliver_once(store, SELF_SESSION, env, || {
        match store.append_inbox(SELF_SESSION, env) {
            Ok(_) => (
                Receipt {
                    msg_id: env.id.clone(),
                    session: SELF_SESSION.to_string(),
                    ..Receipt::delivered(brand::branded(
                        "Written to this computer's QA inbox; no chat received it. Read it with `@cli@ chat inbox --self`.",
                    ))
                },
                true,
            ),
            Err(e) => (
                Receipt::unknown(format!("could not store the message in the QA inbox: {e}")),
                false,
            ),
        }
    })
}

/// `send --self`: the send path of `send_text_routed` with the QA inbox as the one recipient.
/// The envelope is built, limited, stamped, traced and receipted as for a chat; only the final
/// hand-off differs (`deliver_self`). Refused while Chat is off here.
pub fn send_self_traced(
    store: &Store,
    me: &Identity,
    from: &Caller,
    text: &str,
    id: &str,
) -> Result<SendOutcome, ChatError> {
    trace::begin(store, id);
    let sending = trace::start(store, id, "sender.send");
    let result = (|| -> Result<SendOutcome, ChatError> {
        let peer = self_peer(&me.alias);
        if let Some(off) = chat_off(store, "", "") {
            return Ok(SendOutcome {
                msg_id: id.to_string(),
                to: peer,
                status: off.state.as_str().to_string(),
                detail: off.detail,
            });
        }
        send_to_peer(
            store,
            me,
            from,
            peer,
            None,
            Outgoing {
                text,
                notify: false,
                attachment: None,
                id,
            },
            Within::standard(),
        )
    })();
    sending.finish(match &result {
        Ok(outcome) => ReceiptState::parse(&outcome.status)
            .unwrap_or(ReceiptState::Unknown)
            .as_str(),
        Err(error) => trace_error_code(error),
    });
    result
}

/// The receipt for a send that never reached its chat (the target did not resolve, or the
/// delivery failed before a receipt came back).
pub fn failed_traced(label: &str, alias: &str, error: &ChatError, id: &str) -> SendOutcome {
    let mut outcome = failed(label, alias, error);
    outcome.msg_id = id.to_string();
    outcome
}

pub fn failed(label: &str, alias: &str, error: &ChatError) -> SendOutcome {
    let status = match error {
        ChatError::NotFound(_)
        | ChatError::Invalid(_)
        | ChatError::Ambiguous { .. }
        | ChatError::Stale(_) => ReceiptState::Refused,
        _ => ReceiptState::Unknown,
    };
    SendOutcome {
        msg_id: String::new(),
        to: placeholder(label, alias),
        status: status.as_str().to_string(),
        detail: error.to_string(),
    }
}

/// Whether a chat is in a group selection (never a named chat, never a stale one).
pub(super) fn in_group(pick: &Pick, peer: &Peer) -> bool {
    if peer.liveness == "stale" {
        return false;
    }
    match pick {
        Pick::All => true,
        Pick::Device(device) => {
            peer.device.eq_ignore_ascii_case(device)
                || peer.device_alias.eq_ignore_ascii_case(device)
        }
        Pick::Kind(kind) => peer.kind == *kind,
        Pick::Chat(_) => false,
    }
}

/// Send `text` from `from` to the chat `to` names. A chat on this computer
/// gets it at once; a chat on a linked computer gets it over ssh, and this
/// waits for that computer's receipt. Refused while Chat is off here.
pub fn send_text(
    store: &Store,
    me: &Identity,
    from: &Caller,
    to: &str,
    text: &str,
) -> Result<SendOutcome, ChatError> {
    send_text_traced(store, me, from, to, text, &new_trace_id())
}

/// `send_text` as the `send` command routes it (#627): a chat whose last activity is older than
/// 6 hours, or whose liveness is stale outside the recent idle Codex queue route, is refused (`ChatError::Stale`) unless `even_if_stale`;
/// the receipt names the chat it went to. `reply` and other exact-address callers use `send_text`.
pub fn send_text_checked(
    store: &Store,
    me: &Identity,
    from: &Caller,
    to: &str,
    text: &str,
    even_if_stale: bool,
) -> Result<SendOutcome, ChatError> {
    send_text_routed(
        store,
        me,
        from,
        to,
        text,
        false,
        Some(even_if_stale),
        None,
        &new_trace_id(),
        None,
    )
}

/// Send using the same local roster that identified the CLI caller.
pub fn send_text_checked_from_roster(
    store: &Store,
    me: &Identity,
    from: &Caller,
    to: &str,
    text: &str,
    even_if_stale: bool,
    sessions: &[LocalSession],
) -> Result<SendOutcome, ChatError> {
    send_text_routed(
        store,
        me,
        from,
        to,
        text,
        false,
        Some(even_if_stale),
        Some(sessions),
        &new_trace_id(),
        None,
    )
}

/// Stable, payload-free failure codes for outbound timing outcomes.
pub fn trace_error_code(error: &ChatError) -> &'static str {
    match error {
        ChatError::Unsupported(_) => "unsupported",
        ChatError::NotFound(_) => "not_found",
        ChatError::Invalid(_) => "invalid",
        ChatError::Ambiguous { .. } => "ambiguous_recipient",
        ChatError::Stale(_) => "stale_recipient",
        ChatError::Io(_) => "io_error",
        ChatError::Delivery(_) => "delivery_error",
        ChatError::SessionGone(_) => "session_gone",
        ChatError::AuthRejected(_) => "auth_rejected",
    }
}

/// Allocate before discovery so an in-flight send is visible to trace latest.
pub fn new_trace_id() -> String {
    rightkit_logs::identity::random_uuid()
}

/// Trace a bounded operation without recording payloads or error details.
pub fn trace_result<T, E>(
    store: &Store,
    id: &str,
    stage: &'static str,
    work: impl FnOnce() -> Result<T, E>,
) -> Result<T, E> {
    let span = trace::start(store, id, stage);
    let result = work();
    span.finish(if result.is_ok() { "ok" } else { "error" });
    result
}

/// `send_text` against this computer's chats as the caller already has them (the hub's snapshot,
/// `serve::chat_send`): the target, the sender's harness and the delivery come from `sessions`,
/// with no sweep of the chat folders. An exact id the list lacks (a chat newer than the snapshot,
/// or no snapshot yet) is looked up on its own (`roster::local_session_by_id_within`), whatever
/// its kind; a lookup past its wait is a delivery error ("send it again"), never "not found".
pub fn send_text_from_roster(
    store: &Store,
    me: &Identity,
    from: &Caller,
    to: &str,
    text: &str,
    sessions: &[LocalSession],
) -> Result<SendOutcome, ChatError> {
    send_from_roster(store, me, from, to, text, false, sessions)
}

/// `send_text_from_roster`, with the notify-only mark when `notify`.
pub(crate) fn send_from_roster(
    store: &Store,
    me: &Identity,
    from: &Caller,
    to: &str,
    text: &str,
    notify: bool,
    sessions: &[LocalSession],
) -> Result<SendOutcome, ChatError> {
    let extended: Vec<LocalSession>;
    let mut sessions = sessions;
    if let Some(id) = exact_local_id(to)
        && !sessions.iter().any(|s| s.id.eq_ignore_ascii_case(id))
    {
        match roster::local_session_by_id_within(store, id, roster::LOOKUP_WAIT) {
            Ok(Some(found)) if found.id.eq_ignore_ascii_case(id) => {
                extended = sessions.iter().cloned().chain([found]).collect();
                sessions = &extended;
            }
            Ok(_) => {}
            Err(roster::LookupTimedOut) => {
                return Err(ChatError::Delivery(format!(
                    "couldn't look up the chat \"{id}\" on this computer in time; send it again"
                )));
            }
        }
    }
    send_text_routed(
        store,
        me,
        from,
        to,
        text,
        notify,
        None,
        Some(sessions),
        &new_trace_id(),
        None,
    )
}

pub fn send_text_traced(
    store: &Store,
    me: &Identity,
    from: &Caller,
    to: &str,
    text: &str,
    id: &str,
) -> Result<SendOutcome, ChatError> {
    send_text_routed(store, me, from, to, text, false, None, None, id, None)
}

/// The `reply` command's send to a chat on this computer, after the command proved the reply
/// context (the route of the delivered message `answering`, and that the caller is the chat that
/// received it). Only this entry may keep a reply for a chat that no process runs
/// (`offline_claude_reply_target`), and it re-checks the route of exactly `answering`. A public
/// helper, a file reply and an ordinary send never reach that fallback.
pub(super) fn send_local_reply_traced(
    store: &Store,
    me: &Identity,
    from: &Caller,
    to: &str,
    text: &str,
    id: &str,
    answering: &str,
) -> Result<SendOutcome, ChatError> {
    send_text_routed(
        store,
        me,
        from,
        to,
        text,
        false,
        None,
        None,
        id,
        Some(answering),
    )
}

/// A notify-only send (`send --notify`), routed as `send_text_checked_from_roster_traced`.
pub fn send_notify_from_roster_traced(
    store: &Store,
    me: &Identity,
    from: &Caller,
    to: &str,
    notice: Notice<'_>,
    sessions: &[LocalSession],
) -> Result<SendOutcome, ChatError> {
    send_text_routed(
        store,
        me,
        from,
        to,
        notice.text,
        true,
        Some(notice.even_if_stale),
        Some(sessions),
        notice.id,
        None,
    )
}

/// Whether `meta` (from `symlink_metadata`) describes something that is not a link: no symbolic
/// link and, on Windows, no junction or other reparse point.
pub(super) fn not_a_link(meta: &std::fs::Metadata) -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x400;
        if meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0 {
            return false;
        }
    }
    !meta.file_type().is_symlink()
}

pub(super) fn plain_dir(path: &std::path::Path) -> PlainDir {
    match std::fs::symlink_metadata(path) {
        Ok(meta) if meta.is_dir() && not_a_link(&meta) => PlainDir::Plain,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => PlainDir::Absent,
        _ => PlainDir::Unusable,
    }
}

/// `plain_dir` for `path` and every folder above it: `Plain` only when each of them is a plain
/// folder, so no link or junction anywhere in the path can lead a scan out of the folder it
/// names. `Absent` when one is missing (nothing below it exists), and `Unusable` for a link, a
/// file, an unreadable folder or a `..` component. The root and the drive prefix are not folders
/// to read and are skipped.
pub(super) fn plain_ancestry(path: &std::path::Path) -> PlainDir {
    use std::path::Component;
    let mut walked = std::path::PathBuf::new();
    for part in path.components() {
        walked.push(part.as_os_str());
        match part {
            Component::Prefix(_) | Component::RootDir | Component::CurDir => {}
            Component::ParentDir => return PlainDir::Unusable,
            Component::Normal(_) => match plain_dir(&walked) {
                PlainDir::Plain => {}
                other => return other,
            },
        }
    }
    PlainDir::Plain
}

/// Whether the process `pid` is listed (running, or not shown to be gone) by the process table.
/// A table that cannot be read says it is listed.
pub(super) fn process_listed(pid: u32) -> bool {
    let Ok(mut system) = sysinfo::System::new() else {
        return true;
    };
    let target = sysinfo::Pid::from_u32(pid);
    system.refresh_processes(sysinfo::ProcessesToUpdate::Some(&[target]), true);
    system.process(target).is_some()
}

/// The account's own home folder. A unit test gets an empty scratch folder instead, so none of them
/// reads this computer's chats, its Codex queue or its Claude Desktop folders.
#[cfg(not(test))]
pub(crate) fn account_home() -> std::path::PathBuf {
    rightkit_app_host::account_home()
}

#[cfg(test)]
pub(crate) fn account_home() -> std::path::PathBuf {
    let home = std::env::temp_dir().join("rk-chat-test-home");
    std::fs::create_dir_all(&home).expect("a scratch home");
    home
}

/// The folder the environment variable `name` names, when it is set. A unit test takes only one inside
/// the temp folder: a variable of the shell that runs the tests can name the user's real folder.
pub(crate) fn env_folder(name: &str) -> Option<std::ffi::OsString> {
    std::env::var_os(name)
        .filter(|v| !v.is_empty())
        .filter(|v| !cfg!(test) || std::path::Path::new(v).starts_with(std::env::temp_dir()))
}

/// `%APPDATA%` of the account; in a unit test, a folder of the scratch home.
#[cfg(windows)]
pub(crate) fn app_data_folder() -> Option<std::path::PathBuf> {
    if cfg!(test) {
        return Some(account_home().join("AppData").join("Roaming"));
    }
    rightkit_app_host::env_var("APPDATA").map(std::path::PathBuf::from)
}

/// The Claude config folders the offline-reply proofs read, and no others: the account's own
/// `.claude`, and, while `claudeProfiles` is on, `<account home>/ClaudeProfiles/<profile>/.claude`
/// and `.../claude-config` for each profile folder (a plain folder, never a link) and the folders
/// the host app's policy lists in `claudeHomes`. Nothing comes from the environment or from a
/// running process. `None` (the proof is unavailable) when the profiles folder or a profile
/// folder is a link or unreadable, or more than `OFFLINE_CONFIGS_MAX` folders or `budget` are
/// spent; each folder is checked again where it is read.
pub(super) fn offline_claude_configs(
    store: &Store,
    budget: &mut ScanBudget,
) -> Option<Vec<std::path::PathBuf>> {
    let account = crate::chat::account_home();
    let mut configs = vec![account.join(".claude")];
    if store.claude_profiles() {
        let profiles = account.join("ClaudeProfiles");
        match plain_dir(&profiles) {
            PlainDir::Plain => {
                for entry in std::fs::read_dir(&profiles).ok()? {
                    let folder = entry.ok()?.path();
                    if !budget.spend() || configs.len() >= OFFLINE_CONFIGS_MAX {
                        return None;
                    }
                    let meta = std::fs::symlink_metadata(&folder).ok()?;
                    if !not_a_link(&meta) {
                        return None;
                    }
                    if meta.is_dir() {
                        configs.push(folder.join(".claude"));
                        configs.push(folder.join("claude-config"));
                    }
                }
            }
            PlainDir::Absent => {}
            PlainDir::Unusable => return None,
        }
        // A policy file that is unreadable, oversized or lists too many folders makes the proof
        // unavailable; it is never read whole or cut short. A listed folder with a link or
        // junction anywhere in its path (any ancestor, not only its last name) makes it
        // unavailable too: a scan below it could otherwise leave the folder it names.
        for home in store
            .claude_homes_bounded(OFFLINE_CONFIGS_MAX)?
            .into_iter()
            .filter(|home| home.is_absolute())
        {
            if matches!(plain_ancestry(&home), PlainDir::Unusable) {
                return None;
            }
            configs.push(home);
        }
    }
    configs.sort();
    configs.dedup();
    (configs.len() <= OFFLINE_CONFIGS_MAX).then_some(configs)
}

/// Whether the process `pid` is proven gone: no such process, or the pid now has another start
/// than `start` (compared as `deliver_claude::start_check` does). A pid of zero or one that is
/// no process id, a process that runs, a start that cannot be compared (always on Linux) and a
/// process table that cannot be read prove nothing (`false`).
pub(super) fn claude_process_gone(
    pid: u32,
    start: Option<&str>,
    domain: Option<&str>,
    running: &dyn Fn(u32) -> bool,
) -> bool {
    if pid == 0 || i32::try_from(pid).is_err() {
        return false;
    }
    if !running(pid) && !process_listed(pid) {
        return true;
    }
    // The pid now belongs to another process: the chat's own is gone.
    matches!(
        deliver_claude::start_check(pid, start, domain),
        Some(Ok(gap)) if gap > 2.0
    )
}

/// Whether no process runs the Claude session `id` for this account. It needs the positive proof
/// first: `sender`, the process the chat ran in when it sent the delivered message (kept with that
/// message's route), is gone (`claude_process_gone`). A missing registry file is never that proof:
/// Claude deletes its file on exit, so only the route's own record can say which process ended.
/// Then every registry file naming the session (`sessionId` or `hostSessionId`) in `configs`
/// (`<config>/sessions/*.json`, the files a running Claude writes) must belong to a process that
/// is gone as well, so a resumed session that runs under a new pid keeps the reply refused. A
/// running process, a pid that is missing or zero, a start that cannot be compared, a registry
/// folder or file that is a link, unreadable, unparsable or oversized, and a scan past `budget`
/// all leave it unproven (`false`): the reply stays refused.
pub(super) fn no_live_claude_process(
    id: &str,
    sender: &store::SenderProcess,
    configs: &[std::path::PathBuf],
    budget: &mut ScanBudget,
) -> bool {
    let running = roster::live_pids();
    if !claude_process_gone(
        sender.pid,
        Some(sender.start.as_str()),
        sender.domain.as_deref(),
        &running,
    ) {
        return false;
    }
    registered_processes_gone(id, configs, budget, &running)
}
