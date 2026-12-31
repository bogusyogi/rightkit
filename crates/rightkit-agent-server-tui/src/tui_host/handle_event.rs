use super::*;

pub(super) async fn handle_event(
    host: &impl TurnHost,
    event: &TuiEvent,
    view: TuiView<'_>,
    surface: &mut Surface,
    interjections: &InterjectionBuffer,
    state: LoopState<'_>,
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
    let LoopState {
        slots: TurnSlots {
            pending_echoes,
            turn,
        },
        should_exit,
    } = state;
    // Whether a turn was already in flight when this event arrived: a turn
    // that starts *during* this event is the moment attribution (S:I6) and
    // the popup's disabled reasons (S:I10) have to be re-evaluated.
    let turn_was_in_flight = turn.is_some();

    if let TuiEvent::Key(key) = event {
        if key.kind != KeyEventKind::Release
            && crate::tui_projects::key_matches(&session.proj.settings.key_for("clear_screen"), key)
        {
            // The frame loop owns the terminal: clear + repaint happen in `render`.
            session.clear_screen_requested = true;
            requester.schedule_immediate();
            return;
        }
        #[cfg(unix)]
        if key.kind != KeyEventKind::Release
            && crate::tui_projects::key_matches(&session.proj.settings.key_for("suspend"), key)
        {
            suspend_tui();
            // The differential renderer still believes its last frame is on screen; it is not.
            session.resumed_from_suspend = true;
            requester.schedule_immediate();
            return;
        }
        // `effort_up` / `effort_down` (Alt+. / Alt+, by default) step the effort like Alt+E / Alt+Shift+E.
        let effort_step = if key.kind == KeyEventKind::Press {
            if crate::tui_projects::key_matches(&session.proj.settings.key_for("effort_up"), key) {
                Some(rightkit_terminal_ui::nav::CycleDirection::Next)
            } else if crate::tui_projects::key_matches(
                &session.proj.settings.key_for("effort_down"),
                key,
            ) {
                Some(rightkit_terminal_ui::nav::CycleDirection::Previous)
            } else {
                None
            }
        } else {
            None
        };
        if key.kind != KeyEventKind::Release
            && (effort_step.is_some()
                || (key.modifiers.contains(KeyModifiers::ALT)
                    && matches!(key.code, KeyCode::Char('m' | 'M' | 'e' | 'E'))))
        {
            let catalog = host.model_catalog().await;
            let route = host.committed_route();
            let direction = effort_step.unwrap_or_else(|| {
                if key.code == KeyCode::Char('M') || key.code == KeyCode::Char('E') {
                    rightkit_terminal_ui::nav::CycleDirection::Previous
                } else {
                    rightkit_terminal_ui::nav::CycleDirection::Next
                }
            });
            let cycling_model =
                effort_step.is_none() && matches!(key.code, KeyCode::Char('m' | 'M'));
            // `--models` narrows what the keys cycle through; the picker still lists everything.
            let scoped = crate::main_runtime::scoped_cycle_models(&catalog);
            if cycling_model && scoped.as_ref().is_some_and(Vec::is_empty) {
                session.notice(
                    transcript,
                    "None of the models named by --models is in the catalogue; nothing to cycle.",
                );
                requester.schedule_immediate();
                return;
            }
            let selected = if cycling_model {
                rightkit_terminal_ui::nav::cycle_model_intents(
                    scoped.as_deref().unwrap_or(&catalog),
                    route.model.as_deref().unwrap_or(""),
                    direction,
                )
            } else {
                route
                    .model
                    .as_ref()
                    .and_then(|model| catalog.iter().find(|choice| &choice.id == model))
                    .and_then(|choice| {
                        rightkit_terminal_ui::nav::cycle_effort_intent(
                            &choice.efforts,
                            route.effort.as_deref().unwrap_or(""),
                            direction,
                        )
                    })
                    .into_iter()
                    .collect()
            };
            let mut error = None;
            let mut effort_step_applied = false;
            for intent in selected {
                effort_step_applied = true;
                let result = match intent {
                    NavIntent::SelectModel(model) => host.select_model(&model).await,
                    NavIntent::SelectEffort(effort) => host.select_effort(&effort).await,
                    _ => continue,
                };
                if let Err(reason) = result {
                    error = Some(reason);
                    break;
                }
            }
            if let Some(reason) = error {
                session.notice(transcript, reason);
            } else if effort_step.is_some() && !effort_step_applied {
                session.notice(
                    transcript,
                    "No effort options are available for this model.",
                );
            }
            requester.schedule_immediate();
            return;
        }
    }

    if session.pending_trust.is_some()
        && !matches!(event, TuiEvent::Key(key) if key.modifiers.contains(KeyModifiers::CONTROL))
    {
        // D2: the first-launch trust card decides on one key: y trusts, n or
        // Esc stays untrusted (the folder remains reachable via /trust).
        // Ctrl-chords (Ctrl-C quit) are never swallowed by the card.
        if let TuiEvent::Key(key) = event {
            if key.kind != KeyEventKind::Release {
                let decision = match key.code {
                    KeyCode::Char('y') | KeyCode::Char('Y') => Some(true),
                    KeyCode::Char('n') | KeyCode::Char('N') | KeyCode::Esc => Some(false),
                    _ => None,
                };
                if let Some(trust) = decision {
                    if let Some(root) = session.pending_trust.take() {
                        if trust {
                            match host.trust_workspace(&root).await {
                                Ok(()) => session.notice(
                                    transcript,
                                    format!(
                                        "Trusted workspace: {}",
                                        rightkit_terminal_ui::render::display_path_str(&root)
                                    ),
                                ),
                                Err(error) => session.notice(transcript, error),
                            }
                        } else {
                            session.notice(
                                transcript,
                                "Workspace left untrusted. Run /trust to grant access later.",
                            );
                        }
                    }
                }
            }
        }
        requester.schedule_immediate();
        flush_history(transcript, surface, requester);
        return;
    }

    if session.pending_credential.is_some() {
        if !session.approval_input_safe {
            return;
        }
        match event {
            TuiEvent::Paste(text) => {
                if let Some(pending) = session.pending_credential.as_mut() {
                    for ch in text.chars() {
                        if pending.secret.len() + ch.len_utf8() > 8192 {
                            break;
                        }
                        pending.secret.push(ch);
                    }
                }
            }
            TuiEvent::Key(key) if key.kind != KeyEventKind::Release => match key.code {
                KeyCode::Esc => {
                    if let Some(mut pending) = session.pending_credential.take() {
                        pending.secret.clear();
                        if let Err(error) = host
                            .resolve_credential_request(
                                &pending.session_id,
                                &pending.request_id,
                                "cancel",
                                None,
                            )
                            .await
                        {
                            session.notice(transcript, error);
                        }
                    }
                }
                KeyCode::Enter => {
                    if let Some(mut pending) = session.pending_credential.take() {
                        let result = host
                            .resolve_credential_request(
                                &pending.session_id,
                                &pending.request_id,
                                if pending.secret.is_empty() {
                                    "decline"
                                } else {
                                    "supply"
                                },
                                (!pending.secret.is_empty()).then_some(pending.secret.as_str()),
                            )
                            .await;
                        pending.secret.clear();
                        if let Err(error) = result {
                            session.notice(transcript, error);
                        }
                    }
                }
                KeyCode::Backspace => {
                    if let Some(pending) = session.pending_credential.as_mut() {
                        pending.secret.pop();
                    }
                }
                KeyCode::Char(ch)
                    if !key
                        .modifiers
                        .intersects(KeyModifiers::CONTROL | KeyModifiers::ALT) =>
                {
                    if let Some(pending) = session.pending_credential.as_mut() {
                        if pending.secret.len() + ch.len_utf8() <= 8192 {
                            pending.secret.push(ch);
                        }
                    }
                }
                _ => {}
            },
            _ => {}
        }
        requester.schedule_immediate();
        flush_history(transcript, surface, requester);
        return;
    }

    if session.pending_elicitation.is_some() {
        if !session.approval_input_safe {
            return;
        }
        if session
            .pending_elicitation
            .as_ref()
            .is_some_and(|pending| pending.form.is_some())
        {
            use rightkit_terminal_ui::render::elicitation_form::FormOutcome;
            let outcome = match event {
                TuiEvent::Paste(text) => {
                    if let Some(form) = session
                        .pending_elicitation
                        .as_mut()
                        .and_then(|pending| pending.form.as_mut())
                    {
                        form.handle_paste(text);
                    }
                    FormOutcome::Continue
                }
                TuiEvent::Key(key) if key.kind != KeyEventKind::Release => {
                    let typed_with_modifier = matches!(key.code, KeyCode::Char(_))
                        && key
                            .modifiers
                            .intersects(KeyModifiers::CONTROL | KeyModifiers::ALT);
                    match session
                        .pending_elicitation
                        .as_mut()
                        .and_then(|pending| pending.form.as_mut())
                    {
                        Some(form) if !typed_with_modifier => form.handle_key(key.code),
                        _ => FormOutcome::Continue,
                    }
                }
                _ => FormOutcome::Continue,
            };
            let answer = match outcome {
                FormOutcome::Continue => None,
                FormOutcome::Decline => Some((
                    rightkit_agent_engine_protocol::ElicitationAction::Decline,
                    None,
                )),
                FormOutcome::Submit(value) => Some((
                    rightkit_agent_engine_protocol::ElicitationAction::Accept,
                    Some(value),
                )),
            };
            if let Some((action, content)) = answer {
                if let Some(pending) = session.pending_elicitation.take() {
                    if let Err(error) = host
                        .resolve_mcp_elicitation(
                            &pending.session_id,
                            &pending.request_id,
                            action,
                            content,
                        )
                        .await
                    {
                        session.notice(transcript, error);
                    }
                }
            }
            requester.schedule_immediate();
            flush_history(transcript, surface, requester);
            return;
        }
        match event {
            TuiEvent::Paste(text) => {
                if let Some(pending) = session.pending_elicitation.as_mut() {
                    if matches!(
                        &pending.mode,
                        rightkit_agent_engine_protocol::ElicitationRequest::Form { .. }
                    ) {
                        for ch in text.chars() {
                            if pending.content.len() + ch.len_utf8() > 8192 {
                                break;
                            }
                            pending.content.push(ch);
                        }
                    }
                }
            }
            TuiEvent::Key(key) if key.kind != KeyEventKind::Release => match key.code {
                KeyCode::Esc => {
                    if let Some(pending) = session.pending_elicitation.take() {
                        if let Err(error) = host
                            .resolve_mcp_elicitation(
                                &pending.session_id,
                                &pending.request_id,
                                match pending.mode {
                                    rightkit_agent_engine_protocol::ElicitationRequest::Url {
                                        ..
                                    } => rightkit_agent_engine_protocol::ElicitationAction::Cancel,
                                    _ => rightkit_agent_engine_protocol::ElicitationAction::Decline,
                                },
                                None,
                            )
                            .await
                        {
                            session.notice(transcript, error);
                        }
                    }
                }
                KeyCode::Enter => {
                    let (is_url, form_content) = session
                        .pending_elicitation
                        .as_ref()
                        .map(|pending| {
                            (
                                matches!(
                                    &pending.mode,
                                    rightkit_agent_engine_protocol::ElicitationRequest::Url { .. }
                                ),
                                pending.content.clone(),
                            )
                        })
                        .unwrap_or((false, String::new()));
                    let decision = if is_url {
                        Some((
                            rightkit_agent_engine_protocol::ElicitationAction::Accept,
                            None,
                        ))
                    } else if session.pending_elicitation.is_some() {
                        match serde_json::from_str::<serde_json::Value>(&form_content) {
                            Ok(value) if value.is_object() => Some((
                                rightkit_agent_engine_protocol::ElicitationAction::Accept,
                                Some(value),
                            )),
                            Ok(_) => {
                                session.notice(transcript, "MCP response must be a JSON object.");
                                None
                            }
                            Err(error) => {
                                session.notice(transcript, format!("MCP response JSON: {error}"));
                                None
                            }
                        }
                    } else {
                        None
                    };
                    if let Some((action, content)) = decision {
                        if let Some(mut pending) = session.pending_elicitation.take() {
                            let result = host
                                .resolve_mcp_elicitation(
                                    &pending.session_id,
                                    &pending.request_id,
                                    action,
                                    content,
                                )
                                .await;
                            pending.content.clear();
                            if let Err(error) = result {
                                session.notice(transcript, error);
                            }
                        }
                    }
                }
                KeyCode::Backspace => {
                    if let Some(pending) = session.pending_elicitation.as_mut() {
                        pending.content.pop();
                    }
                }
                KeyCode::Char(ch)
                    if !key
                        .modifiers
                        .intersects(KeyModifiers::CONTROL | KeyModifiers::ALT) =>
                {
                    if let Some(pending) = session.pending_elicitation.as_mut() {
                        if matches!(
                            &pending.mode,
                            rightkit_agent_engine_protocol::ElicitationRequest::Form { .. }
                        ) && pending.content.len() + ch.len_utf8() <= 8192
                        {
                            pending.content.push(ch);
                        }
                    }
                }
                _ => {}
            },
            _ => {}
        }
        requester.schedule_immediate();
        flush_history(transcript, surface, requester);
        return;
    }

    if session.pending_plan.is_some() || session.pending_question.is_some() {
        if let TuiEvent::Paste(text) = event {
            if session.approval_input_safe {
                if let Some(pending) = session.pending_question.as_mut() {
                    for character in text.chars() {
                        if pending.answer_text.len() + character.len_utf8() > 8192 {
                            break;
                        }
                        pending.answer_text.push(character);
                    }
                }
            }
            requester.schedule_immediate();
            return;
        }
    }

    // Resize/Resume update geometry before anything else sees the event, so
    // components that read width/height off this event (the composer does)
    // and the surface agree on the same frame.
    match event {
        TuiEvent::Resize { width, height } => {
            surface.resize(*width, *height);
            requester.record_reflow();
        }
        TuiEvent::Resume => {
            // Resizes are not delivered while suspended -- re-query real
            // geometry rather than trusting whatever the surface last held.
            if let Ok((w, h)) = ct_terminal::size() {
                surface.resize(w, h);
                requester.record_reflow();
            }
        }
        _ => {}
    }

    // A070/P-16: while attached to an interactive PTY every key, paste and
    // resize belongs to the child; Ctrl+] detaches.
    if session.pty.is_some() {
        pty_attached_event(host, event, composer, session, transcript, requester).await;
        return;
    }

    // Ctrl-C during a turn cancels the turn immediately, ahead of the
    // composer's own double-tap-to-quit semantics -- the composer has no
    // notion of an in-flight engine turn, only of `streaming`/`shell_running`
    // flags the host sets, so this is the host's own gate, applied before the
    // event ever reaches a component.
    session.width_hint = surface.screen_size().0.max(20);
    // Esc leaves fullscreen only when nothing drawn over it owns Esc: an open picker, card or
    // prompt is closed by its own Esc first, so a picker opened in fullscreen closes back to the
    // same fullscreen screen.
    if surface.modal() == Some(ModalKind::Fullscreen)
        && !esc_owned_by_overlay(session)
        && matches!(event, TuiEvent::Key(key) if key.kind == KeyEventKind::Press && key.code == KeyCode::Esc)
    {
        surface.leave_modal();
        session.proj.settings.fullscreen = false;
        let _ = host.set_tui_setting("fullscreen", "off").await;
        requester.schedule_immediate();
        return;
    }
    if let Some(key) = match event {
        TuiEvent::Key(key) if session.copy_picker.is_some() && key.kind == KeyEventKind::Press => {
            Some(key)
        }
        _ => None,
    } {
        let mut picker = session.copy_picker.take().expect("checked above");
        let code = match key.code {
            KeyCode::Esc => {
                session.notice(transcript, "Copy cancelled.");
                requester.schedule_immediate();
                return;
            }
            KeyCode::Char(ch) => ch,
            _ => return,
        };
        if picker.writing_block {
            picker.writing_block = false;
            if let Some((index, (language, block))) = code
                .to_digit(10)
                .and_then(|n| n.checked_sub(1))
                .map(|n| n as usize)
                .and_then(|index| picker.code_blocks.get(index).map(|entry| (index, entry)))
            {
                let language = language.as_deref().unwrap_or("text");
                let extension = match language {
                    "rust" => "rs",
                    "python" => "py",
                    "javascript" => "js",
                    "typescript" => "ts",
                    "shell" | "bash" | "sh" => "sh",
                    "text" | "plaintext" => "txt",
                    lang if !lang.is_empty() && lang.chars().all(|c| c.is_ascii_alphanumeric()) => {
                        lang
                    }
                    _ => "txt",
                };
                let mut path = std::env::current_dir().unwrap_or_default().join(format!(
                    "code-block-{}.{}",
                    index + 1,
                    extension
                ));
                let mut suffix = 1usize;
                while path.exists() {
                    path = std::env::current_dir().unwrap_or_default().join(format!(
                        "code-block-{}-{suffix}.{}",
                        index + 1,
                        extension
                    ));
                    suffix += 1;
                }
                match std::fs::write(&path, block) {
                    Ok(()) => session.notice(
                        transcript,
                        format!("Wrote code block to {}.", path.display()),
                    ),
                    Err(error) => {
                        session.notice(transcript, format!("Could not write code block: {error}"))
                    }
                }
            } else {
                session.notice(transcript, "Choose a listed code block number.");
                session.copy_picker = Some(picker);
            }
        } else if code == 'f' {
            let text = picker.markdown.clone();
            session.notice(transcript, clipboard_copy_notice(&text));
        } else if code == 'w' {
            if picker.code_blocks.is_empty() {
                session.notice(transcript, "No code blocks in this response.");
            } else {
                picker.writing_block = true;
                session.notice(transcript, "Write which code block? Press its number.");
                session.copy_picker = Some(picker);
            }
        } else if let Some(index) = code
            .to_digit(10)
            .and_then(|n| n.checked_sub(1))
            .map(|n| n as usize)
        {
            if let Some((_, text)) = picker.code_blocks.get(index) {
                let text = text.clone();
                session.notice(transcript, clipboard_copy_notice(&text));
            } else {
                session.notice(transcript, "Choose a listed code block number.");
                session.copy_picker = Some(picker);
            }
        } else {
            session.notice(transcript, "Copy picker: f full response · 1–9 copy block · w then number writes block · Esc cancel.");
            session.copy_picker = Some(picker);
        }
        requester.schedule_immediate();
        return;
    }
    if let Some(mouse) = match event {
        TuiEvent::Mouse(mouse) if surface.modal() == Some(ModalKind::Fullscreen) => Some(mouse),
        _ => None,
    } {
        use ct_event::{MouseButton, MouseEventKind};
        match mouse.kind {
            MouseEventKind::Down(MouseButton::Left) => {
                if let Some((line, column)) = selection_point(session, mouse.column, mouse.row) {
                    if session
                        .selection_lines
                        .get(line)
                        .is_some_and(|text| text.contains("copy · c"))
                    {
                        if let (Some(markdown), blocks) = (
                            transcript
                                .assistant_markdown_at_line(line, surface.screen_size().0)
                                .map(str::to_string),
                            transcript.assistant_code_blocks_at_line(line, surface.screen_size().0),
                        ) {
                            if session.proj.settings.always_copy_full_response {
                                session.notice(transcript, clipboard_copy_notice(&markdown));
                            } else {
                                session.copy_picker = Some(CopyPickerState {
                                    markdown,
                                    code_blocks: blocks,
                                    writing_block: false,
                                });
                                session.notice(transcript, "Copy picker: f full response · 1–9 copy block · w then number writes block · Esc cancel.");
                            }
                        }
                        requester.schedule_immediate();
                        return;
                    }
                    let now = Instant::now();
                    let clicks = session
                        .last_selection_click
                        .filter(|(old_line, old_column, at, _)| {
                            *old_line == line
                                && *old_column == column
                                && now.saturating_duration_since(*at) <= Duration::from_millis(450)
                        })
                        .map_or(1, |(_, _, _, count)| count % 3 + 1);
                    session.last_selection_click = Some((line, column, now, clicks));
                    match clicks {
                        2 => {
                            let (from, to) = word_selection(&session.selection_lines[line], column);
                            session.selection_anchor = Some((line, from));
                            session.selection_extent = Some((line, to));
                        }
                        3 => {
                            session.selection_anchor = Some((line, 0));
                            session.selection_extent =
                                Some((line, session.selection_lines[line].chars().count()));
                        }
                        _ => {
                            session.selection_anchor = Some((line, column));
                            session.selection_extent = Some((line, column));
                        }
                    }
                    session.transcript_drag = true;
                    requester.schedule_immediate();
                    return;
                }
                session.transcript_drag = false;
            }
            MouseEventKind::Drag(MouseButton::Left) if session.transcript_drag => {
                if let Some(point) = selection_point(session, mouse.column, mouse.row) {
                    session.selection_extent = Some(point);
                    requester.schedule_immediate();
                }
                return;
            }
            MouseEventKind::Up(MouseButton::Left) if session.transcript_drag => {
                session.transcript_drag = false;
                let word_or_line_click =
                    session
                        .last_selection_click
                        .is_some_and(|(_, _, at, count)| {
                            count > 1
                                && Instant::now().saturating_duration_since(at)
                                    <= Duration::from_millis(450)
                        });
                if let Some(point) = (!word_or_line_click)
                    .then(|| selection_point(session, mouse.column, mouse.row))
                    .flatten()
                {
                    session.selection_extent = Some(point);
                }
                if selection_text(session).is_some() {
                    if let Some(text) = session
                        .proj
                        .settings
                        .copy_on_select
                        .then(|| selection_text(session))
                        .flatten()
                    {
                        session.notice(transcript, clipboard_copy_notice(&text));
                    }
                }
                requester.schedule_immediate();
                return;
            }
            _ => {}
        }
    }
    if surface.modal() == Some(ModalKind::Fullscreen)
        && matches!(event, TuiEvent::Mouse(mouse) if mouse.kind == ct_event::MouseEventKind::Down(ct_event::MouseButton::Left)
            && mouse.row >= surface.viewport().bottom_exclusive().saturating_sub(1))
        && !session.subagents.is_empty()
    {
        session.subagents_focused = true;
        session.subagents.handle(&TuiEvent::Focus(true));
        let session_id = host
            .current_session()
            .unwrap_or_else(|| session.active_session.clone());
        session
            .subagents
            .set_running(host.running_work(&session_id).await);
        requester.schedule_immediate();
        return;
    }
    if let Some(picker) = session.session_action_picker.as_mut() {
        let outcome = picker.handle(event);
        let accepted = picker
            .drain_actions()
            .into_iter()
            .find_map(|action| match action {
                rightkit_terminal_ui::nav::PickerAction::Accepted { index, .. } => picker
                    .filtered_idx(index)
                    .and_then(|original| session.session_action_kinds.get(original).copied()),
                _ => None,
            });
        let closed = picker.is_done();
        if let Some(action) = accepted {
            if action == "delete" {
                let items = vec![
                    rightkit_terminal_ui::nav::SelectionItem::new("Delete session")
                        .description("permanently removes selected chat"),
                    rightkit_terminal_ui::nav::SelectionItem::new("Cancel"),
                ];
                session.session_action_picker = Some(rightkit_terminal_ui::nav::ListPicker::new(
                    rightkit_terminal_ui::nav::PickerParams::picker(9502, "Confirm delete", items),
                ));
                session.session_action_kinds = vec!["delete-confirm", "cancel"];
            } else {
                session.session_action_picker = None;
                match action {
                    "rename" => {
                        session.pending_rename = session.session_action_id.clone();
                        // The session picker must release input along with
                        // the alternate screen, or it eats the title's keys.
                        nav.close_picker();
                        composer.set_text("");
                        composer.set_placeholder_override(Some(
                            "Type new session title and press Enter".into(),
                        ));
                        surface.leave_modal();
                    }
                    "gone-continue" | "gone-fork" => {
                        session.quit_on_gone_cancel = false;
                        surface.leave_modal();
                        session.session_action_kinds.clear();
                        if let Some(id) = session.session_action_id.take() {
                            let target = if action == "gone-fork" {
                                match host.session_action("fork_here", &id, None).await {
                                    Ok(line) => {
                                        let forked = parse_forked_session_id(&line);
                                        if forked.is_none() {
                                            session.notice(
                                                transcript,
                                                "The fork returned no session id.",
                                            );
                                        }
                                        forked
                                    }
                                    Err(error) => {
                                        session.notice(transcript, error);
                                        None
                                    }
                                }
                            } else {
                                Some(id)
                            };
                            if let Some(target) = target {
                                switch_to_session(
                                    host,
                                    SessionId(target),
                                    TuiView {
                                        composer: &mut *composer,
                                        nav: &mut *nav,
                                        session: &mut *session,
                                        transcript: &mut *transcript,
                                        viewed_agent: &mut *viewed_agent,
                                        paging: &mut *paging,
                                    },
                                    surface,
                                    turn.is_some(),
                                )
                                .await;
                            }
                        }
                    }
                    "delete-confirm" | "cancel" | "gone-cancel" => {
                        if action == "gone-cancel" {
                            surface.leave_modal();
                            if std::mem::take(&mut session.quit_on_gone_cancel) {
                                *should_exit = true;
                            }
                        }
                        if action == "delete-confirm" {
                            if let Some(id) = session.session_action_id.as_deref() {
                                match host.session_action("delete", id, None).await {
                                    Ok(line) => session.notice(transcript, line),
                                    Err(error) => session.notice(transcript, error),
                                }
                                host.refresh_nav(nav, turn.is_some()).await;
                            }
                        }
                        session.session_action_id = None;
                        session.session_action_kinds.clear();
                    }
                    "archive" | "fork" | "export" => {
                        if let Some(id) = session.session_action_id.as_deref() {
                            match host.session_action(action, id, None).await {
                                Ok(line) => session.notice(transcript, line),
                                Err(error) => session.notice(transcript, error),
                            }
                            host.refresh_nav(nav, turn.is_some()).await;
                        }
                        session.session_action_id = None;
                        session.session_action_kinds.clear();
                    }
                    _ => {}
                }
            }
        } else if closed {
            session.session_action_picker = None;
            session.session_action_id = None;
            session.session_action_kinds.clear();
            if std::mem::take(&mut session.quit_on_gone_cancel) {
                // Esc on the launch folder-gone card is Cancel.
                surface.leave_modal();
                *should_exit = true;
            }
        }
        if !matches!(outcome, Outcome::Ignored) || closed {
            requester.schedule_immediate();
        }
        flush_history(transcript, surface, requester);
        return;
    }
    if let TuiEvent::Key(key) = event {
        if key.code == KeyCode::Char('m')
            && key.modifiers == KeyModifiers::NONE
            && key.kind == KeyEventKind::Press
            && surface.mode() == ScreenMode::Alternate
            && nav.sessions_picker_open()
            && !nav.session_filter_active()
        {
            if let Some(selected) = nav.selected_session().cloned() {
                session.session_action_id = Some(selected.id.0.clone());
                let labels = ["Rename", "Fork", "Export", "Archive", "Delete"];
                let items = labels
                    .iter()
                    .map(|label| rightkit_terminal_ui::nav::SelectionItem::new(*label))
                    .collect();
                session.session_action_kinds =
                    vec!["rename", "fork", "export", "archive", "delete"];
                session.session_action_picker = Some(rightkit_terminal_ui::nav::ListPicker::new(
                    rightkit_terminal_ui::nav::PickerParams::picker(
                        9501,
                        format!("Session actions · {}", selected.name),
                        items,
                    ),
                ));
                requester.schedule_immediate();
            } else {
                session.notice(transcript, "No chat is selected.");
            }
            return;
        }
        if let Some(inspection) = session.inspection.as_mut() {
            let outcome = inspection.handle(event);
            if inspection.is_closed() {
                session.inspection = None;
                surface.leave_modal();
            }
            if !matches!(outcome, Outcome::Ignored) {
                requester.schedule_immediate();
            }
            return;
        }
        if crate::tui_projects::key_matches(&session.proj.settings.key_for("transcript"), key)
            && key.kind == KeyEventKind::Press
            && surface.mode() == ScreenMode::Inline
            && session.subagents.is_empty()
            && session.pending_question.is_none()
            && session.pending_plan.is_none()
        {
            session.inspection = Some(crate::tui_inspection::InspectionState::transcript(
                transcript,
                surface.screen_size().0,
                paging.cursor,
                paging.exhausted,
            ));
            surface.enter_modal(ModalKind::Transcript);
            requester.schedule_immediate();
            return;
        }
        let pane_key = crate::tui_panes::PaneKey::lookup(&session.proj.settings, key);
        if (pane_key.is_some() || session.panes.confirming_revert())
            && session.pending_plan.is_none()
            && session.pending_question.is_none()
        {
            let cwd = host
                .active_directory()
                .map(std::path::PathBuf::from)
                .unwrap_or_default();
            if let Some(action) = session.panes.handle_key(key, &cwd, pane_key) {
                show_pane_action(action, session, transcript, surface, requester);
                requester.schedule_immediate();
                return;
            }
        }
        if crate::tui_projects::key_matches(&session.proj.settings.key_for("expand_output"), key)
            && key.kind == KeyEventKind::Press
            && session.pending_plan.is_none()
            && session.pending_question.is_none()
        {
            // The latest cell first; each further press walks back to the next older tool cell.
            let shown = match session.expandable.take() {
                Some(lines) if !lines.is_empty() => {
                    session.expand_cursor =
                        Some(session.expandable_serial.unwrap_or(session.tool_serial + 1));
                    Some(lines)
                }
                _ => {
                    let below = session.expand_cursor.unwrap_or(session.tool_serial + 1);
                    session
                        .tool_history
                        .iter()
                        .rev()
                        .find(|(serial, _)| *serial < below)
                        .map(|(serial, lines)| {
                            session.expand_cursor = Some(*serial);
                            lines.clone()
                        })
                }
            };
            match shown {
                Some(lines) if !lines.is_empty() => {
                    transcript.push_expansion_cell(
                        Box::new(rightkit_terminal_ui::render::cell::PlainCell::new(lines)),
                        &session.theme,
                    );
                    flush_history(transcript, surface, requester);
                }
                _ => {
                    session.notice(transcript, "Nothing to expand.");
                    flush_history(transcript, surface, requester);
                }
            }
            requester.schedule_immediate();
            return;
        }
        if crate::tui_projects::key_matches(&session.proj.settings.key_for("collapse_turns"), key)
            && key.kind == KeyEventKind::Press
            && session.pending_plan.is_none()
            && session.pending_question.is_none()
            && surface.mode() == ScreenMode::Inline
        {
            // Fold or unfold: the screen is cleared and the settled chat repainted without (or with) the
            // tool outputs expanded through Ctrl+O. The chat itself is untouched.
            session.fold_turns = !session.fold_turns;
            session.reprint_request = true;
            session.notice(
                transcript,
                if session.fold_turns {
                    "Tool output of finished turns folded. Alt+C unfolds it."
                } else {
                    "Tool output of finished turns unfolded."
                },
            );
            flush_history(transcript, surface, requester);
            requester.schedule_immediate();
            return;
        }
        // F2 is the settings screen, the same one `/config` opens.
        if key.code == KeyCode::F(2) && key.kind == KeyEventKind::Press {
            host.execute_command("/config", "").await;
            requester.schedule_immediate();
            return;
        }
        if is_ctrl_c(key) && turn.is_some() {
            if let Err(error) = cancel_active_turn(host, turn).await {
                session.notice(transcript, error);
                flush_history(transcript, surface, requester);
                return;
            }
            composer.set_streaming(false);
            composer.note_ctrl_c_turn_cancel();
            session.working_started = None;
            session.working_signal = None;
            session.clear_interaction();
            session.approval_input_safe = true;
            // Ctrl-C stops; it never starts work. The queued messages stay
            // queued and visible ("held"), and go out after the next turn
            // ends, whatever its exit code. A second press reaches the idle
            // composer (`Composer::handle_ctrl_c`): it keeps the draft and only
            // arms the quit, so a third press within 500 ms quits. It never
            // sends the queue.
            match interjections.len() {
                0 => session.notice(transcript, "Turn cancelled (Ctrl-C)."),
                queued => session.notice(
                    transcript,
                    format!("Turn cancelled (Ctrl-C). {queued} queued message(s) kept, not sent."),
                ),
            }
            flush_history(transcript, surface, requester);
            return;
        }

        // Esc on an idle composer dismisses a failure held on the working row.
        if key.code == KeyCode::Esc
            && key.kind == KeyEventKind::Press
            && turn.is_none()
            && session.failed_hold.is_some()
            && composer.is_empty()
        {
            session.failed_hold = None;
            requester.schedule_immediate();
            return;
        }

        // Interaction gates own every key, including keys that arrive before
        // the input quarantine has completed. No answers reach the composer.
        if session.pending_plan.is_some() || session.pending_question.is_some() {
            if !session.approval_input_safe || key.kind != KeyEventKind::Press {
                return;
            }
            if key.code == KeyCode::Esc
                && (session.pending_plan.is_some() || session.pending_question.is_none())
            {
                match cancel_active_turn(host, turn).await {
                    Ok(()) => {
                        composer.set_streaming(false);
                        session.working_started = None;
                        session.working_signal = None;
                        session.clear_interaction();
                        session.notice(transcript, "Turn cancelled (Esc).");
                    }
                    Err(error) => session.notice(transcript, error),
                }
            } else if key.code == KeyCode::Esc {
                // Esc on a question declines that one question (R40): the
                // model is told it was declined, answers already given are
                // kept, the next question is asked and the turn keeps going
                // (Ctrl-C still cancels). Esc on the retry card, where every
                // question is already answered, declines the whole call.
                let mut submit: Option<(String, serde_json::Value)> = None;
                if let Some(pending) = session.pending_question.as_mut() {
                    if pending.current < pending.prompts.len() {
                        pending.answers.insert(
                            pending.current.to_string(),
                            serde_json::json!({ "__declined": true }),
                        );
                        pending.current += 1;
                        pending.answer_text.clear();
                        pending.selected = 0;
                        pending.toggled.clear();
                        session.notice(transcript, "Question declined.");
                    } else {
                        pending.answers.clear();
                        pending.answers.insert("__declined".into(), true.into());
                    }
                }
                if let Some(pending) = session.pending_question.as_ref() {
                    if pending.current >= pending.prompts.len() {
                        submit = Some((
                            pending.question_id.clone(),
                            serde_json::Value::Object(pending.answers.clone()),
                        ));
                    }
                }
                if let Some((question_id, answers)) = submit {
                    match host.answer_question(&question_id, answers).await {
                        Ok(()) => session.record(
                            transcript,
                            DaemonEvent::UserQuestionAnswered { question_id },
                        ),
                        Err(error) => session.notice(transcript, error),
                    }
                }
            } else if let Some(pending) = session.pending_plan.as_mut() {
                match key.code {
                    KeyCode::Char('y' | 'Y') => {
                        pending.decision = Some(true);
                        pending.clear_context = false;
                    }
                    KeyCode::Char('c' | 'C') => {
                        pending.decision = Some(true);
                        pending.clear_context = true;
                    }
                    KeyCode::Char('n' | 'N') => {
                        pending.decision = Some(false);
                        pending.clear_context = false;
                    }
                    KeyCode::Enter => {
                        if let Some(approved) = pending.decision {
                            let plan_id = pending.plan_id.clone();
                            let clear_context = pending.clear_context;
                            match host
                                .resolve_plan_with_context(&plan_id, approved, clear_context)
                                .await
                            {
                                Ok(()) => session.record(
                                    transcript,
                                    DaemonEvent::PlanResolved { plan_id, approved },
                                ),
                                Err(error) => session.notice(transcript, error),
                            }
                        }
                    }
                    _ => {}
                }
            } else if let Some(pending) = session.pending_question.as_mut() {
                let current_prompt = pending.prompts.get(pending.current).cloned();
                let options_len = current_prompt.as_ref().map_or(0, |p| p.options.len());
                let multi = current_prompt.as_ref().is_some_and(|p| p.multi_select);
                let plain = !key
                    .modifiers
                    .intersects(KeyModifiers::CONTROL | KeyModifiers::ALT);
                let mut commit: Option<serde_json::Value> = None;
                let mut try_submit = false;
                match key.code {
                    KeyCode::Up => pending.selected = pending.selected.saturating_sub(1),
                    KeyCode::Down => pending.selected = (pending.selected + 1).min(options_len),
                    KeyCode::Char(' ')
                        if plain
                            && multi
                            && pending.answer_text.is_empty()
                            && pending.selected < options_len =>
                    {
                        let index = pending.selected;
                        if let Some(at) = pending.toggled.iter().position(|i| *i == index) {
                            pending.toggled.remove(at);
                        } else {
                            pending.toggled.push(index);
                        }
                    }
                    KeyCode::Char(digit @ '1'..='9')
                        if plain
                            && pending.answer_text.is_empty()
                            && (digit as usize - '0' as usize) <= options_len =>
                    {
                        let index = digit as usize - '0' as usize - 1;
                        if multi {
                            pending.selected = index;
                            if let Some(at) = pending.toggled.iter().position(|i| *i == index) {
                                pending.toggled.remove(at);
                            } else {
                                pending.toggled.push(index);
                            }
                        } else if let Some(prompt) = &current_prompt {
                            commit = Some(serde_json::Value::String(prompt.options[index].clone()));
                        }
                    }
                    KeyCode::Char(character) if plain && pending.answer_text.len() < 8192 => {
                        pending.answer_text.push(character);
                        pending.selected = options_len;
                    }
                    KeyCode::Backspace => {
                        pending.answer_text.pop();
                    }
                    KeyCode::Enter => {
                        let text = pending.answer_text.trim().to_string();
                        if let Some(prompt) = &current_prompt {
                            if !text.is_empty() {
                                let indices: Option<Vec<usize>> = text
                                    .split(',')
                                    .map(|part| {
                                        part.trim().parse::<usize>().ok().filter(|index| {
                                            *index > 0 && *index <= prompt.options.len()
                                        })
                                    })
                                    .collect();
                                commit = Some(match indices {
                                    Some(indices) if prompt.multi_select => {
                                        let mut selected = Vec::new();
                                        for index in indices {
                                            let value = serde_json::Value::String(
                                                prompt.options[index - 1].clone(),
                                            );
                                            if !selected.contains(&value) {
                                                selected.push(value);
                                            }
                                        }
                                        serde_json::Value::Array(selected)
                                    }
                                    Some(indices) if indices.len() == 1 => {
                                        serde_json::Value::String(
                                            prompt.options[indices[0] - 1].clone(),
                                        )
                                    }
                                    _ => serde_json::Value::String(text),
                                });
                            } else if multi {
                                let mut picked = pending.toggled.clone();
                                if picked.is_empty() && pending.selected < options_len {
                                    picked.push(pending.selected);
                                }
                                picked.sort_unstable();
                                if !picked.is_empty() {
                                    commit = Some(serde_json::Value::Array(
                                        picked
                                            .into_iter()
                                            .map(|i| {
                                                serde_json::Value::String(prompt.options[i].clone())
                                            })
                                            .collect(),
                                    ));
                                }
                            } else if pending.selected < options_len {
                                commit = Some(serde_json::Value::String(
                                    prompt.options[pending.selected].clone(),
                                ));
                            }
                        } else {
                            // Every prompt answered but the submission failed: retry.
                            try_submit = true;
                        }
                    }
                    _ => {}
                }
                if let Some(answer) = commit {
                    if current_prompt.is_some() {
                        pending.answers.insert(pending.current.to_string(), answer);
                        pending.current += 1;
                        pending.answer_text.clear();
                        pending.selected = 0;
                        pending.toggled.clear();
                        try_submit = true;
                    }
                }
                if try_submit && pending.current >= pending.prompts.len() {
                    let question_id = pending.question_id.clone();
                    let answers = serde_json::Value::Object(pending.answers.clone());
                    match host.answer_question(&question_id, answers).await {
                        Ok(()) => session.record(
                            transcript,
                            DaemonEvent::UserQuestionAnswered { question_id },
                        ),
                        Err(error) => session.notice(transcript, error),
                    }
                }
            }
            requester.schedule_immediate();
            flush_history(transcript, surface, requester);
            return;
        }

        // Stage-3 approval modal: while a request is on screen AND the
        // surface is inline (the overlay only draws there), it owns EVERY
        // key — nothing leaks to the composer, and the overlay's own
        // arming gate swallows input that arrived before its first draw
        // (the quarantine drain empties the pre-modal buffer; this gate
        // covers whatever races in after it). On the alternate screen a
        // nav picker owns the keys and requests stay pending — safe.
        // Ctrl-Y/Ctrl-N are translated to the overlay's option digits so
        // the documented bindings stay live without bypassing that gate.
        if surface.mode() == ScreenMode::Inline
            && session.approval_overlay.current_request().is_some()
        {
            if !session.approval_input_safe {
                return;
            }
            let forwarded = session
                .approval_overlay
                .current_request()
                .map(|request| approval_overlay_key(key, request, &session.proj.settings))
                .unwrap_or(TuiEvent::Key(*key));
            let outcome = session.approval_overlay.handle(&forwarded);
            let mut rejected_any = false;
            for intent in session.approval_overlay.drain_intents() {
                match intent {
                    ApprovalIntent::Resolve {
                        session_id,
                        request_id,
                        decision,
                    } => {
                        let review_decision = match decision {
                            ApprovalDecision::Approved => {
                                rightkit_agent_engine_protocol::ReviewDecision::Approved
                            }
                            ApprovalDecision::ApprovedForSession => {
                                rightkit_agent_engine_protocol::ReviewDecision::ApprovedForSession
                            }
                            ApprovalDecision::ApprovedForPrefix => {
                                let entry = session.approval_allow_rules.remove(&request_id);
                                let outcome = install_allow_rule(host, entry, &session_id).await;
                                if outcome.is_ok() {
                                    session.always_grants.insert(request_id.clone());
                                }
                                if let Err(error) = outcome {
                                    session.notice(
                                        transcript,
                                        format!("Always-allow rule not installed ({error}); allowed once."),
                                    );
                                }
                                rightkit_agent_engine_protocol::ReviewDecision::Approved
                            }
                            ApprovalDecision::Denied | ApprovalDecision::Redirect => {
                                rightkit_agent_engine_protocol::ReviewDecision::Abort
                            }
                        };
                        let approved = review_decision.is_approved();
                        let for_session = review_decision
                            == rightkit_agent_engine_protocol::ReviewDecision::ApprovedForSession;
                        if for_session {
                            session.session_grants.insert(request_id.clone());
                        }
                        match host
                            .resolve_approval(&session_id, &request_id, review_decision.clone())
                            .await
                        {
                            Ok(()) => {
                                session.pending_approvals.retain(|(owner, id)| {
                                    !(owner == &session_id && id == &request_id)
                                });
                                session.record(
                                    transcript,
                                    DaemonEvent::ApprovalResolved {
                                        request_id,
                                        approved,
                                    },
                                );
                            }
                            Err(error) => {
                                session.session_grants.remove(&request_id);
                                session.always_grants.remove(&request_id);
                                session.notice(transcript, error)
                            }
                        }
                    }
                    // Esc: reject the request (denied through the same
                    // authority as option 2) and stop the turn that raised
                    // it. Queued messages stay queued; the composer gets
                    // focus with a "tell the model" placeholder.
                    ApprovalIntent::Rejected {
                        session_id,
                        request_id,
                    } => {
                        session.approval_allow_rules.remove(&request_id);
                        match host
                            .resolve_approval(
                                &session_id,
                                &request_id,
                                rightkit_agent_engine_protocol::ReviewDecision::Abort,
                            )
                            .await
                        {
                            Ok(()) => {
                                session.pending_approvals.retain(|(owner, id)| {
                                    !(owner == &session_id && id == &request_id)
                                });
                                session.record(
                                    transcript,
                                    DaemonEvent::ApprovalResolved {
                                        request_id,
                                        approved: false,
                                    },
                                );
                            }
                            Err(error) => session.notice(transcript, error),
                        }
                        rejected_any = true;
                    }
                }
            }
            if rejected_any {
                if let Err(error) = cancel_active_turn(host, turn).await {
                    session.notice(transcript, error);
                }
                composer.set_streaming(false);
                session.working_started = None;
                session.working_signal = None;
                session.approval_input_safe = true;
                let model = footer_model(host, session);
                composer.set_placeholder_override(Some(reject_placeholder(&model)));
                // One stop notice: the rejection itself is already on the
                // ledger as `✗ rejected …`, and the runtime's own
                // `Turn interrupted` for this stop is suppressed.
                session.swallow_interrupt_notice = true;
                session.notice(transcript, "Turn stopped · request rejected");
            }
            match outcome {
                Outcome::Redraw => requester.schedule_immediate(),
                Outcome::Consumed => requester.schedule_frame(),
                Outcome::Ignored => {}
            }
            flush_history(transcript, surface, requester);
            return;
        }
    }

    // Route picker (`/model`, `/effort`): while open AND the surface shows the chat (inline, or
    // the fullscreen chat view, which renders like inline on the alternate screen) it owns key
    // input — under a nav modal on the alternate screen the nav picker already holds the keys.
    // Route selections are applied through the host's route authority — the picker never writes
    // route state itself.
    if surface.mode() == ScreenMode::Inline || surface.modal() == Some(ModalKind::Fullscreen) {
        if session.active_agent.is_some()
            && matches!(event, TuiEvent::Key(key) if key.kind == KeyEventKind::Press && key.code == KeyCode::Esc)
        {
            let from = view_key(session, viewed_agent.as_ref());
            *viewed_agent = None;
            session.active_agent = None;
            let to = view_key(session, viewed_agent.as_ref());
            switch_view(composer, &from, &to);
            session.notice(transcript, "Returned to parent chat.");
            requester.schedule_immediate();
            return;
        }
        if let TuiEvent::Key(key) = event {
            let chat_shortcuts = session.rewind.is_none()
                && session.repository_picker.is_none()
                && session.providers_picker.is_none()
                && session.model_picker.is_none();
            if chat_shortcuts
                && !session.subagents_focused
                && key.kind == KeyEventKind::Press
                && (crate::tui_projects::key_matches(
                    &session.proj.settings.key_for("copy_select"),
                    key,
                ) || (key.modifiers == KeyModifiers::NONE
                    && key.code == KeyCode::Up
                    && session.selected_copy_message.is_some()))
                && composer.is_empty()
            {
                // CG-A05: plain Up belongs to prompt history. Ctrl+Up enters
                // assistant-copy selection; plain arrows then navigate it.
                let count = transcript.assistant_markdown_count();
                if count > 0 {
                    let newest = count - 1;
                    session.selected_copy_message = Some(
                        session
                            .selected_copy_message
                            .map_or(newest, |selected| selected.saturating_sub(1)),
                    );
                    let selected = session.selected_copy_message.unwrap_or(newest);
                    session.notice(
                        transcript,
                        format!("Assistant message {} selected · ↑ older · ↓ newer · c copy · b code blocks · Esc clear", selected + 1),
                    );
                    requester.schedule_immediate();
                    return;
                }
            }
            if chat_shortcuts
                && !session.subagents_focused
                && key.kind == KeyEventKind::Press
                && key.modifiers == KeyModifiers::NONE
                && composer.is_empty()
                && key.code == KeyCode::Down
                && session.selected_copy_message.is_some()
            {
                let selected = session.selected_copy_message.expect("checked above");
                let newest = transcript.assistant_markdown_count().saturating_sub(1);
                if selected >= newest {
                    session.selected_copy_message = None;
                    session.notice(transcript, "Assistant message selection cleared.");
                } else {
                    let selected = selected + 1;
                    session.selected_copy_message = Some(selected);
                    session.notice(
                        transcript,
                        format!("Assistant message {} selected · ↑ older · ↓ newer · c copy · b code blocks · Esc clear", selected + 1),
                    );
                }
                requester.schedule_immediate();
                return;
            }
            if chat_shortcuts
                && !session.subagents_focused
                && key.kind == KeyEventKind::Press
                && key.code == KeyCode::Esc
                && session.selected_copy_message.take().is_some()
            {
                session.notice(transcript, "Assistant message selection cleared.");
                requester.schedule_immediate();
                return;
            }
            if chat_shortcuts
                && !session.subagents_focused
                && key.kind == KeyEventKind::Press
                && key.code == KeyCode::Char('c')
                && key.modifiers == KeyModifiers::NONE
                && composer.is_empty()
                // Only with a message selected: a bare `c` in an empty
                // composer is otherwise the first letter of a new message.
                && session.selected_copy_message.is_some()
            {
                if let Some(markdown) = session
                    .selected_copy_message
                    .and_then(|index| transcript.assistant_markdown_at(index))
                {
                    let copied = markdown.to_string();
                    session.notice(transcript, clipboard_copy_notice(&copied));
                    requester.schedule_immediate();
                    return;
                }
            }
            if chat_shortcuts
                && !session.subagents_focused
                && key.kind == KeyEventKind::Press
                && key.code == KeyCode::Char('b')
                && key.modifiers == KeyModifiers::NONE
                && composer.is_empty()
                // Like `c`: only with a message selected, so a bare `b` still types.
                && session.selected_copy_message.is_some()
            {
                // The code-block picker had only a mouse entry on a hint row that is no longer drawn.
                if let Some(markdown) = session
                    .selected_copy_message
                    .and_then(|index| transcript.assistant_markdown_at(index))
                {
                    let markdown = markdown.to_string();
                    let blocks = Transcript::code_blocks_of(&markdown);
                    if blocks.is_empty() {
                        session.notice(transcript, "No code blocks in this message.");
                    } else {
                        let listing = blocks
                            .iter()
                            .enumerate()
                            .take(9)
                            .map(|(index, (language, _))| {
                                format!("{} {}", index + 1, language.as_deref().unwrap_or("text"))
                            })
                            .collect::<Vec<_>>()
                            .join(", ");
                        session.copy_picker = Some(CopyPickerState {
                            markdown,
                            code_blocks: blocks,
                            writing_block: false,
                        });
                        session.notice(
                            transcript,
                            format!("Code blocks: {listing} · number copies · w then number writes a file · f whole message · Esc cancel"),
                        );
                    }
                    requester.schedule_immediate();
                    return;
                }
            }
            if chat_shortcuts
                && !session.subagents_focused
                && key.kind == KeyEventKind::Press
                && (key.code == KeyCode::Left
                    || crate::tui_projects::key_matches(
                        &session.proj.settings.key_for("transcript"),
                        key,
                    ))
                && composer.is_empty()
                && !session.subagents.is_empty()
            {
                session.subagents_focused = true;
                session.subagents.handle(&TuiEvent::Focus(true));
                let session_id = host
                    .current_session()
                    .unwrap_or_else(|| session.active_session.clone());
                session
                    .subagents
                    .set_running(host.running_work(&session_id).await);
                requester.schedule_immediate();
                return;
            }
        }
        if session.subagents_focused {
            let outcome = session.subagents.handle(event);
            for intent in session.subagents.drain_intents() {
                match intent {
                    LiveSubagentsIntent::Open(id) => {
                        let from = view_key(session, viewed_agent.as_ref());
                        *viewed_agent = Some(id.clone());
                        session.active_agent = Some(id.clone());
                        let to = view_key(session, viewed_agent.as_ref());
                        switch_view(composer, &from, &to);
                        session.subagents_focused = false;
                        session.subagents.handle(&TuiEvent::Focus(false));
                        session.notice(
                            transcript,
                            format!("Chatting with child agent {id}. Esc returns to parent."),
                        );
                        // Match /agents: fetch existing history and seed the
                        // polling cursor before consuming only fresh events.
                        if let Some(excerpt) = host.fetch_agent_transcript(&id).await {
                            session.notice(transcript, excerpt);
                        }
                        flush_history(transcript, surface, requester);
                        requester.schedule_immediate();
                    }
                    LiveSubagentsIntent::ReturnToParent => {
                        let from = view_key(session, viewed_agent.as_ref());
                        *viewed_agent = None;
                        session.active_agent = None;
                        let to = view_key(session, viewed_agent.as_ref());
                        switch_view(composer, &from, &to);
                        session.subagents_focused = false;
                        session.subagents.handle(&TuiEvent::Focus(false));
                    }
                    LiveSubagentsIntent::StopAgent(id) => {
                        session.notice(
                            transcript,
                            format!("Stopping agent {id} requires confirmation."),
                        );
                    }
                    LiveSubagentsIntent::ConfirmStopAgent(id) => {
                        match host.stop_remote_subtree(std::slice::from_ref(&id)).await {
                            Ok(count) => session.notice(
                                transcript,
                                format!("Stopped {count} agent(s) in subtree {}.", id.0),
                            ),
                            Err(error) => session.notice(transcript, error),
                        }
                        host.refresh_nav(nav, turn.is_some()).await;
                    }
                    LiveSubagentsIntent::ShowShellOutput(id) => {
                        match host.running_output(&id).await {
                            Ok(output) => session.notice(transcript, output),
                            Err(error) => session.notice(transcript, error),
                        }
                    }
                    LiveSubagentsIntent::AttachShell(id) => {
                        session.subagents_focused = false;
                        session.subagents.handle(&TuiEvent::Focus(false));
                        run_pty_command(
                            host,
                            rightkit_terminal_ui::pty_attach::PtyCommand::Attach(id),
                            composer,
                            session,
                            transcript,
                            surface,
                            requester,
                        )
                        .await;
                    }
                    LiveSubagentsIntent::StopShell(id) => {
                        let session_id = host
                            .current_session()
                            .unwrap_or_else(|| session.active_session.clone());
                        match host.stop_running_work(&session_id, "shell", &id).await {
                            Ok(_) => {}
                            Err(error) => session.notice(transcript, error),
                        }
                        session
                            .subagents
                            .set_running(host.running_work(&session_id).await);
                    }
                    LiveSubagentsIntent::StopTask(id) => {
                        let session_id = host
                            .current_session()
                            .unwrap_or_else(|| session.active_session.clone());
                        match host.stop_running_work(&session_id, "task", &id).await {
                            Ok(_) => {}
                            Err(error) => session.notice(transcript, error),
                        }
                        session
                            .subagents
                            .set_running(host.running_work(&session_id).await);
                    }
                }
            }
            if session.subagents_focused && !matches!(outcome, Outcome::Ignored) {
                requester.schedule_immediate();
            }
            if session.subagents_focused || matches!(event, TuiEvent::Key(_)) {
                return;
            }
        }
        if session.proj.picker.is_some() {
            if handle_action_picker(
                host,
                event,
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
                turn.is_some(),
                requester,
            )
            .await
            {
                flush_history(transcript, surface, requester);
                return;
            }
        } else if try_open_overlay_chord(host, event, session, transcript, requester).await {
            return;
        }
        if session.rewind.is_some() {
            rewind::handle_key(host, event, composer, session, transcript, requester).await;
            return;
        }
        if let Some(picker) = session.repository_picker.as_mut() {
            let outcome = picker.handle(event);
            let selected = picker
                .drain_actions()
                .into_iter()
                .find_map(|action| match action {
                    rightkit_terminal_ui::nav::PickerAction::Accepted { index, .. } => picker
                        .filtered_idx(index)
                        .and_then(|index| session.repository_choices.get(index))
                        .cloned(),
                    _ => None,
                });
            if picker.is_done() {
                session.repository_picker = None;
            }
            if let Some(root) = selected {
                match host.select_repository(&root).await {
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
                            format!("Opened project {root} · new chat."),
                        )
                        .await;
                    }
                    Err(error) => session.notice(transcript, error),
                }
            }
            if outcome.is_terminal() {
                requester.schedule_immediate();
                return;
            }
        }
        if let Some(picker) = session.providers_picker.as_mut() {
            // `/providers`: checkbox toggles persist through the host's
            // visibility authority as they happen — there is no commit
            // step, closing never commits more.
            let outcome = picker.handle(event);
            let intents = picker.drain_intents();
            let done = picker.is_done();
            if done {
                session.providers_picker = None;
                if std::mem::take(&mut session.proj.first_run) {
                    let rows = host.model_rows().await;
                    if rows.iter().any(|row| row.2) {
                        session.proj.picker = Some(crate::tui_projects::build_default_model(
                            &rows,
                            Some("Keep one as the default."),
                        ));
                        requester.schedule_immediate();
                    }
                }
            }
            for intent in intents {
                match intent {
                    NavIntent::ToggleModelVisibility {
                        provider,
                        model,
                        hidden,
                    } => {
                        if let Err(error) =
                            host.set_model_visibility(&provider, &model, hidden).await
                        {
                            session.notice(transcript, error);
                        }
                    }
                    NavIntent::AddProvider => {
                        session.providers_picker = None;
                        session.proj.picker = Some(crate::tui_projects::build_prompt(
                            "Name",
                            "A short name for this provider (letters, digits, - and _)",
                            crate::tui_projects::PickAction::ServerName,
                        ));
                        requester.schedule_immediate();
                    }
                    NavIntent::ProviderAction {
                        provider,
                        action,
                        secret,
                    } => {
                        let message = match host.provider_action(&provider, action, secret).await {
                            Ok(message) => message,
                            Err(error) => error,
                        };
                        // Fresh status (key set, signed in, ...) back into
                        // the open screen, with the result line.
                        let fresh: Vec<_> = host
                            .provider_catalog()
                            .await
                            .into_iter()
                            .filter(|p| {
                                crate::main_runtime::provider_setup::screen_provider(&p.id)
                                    .is_some()
                            })
                            .collect();
                        if let Some(picker) = session.providers_picker.as_mut() {
                            picker.update_providers(fresh, Some(message));
                        }
                    }
                    _ => {}
                }
            }
            match outcome {
                Outcome::Redraw => requester.schedule_immediate(),
                Outcome::Consumed => requester.schedule_frame(),
                Outcome::Ignored => {}
            }
            if !matches!(outcome, Outcome::Ignored) {
                flush_history(transcript, surface, requester);
                return;
            }
        }
        if let Some(picker) = session.model_picker.as_mut() {
            let outcome = picker.handle(event);
            let intents = picker.drain_intents();
            let done = picker.is_done();
            if done {
                session.model_picker = None;
            }
            let selected_model = intents.iter().find_map(|intent| match intent {
                NavIntent::SelectModel(model) => Some(model.as_str()),
                _ => None,
            });
            let selected_effort = intents.iter().find_map(|intent| match intent {
                NavIntent::SelectEffort(effort) => Some(effort.as_str()),
                _ => None,
            });
            if let Some(model) = selected_model {
                match host.select_route(model, selected_effort).await {
                    Ok(()) => session.notice(transcript, format!("Route selected: {model}.")),
                    Err(error) => session.notice(transcript, error),
                }
            } else {
                for intent in intents {
                    apply_route_intent(host, session, transcript, intent).await;
                }
            }
            match outcome {
                Outcome::Redraw => requester.schedule_immediate(),
                Outcome::Consumed => requester.schedule_frame(),
                Outcome::Ignored => {}
            }
            if !matches!(outcome, Outcome::Ignored) {
                flush_history(transcript, surface, requester);
                return;
            }
        }
    }

    // Keymap actions that turn into a composer submission (B-cxkeys, B-cxdials): `?` opens the command
    // list, Alt+<digit> sends a quick slot, `side` starts a side question, `raw` switches the layout,
    // and Ctrl+Insert copies the newest (or the selected) assistant message.
    let mut synthesized_enter: Option<TuiEvent> = None;
    if let TuiEvent::Key(key) = event {
        if key.kind == KeyEventKind::Press
            && session.pending_plan.is_none()
            && session.pending_question.is_none()
            && session.pending_credential.is_none()
            && session.pending_trust.is_none()
        {
            if crate::tui_projects::key_matches(&session.proj.settings.key_for("raw"), key) {
                session.raw_toggle = true;
                requester.schedule_immediate();
                return;
            }
            if composer.is_empty() && session.selected_copy_message.is_none() {
                let settings = &session.proj.settings;
                let slot_text = match (key.modifiers, key.code) {
                    (KeyModifiers::ALT, KeyCode::Char(digit @ '1'..='9')) => {
                        settings.quick_slot(digit).map(str::to_string)
                    }
                    _ => None,
                };
                if let Some(text) = slot_text {
                    composer.set_text(&text);
                    synthesized_enter = Some(TuiEvent::Key(KeyEvent::new(
                        KeyCode::Enter,
                        KeyModifiers::NONE,
                    )));
                } else if crate::tui_projects::key_matches(&settings.key_for("help"), key) {
                    composer.set_text("/help");
                    synthesized_enter = Some(TuiEvent::Key(KeyEvent::new(
                        KeyCode::Enter,
                        KeyModifiers::NONE,
                    )));
                } else if crate::tui_projects::key_matches(&settings.key_for("side"), key) {
                    composer.set_text("/side ");
                    requester.schedule_immediate();
                    return;
                }
            }
            if composer.is_empty()
                && key.code == KeyCode::Insert
                && key.modifiers == KeyModifiers::CONTROL
            {
                let markdown = session
                    .selected_copy_message
                    .and_then(|index| transcript.assistant_markdown_at(index))
                    .or_else(|| transcript.latest_assistant_markdown())
                    .map(str::to_string);
                match markdown {
                    Some(text) => session.notice(transcript, clipboard_copy_notice(&text)),
                    None => session.notice(transcript, "No assistant message to copy yet."),
                }
                flush_history(transcript, surface, requester);
                requester.schedule_immediate();
                return;
            }
        }
    }
    let enter_event;
    let event = match synthesized_enter {
        Some(synthetic) => {
            enter_event = synthetic;
            &enter_event
        }
        None => event,
    };

    // #227: a Ctrl+V / empty paste with an image on the clipboard inserts an
    // `[Image #N]` placeholder; `ComposerIntent::Push` expands it back to the
    // `@path` mention the submit path turns into an image block.
    let image_paste;
    let event = if crate::tui_image_input::is_image_paste_gesture(event) {
        match crate::tui_image_input::capture_clipboard_image() {
            Some(path) => {
                let pasted_in = host.current_session();
                image_paste = TuiEvent::Paste(crate::tui_image_input::placeholder_for(
                    &path,
                    pasted_in.as_deref(),
                ));
                &image_paste
            }
            None => event,
        }
    } else {
        event
    };

    let outcome = {
        let mut components: [&mut dyn Component; 2] = [nav, composer];
        dispatch(&mut components, event)
    };

    match outcome {
        Outcome::Redraw => requester.schedule_immediate(),
        Outcome::Consumed => requester.schedule_frame(),
        Outcome::Ignored => {}
    }

    // S:I10 — the composer re-syncs its own popup after every key; the host
    // re-syncs here too so an edit that arrives by any other path (a paste,
    // a host-driven `set_text`) cannot leave the popup stale.
    composer.sync_completion();

    for nav_intent in nav.drain_intents() {
        match nav_intent {
            NavIntent::OpenSessions => {
                host.refresh_nav(nav, turn.is_some()).await;
                surface.enter_modal(ModalKind::SessionPicker);
                nav.open_sessions();
                // `open_sessions` re-emits the very intent being handled here;
                // drop the echo so it cannot loop back through this arm on the
                // next event.
                nav.drain_intents();
            }
            NavIntent::OpenAgents => {
                host.refresh_nav(nav, turn.is_some()).await;
                surface.enter_modal(ModalKind::AgentPicker);
                nav.open_agents();
                nav.drain_intents();
            }
            NavIntent::Ascend => {
                if surface.mode() == ScreenMode::Alternate {
                    surface.leave_modal();
                }
                // S:I7 — leaving the agent view is a view switch: stash the
                // composer text for the view being left, restore the one for
                // the view being returned to (a no-op when nothing was
                // descended into, i.e. a picker simply closing).
                let from = view_key(session, viewed_agent.as_ref());
                // P1-5: leaving the agent view stops its live transcript
                // polling; the view itself stays in scrollback history.
                *viewed_agent = None;
                let to = view_key(session, viewed_agent.as_ref());
                switch_view(composer, &from, &to);
            }
            NavIntent::Descend(id) => {
                if id.0 == LOCAL_AGENT_ID {
                    // The local root's turns stream into this very view, so
                    // there is nothing remote to poll — but the breadcrumb
                    // still names it and the notice still fires.
                    *viewed_agent = None;
                    session.notice(
                        transcript,
                        "Already viewing this session's root agent -- it has no subagents.",
                    );
                } else {
                    // P1-5: a daemon-backed host fetches the remote agent's
                    // transcript for read-only viewing AND seeds the per-agent
                    // cursor that the maintenance tick polls from; navigation
                    // never takes execution ownership of the agent (AJ).
                    match host.fetch_agent_transcript(&id).await {
                        Some(excerpt) => {
                            // S:I7 — same switch on the way in.
                            let from = view_key(session, viewed_agent.as_ref());
                            *viewed_agent = Some(id.clone());
                            let to = view_key(session, viewed_agent.as_ref());
                            switch_view(composer, &from, &to);
                            session.notice(transcript, format!("Viewing agent {id} (read-only):"));
                            session.show_agent_text(transcript, excerpt);
                        }
                        None => {
                            session.notice(
                                transcript,
                                format!(
                                    "Cannot view agent {id}: no daemon feed is connected, so only this session's local agent tree exists."
                                ),
                            );
                        }
                    }
                }
            }
            NavIntent::SwitchSession(id) => {
                switch_to_session(
                    host,
                    id,
                    TuiView {
                        composer: &mut *composer,
                        nav: &mut *nav,
                        session: &mut *session,
                        transcript: &mut *transcript,
                        viewed_agent: &mut *viewed_agent,
                        paging: &mut *paging,
                    },
                    surface,
                    turn.is_some(),
                )
                .await;
            }
            NavIntent::Stop(id) => {
                // Scoped stop: the only agent whose lifecycle this host owns is
                // the local root. Settle its engine before discarding its
                // presentation handle. Any other id resolves to its subtree scope
                // (via the nav model) and each id in that scope is interrupted
                // through the daemon — recursion is the daemon's, but the scope
                // must be the subtree, never "everything".
                if id.0 == LOCAL_AGENT_ID {
                    if turn.is_some() {
                        if let Err(error) = cancel_active_turn(host, turn).await {
                            session.notice(transcript, error);
                            continue;
                        }
                        composer.set_streaming(false);
                        session.working_started = None;
                        session.working_signal = None;
                        // Aborting skips the `wait_turn` branch, so queued
                        // interjections would silently never run; report them
                        // dropped, same as an explicit cancel.
                        let dropped = interjections
                            .drain()
                            .iter()
                            .filter(|d| matches!(d, Directive::Steer(_) | Directive::Reprompt(_)))
                            .count();
                        session.notice(transcript, if dropped == 0 {
                            "Stopped the running turn (scoped: this session's root agent only).".to_string()
                        } else if dropped == 1 {
                            "Stopped the running turn. 1 queued message was discarded.".to_string()
                        } else {
                            format!("Stopped the running turn. {dropped} queued messages were discarded.")
                        });
                    } else {
                        session.notice(
                            transcript,
                            "The root agent has no turn in flight; nothing to stop.",
                        );
                    }
                } else {
                    // Resolve the exact subtree scope from the loaded tree, so a
                    // stop of a sub-agent also interrupts its descendants
                    // (invariant AL: that subtree only, never parent/siblings).
                    let scope = nav.stop_scope(&id);
                    let scope_text = scope
                        .iter()
                        .map(|agent| agent.0.as_str())
                        .collect::<Vec<_>>()
                        .join(", ");
                    match host.stop_remote_subtree(&scope).await {
                        Ok(stopped) => {
                            session.notice(
                                transcript,
                                format!("Stopped {stopped} agent(s) (scope: {scope_text})."),
                            );
                        }
                        Err(reason) => {
                            session.notice(transcript, reason);
                        }
                    }
                }
            }
            // Route selections emitted by nav-owned surfaces land on the
            // same host authority the model picker uses.
            NavIntent::SelectModel(_) | NavIntent::SelectEffort(_) => {
                apply_route_intent(host, session, transcript, nav_intent).await;
            }
            // A visibility toggle routed here instead of through the
            // `/providers` picker's own drain — same host authority either
            // way.
            NavIntent::ToggleModelVisibility {
                provider,
                model,
                hidden,
            } => {
                if let Err(error) = host.set_model_visibility(&provider, &model, hidden).await {
                    session.notice(transcript, error);
                }
            }
            // `/providers` actions are drained by the picker's own handler
            // above; nav never emits one.
            NavIntent::ProviderAction { .. } | NavIntent::AddProvider => {}
            // Picker `*`: pin or unpin the row; the list is rebuilt so the star and the order show at once.
            NavIntent::TogglePinSession(id) => {
                crate::session_seen::toggle_pin(&id.0);
                host.refresh_nav(nav, turn.is_some()).await;
            }
            // Picker `r`: same title prompt the `m` -> Rename action opens.
            NavIntent::RenameSession(id) => {
                session.pending_rename = Some(id.0);
                nav.close_picker();
                composer.set_text("");
                composer.set_placeholder_override(Some(
                    "Type new session title and press Enter".into(),
                ));
                surface.leave_modal();
            }
            // Picker `d` + `y`: confirmation already happened in the picker.
            NavIntent::DeleteSession(id) => {
                if id.0 == session.active_session {
                    session.notice(
                        transcript,
                        "Cannot delete the active session from the picker; use /delete.",
                    );
                } else {
                    match host.session_action("delete", &id.0, None).await {
                        Ok(line) => session.notice(transcript, line),
                        Err(error) => session.notice(transcript, error),
                    }
                    host.refresh_nav(nav, turn.is_some()).await;
                }
            }
        }
    }

    for intent in composer.drain_intents() {
        match intent {
            ComposerIntent::Submit(text) => {
                let session_before = host.current_session();
                let text = crate::tui_image_input::expand_image_placeholders(
                    &text,
                    session_before.as_deref(),
                );
                if handle_submit(
                    host,
                    text,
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
                    TurnSlots {
                        pending_echoes: &mut *pending_echoes,
                        turn: &mut *turn,
                    },
                    requester,
                )
                .await
                {
                    *should_exit = true;
                }
                if let Some(id) = host
                    .current_session()
                    .filter(|id| Some(id.as_str()) != session_before.as_deref())
                {
                    let _ = id;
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
                        "Switched to selected workspace.".into(),
                    )
                    .await;
                }
            }
            ComposerIntent::CommandEffect(effect) => {
                // S:I5 — the six truthfully-distinct session effects. The
                // composer resolved the typed verb (name or alias) before it
                // got here; `quit`/`exit`/`q` are deliberately NOT in this
                // registry and still arrive as `ComposerIntent::Quit`.
                apply_command_effect(
                    host,
                    effect,
                    TuiView {
                        composer: &mut *composer,
                        nav: &mut *nav,
                        session: &mut *session,
                        transcript: &mut *transcript,
                        viewed_agent: &mut *viewed_agent,
                        paging: &mut *paging,
                    },
                    interjections,
                    turn,
                    requester,
                )
                .await;
            }
            ComposerIntent::Quit => *should_exit = true,
            ComposerIntent::CyclePermissionMode => {
                let next = host.permission_mode().next_in_cycle();
                host.set_permission_mode(next);
                // The footer shows the mode; the transcript note says when it
                // takes effect so a mid-turn Shift+Tab is not misread.
                if turn.is_some() {
                    session.notice(
                        transcript,
                        format!(
                            "Permission mode: {} (applies from the next turn).",
                            next.display_label()
                        ),
                    );
                }
            }
            ComposerIntent::CancelStreamingTurn => {
                if let Err(error) = cancel_active_turn(host, turn).await {
                    session.notice(transcript, error);
                    continue;
                }
                composer.set_streaming(false);
                session.working_started = None;
                session.working_signal = None;
                // Same rule as Ctrl-C: a cancel stops; it never starts work.
                // The queued messages stay queued and visible, and go out
                // after the next turn ends, whatever its exit code.
                match interjections.len() {
                    0 => session.notice(transcript, "Turn cancelled."),
                    queued => session.notice(
                        transcript,
                        format!("Turn cancelled. {queued} queued message(s) kept, not sent."),
                    ),
                }
                // The stop is ours: show it once, instead of also printing the
                // runtime's matching `Turn interrupted`.
                session.swallow_interrupt_notice = true;
            }
            ComposerIntent::Push(text) => {
                // `[Image #N]` placeholders become the `@path` mentions every
                // route below (submit, steer, queue) attaches from.
                let text = crate::tui_image_input::expand_image_placeholders(
                    &text,
                    host.current_session().as_deref(),
                );
                if turn.is_none() || text.trim_start().starts_with('/') {
                    let session_before = host.current_session();
                    if handle_submit(
                        host,
                        text,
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
                        TurnSlots {
                            pending_echoes: &mut *pending_echoes,
                            turn: &mut *turn,
                        },
                        requester,
                    )
                    .await
                    {
                        *should_exit = true;
                    }
                    if let Some(id) = host
                        .current_session()
                        .filter(|id| Some(id.as_str()) != session_before.as_deref())
                    {
                        let _ = id;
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
                            "Switched to selected workspace.".into(),
                        )
                        .await;
                    }
                } else {
                    let framed = InterjectionBuffer::frame_steer(&text);
                    match host.steer_turn(&framed).await {
                        Ok(()) => {
                            // A steer is injected into the running turn; the
                            // runtime records no durable `userMessageSubmitted`
                            // for it, so no echo is owed (a stale entry would
                            // block every later echo from being matched).
                            session.record(
                                transcript,
                                DaemonEvent::UserMessage { text: text.clone() },
                            );
                            session.notice(transcript, "Pushed into the running turn.");
                        }
                        Err(_) => {
                            // No steer seam: keep the message, as a queued one.
                            interjections.push(text, InterjectKind::Steer);
                            session
                                .notice(transcript, "Cannot push into this turn; queued instead.");
                        }
                    }
                }
            }
            ComposerIntent::EditLastQueued => {
                if let Some(text) = interjections.pop_last() {
                    composer.set_text(&text);
                }
            }
            ComposerIntent::RemoveLastQueued => {
                if interjections.pop_last().is_some() {
                    session.notice(transcript, "Removed the last queued message.");
                }
            }
            ComposerIntent::AbortRunningShell => {
                // `!cmd` runs in the background; Esc / Ctrl+C kills it.
                if rightkit_terminal_ui::user_shell::cancel_active() {
                    session.notice(transcript, "Stopping shell command...");
                }
            }
            ComposerIntent::ExitShellInputMode => {}
            ComposerIntent::OpenExternalEditor(text) => {
                run_external_editor(composer, session, transcript, surface, requester, &text);
            }
            ComposerIntent::OpenPicker => {
                // D3: Esc-Esc on an idle empty composer opens the rewind
                // message picker (the session list stays on /resume).
                rewind::open(host, session, transcript, requester).await;
            }
            ComposerIntent::Copy(text) => {
                session.notice(transcript, clipboard_copy_notice(&text));
            }
        }
    }
    composer.set_queued_count(interjections.len());
    session.queued_preview = interjections.texts();

    // `@` file search: the composer queued its requests during the handle +
    // intent processing above; answer the latest one now that every text
    // mutation for this event has settled.

    // S:I6 — a turn that JUST started is the moment the model/actor serving
    // it becomes knowable, so refresh the feed then and record the route
    // decision: that is what the identity strip attributes this turn to (and
    // what marks a boundary if the model changed since the last one).
    if !turn_was_in_flight && turn.is_some() {
        // A new turn may switch model/provider before its daemon route event
        // reaches this host. Permit the refreshed nav snapshot to seed that
        // transition; any subsequent RouteDecided event becomes authoritative
        // again through SessionState::record.
        session.authoritative_route = false;
        host.refresh_nav(nav, turn.is_some()).await;
    }
    sync_route(nav, session, transcript);
    // S:I10 — turn state may have changed above; the popup's disabled
    // reasons have to match what the effects will actually do now.
    refresh_completion_catalog(composer, session, turn.is_some());

    flush_history(transcript, surface, requester);
    requester.schedule_frame();
}
