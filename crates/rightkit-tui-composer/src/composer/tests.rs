use super::*;

/// A `Composer` with donor test defaults: fresh draft, paste-burst
/// detection on, no host attached. The second tuple slot is unit, so
/// lifted tests keep their `let (mut composer, _) = ...` bindings.
pub fn new_test_composer() -> (Composer, ()) {
    let mut composer = Composer::new();
    // The host adds its own catalog commands to the defaults; tests stand in for it with the
    // two they type.
    let mut catalog = default_completion_catalog();
    for (name, summary) in [
        ("plan", "Switch to plan mode"),
        ("diff", "Ask the agent for a git diff review."),
    ] {
        if !catalog.iter().any(|entry| entry.name == name) {
            catalog.push(CompletionCandidate::new(name, summary));
        }
    }
    composer.set_completion_catalog(catalog);
    (composer, ())
}

#[test]
fn a_selected_path_with_a_space_and_a_quote_is_quoted_with_the_quote_escaped() {
    let (mut composer, _) = new_test_composer();
    composer.set_text("@");
    composer.insert_selected_path(0..1, "my \"notes\".md");
    assert_eq!(composer.current_text().trim_end(), r#""my \"notes\".md""#);
}

#[test]
fn question_mark_is_literal_and_f1_toggles_local_help() {
    let (mut composer, _) = new_test_composer();
    let question = KeyEvent::new(KeyCode::Char('?'), KeyModifiers::SHIFT);
    composer.handle_key(&question);
    std::thread::sleep(Composer::recommended_paste_flush_delay());
    composer.flush_paste_burst_if_due();
    assert!(!composer.shortcut_overlay_visible());
    assert_eq!(composer.current_text(), "?");
    composer.set_text("");
    let f1 = KeyEvent::new(KeyCode::F(1), KeyModifiers::NONE);
    composer.handle_key(&f1);
    assert!(composer.shortcut_overlay_visible());
    assert!(composer.current_text().is_empty());
    assert!(composer.drain_intents().is_empty());
    composer.handle_key(&KeyEvent::new_with_kind(
        KeyCode::F(1),
        KeyModifiers::NONE,
        KeyEventKind::Release,
    ));
    assert!(composer.shortcut_overlay_visible());
    composer.handle_key(&KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE));
    assert!(!composer.shortcut_overlay_visible());
    composer.set_text("who are you");
    composer.handle_key(&question);
    std::thread::sleep(Composer::recommended_paste_flush_delay());
    composer.flush_paste_burst_if_due();
    assert_eq!(composer.current_text(), "who are you?");
    assert!(!composer.shortcut_overlay_visible());
}

fn press(code: KeyCode) -> KeyEvent {
    KeyEvent::new(code, KeyModifiers::NONE)
}

#[test]
fn enter_accepts_a_slash_command_still_held_by_the_paste_burst() {
    // Terminals that deliver keystrokes in one read (ConPTY) leave the
    // typed `/pla` in the burst buffer when Enter arrives; the first Enter
    // used to be swallowed as a pasted newline.
    let (mut composer, _) = new_test_composer();
    for c in "/pla".chars() {
        composer.handle_key(&press(KeyCode::Char(c)));
    }
    composer.handle_key(&press(KeyCode::Enter));
    assert_eq!(
        composer.drain_intents(),
        vec![Intent::Submit("/plan".into())]
    );
    assert!(composer.current_text().is_empty());
}

#[test]
fn tab_completes_the_highlighted_slash_command_without_submitting() {
    let (mut composer, _) = new_test_composer();
    for c in "/he".chars() {
        composer.handle_key(&press(KeyCode::Char(c)));
    }
    composer.handle_key(&press(KeyCode::Tab));
    assert!(composer.drain_intents().is_empty());
    assert!(
        composer.current_text().starts_with("/help"),
        "got {:?}",
        composer.current_text()
    );
}

#[test]
fn fast_typed_slash_command_with_a_path_arg_is_submitted_verbatim() {
    // `/` in an argument while the popup is open used to complete `/w` from
    // the stale textarea and then append the held rest: `/worktree orktree ..`.
    for line in ["/worktree add a b", "/worktree add ../wt feature/x"] {
        let (mut composer, _) = new_test_composer();
        composer.set_completion_catalog(vec![CompletionCandidate::new(
            "worktree",
            "Manage worktrees",
        )]);
        for c in line.chars() {
            composer.handle_key(&press(KeyCode::Char(c)));
        }
        composer.handle_key(&press(KeyCode::Enter));
        assert_eq!(
            composer.drain_intents(),
            vec![Intent::Submit(line.into())],
            "typed {line:?}"
        );
    }
}

#[test]
fn ctrl_k_u_w_then_ctrl_y_round_trip_through_the_composer() {
    let (mut composer, _) = new_test_composer();
    composer.set_text("alpha beta");
    composer.handle_key(&KeyEvent::new(KeyCode::Char('w'), KeyModifiers::CONTROL));
    assert_eq!(composer.current_text(), "alpha ");
    composer.handle_key(&KeyEvent::new(KeyCode::Char('y'), KeyModifiers::CONTROL));
    assert_eq!(composer.current_text(), "alpha beta");
}

#[test]
fn esc_cancels_only_from_an_empty_prompt_while_a_turn_runs() {
    let (mut composer, _) = new_test_composer();
    composer.set_streaming(true);
    composer.set_text("half typed");
    composer.handle_key(&press(KeyCode::Esc));
    assert!(
        composer.drain_intents().is_empty(),
        "esc must not send, queue or cancel"
    );
    assert_eq!(composer.current_text(), "half typed");
    composer.set_text("");
    composer.handle_key(&press(KeyCode::Esc));
    assert_eq!(composer.drain_intents(), vec![Intent::CancelStreamingTurn]);
}

#[test]
fn ctrl_c_cancels_a_running_turn_even_with_text_and_keeps_the_draft() {
    let (mut composer, _) = new_test_composer();
    composer.set_streaming(true);
    composer.set_text("keep me");
    composer.handle_key(&KeyEvent::new(KeyCode::Char('c'), KeyModifiers::CONTROL));
    assert_eq!(composer.drain_intents(), vec![Intent::CancelStreamingTurn]);
    assert_eq!(composer.current_text(), "keep me");
}

#[test]
fn esc_and_ctrl_c_abort_a_running_shell_and_keep_the_draft() {
    let (mut composer, _) = new_test_composer();
    composer.set_shell_running(true);
    composer.set_text("keep me");
    composer.handle_key(&press(KeyCode::Esc));
    assert_eq!(composer.drain_intents(), vec![Intent::AbortRunningShell]);
    composer.handle_key(&KeyEvent::new(KeyCode::Char('c'), KeyModifiers::CONTROL));
    assert_eq!(composer.drain_intents(), vec![Intent::AbortRunningShell]);
    assert_eq!(composer.current_text(), "keep me");
}

#[test]
fn tab_pushes_while_running_and_is_inert_when_idle() {
    let (mut composer, _) = new_test_composer();
    composer.set_text("do it now");
    composer.handle_key(&press(KeyCode::Tab));
    assert!(composer.drain_intents().is_empty());
    assert_eq!(composer.current_text(), "do it now");
    composer.set_streaming(true);
    composer.handle_key(&press(KeyCode::Tab));
    assert_eq!(
        composer.drain_intents(),
        vec![Intent::Push("do it now".into())]
    );
    assert!(composer.current_text().is_empty());
}

#[test]
fn enter_while_running_submits_for_the_host_to_queue() {
    let (mut composer, _) = new_test_composer();
    composer.set_streaming(true);
    composer.set_text("later");
    composer.handle_key(&press(KeyCode::Enter));
    assert_eq!(
        composer.drain_intents(),
        vec![Intent::Submit("later".into())]
    );
}

#[test]
fn up_and_ctrl_x_on_an_empty_prompt_act_on_the_queue() {
    let (mut composer, _) = new_test_composer();
    composer.set_streaming(true);
    composer.handle_key(&press(KeyCode::Up));
    assert!(
        composer.drain_intents().is_empty(),
        "nothing queued: up is history"
    );
    composer.set_queued_count(2);
    composer.handle_key(&press(KeyCode::Up));
    assert_eq!(composer.drain_intents(), vec![Intent::EditLastQueued]);
    composer.handle_key(&KeyEvent::new(KeyCode::Char('x'), KeyModifiers::CONTROL));
    assert_eq!(composer.drain_intents(), vec![Intent::RemoveLastQueued]);
}

#[test]
fn shift_tab_emits_cycle_permission_mode_without_touching_the_draft() {
    let (mut composer, _rx) = new_test_composer();
    for key in [
        KeyEvent::new(KeyCode::BackTab, KeyModifiers::SHIFT),
        KeyEvent::new(KeyCode::Tab, KeyModifiers::SHIFT),
    ] {
        composer.handle_key(&key);
        assert_eq!(composer.drain_intents(), vec![Intent::CyclePermissionMode]);
        assert_eq!(composer.current_text(), "");
    }
    // Plain Tab never cycles the mode.
    composer.handle_key(&KeyEvent::from(KeyCode::Tab));
    assert!(
        !composer
            .drain_intents()
            .contains(&Intent::CyclePermissionMode)
    );
}

/// `/login` has no command of its own: the description tier must still
/// open the popup and surface `/providers` ("sign in" in its
/// description). Guards the `is_editing_command_name` gate — a
/// name/alias-only gate never lets the description tier render.
#[test]
fn description_only_match_opens_the_command_popup() {
    let (mut composer, _rx) = new_test_composer();
    composer.set_completion_catalog(vec![
        CompletionCandidate::new(
            "providers",
            "Providers & account — sign in, API keys, models",
        )
        .with_aliases(["account"]),
        CompletionCandidate::new("quit", "Quit").with_aliases(["exit", "q"]),
    ]);
    composer.set_text("/login");
    composer.sync_popups();
    assert!(composer.completion_open());
    assert_eq!(
        composer
            .completion()
            .selected_candidate()
            .map(|c| c.name.as_str()),
        Some("providers")
    );
    // And a description-only miss stays closed.
    composer.set_text("/zzzqqq");
    composer.sync_popups();
    assert!(!composer.completion_open());
}

#[test]
fn copy_line_copies_the_cursor_line_not_the_whole_draft() {
    let (mut composer, _) = new_test_composer();
    composer.set_text("a\nb");
    composer.drain_intents();
    assert!(composer.request_copy_line(0));
    assert!(matches!(
        composer.drain_intents().as_slice(),
        [Intent::Copy(text)] if text == "b"
    ));
}
