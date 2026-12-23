//! Daemon-start reconciliation of session status (sessions rules 4 and 34).
//!
//! There is no turn journal. The crash record is `sessions.status`: a session
//! that was running when the daemon died is stamped `interrupted`, and
//! `resume_session` adds the recovery note for it. A status that already
//! records an end (an idle chat, a dormant or archived one, or a child that
//! finished as `completed`, `failed` or `cancelled`) is left alone.

/// A session status that records a settled state: nothing was running.
pub(crate) fn status_is_settled(status: &str) -> bool {
    matches!(
        status,
        "dormant"
            | "done"
            | "deleted"
            | "archived"
            | "idle"
            | ""
            | "completed"
            | "failed"
            | "cancelled"
            | "interrupted"
    )
}

/// Stamp every session whose status is not settled as `interrupted`.
///
/// The write is conditional on the row still being exactly what the scan read
/// (same status and `updated_at`, and older than `scan_started`), so a turn
/// accepted while the scan runs and persisted as `running` is never replaced by
/// a stale `interrupted` (ra-008). Returns how many rows were stamped.
pub(crate) fn mark_unsettled_sessions_interrupted(
    store: &rightkit_agent_engine_storage::Storage,
    scan_started: &str,
    now: &str,
) -> usize {
    mark_unsettled_sessions_interrupted_where(store, scan_started, now, |_| true)
}

/// [`mark_unsettled_sessions_interrupted`] for the sessions `abandoned` says nobody is running.
fn mark_unsettled_sessions_interrupted_where(
    store: &rightkit_agent_engine_storage::Storage,
    scan_started: &str,
    now: &str,
    abandoned: impl Fn(&str) -> bool,
) -> usize {
    let Ok(sessions) = store.list_sessions() else {
        return 0;
    };
    let mut stamped = 0;
    for session in sessions {
        if status_is_settled(&session.status) || !abandoned(&session.id) {
            continue;
        }
        if store
            .update_session_status_if_unchanged(
                &session.id,
                "interrupted",
                now,
                &session.status,
                &session.updated_at,
                Some(scan_started),
            )
            .unwrap_or(false)
        {
            stamped += 1;
        }
    }
    stamped
}

/// Daemon start: give every tool call a killed process left started and unsettled its durable
/// `interrupted_unknown` result, without waiting for the chat to be resumed. Run it before the
/// daemon accepts any request and before [`mark_unsettled_sessions_interrupted`] stamps the rows:
/// only sessions that were mid-turn are read, and only calls recorded no later than
/// `process_started` are settled. Returns how many calls were settled.
pub(crate) fn settle_unfinished_tool_calls(
    store: &mut rightkit_agent_engine_storage::Storage,
    process_started: &str,
) -> usize {
    let Ok(sessions) = store.list_sessions() else {
        return 0;
    };
    let mut settled = 0;
    for session in sessions {
        if status_is_settled(&session.status) {
            continue;
        }
        match settle_session(store, &session.id, process_started) {
            Ok(calls) => settled += calls,
            Err(error) => {
                tracing::warn!(session_id = %session.id, %error, "unfinished tool calls were not settled");
            }
        }
    }
    settled
}

fn settle_session(
    store: &mut rightkit_agent_engine_storage::Storage,
    session_id: &str,
    process_started: &str,
) -> Result<usize, String> {
    const PAGE_ROWS: usize = 500;
    let mut scan = crate::api_tool_invocations::InterruptedEffectScan::default();
    let mut after = 0;
    let mut last_seq = 0;
    loop {
        let mut page = store
            .events_page_after(session_id, after, PAGE_ROWS)
            .map_err(|error| error.to_string())?;
        // A result past the spill size is stored as a stub; unrestored, its call looks unsettled.
        store
            .restore_spilled_payloads(session_id, &mut page.rows)
            .map_err(|error| error.to_string())?;
        for row in &page.rows {
            last_seq = row.seq;
            if let Ok(event) = serde_json::from_str::<rightkit_agent_engine_protocol::ProtocolEvent>(
                &row.payload_json,
            ) {
                // Both are fixed-width UTC text, so text order is time order.
                let live = matches!(
                    &event,
                    rightkit_agent_engine_protocol::ProtocolEvent::ToolCallStarted {
                        created_at, ..
                    } if created_at.as_str() > process_started
                );
                if !live {
                    scan.note(session_id, row.seq, &event);
                }
            }
        }
        after = page.next;
        if page.complete {
            break;
        }
    }
    scan.settle(store, session_id, last_seq)
        .map(|calls| calls.len())
}

/// In-process host start: stamp the sessions a killed in-process run left `running` as
/// `interrupted`, as the daemon does at its own start. A one-shot run has no daemon to do it
/// later, so the session would read `running` forever. Other in-process hosts may be alive on
/// the same account (issue 510): a session is stamped only when no live process holds its lease
/// (`session_lease`), so a session another run is working on is never touched and a crashed one
/// is settled by the next run that starts, whatever else is running. Returns how many rows were
/// stamped.
pub(crate) fn recover_for_inline_host(store: &rightkit_agent_engine_storage::Storage) -> usize {
    crate::session_lease::prune_stale();
    let scan_started = rightkit_agent_engine_protocol::now_iso();
    mark_unsettled_sessions_interrupted_where(
        store,
        &scan_started,
        &rightkit_agent_engine_protocol::now_iso(),
        crate::session_lease::is_free,
    )
}

#[cfg(test)]
mod startup_settle_tests {
    use super::*;

    #[test]
    fn a_killed_tool_call_is_settled_once_at_start() {
        let mut store =
            rightkit_agent_engine_storage::Storage::open_in_memory().expect("in-memory storage");
        store
            .create_session(&rightkit_agent_engine_storage::SessionRow {
                id: "s-killed".to_string(),
                title: "s-killed".to_string(),
                workspace_root: std::env::temp_dir().to_string_lossy().to_string(),
                created_at: "2026-12-12T00:00:00Z".to_string(),
                updated_at: "2026-12-12T00:00:00Z".to_string(),
                parent_session_id: None,
                role: None,
                status: "running".to_string(),
                config_json: "{}".to_string(),
                tags: String::new(),
                recovery_marker: None,
            })
            .expect("store row");
        let started = rightkit_agent_engine_protocol::ProtocolEvent::ToolCallStarted {
            session_id: "s-killed".to_string(),
            seq: 1,
            created_at: "2026-12-12T00:00:00Z".to_string(),
            call: rightkit_agent_engine_protocol::ToolCall {
                id: "call-1".to_string(),
                name: "shell".to_string(),
                arguments_json: "{}".to_string(),
            },
        };
        crate::api::append_event_via_storage_authority(
            &mut store,
            "s-killed",
            1,
            "toolCallStarted",
            &serde_json::to_string(&started).expect("payload"),
        )
        .expect("append");

        // A call recorded after this process started is running: it is left alone.
        let before = "2026-12-11T00:00:00Z";
        assert_eq!(settle_unfinished_tool_calls(&mut store, before), 0);
        let after = "2026-12-13T00:00:00Z";
        assert_eq!(settle_unfinished_tool_calls(&mut store, after), 1);
        assert_eq!(settle_unfinished_tool_calls(&mut store, after), 0);

        // A spilled result still settles its call.
        let mut second = started.clone();
        if let rightkit_agent_engine_protocol::ProtocolEvent::ToolCallStarted {
            seq, call, ..
        } = &mut second
        {
            *seq = 3;
            call.id = "call-2".to_string();
        }
        let result = rightkit_agent_engine_protocol::ProtocolEvent::ToolResultAdded {
            session_id: "s-killed".to_string(),
            seq: 4,
            created_at: "2026-12-12T00:00:00Z".to_string(),
            result: rightkit_agent_engine_protocol::TranscriptMessage::Tool {
                id: "result-2".to_string(),
                created_at: "2026-12-12T00:00:00Z".to_string(),
                tool_call_id: "call-2".to_string(),
                summary: "big line of output\n".repeat(200_000),
                output: None,
                trust: None,
                is_error: false,
                pinned: false,
                process_id: None,
            },
        };
        for (seq, kind, event) in [
            (3, "toolCallStarted", second),
            (4, "toolResultAdded", result),
        ] {
            crate::api::append_event_via_storage_authority(
                &mut store,
                "s-killed",
                seq,
                kind,
                &serde_json::to_string(&event).expect("payload"),
            )
            .expect("append");
        }
        assert_eq!(settle_unfinished_tool_calls(&mut store, after), 0);
    }
}
