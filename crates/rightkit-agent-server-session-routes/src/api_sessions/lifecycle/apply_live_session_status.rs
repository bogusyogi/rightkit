use super::*;

pub(super) async fn apply_live_session_status(
    state: &SessionRoutesCtx,
    id: &str,
    status: &str,
) -> Result<(), StatusCode> {
    if status == "archived" {
        if let Some(live) = lock_recover(&state.sessions, "sessions").remove(id) {
            if let Some(tx) = &live.interrupt_tx {
                let _ = tx.send(true);
            }
            live.kill_background_shells();
            live.mark_removed();
        }
        crate::session_release::forget_slept(id);
        crate::daemon_state::set_session_config_grant(id, false);
    } else if status == "running" {
        state
            .resume_session(id)
            .await
            .ok_or(StatusCode::NOT_FOUND)?;
    }
    Ok(())
}

/// A client-chosen session id becomes a directory name (history snapshots,
/// isolation worktrees, traces), so refuse ids that are empty, `.`/`..`,
/// contain a path separator or control character, or are unreasonably long.
/// The rule is the same on every OS, because a session can move between hosts:
/// ids Windows cannot hold as a directory name are refused everywhere too
/// (the characters `: * ? " < > |`, a trailing `.` or space, and the reserved
/// device names of [`rightkit_fs::names::is_windows_reserved_name`], with or
/// without an extension). Windows rejects or rewrites those names (`...`
/// resolves to the parent directory), so the isolation worktree would fall
/// back to running in place (audit 2026-11-05 round 2, finding 5).
pub(in super::super) fn is_safe_client_session_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 256
        && id != "."
        && id != ".."
        && !id.chars().any(|c| {
            matches!(c, '/' | '\\' | ':' | '*' | '?' | '"' | '<' | '>' | '|') || c.is_control()
        })
        && !id.ends_with('.')
        && !id.ends_with(' ')
        && !rightkit_fs::names::is_windows_reserved_name(id)
}

/// Where a fork's history copy is read from and written to (audit 2026-11-05
/// round 2, finding 1): `(parent_root, child_root)`.
///
/// The parent's history lives where it ran: its forced isolation worktree
/// (`<workspace>/<state-dir>/worktrees/<id>`, a real checkout with `.git`) when
/// bypass mode forced one, else the workspace. A fork never runs in such a
/// worktree: it is a stored session that only ever resumes, a resume restores
/// Ask or Plan and never Bypass (sessions rule 35), and only Bypass forces
/// isolation. So the fork runs, and keeps its history, in the stored workspace
/// root, and the copy goes there, its paths rebased from the parent's worktree
/// onto the workspace. The old target, `worktrees/<child>`, was read by nothing,
/// survived session delete, and, once written, made any later `git worktree
/// add` for that id refuse the non-empty directory.
pub(super) fn fork_history_roots(
    workspace: &std::path::Path,
    parent_id: &str,
) -> (std::path::PathBuf, std::path::PathBuf) {
    let parent_isolated = workspace
        .join(rightkit_agent_config::state_dir_name())
        .join("worktrees")
        .join(parent_id);
    if parent_isolated.join(".git").exists() {
        (parent_isolated, workspace.to_path_buf())
    } else {
        (workspace.to_path_buf(), workspace.to_path_buf())
    }
}

/// Every root a session's history may live under: the workspace, and its
/// isolation worktree directory when one exists (a session that ran isolated
/// and later resumed in place has history in both). Deleting both also removes
/// a copy an earlier fork wrote into `worktrees/<child>`, a directory that never
/// became a checkout (audit 2026-11-05 round 2, finding 1).
pub(super) fn session_history_roots(
    workspace: &std::path::Path,
    session_id: &str,
) -> Vec<std::path::PathBuf> {
    let mut roots = vec![workspace.to_path_buf()];
    let isolated = workspace
        .join(rightkit_agent_config::state_dir_name())
        .join("worktrees")
        .join(session_id);
    if isolated.is_dir() {
        roots.push(isolated);
    }
    roots
}

/// History snapshots a turn-scoped fork keeps: those taken before the cut user turn
/// (`created_at`: epoch seconds as the event log stores it, or RFC 3339 for older
/// rows), or all of them for a whole-session fork.
pub(super) fn history_cutoff_ns(cut_at: Option<&str>) -> u128 {
    cut_at
        .and_then(|at| {
            at.trim().parse::<u128>().ok().or_else(|| {
                rightkit_time::DateTime::parse_rfc3339(at)
                    .and_then(|at| u128::try_from(at.unix_seconds()).ok())
            })
        })
        .map(|secs| secs * 1_000_000_000)
        .unwrap_or(u128::MAX)
}

#[cfg(test)]
mod client_session_id_tests {
    use super::is_safe_client_session_id;

    #[test]
    fn ids_that_could_escape_a_directory_are_refused() {
        for id in [
            "", ".", "..", "../x", "a/b", "a\\b", "..\\..", "/", "a\0b", "a\nb",
        ] {
            assert!(!is_safe_client_session_id(id), "{id:?}");
        }
        assert!(!is_safe_client_session_id(&"x".repeat(257)));
    }

    #[test]
    fn ordinary_ids_are_accepted() {
        for id in [
            "s-0193a1b2",
            "my-session",
            "a.b",
            "日本",
            "console",
            "COM0",
            "LPT10",
            "nul-x",
        ] {
            assert!(is_safe_client_session_id(id), "{id:?}");
        }
    }

    #[test]
    fn ids_windows_cannot_hold_as_a_directory_are_refused_everywhere() {
        for id in [
            "x:y",
            "a*b",
            "a?b",
            "a\"b",
            "a<b",
            "a>b",
            "a|b",
            "...",
            "a.",
            "a ",
            "CON",
            "con",
            "Nul",
            "nul.txt",
            "AUX",
            "PRN",
            "COM1",
            "com9.log",
            "LPT1",
            "CON .x",
            "COM\u{b9}",
            "lpt\u{b2}.txt",
            "CONIN$",
            "conout$.log",
        ] {
            assert!(!is_safe_client_session_id(id), "{id:?}");
        }
    }
}

#[cfg(test)]
mod fork_history_tests {
    use super::{fork_history_roots, session_history_roots};

    fn git(dir: &std::path::Path, args: &[&str]) -> bool {
        rightkit_child_process::command_std("git")
            .arg("-C")
            .arg(dir)
            .args(args)
            .output()
            .is_ok_and(|output| output.status.success())
    }

    #[test]
    fn a_fork_of_an_isolated_parent_copies_into_the_workspace_it_runs_in() {
        let ws = tempfile::tempdir().unwrap();
        let root = ws.path();
        if !git(root, &["init", "-q"]) {
            eprintln!("git unavailable; skipped");
            return;
        }
        std::fs::write(root.join("f.txt"), b"x").unwrap();
        assert!(git(root, &["add", "f.txt"]));
        assert!(git(
            root,
            &[
                "-c",
                "user.name=t",
                "-c",
                "user.email=t@t",
                "-c",
                "commit.gpgsign=false",
                "commit",
                "-q",
                "-m",
                "init"
            ]
        ));
        let worktrees = root
            .join(rightkit_agent_config::state_dir_name())
            .join("worktrees");
        let parent = worktrees.join("P");
        std::fs::create_dir_all(&parent).unwrap();
        assert!(git(
            root,
            &[
                "worktree",
                "add",
                "--detach",
                "--force",
                parent.to_str().unwrap(),
                "HEAD"
            ]
        ));
        let parent_file = parent.join("f.txt");
        let store = rightkit_agent_engine_history::HistoryStore::new(
            &parent,
            rightkit_agent_config::state_dir_name(),
            "P",
        );
        store
            .snapshot_targets(std::slice::from_ref(&parent_file))
            .unwrap();
        std::fs::write(&parent_file, b"y").unwrap();
        assert!(store
            .record_after_targets(std::slice::from_ref(&parent_file))
            .is_empty());

        let (parent_root, child_root) = fork_history_roots(root, "P");
        assert_eq!(parent_root, parent);
        assert_eq!(child_root, root);
        rightkit_agent_engine_history::HistoryStore::fork_from(
            &parent_root,
            &child_root,
            rightkit_agent_config::state_dir_name(),
            "P",
            "C",
            u128::MAX,
        )
        .unwrap();
        assert!(
            !worktrees.join("C").exists(),
            "nothing is written where a `git worktree add` for the child would go"
        );
        let copy = root
            .join(rightkit_agent_config::state_dir_name())
            .join("history")
            .join("C");
        assert!(copy.is_dir(), "the copy is where the child runs");

        // The copy is the child's: rebased onto the workspace, so a rewind in the child
        // restores the workspace file and never touches the parent's worktree.
        std::fs::write(root.join("f.txt"), b"y").unwrap();
        let report = rightkit_agent_engine_history::HistoryStore::new(
            root,
            rightkit_agent_config::state_dir_name(),
            "C",
        )
        .restore_since(root, 0);
        assert_eq!(report.restored.len(), 1, "{report:?}");
        assert_eq!(std::fs::read(root.join("f.txt")).unwrap(), b"x");
        assert_eq!(std::fs::read(&parent_file).unwrap(), b"y");

        // Session delete removes the copy.
        for history_root in session_history_roots(root, "C") {
            rightkit_agent_engine_history::HistoryStore::new(
                &history_root,
                rightkit_agent_config::state_dir_name(),
                "C",
            )
            .delete_session()
            .unwrap();
        }
        assert!(!copy.exists());
    }

    #[test]
    fn a_fork_of_a_parent_that_ran_in_place_copies_in_place() {
        let ws = tempfile::tempdir().unwrap();
        let (parent_root, child_root) = fork_history_roots(ws.path(), "P");
        assert_eq!(parent_root, ws.path());
        assert_eq!(child_root, ws.path());
    }

    #[test]
    fn delete_also_clears_a_copy_left_in_a_directory_that_never_became_a_worktree() {
        let ws = tempfile::tempdir().unwrap();
        let stray = ws
            .path()
            .join(rightkit_agent_config::state_dir_name())
            .join("worktrees")
            .join("C");
        let store = rightkit_agent_engine_history::HistoryStore::new(
            &stray,
            rightkit_agent_config::state_dir_name(),
            "C",
        );
        let file = stray.join("f.txt");
        std::fs::create_dir_all(&stray).unwrap();
        std::fs::write(&file, b"x").unwrap();
        store.snapshot_targets(&[file]).unwrap();
        let copy = stray
            .join(rightkit_agent_config::state_dir_name())
            .join("history")
            .join("C");
        assert!(copy.is_dir());
        for root in session_history_roots(ws.path(), "C") {
            rightkit_agent_engine_history::HistoryStore::new(
                &root,
                rightkit_agent_config::state_dir_name(),
                "C",
            )
            .delete_session()
            .unwrap();
        }
        assert!(!copy.exists());
    }
}

#[cfg(test)]
mod stored_row_permission_mode_tests {
    use super::*;

    fn stored_row(
        id: &str,
        config: serde_json::Value,
    ) -> rightkit_agent_engine_storage::SessionRow {
        rightkit_agent_engine_storage::SessionRow {
            id: id.to_string(),
            title: id.to_string(),
            workspace_root: std::env::temp_dir().to_string_lossy().to_string(),
            created_at: "2026-12-12T00:00:00Z".to_string(),
            updated_at: "2026-12-12T00:00:00Z".to_string(),
            parent_session_id: None,
            role: None,
            status: "idle".to_string(),
            config_json: config.to_string(),
            tags: String::new(),
            recovery_marker: None,
        }
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn stored_rows_carry_the_mode_a_resume_starts_in() {
        let _ = rightkit_agent_coding_tools::process_resource_authority::install_process_resource_profile(
            rightkit_agent_coding_tools::process_resource_authority::ResourceProfile::Expanded,
        );
        let storage =
            rightkit_agent_engine_storage::Storage::open_in_memory().expect("in-memory storage");
        let cases = [
            (
                "stored-plan",
                serde_json::json!({"permissionMode": "plan"}),
                "plan",
            ),
            (
                "stored-ask",
                serde_json::json!({"permissionMode": "ask"}),
                "ask",
            ),
            (
                "stored-bypass",
                serde_json::json!({"permissionMode": "bypass"}),
                "ask",
            ),
            (
                "stored-auto-safe",
                serde_json::json!({"permissionMode": "auto-safe"}),
                "ask",
            ),
            ("stored-none", serde_json::json!({}), "ask"),
        ];
        for (id, config, _) in &cases {
            storage
                .create_session(&stored_row(id, config.clone()))
                .expect("store row");
        }
        let state = crate::scratch_state::scratch_daemon()
            .with_storage(crate::api::SharedStorage::new(storage));
        let state = crate::ctx_of(&state);
        let Json(rows) = list_sessions(State(state.clone()), Query(SessionListQuery::default()))
            .await
            .expect("list sessions");
        for (id, _, expected) in &cases {
            let listed = rows
                .iter()
                .find(|row| row["id"] == *id)
                .unwrap_or_else(|| panic!("{id} is listed"));
            assert_eq!(listed["permissionMode"], *expected, "list row {id}");
            let bound = crate::api::session_binding_row(&state, id)
                .await
                .expect("binding row");
            assert_eq!(bound["permissionMode"], *expected, "binding row {id}");
            // The session a message wakes, with no mode from the client, runs in that mode.
            let live = state
                .resume_session(id)
                .await
                .unwrap_or_else(|| panic!("{id} resumes"));
            assert_eq!(
                crate::api::session_row(&live)["permissionMode"],
                *expected,
                "resumed {id}"
            );
        }
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_fork_row_carries_the_mode_it_resumes_in_and_its_driver_kind() {
        let _ = rightkit_agent_coding_tools::process_resource_authority::install_process_resource_profile(
            rightkit_agent_coding_tools::process_resource_authority::ResourceProfile::Expanded,
        );
        let storage =
            rightkit_agent_engine_storage::Storage::open_in_memory().expect("in-memory storage");
        storage
            .create_session(&stored_row(
                "fork-parent",
                serde_json::json!({"permissionMode": "plan", "driverKind": "claude"}),
            ))
            .expect("store parent");
        let state = crate::scratch_state::scratch_daemon()
            .with_storage(crate::api::SharedStorage::new(storage));
        let state = crate::ctx_of(&state);
        let Json(response) = fork_session_once(
            state,
            "fork-parent".to_string(),
            HeaderMap::new(),
            ForkSessionRequest {
                id: Some("fork-child".to_string()),
                title: None,
                before_seq: None,
                turns_back: None,
                nonce: None,
                workspace_root: None,
            },
        )
        .await
        .expect("fork");
        assert_eq!(response["session"]["id"], "fork-child");
        assert_eq!(response["session"]["permissionMode"], "plan");
        assert_eq!(response["session"]["driverKind"], "claude");
    }
}

#[cfg(test)]
mod removed_session_shell_tests {
    use super::*;
    use rightkit_agent_coding_tools::background_shell::{
        spawn_background, spawn_background_program_with_kind_and_target, BgExecutionTarget,
        BgStatus,
    };
    use rightkit_agent_coding_tools::process_resource_authority as authority;
    use rightkit_agent_engine_core::conduit::ConduitReceive;

    #[tokio::test(flavor = "multi_thread")]
    async fn a_removed_session_ends_its_shells_but_not_its_terminal() {
        let _ = authority::install_process_resource_profile(authority::ResourceProfile::Expanded);
        let state = crate::scratch_state::scratch_daemon();
        let state = crate::ctx_of(&state);
        let workspace = std::env::temp_dir();
        let (program, flag, command) = if cfg!(windows) {
            ("cmd", "/C", "ping -n 60 127.0.0.1")
        } else {
            ("sh", "-c", "sleep 60")
        };
        for way in ["delete", "kill", "archive"] {
            let id = format!("removed-shells-{way}");
            let live =
                state.create_session(&id, None, &workspace.to_string_lossy(), "shells", None);
            // Let the engine's watcher serve one interrupt first. While the flag stays up it does
            // not fire again, as for the shells of a finished turn: only the removal can end them.
            let mut events = live.conduit.subscribe();
            live.interrupt_tx
                .as_ref()
                .expect("an engine session")
                .send(true)
                .expect("the engine listens");
            tokio::time::timeout(std::time::Duration::from_secs(30), async {
                loop {
                    match events.recv().await {
                        ConduitReceive::Event(
                            ProtocolEvent::OrchestrationObservationRecorded { observation, .. },
                        ) if observation.kind == "background_shell_cancel" => break,
                        ConduitReceive::Closed => panic!("the interrupt was not handled"),
                        _ => {}
                    }
                }
            })
            .await
            .expect("the watcher serves the interrupt");
            let shell = spawn_background(command.into(), &workspace, &live.background_shells, None)
                .expect("shell");
            let terminal = spawn_background_program_with_kind_and_target(
                program.into(),
                vec![flag.into(), command.into()],
                command.into(),
                &workspace,
                &live.background_shells,
                None,
                BgExecutionTarget::default(),
                false,
                "terminalSession",
            )
            .expect("terminal");
            let found = |shell_id: &str| {
                lock_recover(&live.background_shells, "test.background_shells")[shell_id].clone()
            };
            assert!(found(&shell).status() == BgStatus::Running, "{way}");
            match way {
                "delete" => {
                    let _ =
                        delete_session_handler(State(state.clone()), Path(id), HeaderMap::new())
                            .await
                            .expect("delete");
                }
                "kill" => {
                    let _ = kill_session(State(state.clone()), Path(id), HeaderMap::new())
                        .await
                        .expect("kill");
                }
                _ => apply_live_session_status(&state, &id, "archived")
                    .await
                    .expect("archive"),
            }
            // `kill` answers true only if nothing signalled the process before.
            assert!(!found(&shell).kill(), "{way}: the shell was left running");
            assert!(found(&terminal).kill(), "{way}: the terminal was signalled");
        }
    }
}

#[cfg(test)]
mod tombstone_tests {
    use super::*;
    use crate::api::SessionRuntimeOptions;

    fn marked(state: &SessionRoutesCtx, id: &str) -> bool {
        lock_recover(&state.deleted_session_ids, "deleted_session_ids").contains(id)
    }

    /// Sub-agents of one reply are started by one task. When a write that waited for the store kept the marks
    /// locked, that task stood still at the next start while it was itself next in line for the store.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_write_that_waits_for_the_store_does_not_hold_up_the_next_session() {
        let storage =
            rightkit_agent_engine_storage::Storage::open_in_memory().expect("in-memory storage");
        let state = crate::scratch_state::scratch_daemon()
            .with_storage(crate::api::SharedStorage::new(storage));
        let state = crate::ctx_of(&state);
        let workspace = tempfile::tempdir().unwrap();
        let store = state.storage.clone().expect("storage");
        let held = store.lock().await;
        let live = state.create_session_with_options(
            "first",
            None,
            workspace.path().to_str().unwrap(),
            "t",
            None,
            SessionRuntimeOptions::default(),
        );
        crate::api_sessions::messages::publish_turn_finished(
            &live.conduit,
            "first",
            "turn",
            "completed",
        );
        for _ in 0..20 {
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
            assert!(state.deleted_session_ids.try_lock().is_ok());
        }
        drop(held);
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_deleted_id_can_be_used_again_and_an_unknown_one_is_not_marked() {
        let state = crate::scratch_state::scratch_daemon();
        let state = crate::ctx_of(&state);
        let workspace = tempfile::tempdir().unwrap();
        let root = workspace.path().to_str().unwrap();
        let delete = |id: &str| {
            delete_session_handler(State(state.clone()), Path(id.to_string()), HeaderMap::new())
        };
        let create = || {
            state.create_session_with_options(
                "used-again",
                None,
                root,
                "t",
                None,
                SessionRuntimeOptions::default(),
            )
        };

        assert_eq!(delete("never-was").await.err(), Some(StatusCode::NOT_FOUND));
        assert!(!marked(&state, "never-was"));

        create();
        let (_, link, _) =
            rightkit_agent_server_host::guest_share_store::mint("used-again", 3600, true)
                .expect("link");
        let (_, other, _) =
            rightkit_agent_server_host::guest_share_store::mint("still-there", 3600, true)
                .expect("link");
        let _ = delete("used-again").await.expect("deleted");
        create();
        assert!(
            rightkit_agent_server_host::guest_share_store::resolve(&link).is_none(),
            "a link of the deleted session opens the new one"
        );
        assert!(rightkit_agent_server_host::guest_share_store::resolve(&other).is_some());
        assert!(!marked(&state, "used-again"));
    }
}
