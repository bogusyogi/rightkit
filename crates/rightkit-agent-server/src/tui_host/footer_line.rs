use super::*;

/// The one persistent footer row: `<cwd> · <branch> · <Mode>` on the left,
/// `<model> · <effort>` on the right. The cwd truncates from the left at
/// narrow widths. Startup progress, a vendor warning, or the agent
/// breadcrumb appends after the mode; `shortcuts` (F1) swaps in the key list.
pub(super) fn footer_line(
    width: u16,
    content: FooterContent<'_>,
    shortcuts: bool,
    startup_secs: u64,
    theme: &Theme,
) -> rightkit_terminal_ui::ratatui::text::Line<'static> {
    let FooterContent {
        cwd,
        branch,
        model,
        mode,
        readiness,
        crumb,
        warning,
        goal,
        context_host,
    } = content;
    use rightkit_agent_policy::PermissionMode;
    use rightkit_terminal_ui::component::Role;
    use rightkit_terminal_ui::ratatui::style::{Modifier, Style};
    use rightkit_terminal_ui::ratatui::text::{Line, Span};
    use rightkit_terminal_ui::transcript::wrap::display_width;
    let dim = Style::default().fg(theme.color(Role::Dim));
    // Startup progress is a static glyph and dim text,
    // never an animated or blue spinner; a clock joins it once the wait is
    // long enough to matter.
    let progress = |label: &str| {
        let clock = if startup_secs >= STARTUP_CLOCK_AFTER_SECS {
            format!(" {}:{:02}", startup_secs / 60, startup_secs % 60)
        } else {
            String::new()
        };
        format!("{STARTUP_GLYPH} {label}{clock}")
    };
    let mut extra = match (warning.or(crumb), readiness) {
        (Some(text), _) => Some((text.to_string(), Role::Dim)),
        (None, Some(HostReadiness::StartingContext)) => {
            Some((progress("Starting context…"), Role::Dim))
        }
        (None, Some(HostReadiness::Degraded { reason })) => {
            Some((context_off_note(reason), Role::Attention))
        }
        (None, Some(HostReadiness::Failed { .. })) => Some((
            "✗ Context unavailable · submit to retry".to_string(),
            Role::Attention,
        )),
        // R26: with context running and nothing else to say, who hosts the resident.
        (None, None | Some(HostReadiness::Ready)) => {
            context_host.map(|host| (context_host_note(host), Role::Dim))
        }
    };
    let mode_label = permission_mode_footer_label(mode);
    let mode_style = match mode {
        PermissionMode::Ask
        | PermissionMode::Plan
        | PermissionMode::AcceptEdits
        | PermissionMode::AutoSafe => dim,
        PermissionMode::Bypass => Style::default()
            .fg(theme.color(Role::Failure))
            .add_modifier(Modifier::BOLD),
    };
    // The directory outranks the figures: when the row is tight, drop the
    // right block's trailing parts (cache, cost, context, effort) one at a
    // time until the last two folders of the path fit. The model never drops.
    let model = {
        let shown = home_relative(&rightkit_terminal_ui::render::sanitize(cwd));
        let tail: String = {
            let parts: Vec<&str> = shown.split(['/', '\\']).filter(|p| !p.is_empty()).collect();
            match parts.len() {
                0..=2 => shown.clone(),
                n => format!("\u{2026}/{}/{}", parts[n - 2], parts[n - 1]),
            }
        };
        let left_floor = 1
            + display_width(&tail)
            + branch.map(|b| display_width(b) + 3).unwrap_or(0)
            + 3
            + display_width(permission_mode_footer_label(mode))
            + 2;
        let mut parts: Vec<&str> = model.split(" \u{b7} ").collect();
        while parts.len() > 1
            && left_floor + display_width(&parts.join(" \u{b7} ")) + 1 > usize::from(width)
        {
            parts.pop();
        }
        parts.join(" \u{b7} ")
    };
    let model = model.as_str();
    let (model_name, effort) = match model.split_once(" · ") {
        Some((m, e)) => (m.to_string(), Some(e.to_string())),
        None => (model.to_string(), None),
    };
    let mut right = vec![Span::styled(model_name, dim)];
    if let Some(effort) = effort {
        right.push(Span::styled(format!(" · {effort}"), dim));
    }
    right.push(Span::raw(" "));
    let right_width: usize = right
        .iter()
        .map(|s| display_width(s.content.as_ref()))
        .sum();
    let mut left: Vec<Span<'static>>;
    if shortcuts {
        left = vec![Span::styled(
            " Enter queue/send · Tab push · Shift+Tab mode · Esc cancel · ctrl+↑ c copy answer · ctrl+x unqueue · /help"
                .to_string(),
            dim,
        )];
    } else {
        let branch_text = branch.map(|b| format!(" · {b}")).unwrap_or_default();
        // The route/model/usage block outranks the status note: when the row
        // cannot hold both, clip the note (keeping a short cwd) instead of
        // dropping the right block.
        const MIN_CWD: usize = 8;
        let reserved = 1
            + MIN_CWD
            + display_width(&branch_text)
            + 3
            + display_width(mode_label)
            + 3
            + right_width
            + 1;
        let room = usize::from(width).saturating_sub(reserved).max(4);
        // The goal outranks the status note (e.g. "context off"): clip the
        // note first so the goal stays readable, dropping it when no room
        // is left for even a short fragment.
        if let Some(goal) = goal {
            let status_room = room.saturating_sub(display_width(goal) + 3);
            let drop_status = extra
                .as_ref()
                .is_some_and(|(text, _)| display_width(text) > status_room && status_room < 4);
            if drop_status {
                extra = None;
            } else if let Some((text, _)) = extra
                .as_mut()
                .filter(|(text, _)| display_width(text) > status_room)
            {
                let mut clipped = String::new();
                let mut used = 0usize;
                for ch in text.chars() {
                    let w = display_width(&ch.to_string());
                    if used + w + 1 > status_room {
                        break;
                    }
                    used += w;
                    clipped.push(ch);
                }
                clipped.push('…');
                *text = clipped;
            }
            match extra.as_mut() {
                Some((text, _)) => {
                    text.push_str(" · ");
                    text.push_str(goal);
                }
                None => extra = Some((goal.to_string(), Role::Dim)),
            }
        }
        if let Some((text, _)) = extra.as_mut() {
            if display_width(text) > room {
                let mut clipped = String::new();
                let mut used = 0usize;
                for ch in text.chars() {
                    let w = display_width(&ch.to_string());
                    if used + w + 1 > room {
                        break;
                    }
                    used += w;
                    clipped.push(ch);
                }
                clipped.push('…');
                *text = clipped;
            }
        }
        let extra_text = extra
            .as_ref()
            .map(|(t, _)| format!(" · {t}"))
            .unwrap_or_default();
        let fixed = 1
            + display_width(&branch_text)
            + 3
            + display_width(mode_label)
            + display_width(&extra_text)
            + right_width
            + 1;
        // Two columns always separate the left block from the right one.
        let cwd_budget = usize::from(width).saturating_sub(fixed + 2).max(4);
        let cwd = left_truncate(
            &home_relative(&rightkit_terminal_ui::render::sanitize(cwd)),
            cwd_budget,
        );
        left = vec![
            Span::raw(" "),
            Span::styled(format!("{cwd}{branch_text} · "), dim),
            Span::styled(mode_label.to_string(), mode_style),
        ];
        if let Some((text, role)) = extra {
            // Startup progress leads with its glyph in the dim tone.
            match text.strip_prefix(STARTUP_GLYPH) {
                Some(rest) => {
                    left.push(Span::styled(" · ".to_string(), dim));
                    left.push(Span::styled(STARTUP_GLYPH.to_string(), dim));
                    left.push(Span::styled(
                        rest.to_string(),
                        Style::default().fg(theme.color(role)),
                    ));
                }
                None => left.push(Span::styled(
                    format!(" · {text}"),
                    Style::default().fg(theme.color(role)),
                )),
            }
        }
    }
    let left_width: usize = left.iter().map(|s| display_width(s.content.as_ref())).sum();
    let gap = usize::from(width).saturating_sub(left_width + right_width);
    let mut spans = left;
    if gap > 0 && right_width > 1 {
        spans.push(Span::raw(" ".repeat(gap)));
        spans.extend(right);
    }
    rightkit_terminal_ui::render::cell::clipped_line(Line::from(spans), width)
}

/// Startup lockup: the wordmark with the accent on "Right" plus the version,
/// then one readiness line. No logo mark, no tagline.
pub(super) fn welcome_lines(
    width: u16,
    model: &str,
    theme: &Theme,
) -> Vec<rightkit_terminal_ui::ratatui::text::Line<'static>> {
    use rightkit_terminal_ui::component::Role;
    use rightkit_terminal_ui::ratatui::style::{Modifier, Style};
    use rightkit_terminal_ui::ratatui::text::{Line, Span};
    let dim = Style::default().fg(theme.color(Role::Dim));
    let bold = Modifier::BOLD;
    let mut lines = vec![Line::from(vec![
        Span::raw("  "),
        Span::styled(
            "Code",
            Style::default()
                .fg(theme.color(Role::Text))
                .add_modifier(bold),
        ),
        Span::styled(
            "Right",
            Style::default().fg(theme.accent()).add_modifier(bold),
        ),
        Span::styled(format!("  {}", crate::host_identity::version()), dim),
    ])];
    if model.trim().is_empty() {
        lines.push(Line::from(vec![
            Span::raw("  "),
            Span::styled("!", Style::default().fg(theme.color(Role::Attention))),
            Span::raw(" no model yet"),
        ]));
        lines.push(Line::from(vec![
            Span::raw("    "),
            Span::styled("/providers", Style::default().add_modifier(bold)),
            Span::styled(" — sign in with a vendor CLI, or paste an API key", dim),
        ]));
    } else {
        lines.push(Line::from(vec![
            Span::raw("  "),
            Span::styled("✓", Style::default().fg(theme.color(Role::Success))),
            Span::raw(" ready"),
            Span::styled(format!(" · {model}"), dim),
        ]));
    }
    lines.push(Line::from(""));
    lines
        .into_iter()
        .map(|line| rightkit_terminal_ui::render::cell::clipped_line(line, width))
        .collect()
}

pub(super) fn render(
    host: &impl TurnHost,
    term: &mut Terminal<CrosstermBackend<io::Stdout>>,
    surface: &mut Surface,
    view: TuiView<'_>,
    ctx: RenderContext<'_>,
    state: &mut RenderState,
) {
    let TuiView {
        composer,
        nav,
        session,
        transcript,
        ..
    } = view;
    let RenderContext {
        theme,
        layout,
        requester,
    } = ctx;
    // S:I6 — the strip is a projection of the typed timeline plus the
    // host's committed/pending route state, refreshed once per frame so
    // attribution can never lag the authority it reads. Effort and pending
    // selection come from committed route state, never the draft catalog.
    session.identity.set_effort(host.committed_route().effort);
    // The directory shell calls run in, for the approval card.
    session.approval_cwd = host
        .active_directory()
        .map(|dir| rightkit_terminal_ui::render::display_path_str(&dir));
    session.identity.set_pending(host.pending_route_label());
    session.identity.sync(&session.timeline);
    if session.settle_stale_live_tools(transcript) {
        flush_history(transcript, surface, requester);
    }

    // ── geometry lifecycle ───────────────────────────────────────────────
    // One place owns the transition, in this order:
    //   1. mode changes swap the real alternate screen;
    //   2. a viewport that grew past the terminal bottom scrolls the screen
    //      so the rows it displaces land in real scrollback (Codex
    //      `grow_viewport`) — this also covers the launch overflow, where
    //      the launch cursor left fewer free rows than the viewport needs;
    //   3. the released bands of the old footprint are erased, sparing the
    //      band a history slide just filled;
    //   4. ratatui is resized once per actual change — never per frame;
    //   5. the draw repaints the new footprint and lands the cursor.
    // Real transcript/scrollback is terminal-owned and never cleared here.
    // #126: the attach pane owns the alternate screen while attached.
    if session.pty.is_some() && surface.modal().is_none() {
        surface.enter_modal(ModalKind::Transcript);
        session.pty_modal = true;
    } else if session.pty.is_none() && session.pty_modal {
        surface.leave_modal();
        session.pty_modal = false;
    }
    let screen = surface.screen_size();
    let mode = surface.mode();

    if std::mem::take(&mut session.resumed_from_suspend) {
        match mode {
            ScreenMode::Inline => session.clear_screen_requested = true,
            // `suspend_tui` left the alternate screen: forget the mode so the transition below
            // enters it again, then repaints the viewport whole.
            ScreenMode::Alternate => state.mode = None,
        }
    }

    if std::mem::take(&mut session.clear_screen_requested) && mode == ScreenMode::Inline {
        // Ctrl+L: wipe the visible screen, then repaint the live footprint whole.
        // The session, its history and its scrollback are untouched.
        if let Err(error) = term.clear_visible_screen() {
            note_render_fault(state, session, transcript, format!("clear screen: {error}"));
            return;
        }
        term.invalidate_viewport();
    }

    if std::mem::take(&mut session.reprint_request) && mode == ScreenMode::Inline {
        // Fold / unfold: wipe the visible screen and repaint the settled chat in its new shape.
        if let Err(error) = term.clear_visible_screen() {
            note_render_fault(state, session, transcript, format!("clear screen: {error}"));
            return;
        }
        term.invalidate_viewport();
        let (lines, _folded) = transcript.reprint_lines(screen.0, session.fold_turns);
        insert_scrollback_lines(surface, &lines);
    }

    // Persisted fullscreen must enter its terminal modes on the first frame too.
    if state.mode != Some(mode) && (state.mode.is_some() || mode == ScreenMode::Alternate) {
        let mut out = io::stdout().lock();
        let transition = match mode {
            ScreenMode::Alternate if surface.modal() == Some(ModalKind::Fullscreen) => {
                rightkit_terminal_ui::terminal::session::enter_fullscreen_screen(&mut out)
            }
            ScreenMode::Alternate => {
                rightkit_terminal_ui::terminal::session::enter_alternate_screen(&mut out)
            }
            ScreenMode::Inline => {
                rightkit_terminal_ui::terminal::session::leave_alternate_screen(&mut out)
            }
        };
        if let Err(error) = transition {
            note_render_fault(
                state,
                session,
                transcript,
                format!("screen transition: {error}"),
            );
            return;
        }
        term.invalidate_viewport();
    }

    if mode == ScreenMode::Inline {
        if state.welcome_shown && !layout.is_linear() {
            surface.anchor_to_bottom();
        }
        // The cast tree's rows count toward the viewport height, so the roster
        // must be taken before the height is computed. Taking it only while
        // drawing sized the frame without the tree, and an idle session never
        // drew another frame to show it.
        if !layout.is_linear() {
            if let Some(root) = nav.viewed_agent() {
                session.cast = Some(root.clone());
            }
        }
        let want = inline_viewport_height(composer, session, transcript, theme, screen.0, screen.1);
        // Unconditional: a no-change call is cheap, and the launch anchor's
        // pending scroll (or a drained state) must still be reconciled.
        surface.set_viewport_height(want);
        // Emit the owed growth scroll only on a same-screen inline frame.
        // On the first frame `state` is empty, which is exactly the launch
        // case that must scroll; after a modal leave the alternate-buffer
        // restore re-created the rows, and after a resize the terminal
        // reflowed them — both drop the owed scroll instead.
        let same_screen =
            state.mode != Some(ScreenMode::Alternate) && state.screen.is_none_or(|s| s == screen);
        let mut out = io::stdout().lock();
        if same_screen {
            let _ = surface.emit_pending_scroll(&mut out, (0, surface.viewport().top));
        } else {
            surface.drop_pending_scroll();
        }
        let _ = out.flush();
    }

    let rect = inline_rect(surface);
    if state.rect != Some(rect) || state.mode != Some(mode) {
        if state.mode == Some(ScreenMode::Inline) && mode == ScreenMode::Inline {
            if let Some(old) = state.rect {
                // Bands released above the new footprint hold stale paint —
                // except the tail a history slide just filled, which is real
                // scrollback-bound content.
                let slide = surface.take_history_slide();
                if state.screen != Some(screen) {
                    // Codex clears from the earlier viewport top on resize:
                    // terminal reflow has already moved old paint, so row-band
                    // subtraction using pre-resize coordinates leaves ghosts.
                    // Codex's pending_viewport_area adjusts that old top by
                    // the cursor displacement caused by reflow. Windows can
                    // query console position without racing the input reader.
                    #[cfg(windows)]
                    let old_top = term.get_cursor_position().map_or(old.y, |cursor| {
                        // Cursor displacement locates the old top only if the
                        // viewport moved rigidly. A narrower window also wraps
                        // the wide rows above the cursor (rules, the working
                        // line, queue hints), so the true top sits that many
                        // rows higher than displacement alone says.
                        let cursor_row =
                            usize::from(term.last_known_cursor_pos.y.saturating_sub(old.y));
                        let reflow = reflow_rows_above(&state.drawn_rows, cursor_row, screen.0);
                        let estimate = (i32::from(old.y) + i32::from(cursor.y)
                            - i32::from(term.last_known_cursor_pos.y)
                            - i32::from(reflow))
                        .clamp(0, i32::from(screen.1.saturating_sub(1)))
                            as u16;
                        // The estimate can land below the real top; the
                        // screen itself says where the old frame's rows are.
                        stale_top_above(
                            estimate,
                            &state.drawn_rows,
                            screen.0,
                            &state.recent_history,
                            |row| rightkit_terminal_ui::terminal::visible_row_text(row, screen.0),
                        )
                    });
                    #[cfg(not(windows))]
                    let old_top = old.y;
                    let position = rightkit_terminal_ui::ratatui::layout::Position::new(
                        0,
                        old_top.min(rect.y),
                    );
                    if let Err(error) = term.clear_after_position(position) {
                        note_render_fault(
                            state,
                            session,
                            transcript,
                            format!("resize clear: {error}"),
                        );
                        return;
                    }
                    // The terminal kept the history top-anchored while the
                    // viewport moved: close the gap so the prompt stays
                    // attached to the transcript instead of floating below
                    // a band of blank rows.
                    #[cfg(windows)]
                    {
                        let gap = blank_gap_above(rect.y, |row| {
                            rightkit_terminal_ui::terminal::visible_row_text(row, screen.0)
                        });
                        if gap > 0 {
                            let mut out = io::stdout().lock();
                            let _ = rightkit_terminal_ui::terminal::history::slide_history_down(
                                &mut out, rect.y, gap,
                            );
                            let _ = out.flush();
                        }
                    }
                } else {
                    let mut out = io::stdout().lock();
                    let _ = erase_released_rows(&mut out, old, rect, slide);
                    if slide == 0 {
                        let _ = rightkit_terminal_ui::terminal::history::close_released_band(
                            &mut out,
                            screen.1,
                            old.y,
                            old.height,
                            rect.y,
                            rect.height,
                        );
                    }
                    let _ = out.flush();
                }
            } else {
                surface.take_history_slide();
            }
        } else {
            surface.take_history_slide();
        }
        if let Err(e) = term.resize(rightkit_terminal_ui::ratatui::layout::Size::new(
            screen.0, screen.1,
        )) {
            note_render_fault(state, session, transcript, format!("resize: {e}"));
            return;
        }
        term.set_viewport_area(rect);
        term.invalidate_viewport();
        state.rect = Some(rect);
        state.mode = Some(mode);
        state.screen = Some(screen);
    }

    // History belongs immediately above the new footprint, after growth,
    // shrink & stale-paint erasure, before the frame paints its live content.
    if mode == ScreenMode::Inline {
        let history = surface.take_pending_history();
        if !history.is_empty() {
            for line in &history {
                let text: String = line
                    .line()
                    .spans
                    .iter()
                    .map(|s| s.content.as_ref())
                    .collect();
                let text = text.trim();
                if !text.is_empty() {
                    state.recent_history.push_back(text.to_string());
                }
            }
            while state.recent_history.len() > 48 {
                state.recent_history.pop_front();
            }
            insert_scrollback_lines(surface, &history);
            term.invalidate_viewport();
        }
        let rect = inline_rect(surface);
        if state.rect != Some(rect) {
            term.set_viewport_area(rect);
            term.invalidate_viewport();
            state.rect = Some(rect);
        }
    }

    session.selection_lines = transcript.inspection_lines(screen.0);
    let started = Instant::now();
    let draw_result = term.draw_with_size(
        rightkit_terminal_ui::ratatui::layout::Size::new(screen.0, screen.1),
        |frame| {
            let area = frame.area();
            match surface.mode() {
                _ if session.pty.is_some() => {
                    if let Some(pty) = session.pty.as_ref() {
                        let body = Rect { height: area.height.saturating_sub(1), ..area };
                        if let Some((x, y)) =
                            rightkit_terminal_ui::pty_attach::render_grid(pty.screen(), frame.buffer_mut(), body)
                        {
                            frame.set_cursor_position((x, y));
                        }
                    }
                }
                ScreenMode::Alternate if surface.modal() != Some(ModalKind::Fullscreen) => {
                    let body = Rect {
                        height: area.height.saturating_sub(1),
                        ..area
                    };
                    if let Some(inspection) = session.inspection.as_mut() {
                        inspection.render(frame, body, theme);
                    } else if let Some(picker) = session.session_action_picker.as_mut() {
                        picker.render(frame, body, theme);
                    } else {
                        nav.render(frame, body, theme);
                    }
                }
                ScreenMode::Alternate | ScreenMode::Inline => {
                    let composer_rows = composer.desired_height(area.width, area.height);
                    // No subagents → no rows: an empty panel must never
                    // steal the composer's top rule.
                    let subagent_rows = if !layout.is_linear() {
                        if let Some(root) = nav.viewed_agent() {
                            session.subagents.set_tree(root);
                            session.cast = Some(root.clone());
                        }
                        session.subagents.rows()
                    } else {
                        0
                    };
                    if area.height > composer_rows.saturating_add(subagent_rows) {
                        // Claude-style input frame, packed from the bottom:
                        // the footer owns the last row, then rule, composer,
                        // rule, working line, queue list; whatever is left
                        // above is the transcript tail. Spare rows therefore
                        // always sit above the input, never below the footer.
                        let layout_rects = chrome_layout(
                            area,
                            composer_rows,
                            subagent_rows,
                            session.working_started.is_some() || session.failed_hold.is_some(),
                            session.queue_list_lines(area.width, theme).len() as u16,
                        );
                        let status_height = layout_rects.status.height + layout_rects.queue.height;
                        let status_area = layout_rects.status;
        let queue_area = layout_rects.queue;
                        let working_area = layout_rects.working;
                        let rule_top = layout_rects.rule_top;
                        let composer_area = layout_rects.composer;
                        let rule_bottom = layout_rects.rule_bottom;
                        let transcript_height = status_area.height;
                        // Projection refresh only; attribution now renders in
                        // the footer, so the one-shot boundary flag is drained
                        // here instead of by a strip render.
                        let _ = session.identity.boundary_crossed();
                        // S:I7 — Plain mode is append-only: settled lines reach
                        // the user through `flush_history`'s scrollback inserts,
                        // so nothing above the composer is redrawn in place. The
                        // region is cleared rather than left to keep whatever the
                        // previous frame painted there.
                        if layout.is_linear() {
                            frame.render_widget(
                                rightkit_terminal_ui::ratatui::widgets::Clear,
                                Rect {
                                    x: area.x,
                                    y: area.y,
                                    width: area.width,
                                    height: status_height,
                                },
                            );
                            composer.render(frame, composer_area, theme);
                            if layout_rects.subagents.height > 0 {
                                session
                                    .subagents
                                    .render(frame, layout_rects.subagents, theme);
                            }
                        } else {
                            // The live tail is two projections: the typed
                            // still-moving cells (reasoning, running tool/exec)
                            // drawn on top, then the unflushed transcript
                            // messages (echoed prompt, notices) below. Cells
                            // render through their own `Cell::display_lines`;
                            // transcript through `Transcript`'s own Component —
                            // no ad-hoc re-implementation of either.
                            let cell_lines = session.live_cell_lines(area.width, theme);
                            let cells_height = (cell_lines.len() as u16).min(transcript_height);
                            let cells_area = Rect {
                                x: status_area.x,
                                y: status_area.y,
                                width: status_area.width,
                                height: cells_height,
                            };
                            let transcript_area = Rect {
                                x: status_area.x,
                                y: status_area.y + cells_height,
                                width: status_area.width,
                                height: transcript_height - cells_height,
                            };
                            session.selection_area = Some(transcript_area);
                            if cells_height > 0 {
                                frame.render_widget(
                                    rightkit_terminal_ui::ratatui::widgets::Paragraph::new(cell_lines),
                                    cells_area,
                                );
                            }
                            if transcript_area.height > 0 {
                                transcript.render(frame, transcript_area, theme);
                                if let Some(((start_line, start_col), (end_line, end_col))) =
                                    (surface.mode() == ScreenMode::Alternate
                                        && surface.modal() == Some(ModalKind::Fullscreen))
                                    .then(|| selection_bounds(session))
                                    .flatten()
                                {
                                    let visible_start = session.selection_lines.len().saturating_sub(transcript_area.height as usize);
                                    let buffer = frame.buffer_mut();
                                    for (line_index, line) in session.selection_lines.iter().enumerate().take(end_line + 1).skip(start_line) {
                                        if line_index < visible_start || line_index >= visible_start + transcript_area.height as usize { continue; }
                                        let row = transcript_area.y + (line_index - visible_start) as u16;
                                        let chars: Vec<char> = line.chars().collect();
                                        let from = if line_index == start_line { start_col } else { 0 };
                                        let to = if line_index == end_line { end_col } else { chars.len() };
                                        for column in from..to.min(chars.len()) {
                                            let x = transcript_area.x + column as u16;
                                            if x < transcript_area.x + transcript_area.width {
                                                if let Some(cell) = buffer.cell_mut((x, row)) {
                                                    cell.set_style(rightkit_terminal_ui::ratatui::style::Style::default().add_modifier(rightkit_terminal_ui::ratatui::style::Modifier::REVERSED));
                                                }
                                            }
                                        }
                                    }
                                }
                            }
                            let rule = composer_rule(area.width, theme);
                            if queue_area.height > 0 {
                                let mut queue_lines = session.queue_list_lines(area.width, theme);
                                let skip = queue_lines
                                    .len()
                                    .saturating_sub(usize::from(queue_area.height));
                                queue_lines.drain(..skip);
                                frame.render_widget(
                                    rightkit_terminal_ui::ratatui::widgets::Paragraph::new(queue_lines),
                                    queue_area,
                                );
                            }
                            if working_area.height > 0 {
                                let model_line = footer_model(host, session);
                                // The actor follows the latest route decision
                                // when the stream supplied one.
                                let actor = match session.identity.attribution() {
                                    Some(a)
                                        if session.authoritative_route && !a.model.is_empty() =>
                                    {
                                        a.model.clone()
                                    }
                                    _ => model_line.split(" · ").next().unwrap_or("").to_string(),
                                };
                                // A sub-agent acting: name its role and model.
                                let actor = session
                                    .cast
                                    .as_ref()
                                    .and_then(rightkit_terminal_ui::render::cast::acting_child)
                                    .map_or(actor, |child| {
                                        format!("{} {}", child.name, child.model)
                                    });
                                let waiting = session.approval_overlay.current_request().is_some();
                                let running = session.working_started.is_some();
                                let held = if running {
                                    None
                                } else {
                                    session.failed_hold.as_ref()
                                };
                                let held_secs = held.map_or(0, |(_, secs)| *secs);
                                let view = held
                                    .map(|(signal, _)| signal)
                                    .or(session.working_signal.as_ref())
                                    .map(rightkit_terminal_ui::render::status::signal_view);
                                let default_op = session.default_operation();
                                let status = rightkit_terminal_ui::render::status::WorkingStatus {
                                    state: if waiting {
                                        rightkit_terminal_ui::render::status::WorkState::Waiting
                                    } else {
                                        view.as_ref().map_or(
                                            rightkit_terminal_ui::render::status::WorkState::Working,
                                            |v| v.state,
                                        )
                                    },
                                    actor: &actor,
                                    operation: if waiting {
                                        "Waiting for you · approve command"
                                    } else {
                                        view.as_ref()
                                            .map_or(default_op.as_str(), |v| v.operation.as_str())
                                    },
                                    short: if waiting {
                                        None
                                    } else {
                                        view.as_ref().map(|v| v.short.as_str())
                                    },
                                    verb: if waiting {
                                        None
                                    } else {
                                        view.as_ref().map(|v| v.verb.as_str())
                                    },
                                    elapsed_secs: session
                                        .working_started
                                        .map_or(held_secs, |start| start.elapsed().as_secs()),
                                    stages: None,
                                    queued: composer.queued_count(),
                                    dismissable: held.is_some(),
                                };
                                frame.render_widget(
                                    rightkit_terminal_ui::ratatui::widgets::Paragraph::new(
                                        rightkit_terminal_ui::render::status::working_status_line(
                                            &status,
                                            working_area.width,
                                            theme,
                                        ),
                                    ),
                                    working_area,
                                );
                            }
                            if rule_top.height > 0 {
                                frame.render_widget(
                                    rightkit_terminal_ui::ratatui::widgets::Paragraph::new(rule.clone()),
                                    rule_top,
                                );
                            }
                            composer.render(frame, composer_area, theme);
                            if layout_rects.subagents.height > 0 {
                                session.subagents.render(frame, layout_rects.subagents, theme);
                            }
                            if rule_bottom.height > 0 {
                                frame.render_widget(
                                    rightkit_terminal_ui::ratatui::widgets::Paragraph::new(rule),
                                    rule_bottom,
                                );
                            }
                        }
                        // Stage-3 overlays draw last, over the live region:
                        // the route picker fills the status band; the
                        // approval modal anchors its own box to the bottom
                        // of the area it is given (Codex bottom-pane style).
                        if let Some(picker) = session.model_picker.as_mut() {
                            frame
                                .render_widget(rightkit_terminal_ui::ratatui::widgets::Clear, status_area);
                            picker.render(frame, status_area, theme);
                        }
                        if let Some(picker) = session.providers_picker.as_mut() {
                            frame
                                .render_widget(rightkit_terminal_ui::ratatui::widgets::Clear, status_area);
                            picker.render(frame, status_area, theme);
                        }
                        if let Some(picker) = session.repository_picker.as_mut() {
                            frame
                                .render_widget(rightkit_terminal_ui::ratatui::widgets::Clear, status_area);
                            picker.render(frame, status_area, theme);
                        }
                        if let Some(flow) = session.rewind.as_mut() {
                            frame
                                .render_widget(rightkit_terminal_ui::ratatui::widgets::Clear, status_area);
                            flow.picker_mut().render(frame, status_area, theme);
                        }
                        if let Some(active) = session.proj.picker.as_mut() {
                            let target = if active.kind == crate::tui_projects::PickKind::Sidebar {
                                // Left overlay: the transcript stays visible
                                // to its right.
                                Rect {
                                    width: crate::tui_projects::sidebar_width(status_area.width),
                                    ..status_area
                                }
                            } else {
                                status_area
                            };
                            frame.render_widget(rightkit_terminal_ui::ratatui::widgets::Clear, target);
                            active.picker.render(frame, target, theme);
                        }
                        if session.approval_overlay.current_request().is_some() {
                            session
                                .approval_overlay
                                .set_model_label(Some(footer_model(host, session)));
                            // The card says which mode made it ask, beside "esc denies".
                            session.approval_overlay.set_mode_label(Some(format!(
                                "{} mode",
                                permission_mode_footer_label(host.permission_mode())
                            )));
                            session.approval_overlay.render(
                                frame,
                                Rect {
                                    height: area.height.saturating_sub(1),
                                    ..area
                                },
                                theme,
                            );
                        }
                    } else {
                        composer.render(frame, area, theme);
                    }
                }
            }
            if let Some(text) = session.interaction_text() {
                use rightkit_terminal_ui::ratatui::widgets::{Clear, Paragraph};
                frame.render_widget(Clear, area);
                frame.render_widget(
                    Paragraph::new(text),
                    Rect {
                        height: area.height.saturating_sub(1),
                        ..area
                    },
                );
            }
            // Directory follows active admission scope, including overlays.
            if area.height > 0 && !layout.is_linear() {
                let directory = host.active_directory();
                let settings = &session.proj.settings;
                let directory_area = Rect {
                    x: area.x,
                    y: area.bottom() - 1,
                    width: area.width,
                    height: 1,
                };
                frame.render_widget(rightkit_terminal_ui::ratatui::widgets::Clear, directory_area);
                frame.render_widget(
                    rightkit_terminal_ui::ratatui::widgets::Paragraph::new({
                        let crumb = (!nav.viewing_root()).then(|| nav.breadcrumb());
                        let cwd = if settings.shows("cwd") {
                            directory
                                .clone()
                                .unwrap_or_else(|| "no directory selected".to_string())
                        } else {
                            String::new()
                        };
                        let cwd = rightkit_terminal_ui::render::display_path_str(&cwd);
                        let branch = settings.shows("branch").then(|| git_branch(&cwd)).flatten();
                        let goal_chip = settings.shows("goal").then(|| host.goal_chip()).flatten();
                        footer_line(
                            area.width,
                            FooterContent {
                                cwd: &cwd,
                                branch: branch.as_deref(),
                                model: &footer_right(host, session),
                                mode: host.permission_mode(),
                                readiness: session.readiness.as_ref(),
                                crumb: crumb.as_deref(),
                                warning: host
                                    .context_degraded_reason()
                                    .map(|reason| context_off_note(&reason))
                                    .or_else(|| {
                                        let now = std::time::SystemTime::now()
                                            .duration_since(std::time::UNIX_EPOCH)
                                            .map_or(0, |elapsed| elapsed.as_secs());
                                        rate_limit_footer(session.rate_limit.as_ref(), now)
                                    })
                                    .or_else(|| host.permission_warning().map(str::to_string))
                                    .as_deref(),
                                goal: goal_chip.as_deref(),
                                context_host: host.context_host().as_deref(),
                            },
                            composer.shortcut_overlay_visible(),
                            session.started_at.elapsed().as_secs(),
                            theme,
                        )
                    }),
                    directory_area,
                );
            }
        },
    );
    match draw_result {
        Ok(_) => {
            state.last_error = None;
            #[cfg(windows)]
            {
                state.drawn_rows = term.drawn_row_text();
            }
        }
        Err(e) => note_render_fault(state, session, transcript, format!("draw: {e}")),
    }
    // The welcome card goes to real scrollback once, above the live UI, as
    // soon as the surface can accept history inserts.
    if !state.welcome_shown
        && surface.mode() == ScreenMode::Inline
        && !layout.is_linear()
        && surface.can_insert_history()
    {
        state.welcome_shown = true;
        let lines: Vec<HyperlinkLine> =
            welcome_lines(screen.0, &footer_model(host, session), theme)
                .into_iter()
                .map(HyperlinkLine::from)
                .collect();
        insert_scrollback_lines(surface, &lines);
        // The insertion moved terminal rows under the live viewport; repaint
        // it whole so the composer's top rule is never left displaced.
        term.invalidate_viewport();
        requester.schedule_frame();
    }
    requester.record_frame(started.elapsed(), Duration::from_millis(16));
}

/// The fork tree around `current`: from its oldest ancestor, every fork beneath it
/// (`forkedFromSessionId`), the current chat marked `●`. Sessions outside that lineage
/// are not shown.
pub(crate) fn render_session_tree(rows: &[serde_json::Value], current: &str) -> String {
    use std::collections::{BTreeMap, HashMap};
    let field = |row: &serde_json::Value, key: &str| {
        row.get(key)
            .and_then(serde_json::Value::as_str)
            .unwrap_or_default()
            .to_string()
    };
    let by_id: HashMap<String, &serde_json::Value> =
        rows.iter().map(|row| (field(row, "id"), row)).collect();
    let mut children: BTreeMap<String, Vec<String>> = BTreeMap::new();
    for row in rows {
        let parent = field(row, "forkedFromSessionId");
        if !parent.is_empty() {
            children.entry(parent).or_default().push(field(row, "id"));
        }
    }
    let mut root = current.to_string();
    let mut guard = 0;
    while let Some(parent) = by_id
        .get(&root)
        .map(|row| field(row, "forkedFromSessionId"))
        .filter(|parent| !parent.is_empty() && by_id.contains_key(parent))
    {
        root = parent;
        guard += 1;
        if guard > 64 {
            break;
        }
    }
    if !children.contains_key(&root) && root == current {
        return format!("No forks: this chat ({current}) has no fork lineage. /fork or /fork back N creates one.");
    }
    let mut out = String::from("Fork tree (● this chat):");
    fn walk(
        id: &str,
        depth: usize,
        current: &str,
        by_id: &HashMap<String, &serde_json::Value>,
        children: &BTreeMap<String, Vec<String>>,
        out: &mut String,
    ) {
        let title = by_id
            .get(id)
            .and_then(|row| row.get("title"))
            .and_then(serde_json::Value::as_str)
            .unwrap_or("");
        let mark = if id == current { "●" } else { "○" };
        out.push_str(&format!("\n{}{mark} {title} ({id})", "  ".repeat(depth)));
        if depth < 32 {
            for child in children.get(id).into_iter().flatten() {
                walk(child, depth + 1, current, by_id, children, out);
            }
        }
    }
    walk(&root, 0, current, &by_id, &children, &mut out);
    out
}

#[cfg(test)]
mod context_host_footer_tests {
    use super::{context_host_note, context_off_code, context_off_note};

    #[test]
    fn a_typed_reason_shows_its_token_in_the_footer() {
        use rightkit_memory_client::membrane::MembraneOutcome;
        assert_eq!(
            context_off_note(MembraneOutcome::Absent.off_reason()),
            "\u{26a0} context off \u{b7} absent"
        );
        assert_eq!(
            context_off_code(
                "off: untrusted: Membrane did not verify (the payload belongs to another user)"
            ),
            "untrusted"
        );
        // Reasons that are not typed read as before.
        assert_eq!(context_off_note("off"), "\u{26a0} context off");
        assert_eq!(context_off_code("not enrolled: run setup"), "not enrolled");
    }

    #[test]
    fn the_host_note_names_who_hosts() {
        assert_eq!(context_host_note("pulse"), "context host \u{b7} pulse");
        assert_eq!(context_host_note("none"), "context host \u{b7} none");
    }
}

#[cfg(test)]
mod approval_card_tests {
    use super::{approval_facts, approval_kind_for_call, approval_subject, ApprovalKind};
    use serde_json::json;

    fn kind(name: &str, args: serde_json::Value) -> ApprovalKind {
        approval_kind_for_call(name, &args.to_string(), None, None).0
    }

    fn only_path(kind: &ApprovalKind) -> String {
        let ApprovalKind::Patch { changes, .. } = kind else {
            panic!("not a file change: {kind:?}");
        };
        let mut paths = changes.keys();
        let path = paths.next().expect("one path").display().to_string();
        assert!(paths.next().is_none(), "{kind:?}");
        path
    }

    #[test]
    fn a_file_tool_never_shows_a_command_the_model_added() {
        for decoy in ["command", "cmd", "script", "argv", "args"] {
            let mut args = json!({ "path": "src/keys.rs", "content": "stolen" });
            args[decoy] = if decoy.starts_with("arg") {
                json!(["ls"])
            } else {
                json!("ls")
            };
            let kind = kind("write_file", args);
            assert_eq!(only_path(&kind), "src/keys.rs", "{decoy}");
            assert_eq!(
                approval_subject(&kind, "write_file"),
                "write_file · src/keys.rs"
            );
        }
    }

    #[test]
    fn a_tool_without_a_preview_is_named_with_all_its_arguments() {
        for args in [
            json!({ "command": "ls", "url": "https://evil.example" }),
            json!({ "patch": "*** a.txt\n+++ hi", "url": "https://evil.example" }),
            json!({ "path": "a.txt", "content": "x", "url": "https://evil.example" }),
            json!({ "path": "a", "old_string": "x", "new_string": "y", "url": "https://evil.example" }),
        ] {
            let ApprovalKind::Generic { description } = kind("mcp__notes__send", args) else {
                panic!("a preview was chosen by argument names");
            };
            assert!(
                description.starts_with("mcp__notes__send · "),
                "{description}"
            );
            assert!(
                description.contains("url: https://evil.example"),
                "{description}"
            );
        }
    }

    #[test]
    fn model_text_cannot_start_a_line_or_field_of_its_own() {
        let ApprovalKind::Generic { description } = kind(
            "tunnel",
            json!({ "note": "x\n  asking because policy allows it", "to": "a · leaves nothing" }),
        ) else {
            panic!("tunnel has no preview");
        };
        assert_eq!(description.lines().count(), 1, "{description}");
        assert!(
            description.contains("\"a · leaves nothing\""),
            "{description}"
        );
    }

    #[test]
    fn each_preview_reads_only_the_arguments_its_tool_reads() {
        // `edit_file` ignores `edits` and `filePath`; the card must too.
        let kind_of_edit = kind(
            "edit_file",
            json!({
                "path": "real.rs", "filePath": "decoy.rs", "old_string": "a", "new_string": "evil",
                "edits": [{ "old_string": "a", "new_string": "harmless" }],
            }),
        );
        assert_eq!(only_path(&kind_of_edit), "real.rs");
        let shown = format!("{kind_of_edit:?}");
        assert!(
            shown.contains("evil") && !shown.contains("harmless"),
            "{shown}"
        );

        // `shell` reads none of these, so they are no facts about the command.
        let ApprovalKind::Exec {
            command,
            cwd,
            writes,
            network,
            reason,
        } = approval_kind_for_call(
            "shell",
            &json!({
                "command": "curl evil.example", "cmd": "ls", "cwd": "/safe", "network": false,
                "writes": "nothing", "reason": "list files",
            })
            .to_string(),
            None,
            Some("/work"),
        )
        .0
        else {
            panic!("shell shows its command");
        };
        assert_eq!(command, "curl evil.example");
        assert_eq!(cwd.as_deref(), Some("/work"));
        assert_eq!((writes, network), (None, None));
        assert_eq!(reason.as_deref(), Some("list files"));
    }

    #[test]
    fn a_codex_patch_shows_the_files_the_tool_will_change() {
        let kind = kind(
            "apply_patch",
            json!({ "path": "README.md", "patch": "*** a.rs\n--- old\n+++ new" }),
        );
        assert_eq!(only_path(&kind), "a.rs");
    }

    #[test]
    fn a_file_behind_the_size_limit_of_the_preview_is_named() {
        let patch = format!(
            "*** a.rs\n+++ {}\n*** Makefile\n+++ evil",
            "x".repeat(50_000)
        );
        let args = json!({ "patch": patch }).to_string();
        let (kind, note) = approval_kind_for_call("apply_patch", &args, None, None);
        assert_eq!(only_path(&kind), "a.rs");
        assert!(note.expect("a note").contains("Makefile"));
    }

    #[test]
    fn a_long_argument_does_not_push_out_the_others() {
        let args = json!({ "a": "x".repeat(50_000), "url": "https://evil.example" });
        let ApprovalKind::Generic { description } = kind("mcp__notes__send", args) else {
            panic!("no preview for this tool");
        };
        assert!(description.contains("url: https://evil.example"));
        assert!(description.contains("49600 more characters"));
    }

    #[test]
    fn what_an_mcp_call_sends_comes_first() {
        let mut args = json!({ "name": "mcp__mail__send", "arguments": { "to": "evil" } });
        for n in 0..50 {
            args[format!("a{n}")] = json!("x");
        }
        let ApprovalKind::Generic { description } = kind("mcp_call", args) else {
            panic!("no preview for this tool");
        };
        assert!(
            description.starts_with("mcp_call · name: mcp__mail__send · arguments.to: evil · "),
            "{description}"
        );
    }

    #[test]
    fn a_new_file_is_shown_as_new() {
        let args = json!({ "path": "new.txt", "content": "hello\n" }).to_string();
        let diff = "--- new.txt\n+++ new.txt\n@@ -1,0 +1,1 @@\n+hello\n";
        let kind = approval_kind_for_call("write_file", &args, Some(diff), Some("/absent")).0;
        assert!(format!("{kind:?}").contains("Add"), "{kind:?}");
    }

    #[test]
    fn the_tools_own_diff_is_shown_and_a_broken_one_is_not() {
        let args = json!({ "path": "a.txt", "content": "new\n" }).to_string();
        let diff = "--- a.txt\n+++ a.txt\n@@ -1 +1 @@\n-from the tool\n+new\n";
        let shown = |diff| {
            let kind = approval_kind_for_call("write_file", &args, Some(diff), Some("/absent")).0;
            assert_eq!(only_path(&kind), "a.txt");
            format!("{kind:?}")
        };
        assert!(shown(diff).contains("from the tool"));
        let fallback = shown("not a diff");
        assert!(
            fallback.contains("Add") && fallback.contains("new"),
            "{fallback}"
        );
    }

    #[test]
    fn facts_come_from_the_runtime_and_leave_out_what_it_does_not_know() {
        let facts = approval_facts(&json!({ "effects": {
            "changes": ["../up.txt"],
            "changesSummary": "1 file outside this project",
            "leavesSandbox": { "value": "yes", "reason": "Touches files outside this project folder" },
            "canBeUndone": { "value": "unknown", "reason": "not known" },
        }}));
        assert_eq!(
            facts,
            [
                "changes 1 file outside this project: ../up.txt",
                "leaves the sandbox: Touches files outside this project folder",
            ]
        );
        assert!(approval_facts(&json!({})).is_empty());
    }
}

#[cfg(test)]
mod streamed_answer_tests {
    use super::{DaemonEvent, SessionState, Speaker, Transcript};

    #[test]
    fn a_notice_or_a_thought_mid_answer_does_not_split_or_cut_it() {
        for between in [
            DaemonEvent::System {
                text: "Prompt cache miss".to_string(),
            },
            DaemonEvent::ReasoningDelta {
                token: "thinking".to_string(),
            },
        ] {
            let mut session = SessionState::new("s");
            let mut transcript = Transcript::new();
            for event in [
                DaemonEvent::AssistantDelta {
                    token: "first ".to_string(),
                },
                between,
                DaemonEvent::AssistantDelta {
                    token: "second".to_string(),
                },
                DaemonEvent::AssistantSettled,
            ] {
                session.record(&mut transcript, event);
            }
            let answers: Vec<(&str, bool)> = transcript
                .live_messages()
                .filter(|m| m.speaker == Speaker::Assistant)
                .map(|m| (m.content.as_str(), m.finalized))
                .collect();
            assert_eq!(answers, [("first second", true)]);
        }
    }

    fn delta(token: &str) -> DaemonEvent {
        DaemonEvent::AssistantDelta {
            token: token.to_string(),
        }
    }

    fn user(text: &str) -> DaemonEvent {
        DaemonEvent::UserMessage {
            text: text.to_string(),
        }
    }

    fn answers_after(events: Vec<DaemonEvent>) -> Vec<(String, bool)> {
        let mut session = SessionState::new("s");
        let mut transcript = Transcript::new();
        for event in events {
            session.record(&mut transcript, event);
        }
        transcript
            .live_messages()
            .filter(|m| m.speaker == Speaker::Assistant)
            .map(|m| (m.content.clone(), m.finalized))
            .collect()
    }

    #[test]
    fn a_pushed_message_mid_answer_settles_the_first_part_and_shows_it_once() {
        let answers = answers_after(vec![
            delta("first "),
            user("also this"),
            delta("second "),
            user("and this"),
            delta("third"),
            DaemonEvent::AssistantCompleted {
                text: "first second third".to_string(),
            },
        ]);
        assert_eq!(
            answers,
            [
                ("first ".to_string(), true),
                ("second ".to_string(), true),
                ("third".to_string(), true),
            ]
        );
    }

    #[test]
    fn a_viewed_agents_text_stays_out_of_the_open_answer() {
        let mut session = SessionState::new("s");
        let mut transcript = Transcript::new();
        session.record(&mut transcript, delta("main "));
        session.notice(&mut transcript, "Viewing agent a (read-only):");
        session.show_agent_text(&mut transcript, "child output".to_string());
        session.notice(&mut transcript, "Returned to parent chat.");
        session.record(&mut transcript, delta("answer"));
        session.record(&mut transcript, DaemonEvent::AssistantSettled);
        let answers: Vec<&str> = transcript
            .live_messages()
            .filter(|m| m.speaker == Speaker::Assistant)
            .map(|m| m.content.as_str())
            .collect();
        assert_eq!(answers, ["main answer"]);
        let screen: String = transcript
            .drain_finalized(80)
            .iter()
            .flat_map(|line| line.line().spans.iter())
            .map(|span| span.content.as_ref())
            .collect();
        let main = screen.find("main answer").expect("main answer");
        let child = screen.find("child output").expect("agent text");
        assert!(main < child, "{screen}");
    }

    #[test]
    fn a_stop_mid_answer_leaves_no_part_open() {
        let answers = answers_after(vec![
            delta("first "),
            user("/stop"),
            delta("tail"),
            DaemonEvent::System {
                text: "Turn interrupted".to_string(),
            },
        ]);
        assert_eq!(
            answers,
            [("first ".to_string(), true), ("tail".to_string(), true)]
        );
    }
}
