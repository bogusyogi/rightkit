use super::*;

/// Drive one interactive TUI session to completion. Returns the process exit
/// code.
///
/// # User experience this loop implements
///
/// 1. **Launch**: the terminal enters raw mode; the composer occupies the
///    bottom rows; everything above it is the terminal's own (empty)
///    scrollback.
/// 2. **First frame**: an empty composer, cursor parked at column 0 of the
///    bottom row.
/// 3. **Typing** echoes immediately (`Lane::Immediate` in `app::lane_for`,
///    honored here by calling `FrameRequester::schedule_immediate` on every
///    `Outcome::Redraw`).
/// 4. **Submitting a turn**: Enter on non-empty text pushes the prompt into
///    the transcript, flushes it into real scrollback above the composer via
///    `Surface::insert_history`, and starts a turn with
///    `TurnHost::spawn_turn`.
/// 5. **Interjecting mid-turn**: the event loop keeps running while a turn is
///    in flight. Typing more text and pressing Enter again does *not* start
///    a second concurrent turn -- plain text queues as a FIFO steer that is
///    drained and run as sequential follow-up turns once the current one
///    finishes. A typed `/cancel` (or `/stop`, `/abort`) aborts the
///    in-flight turn IMMEDIATELY, and `/reprompt ...` aborts it and spawns
///    its replacement immediately; both discard everything else queued.
///    Typing a slash command mid-turn is gated through
///    `TurnHost::check_command` before it is allowed to execute.
/// 6. **Ctrl-C**: while a turn is in flight, a bare Ctrl-C aborts that turn
///    immediately (independent of the composer's own semantics, which have
///    no notion of an in-flight engine turn). At idle, Ctrl-C is the
///    composer's existing double-tap-to-quit: one press clears the
///    composer, a second within 500ms quits.
/// 7. **Quit**: `/quit`, Ctrl-D on an empty composer, double Ctrl-C, or a
///    closed input channel (EOF/error from the input thread) all exit
///    cleanly, restoring the terminal via `TerminalGuard`'s `Drop` on the
///    way out.
pub(super) fn tool_render_class_to_tui(
    class: rightkit_agent_coding_tools::ToolRenderClass,
) -> RenderClass {
    match class {
        rightkit_agent_coding_tools::ToolRenderClass::FileRead => RenderClass::FileRead,
        rightkit_agent_coding_tools::ToolRenderClass::FileWrite => RenderClass::FileWrite,
        rightkit_agent_coding_tools::ToolRenderClass::Shell => RenderClass::Shell,
        rightkit_agent_coding_tools::ToolRenderClass::Search => RenderClass::Search,
        rightkit_agent_coding_tools::ToolRenderClass::Network => RenderClass::Network,
        rightkit_agent_coding_tools::ToolRenderClass::Generic => RenderClass::Generic,
    }
}

pub async fn drive(host: impl TurnHost, server: crate::ServerHost) -> i32 {
    crate::server_host::install(server);
    // P1-4/KRN-007: {app}-tools owns executable registry construction.
    // TUI consumes only the tools-owned metadata projection; unknown/dynamic
    // tools remain bounded `Generic`.
    let live_classes = rightkit_agent_coding_tools::default_tool_render_classes();
    // Leak the owned metadata names so they are `'static` for the TUI's
    // process-wide presentation map. No executable tool authority crosses
    // into the frontend.
    let owned: Vec<(&'static str, RenderClass)> = live_classes
        .into_iter()
        .map(|(name, class)| {
            let leaked: &'static str = Box::leak(name.into_boxed_str());
            (leaked, tool_render_class_to_tui(class))
        })
        .collect();
    rightkit_terminal_ui::register_render_classes(owned);
    // P1-4: the production path registers ONLY the live registry-derived
    // classes above. The compile-time PRODUCTION_RENDER_CLASSES table is a
    // test fixture; registering it here too (the old "last-write wins")
    // let the static table silently overwrite whatever the production
    // registry actually says.

    // Read before raw mode is entered: a terminal that is already raw belongs
    // to a parent still reading it, and must not be asked questions.
    let inherited_raw = rightkit_terminal_ui::terminal::stdin_inherited_raw();
    let _guard = match TerminalGuard::engage() {
        Ok(g) => g,
        Err(e) => {
            eprintln!("[tui] failed to enable raw mode: {e}");
            return 1;
        }
    };

    let mut profile = TerminalProfile::from_env(&SystemEnv, None);
    // `--plain` means no decoration, so it takes the colour-free path `NO_COLOR` takes.
    if host.plain_output() {
        profile.capabilities.color_depth = rightkit_terminal_ui::terminal::ColorDepth::Monochrome;
    }
    let tui_settings = host.tui_settings();
    // Issue #537: with no forced theme, ask the terminal which background it
    // paints, now that it is raw and before anything else reads the keyboard.
    let background_query = launch_background_query(&tui_settings.theme, inherited_raw);
    if let Some(background) = background_query.background {
        profile = profile.with_queried_background(background);
    }
    let mut theme = Theme::new(
        effective_background(&tui_settings.theme, profile.background),
        profile.capabilities.color_depth,
    );

    let (cols, rows) = ct_terminal::size().unwrap_or((80, 24));
    let mut composer = Composer::new();
    // Lane 4: cross-session prompt history (Up / Ctrl+R) and the shared
    // input-pause handle Ctrl+G's editor hand-off needs.
    if let Some(state_root) = rightkit_agent_config::state_root() {
        composer.enable_persistent_history(rightkit_terminal_ui::composer::default_history_path(
            &state_root,
        ));
    }
    let mut notifier = build_notifier(
        &tui_settings.notify,
        &std::env::current_dir().unwrap_or_default(),
    );
    if tui_settings.vim {
        composer.set_vim_enabled(true);
    }
    let mut nav = NavView::new();
    let mut transcript = Transcript::new();
    transcript.set_theme(&theme);
    // S:I3/S:I6 — typed timeline + its identity-strip projection, seeded
    // with the session this host starts on.
    let initial_session = host
        .current_session()
        .unwrap_or_else(|| LOCAL_SESSION_ID.into());
    let mut session = SessionState::new(&initial_session);
    session.theme = theme;
    let fullscreen_enabled =
        tui_settings.fullscreen && !crate::main_runtime::no_alt_screen_requested();
    session.proj.settings = tui_settings;
    // A `[tui] keymap` entry that is unknown, not a key, doubled or colliding
    // with an editor key is reported now, never silently shadowed.
    for problem in session.proj.settings.keymap_problems() {
        session.notice(&mut transcript, problem);
    }
    let interjections = InterjectionBuffer::new();
    // S:I7 — resolve the render mode once (CLI flags via the host, the rest
    // from the environment) and hand it to the composer, which owns the
    // per-component consequences of it.
    let mut layout = resolve_layout_mode(&host);
    let launch_layout = layout;
    composer.set_layout_mode(layout);
    // Seed the composer's geometry inputs (height cap, wrap width) from the
    // real terminal before anything asks it for a desired height — its own
    // Resize handler is the single place those inputs are set.
    let _ = composer.handle(&TuiEvent::Resize {
        width: cols,
        height: rows,
    });
    // Launch-at-cursor (Codex `tui.rs` init, donor commit
    // 3074be908ac7f270b1b4781f2f8c55662067b96a, Apache-2.0): read the cursor
    // BEFORE the input reader below starts -- a running input reader
    // would race the CPR reply. On Windows this is a console-API read that
    // never touches stdin; on Unix it is crossterm's own poll-bounded
    // query, so it cannot hang indefinitely. A failure or timeout falls
    // back to row 0 -- the donor's "defaulting to origin" choice: the
    // viewport then simply owns the screen top rather than guessing a row.
    let launch_row = match ct_cursor::position() {
        Ok((_, row)) => row,
        Err(error) => {
            tracing::warn!("initial cursor position probe failed, anchoring at origin: {error}");
            0
        }
    };
    // Bottom-anchor the first frame: the input frame owns the last rows of
    // the screen from the start, so it does not hop down on first input.
    let initial_height =
        inline_viewport_height(&composer, &session, &mut transcript, &theme, cols, rows);
    let launch_row = bottom_anchored_launch_row(launch_row, rows, initial_height);
    let mut surface = Surface::new(cols, rows, launch_row, initial_height, profile.insert_mode);
    if fullscreen_enabled {
        surface.enter_modal(ModalKind::Fullscreen);
    }

    let (draw_tx, mut draw_rx) = broadcast::channel::<()>(DRAW_QUEUE_CAPACITY);
    let requester: FrameRequester = rightkit_terminal_ui::scheduler::spawn(draw_tx);
    let _metrics_export = render_metrics_export::start(requester.metrics());

    let backend = CrosstermBackend::new(io::stdout());
    let mut term = match Terminal::with_options_and_cursor_position(backend, (0, launch_row).into())
    {
        Ok(t) => t,
        Err(e) => {
            eprintln!("[tui] failed to start renderer: {e}");
            return 1;
        }
    };

    term.set_viewport_area(inline_rect(&surface));

    let input_pause = InputPause::new();
    host.attach_input_pause(input_pause.clone());
    let _ = EDITOR_INPUT_PAUSE.set(input_pause.clone());
    let mut input_rx = spawn_input_thread(
        input_pause.clone(),
        background_query.late_reply,
        background_query.typed,
    );
    let mut turn: Option<JoinHandle<i32>> = None;
    // Drained interjection directives awaiting a free turn slot. Kept outside
    // `interjections` because they are already framed; they run one at a
    // time, each spawned only after the previous turn settles.
    let mut pending_followups: std::collections::VecDeque<Directive> =
        std::collections::VecDeque::new();
    // Submissions echo into the transcript immediately so the user sees
    // their message the instant they submit. The same text then arrives a
    // second time from the durable event stream as `userMessageSubmitted`;
    // this FIFO suppresses exactly those echoes so the prompt renders once.
    let mut pending_echoes: std::collections::VecDeque<String> = std::collections::VecDeque::new();
    // The last finished turn's code: it only words the "no response" notice
    // below and never becomes the process exit (R4).
    let mut exit_code: i32 = 0;
    // A turn task that panicked is the only turn outcome that fails the process.
    let mut turn_task_panicked = false;
    let mut should_exit = false;

    // P1-5: which agent's transcript is currently viewed (Descend), so the
    // maintenance tick can keep it live. Cleared on Ascend and session
    // switch (the view itself is reset via `Transcript::clear`).
    let mut viewed_agent: Option<AgentId> = None;
    // P2-5: scrollback paging state — the durable-history cursor (smallest
    // seq still needed), whether the ledger has been exhausted, and how far
    // eviction had advanced when we last paged. Owned as one struct because
    // all three describe the currently viewed session's ledger and must be
    // rebound together when the view moves to a different session.
    let mut paging = HistoryPaging::default();
    // Maintenance tick: keeps a descended agent transcript live (P1-5) and
    // pages evicted history into terminal scrollback (P2-5).
    let mut maintenance = tokio::time::interval(Duration::from_millis(750));
    maintenance.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    // An idle terminal UI slows this beat (750 ms, then 2 s, then 5 s) and goes back to 750 ms on any key, polled
    // event or running work, so background updates still arrive but an idle session barely wakes.
    let mut idle_since = Instant::now();
    let mut maintenance_period = Duration::from_millis(750);
    // While a turn runs, the live feed is read every 50 ms so streamed text
    // lands as it arrives, not on the slow maintenance beat. Only the feed
    // read runs here; the rest of maintenance keeps its own pace.
    let mut stream_tick = tokio::time::interval(Duration::from_millis(50));
    stream_tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    let mut diff_tick = tokio::time::interval(Duration::from_millis(100));
    diff_tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    let mut shell_tick = tokio::time::interval(Duration::from_millis(100));
    shell_tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    // `[tui] statusline-command`: refreshed on its own slow tick, even on an idle terminal.
    let mut status_tick = tokio::time::interval(Duration::from_secs(1));
    status_tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    let mut last_status_line: Option<String> = None;
    let mut plugin_tick = tokio::time::interval(Duration::from_secs(2));
    plugin_tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    let mut last_plugin_footer: Option<String> = None;
    // The stream pacer's tick (A219): runs only while answer lines wait.
    let mut pacer_tick = tokio::time::interval(rightkit_terminal_ui::transcript::pacer::TICK);
    pacer_tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);

    // What the renderer last painted — geometry reconciliation state for the
    // whole session, so transitions erase/reclaim exactly the released rows.
    let mut render_state = RenderState::default();

    // S:I6 — seed attribution before the first frame: refresh the feed once
    // so the identity strip names a real project/model/actor instead of
    // waiting for the user to open a picker.
    host.refresh_nav(&mut nav, false).await;
    let running_session = host
        .current_session()
        .unwrap_or_else(|| session.active_session.clone());
    session
        .subagents
        .set_running(host.running_work(&running_session).await);
    if let Some(root) = nav.viewed_agent() {
        session.subagents.set_tree(root);
    }
    if session.proj.settings.agents_view_default && !session.subagents.is_empty() {
        session.subagents_focused = true;
        session.subagents.handle(&TuiEvent::Focus(true));
    }
    let _ = host.goal_op("get", None).await;
    let mut pending_trust_root: Option<String> = None;
    if let Some(root) = host.active_directory() {
        if matches!(
            host.workspace_trust(&root).await,
            Ok(rightkit_agent_policy::WorkspaceTrust::Untrusted)
        ) {
            // Deferred until the launch welcome card is in scrollback: a
            // card raised before the welcome slide displaces the
            // composer's top rule.
            pending_trust_root = Some(root.clone());
        }
    }
    sync_route(&nav, &mut session, &mut transcript);
    // CG-A01/S:I10 — seed both shared command grammar & local truthful
    // effects; rebuild whenever turn state changes.
    refresh_completion_catalog(&mut composer, &session, false);
    // No built-in model: a host that starts without one asks for the picker
    // at launch instead of waiting for a keystroke.
    let first_request = host
        .take_picker_request()
        .or_else(|| host.take_startup_picker());
    if let Some(request) = first_request {
        service_picker_request(
            &host,
            request,
            TuiView {
                composer: &mut composer,
                nav: &mut nav,
                session: &mut session,
                transcript: &mut transcript,
                viewed_agent: &mut viewed_agent,
                paging: &mut paging,
            },
            &mut surface,
            false,
            &requester,
        )
        .await;
    }

    requester.schedule_immediate();

    // KRN defect #4: truthful readiness. `None` means this host has no such
    // background lifecycle (e.g. an already-connected ServiceHost) -- the
    // arm below then never fires again once the channel is confirmed absent.
    let mut readiness_rx = host.readiness();
    let mut last_readiness: Option<HostReadiness> = None;
    let mut degraded_notified = false;
    // A host with a readiness lifecycle starts "not ready" in the footer, so
    // the ready hints never appear before the host actually reports Ready.
    if let Some(rx) = readiness_rx.as_ref() {
        session.readiness = Some(rx.borrow().clone());
    }

    let mut paste_tick = tokio::time::interval(Composer::recommended_paste_flush_delay());
    paste_tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    // One redraw a second while the host is still starting, so the footer's
    // startup clock advances without any other input.
    let mut startup_tick = tokio::time::interval(Duration::from_secs(1));
    startup_tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    // A070: poll the attached PTY's output so a quiet child still shows output.
    let mut pty_tick = tokio::time::interval(Duration::from_millis(150));
    pty_tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    // Borrowed futures are polled beside input; discovery never owns input latency.
    // The maintenance poll reads host state (InlineHost may rebuild its
    // composed state, which can take seconds on a cold or failing context
    // worker). It is never awaited inside an arm body: that froze the whole
    // loop -- input, timers, redraws -- for the poll's duration and made
    // typed keys arrive in bunches that read as a paste burst. It lives here
    // and is polled as its own arm instead.
    let mut timeline_poll: Option<
        std::pin::Pin<Box<dyn std::future::Future<Output = Vec<DaemonEvent>> + '_>>,
    > = None;
    let mut file_search: Option<FileSearchFuture<'_>> = None;
    // The resume picker's content search: a debounced in-process search of message text for a typed filter of three
    // characters or more, merged into the list by `NavView::set_content_matches`.
    let mut content_search: Option<ContentSearchFuture<'_>> = None;
    let mut content_query_seen = (String::new(), Instant::now());
    let mut content_query_done = String::new();
    let mut content_tick = tokio::time::interval(Duration::from_millis(150));
    content_tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    // `kill` / a closed terminal must leave the loop the normal way so the
    // guard restores the terminal; without a handler the shell stays in raw
    // mode with paste and focus reporting on.
    let terminate = Arc::new(tokio::sync::Notify::new());
    #[cfg(unix)]
    {
        use tokio::signal::unix::{signal, SignalKind};
        if let (Ok(mut term), Ok(mut hup)) = (
            signal(SignalKind::terminate()),
            signal(SignalKind::hangup()),
        ) {
            let terminate = terminate.clone();
            tokio::spawn(async move {
                tokio::select! {
                    _ = term.recv() => {}
                    _ = hup.recv() => {}
                }
                terminate.notify_one();
            });
        }
    }
    while !should_exit {
        if turn.is_some() {
            idle_since = Instant::now();
        }
        let wanted_period = match idle_since.elapsed() {
            idle if idle < Duration::from_secs(3) => Duration::from_millis(750),
            idle if idle < Duration::from_secs(12) => Duration::from_secs(2),
            _ => Duration::from_secs(5),
        };
        if wanted_period != maintenance_period {
            maintenance_period = wanted_period;
            maintenance = tokio::time::interval_at(
                tokio::time::Instant::now() + wanted_period,
                wanted_period,
            );
            maintenance.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        }
        // Lane 4: window title + unfocused completion/approval notification.
        let status_block = if session.approval_overlay.current_request().is_some() {
            Some(rightkit_terminal_ui::terminal::notify::BlockKind::Permission)
        } else if session.pending_question.is_some() {
            Some(rightkit_terminal_ui::terminal::notify::BlockKind::Question)
        } else if session.pending_credential.is_some() {
            Some(rightkit_terminal_ui::terminal::notify::BlockKind::Auth)
        } else {
            None
        };
        let _ = notifier.observe_status(
            &mut io::stdout(),
            turn.is_some(),
            status_block,
            exit_code != 0,
        );
        if !session.images_to_show.is_empty() {
            let shown = std::mem::take(&mut session.images_to_show);
            if profile.capabilities.image_protocol
                == rightkit_terminal_ui::terminal::capability::ImageProtocol::Kitty
                && surface.mode() == ScreenMode::Inline
                && !layout.is_linear()
            {
                for path in shown {
                    let root = host.active_directory().map(std::path::PathBuf::from);
                    show_kitty_image(&mut surface, root.as_deref(), &path);
                }
                term.invalidate_viewport();
                requester.schedule_immediate();
            }
        }
        if std::mem::take(&mut session.raw_toggle) {
            // `/raw`: the plain layout (flat rows, no animation or boxes), and back to the launch layout. The prompt line
            // is still drawn in place: an append-only stream with no cursor addressing is not built.
            layout = if layout.is_linear() {
                if launch_layout.is_linear() {
                    LayoutMode::Normal
                } else {
                    launch_layout
                }
            } else {
                LayoutMode::Plain
            };
            composer.set_layout_mode(layout);
            session.notice(
                &mut transcript,
                if layout.is_linear() {
                    "Plain layout on: flat rows, no animation. /raw returns to the full layout."
                } else {
                    "Full layout."
                },
            );
            flush_history(&mut transcript, &mut surface, &requester);
            term.invalidate_viewport();
            requester.schedule_immediate();
        }
        tokio::select! {
            biased;

            _ = terminate.notified() => {
                should_exit = true;
            }

            readiness_changed = async {
                match readiness_rx.as_mut() {
                    Some(rx) => rx.changed().await,
                    None => std::future::pending().await,
                }
            }, if readiness_rx.is_some() => {
                match readiness_changed {
                    Ok(()) => {
                        let state = readiness_rx.as_ref().map(|rx| rx.borrow().clone());
                        if let Some(state) = state {
                            if last_readiness.as_ref() != Some(&state) {
                                // Progress lives in the footer; only a failure
                                // is transcript-worthy.
                                if let HostReadiness::Degraded { reason } = &state {
                                    if !degraded_notified {
                                        degraded_notified = true;
                                        session.notice(
                                            &mut transcript,
                                            format!(
                                                "! context off \u{b7} {} \u{b7} this chat has no memory or repository map \u{b7} /status",
                                                // "off: pulse not installed" reads as "context off · off: …"; keep the detail only.
                                                reason.strip_prefix("off:").map(str::trim).filter(|detail| !detail.is_empty()).unwrap_or(reason.as_str())
                                            ),
                                        );
                                        flush_history(&mut transcript, &mut surface, &requester);
                                    }
                                }
                                if let HostReadiness::Failed { message } = &state {
                                    session.notice(
                                        &mut transcript,
                                        format!(
                                            "Context start failed: {message} Submitting again will retry."
                                        ),
                                    );
                                    flush_history(&mut transcript, &mut surface, &requester);
                                }
                                session.readiness = Some(state.clone());
                                if matches!(state, HostReadiness::Ready | HostReadiness::Degraded { .. }) {
                                    // Cold startup skipped read-only goal projection.
                                    // Durable session state remains available without context.
                                    let _ = host.goal_op("get", None).await;
                                }
                                // The home screen opened before the context
                                // had a session list; fill it in once ready.
                                if matches!(state, HostReadiness::Ready | HostReadiness::Degraded { .. })
                                    && session.proj.home_refresh
                                    && session.proj.picker.as_ref().is_some_and(|p| {
                                        p.kind == crate::tui_projects::PickKind::Home
                                            && p.picker.query().is_empty()
                                    })
                                {
                                    open_project_picker(
                                        &host, &mut session, crate::tui_projects::PickKind::Home,
                                    )
                                    .await;
                                }
                                last_readiness = Some(state);
                            }
                        }
                        requester.schedule_frame();
                    }
                    Err(_) => {
                        // Sender dropped: this host will never report again.
                        readiness_rx = None;
                    }
                }
            }

            _ = startup_tick.tick(), if matches!(
                session.readiness,
                Some(HostReadiness::StartingContext)
            ) => {
                requester.schedule_frame();
            }

            _ = pty_tick.tick(), if session.pty.is_some() => {
                pty_poll(&host, &mut session, &mut transcript).await;
                pty_show_partial(&mut composer, &session);
                requester.schedule_frame();
            }

            _ = paste_tick.tick(), if composer.is_in_paste_burst() => {
                if flush_paste_burst_if_input_drained(&mut composer, &input_rx) {
                    requester.schedule_frame();
                }
                // A flushed burst can move the `@` token too; drain any
                // file-search requests it queued before sleeping again.
            }

            maybe_event = input_rx.recv() => {
                match maybe_event {
                    Some(Ok(raw)) => {
                        let input_received_at = Instant::now();
                        idle_since = input_received_at;
                        if host.input_paused() {
                            // P1-10: events racing the pause window (queued
                            // between the reader's last cycle and its
                            // acknowledgement) are stale from the composer's
                            // point of view — the pausing surface's own
                            // prompts consumed the live keystrokes. Drop them.
                        } else if let Some(event) = translate(raw) {
                            if let TuiEvent::Focus(focused) = &event {
                                notifier.set_focus(*focused);
                            }
                            composer.set_defer_paste_burst_idle_flush(true);
                            handle_event(
                                &host,
                                &event,
                                TuiView { composer: &mut composer, nav: &mut nav, session: &mut session, transcript: &mut transcript, viewed_agent: &mut viewed_agent, paging: &mut paging },
                                &mut surface,
                                &interjections,
                                LoopState { slots: TurnSlots { pending_echoes: &mut pending_echoes, turn: &mut turn }, should_exit: &mut should_exit },
                                &requester,
                            )
                            .await;
                            session.composer_has_text = !composer.is_empty();
                            if session.proj.settings_dirty {
                                session.proj.settings = host.tui_settings();
                                theme = Theme::new(
                                    effective_background(&session.proj.settings.theme, profile.background),
                                    profile.capabilities.color_depth,
                                );
                                session.theme = theme;
                                transcript.set_theme(&theme);
                                composer.set_vim_enabled(session.proj.settings.vim);
                                notifier = build_notifier(
                                    &session.proj.settings.notify,
                                    &std::env::current_dir().unwrap_or_default(),
                                );
                                session.proj.settings_dirty = false;
                            }
                            composer.set_defer_paste_burst_idle_flush(false);
                        }
                        requester.record_input_latency(input_received_at.elapsed());
                    }
                    // A poll/read error or a closed channel both mean input
                    // is gone (e.g. stdin closed under a supervisor) --
                    // exit cleanly rather than spin.
                    Some(Err(_)) | None => should_exit = true,
                }
                // A command surface may have asked for a route picker
                // (e.g. `/model`, `/effort` executed above); consume the
                // one-shot request and open over the real catalog.
                if let Some(request) = host.take_picker_request() {
                    service_picker_request(&host, request, TuiView { composer: &mut composer, nav: &mut nav, session: &mut session, transcript: &mut transcript, viewed_agent: &mut viewed_agent, paging: &mut paging }, &mut surface, turn.is_some(), &requester).await;
                }
                if !picker_open(&session) {
                    if let Some(request) = host.take_startup_picker() {
                        service_picker_request(&host, request, TuiView { composer: &mut composer, nav: &mut nav, session: &mut session, transcript: &mut transcript, viewed_agent: &mut viewed_agent, paging: &mut paging }, &mut surface, turn.is_some(), &requester).await;
                    }
                }
                // A new approval request enqueued while handling this event
                // (rare — requests normally arrive via the polled feed, but
                // a local effect can raise one): quarantine whatever input
                // is still buffered so nothing typed against the pre-modal
                // screen can reach the armed overlay.
                if session.take_input_quarantine() {
                    quarantine_approval_input(&input_pause, &mut input_rx, &mut session, &mut transcript);
                }
                // A blocking command (e.g. /onboard) paused input and ran its
                // own prompts while THIS loop was blocked, so the drain check
                // above could not run during it. The host records that a drain
                // is owed; when the command returns, drop every stale event
                // queued before/around the ACKNOWLEDGED pause window so the
                // composer never replays keystrokes the user typed at a prompt
                // that has moved on.
                if host.take_input_drain() {
                    while input_rx.try_recv().is_ok() {}
                }
            }

            _ = draw_rx.recv() => {
                render(
                    &host,
                    &mut term,
                    &mut surface,
                    TuiView { composer: &mut composer, nav: &mut nav, session: &mut session, transcript: &mut transcript, viewed_agent: &mut viewed_agent, paging: &mut paging },
                    RenderContext { theme: &theme, layout, requester: &requester },
                    &mut render_state,
                );
                if render_state.welcome_shown {
                    if let Some(root) = pending_trust_root.take() {
                        session.pending_trust = Some(root);
                        requester.schedule_immediate();
                    }
                }
            }

            (result, panicked) = wait_turn(&mut turn), if turn.is_some() => {
                turn = None;
                composer.set_streaming(false);
                let summary = session.take_turn_summary();
                session.working_started = None;
                session.live_tail_until = Some(Instant::now() + Duration::from_secs(10));
                session.working_signal = None;
                exit_code = result;
                turn_task_panicked |= panicked;
                if panicked {
                    // The panic hook already left raw mode for this recovered
                    // panic; the loop keeps running, so take the terminal back.
                    rearm_terminal();
                    requester.schedule_immediate();
                }
                session.clear_interaction();

                // Drain the events the turn produced between the last
                // maintenance tick and settle, so the tail (final deltas,
                // tool results, approvals) lands immediately instead of
                // waiting for the next poll — which idle gating may never
                // run once no producer remains.
                // Settle any in-flight maintenance poll first so the cursor
                // advances once and queued host events are not dropped.
                let mut tail_events = match timeline_poll.take() {
                    Some(poll) => poll.await,
                    None => Vec::new(),
                };
                tail_events.extend(host.poll_timeline_events().await);
                refresh_deny_rules(&host, &mut session, &tail_events).await;
                if !tail_events.is_empty() {
                    for event in tail_events {
                        record_polled_event(
                            &mut session,
                            &mut transcript,
                            &mut pending_echoes,
                            event,
                        );
                    }
                    flush_history(&mut transcript, &mut surface, &requester);
                    session.clear_interaction();
                    // Stage-3 modal quarantine: a request folded in above
                    // armed the overlay; keystrokes buffered before its
                    // first draw must be dropped, never replayed into it.
                    if session.take_input_quarantine() {
                        quarantine_approval_input(&input_pause, &mut input_rx, &mut session, &mut transcript);
                    }
                }
                // The turn is over: re-read the agent tree so subagents it spawned (and their
                // final state) show in the list under the composer.
                host.refresh_nav(&mut nav, false).await;
                // A background shell or task the turn left running shows in the panel under the
                // composer now, not at the next tick (none comes once the panel is empty).
                {
                    let running_session = host.current_session().unwrap_or_else(|| session.active_session.clone());
                    session.subagents.set_running(host.running_work(&running_session).await);
                    requester.schedule_immediate();
                }
                // The turn is over: nothing in it is still moving, so a dangling
                // call or already-answered card must not keep `/new` disabled.
                session.timeline.settle_open_entries();
                session.settle_reasoning(&mut transcript);
                // Every terminal state is visible: a turn that ended with no
                // answer, tool, notice or failure must not look like success.
                if !session.turn_outcome_seen
                    && session.failed_hold.is_none()
                    && session.pending_question.is_none()
                    && session.pending_plan.is_none()
                {
                    session.notice(
                        &mut transcript,
                        if exit_code == 0 {
                            "Turn ended with no response from the model. Try again or switch model."
                        } else {
                            "Turn ended without a response and without an error report."
                        },
                    );
                    flush_history(&mut transcript, &mut surface, &requester);
                }
                session.turn_outcome_seen = true;
                if let Some(request) = host.take_picker_request() {
                    service_picker_request(&host, request, TuiView { composer: &mut composer, nav: &mut nav, session: &mut session, transcript: &mut transcript, viewed_agent: &mut viewed_agent, paging: &mut paging }, &mut surface, turn.is_some(), &requester).await;
                }
                if !picker_open(&session) {
                    if let Some(request) = host.take_startup_picker() {
                        service_picker_request(&host, request, TuiView { composer: &mut composer, nav: &mut nav, session: &mut session, transcript: &mut transcript, viewed_agent: &mut viewed_agent, paging: &mut paging }, &mut surface, turn.is_some(), &requester).await;
                    }
                }

                // Each drained entry is a `Directive`, not bare text: the kind
                // the user meant survives all the way here, so a cancel can
                // never be run as a steer. Order is FIFO, and a directive that
                // stops the turn discards everything queued behind it -- once
                // the user has said "stop", the messages they typed before
                // that are no longer requests they want carried out.
                //
                // P1-7: with immediate-interrupt semantics this arm normally
                // sees Steers only (Cancel/Reprompt act at enqueue time), but
                // every kind stays handled here so a directive queued in a
                // race window can never be silently dropped.
                //
                // A follow-up is spawned as the next in-flight turn and NOT
                // awaited inside this branch: awaiting its JoinHandle here
                // would hold the whole select! loop for the turn's duration,
                // freezing input, rendering, and cancellation until the
                // follow-up finished. Remaining directives stay queued and
                // are serviced when that turn ends.
                if pending_followups.is_empty() {
                    if let Some(handle) = send_queued(
                        &host, &interjections, &mut session, &mut transcript,
                        &mut pending_echoes, &mut composer,
                    ) {
                        turn = Some(handle);
                    }
                }
                if let Some(directive) = pending_followups.pop_front() {
                    match directive {
                        Directive::Steer(framed) | Directive::Reprompt(framed) => {
                            // The raw user text was already echoed at enqueue.
                            pending_echoes.push_back(framed.clone());
                            if let Some(note) = crate::tui_image_input::attachment_notice(
                                &framed,
                                host.active_directory().as_deref().map(std::path::Path::new),
                            ) {
                                session.notice(&mut transcript, note);
                            }
                            composer.set_streaming(true);
                            session.working_started = Some(Instant::now());
                            session.working_signal = None;
                            session.begin_turn_status();
                            turn = Some(host.spawn_turn(framed));
                        }
                        // A cancelled turn has no reader left to deliver to;
                        // the text was recorded in the transcript when it was
                        // typed. Nothing is sent to the model.
                        Directive::Cancel => {
                            session.notice(&mut transcript, "Turn cancelled.");
                            pending_followups.clear();
                        }
                    }
                }
                if let Some(summary) = summary {
                    session.notice(&mut transcript, summary);
                }
                // S:I10 — nothing is in flight now (unless a steer just
                // spawned a follow-up), so the popup's disabled reasons are
                // rebuilt from the registry against the new turn state.
                composer.set_queued_count(interjections.len());
                session.queued_preview = interjections.texts();
                refresh_completion_catalog(&mut composer, &session, turn.is_some());
                requester.schedule_frame();
            }

            // The maintenance tick is enabled only while a producer or
            // pending work exists: an in-flight turn, an open agent view,
            // unpaged evictions, or an already-connected service feed.
            // Otherwise the loop sleeps on real events instead of polling a
            // feed that cannot produce (or autostarting a daemon to watch).
            (query, matches) = async {
                match file_search.as_mut() {
                    Some(search) => search.as_mut().await,
                    None => std::future::pending().await,
                }
            }, if file_search.is_some() => {
                file_search = None;
                composer.on_file_search_result(query, matches);
                requester.schedule_frame();
            }

            (query, hits) = async {
                match content_search.as_mut() {
                    Some(search) => search.as_mut().await,
                    None => std::future::pending().await,
                }
            }, if content_search.is_some() => {
                content_search = None;
                let rows = hits
                    .into_iter()
                    .map(|(id, title, snippet)| {
                        let title = if title.trim().is_empty() { id.clone() } else { title };
                        let snippet: String = snippet.chars().filter(|c| !c.is_control()).take(100).collect();
                        (rightkit_terminal_ui::nav::SessionSummary { id: rightkit_terminal_ui::nav::SessionId(id), name: title }, snippet)
                    })
                    .collect();
                nav.set_content_matches(&query, rows);
                content_query_done = query;
                requester.schedule_frame();
            }

            _ = content_tick.tick(), if nav.sessions_picker_open() => {
                let typed = nav.session_query().to_string();
                if typed != content_query_seen.0 {
                    content_query_seen = (typed.clone(), Instant::now());
                    content_query_done.clear();
                } else if content_search.is_none()
                    && typed.chars().count() >= 3
                    && typed != content_query_done
                    && content_query_seen.1.elapsed() >= Duration::from_millis(300)
                {
                    let source = &host;
                    content_search = Some(Box::pin(async move {
                        let hits = source.search_session_content(&typed).await;
                        (typed, hits)
                    }));
                }
            }

            timeline_events = async {
                match timeline_poll.as_mut() {
                    Some(poll) => poll.as_mut().await,
                    None => std::future::pending().await,
                }
            }, if timeline_poll.is_some() => {
                timeline_poll = None;
                refresh_deny_rules(&host, &mut session, &timeline_events).await;
                if !timeline_events.is_empty() {
                    idle_since = Instant::now();
                    // Subagent spawn/finish changes the agent tree behind the list under the
                    // composer; re-read it when the batch carries such an event.
                    let roster_changed = timeline_events.iter().any(is_roster_event);
                    for event in timeline_events {
                        record_polled_event(
                            &mut session,
                            &mut transcript,
                            &mut pending_echoes,
                            event,
                        );
                    }
                    flush_history(&mut transcript, &mut surface, &requester);
                    requester.record_timeline(session.timeline.len(), session.timeline.evicted());
                    if session.take_input_quarantine() {
                        quarantine_approval_input(&input_pause, &mut input_rx, &mut session, &mut transcript);
                    }
                    if roster_changed {
                        host.refresh_nav(&mut nav, turn.is_some()).await;
                    }
                    requester.schedule_frame();
                }
            }

            // The diff pane's `git diff` runs on a thread; collect it here so typing never waits on it.
            _ = diff_tick.tick(), if session.panes.diff_pending() => {
                if let Some(action) = session.panes.poll_diff() {
                    show_pane_action(action, &mut session, &mut transcript, &mut surface, &requester);
                    requester.schedule_immediate();
                }
            }

            _ = stream_tick.tick(), if turn.is_some() && timeline_poll.is_none() => {
                timeline_poll = Some(Box::pin(host.poll_timeline_events()));
            }

            _ = pacer_tick.tick(), if session.pacer.pending() => {
                let ready = session.pacer.tick(Instant::now());
                if !ready.is_empty() {
                    session.apply_assistant_text(&mut transcript, &ready);
                    requester.schedule_frame();
                }
            }

            _ = status_tick.tick(), if !session.proj.settings.statusline_command.is_empty() => {
                let route = host.committed_route();
                let payload = serde_json::json!({
                    "model": route.model.unwrap_or_default(),
                    "cwd": host.active_directory().unwrap_or_default(),
                    "session_id": session.active_session.clone(),
                    "context_percent": session.context_fraction.map(|fraction| (fraction * 100.0).round()),
                    "cost_usd": session.cost_usd,
                    "permission_mode": host.permission_mode().display_label(),
                });
                let cwd = host.active_directory().map(std::path::PathBuf::from).unwrap_or_default();
                let command = session.proj.settings.statusline_command.clone();
                session.status_script.refresh(&command, &cwd, &payload);
                let line = session.status_script.line();
                if line != last_status_line {
                    last_status_line = line;
                    requester.schedule_frame();
                }
            }

            _ = plugin_tick.tick() => {
                let now = Instant::now();
                if session.plugin_slots.list_due(now) {
                    let specs = tokio::time::timeout(Duration::from_secs(5), host.plugin_ui_slots()).await.unwrap_or_default();
                    session.plugin_slots.set_specs(specs, now);
                }
                while let Some(slot_id) = session.plugin_slots.next_due(now) {
                    let out = tokio::time::timeout(Duration::from_secs(5), host.plugin_slot_output(&slot_id)).await.ok().flatten();
                    session.plugin_slots.apply_output(&slot_id, out.as_deref(), Instant::now());
                }
                for toast in session.plugin_slots.take_toasts() {
                    session.notice(&mut transcript, toast);
                    requester.schedule_frame();
                }
                let footer = session.plugin_slots.footer_part();
                if footer != last_plugin_footer {
                    last_plugin_footer = footer;
                    requester.schedule_frame();
                }
            }

            // `!cmd` stream/settle tick; enabled only while one is running.
            _ = shell_tick.tick(), if rightkit_terminal_ui::user_shell::is_active() => {
                drain_user_shell(&mut composer, &mut session, &mut transcript, &mut surface, &requester);
            }

            _ = maintenance.tick(), if turn.is_some()
                || !session.subagents.is_empty()
                || viewed_agent.is_some()
                || transcript.evicted_count() > paging.paged_through_evictions
                || host.external_feed_available() => {
                requester.record_maintenance_tick();
                let running_session = host.current_session().unwrap_or_else(|| session.active_session.clone());
                let running = host.running_work(&running_session).await;
                if !running.is_empty() || !session.subagents.is_empty() || viewed_agent.is_some() {
                    idle_since = Instant::now();
                }
                session.subagents.set_running(running);
                // S:I3: fold raw active-session daemon events through the
                // typed reducer. Agent transcript viewing remains a distinct,
                // display-only projection below; it must not erase tool,
                // approval, route, task, or check event kinds.
                if timeline_poll.is_none() {
                    timeline_poll = Some(Box::pin(host.poll_timeline_events()));
                }
                if let Some(request) = host.take_picker_request() {
                    service_picker_request(&host, request, TuiView { composer: &mut composer, nav: &mut nav, session: &mut session, transcript: &mut transcript, viewed_agent: &mut viewed_agent, paging: &mut paging }, &mut surface, turn.is_some(), &requester).await;
                }
                if !picker_open(&session) {
                    if let Some(request) = host.take_startup_picker() {
                        service_picker_request(&host, request, TuiView { composer: &mut composer, nav: &mut nav, session: &mut session, transcript: &mut transcript, viewed_agent: &mut viewed_agent, paging: &mut paging }, &mut surface, turn.is_some(), &requester).await;
                    }
                }
                // P1-5: while an agent view is open, poll for NEW events after
                // the host's per-agent cursor and append them. Reading history
                // never pauses or owns the viewed worker.
                if let Some(id) = viewed_agent.clone() {
                    if let Some(lines) = host.poll_agent_transcript(&id).await {
                        if !lines.is_empty() {
                            session.show_agent_text(&mut transcript, lines.join("\n"));
                            flush_history(&mut transcript, &mut surface, &requester);
                        }
                        requester.schedule_frame();
                    }
                }
                // P2-5: evicted content must stay visible in terminal
                // scrollback while RSS stays bounded: salvage anything
                // evicted before it was ever shown.
                let (width, _) = surface.screen_size();
                // Keep resident overflow until inline scrollback is writable;
                // alternate-screen/modal states must not consume unseen rows.
                if surface.can_insert_history() {
                    let salvaged = transcript.drain_eviction_overflow_lines(width);
                    insert_scrollback_lines(&mut surface, &salvaged);
                }
                // An evicted entry is already in the terminal's scrollback: it was either flushed
                // there while it was live or salvaged just above. This used to fetch the newest page
                // of the stored chat as well and append it to the scrollback, which wrote lines the
                // person had already seen a second time (first of all `[user] <prompt>`, issue 542),
                // and out of order. Older stored history is read in the Ctrl+T reader, which pages
                // it in place (A026, below). Note the evictions as handled so the tick can rest.
                paging.paged_through_evictions = transcript.evicted_count();
                // A026: the full-screen transcript reader asks for an older
                // durable page when scrolled to its top; prepend what arrives.
                if let Some(inspection) = session.inspection.as_mut() {
                    if let Some(request) = inspection.take_older_request() {
                        match host
                            .fetch_older_history_page(request.before_seq, request.limit)
                            .await
                        {
                            Ok(page) => {
                                let lowest = next_paging_cursor(&page);
                                let lines = page
                                    .iter()
                                    .filter_map(|entry| entry.line.clone())
                                    .collect();
                                inspection.older_page_loaded(lines, lowest);
                            }
                            Err(_) => inspection.older_page_failed(),
                        }
                        requester.schedule_frame();
                    }
                }
                // S:I7 — only an animating mode repaints on a timer while a
                // turn is in flight. Plain/ReducedMotion repaint on real
                // change (a keystroke, a turn ending) and never for motion's
                // sake; the scheduler coalesces whatever is requested.
                if turn.is_some() {
                    requester.schedule_frame();
                }
            }
        }
        if let Some(query) = composer.drain_file_search_requests().into_iter().last() {
            file_search = None; // Drop stale query before admitting its replacement.
            if !query.is_empty() {
                let source = &host;
                file_search = Some(Box::pin(async move {
                    let matches = source.file_search(&query).await;
                    (query, matches)
                }));
            }
        }
    }
    drop(file_search);
    drop(content_search);
    drop(timeline_poll);
    let _ = notifier.clear_title(&mut io::stdout());

    // R10: quitting closes every open card as `detached` before the turn is
    // cancelled.
    {
        let approvals: Vec<(String, String)> = session
            .approval_overlay
            .pending_requests()
            .map(|request| (request.session_id.clone(), request.request_id.clone()))
            .collect();
        let questions: Vec<String> = session
            .pending_question
            .iter()
            .map(|pending| pending.question_id.clone())
            .collect();
        let plans: Vec<String> = session
            .pending_plan
            .iter()
            .map(|pending| pending.plan_id.clone())
            .collect();
        if !(approvals.is_empty() && questions.is_empty() && plans.is_empty()) {
            host.decline_open_interactions_as_detached(approvals, questions, plans)
                .await;
        }
    }
    if let Err(error) = cancel_active_turn(&host, &mut turn).await {
        eprintln!("{error}");
        return 1;
    }
    // R4: 0 after a normal quit whatever the last turn did; 1 for a panicked
    // turn task or a failed final cancel (above). Terminal-setup failures
    // return 1 and launch validation errors 2 before this point.
    i32::from(turn_task_panicked)
}

/// Keep a delayed paste burst intact while the input reader still has events
/// queued. Rendering maintenance can lag behind a ConPTY burst; flushing at
/// that boundary would classify one paste as several ordinary fragments.
pub(super) fn flush_paste_burst_if_input_drained(
    composer: &mut Composer,
    input_rx: &mpsc::Receiver<io::Result<ct_event::Event>>,
) -> bool {
    if !input_rx.is_empty() {
        return false;
    }
    composer.flush_paste_burst_if_due()
}

/// Await the in-flight turn if there is one; otherwise never resolves, so it
/// is safe as a `select!` branch gated on `turn.is_some()`. Returns the turn's
/// code and whether its task panicked.
pub(super) async fn wait_turn(turn: &mut Option<JoinHandle<i32>>) -> (i32, bool) {
    match turn {
        Some(handle) => match handle.await {
            Ok(code) => (code, false),
            Err(_) => (1, true),
        },
        None => std::future::pending().await,
    }
}

pub(super) async fn cancel_active_turn(
    host: &impl TurnHost,
    turn: &mut Option<JoinHandle<i32>>,
) -> Result<(), String> {
    if turn.is_some() {
        // The cancel is requested at once; waiting for the engine to settle must not hold the event loop (typing,
        // redraw) for the engine's own 10 s bound when a tool or provider ignores the interrupt. A press that
        // times out leaves the turn running; the next press asks again.
        tokio::time::timeout(Duration::from_secs(2), host.cancel_turn())
            .await
            .map_err(|_| {
                "Cancel requested; the engine is still stopping the turn. Press Ctrl-C again to keep waiting."
                    .to_string()
            })??;
        if let Some(handle) = turn.take() {
            handle.abort();
            let _ = handle.await;
        }
    }
    Ok(())
}

/// The fixed area ratatui owns: the surface's own inline viewport when
/// showing the composer, or the whole screen while a modal has taken the
/// alternate buffer. Recomputed every render rather than cached, since the
/// surface is the single source of truth for this geometry.
pub(super) fn inline_rect(surface: &Surface) -> Rect {
    let (width, _) = surface.screen_size();
    let viewport = surface.viewport();
    Rect {
        x: 0,
        y: viewport.top,
        width,
        height: viewport.height.max(1),
    }
}

/// The total inline row budget: how tall the live region needs to be to show
/// the prompt affordance, the status chrome, and the live transcript tail.
///
/// This is the fix for the "bare startup" defect: the old code sized the
/// surface to `composer.desired_height`, which returned the composer's
/// maximum unconditionally, so the whole viewport was composer and nothing
/// above it could ever render. Here the composer's content-aware height is
/// one term alongside real chrome and live-output rows.
pub(super) fn inline_viewport_height(
    composer: &Composer,
    session: &SessionState,
    transcript: &mut Transcript,
    theme: &Theme,
    width: u16,
    screen_height: u16,
) -> u16 {
    let composer_rows = composer.desired_height(width, screen_height);
    if session.model_picker.is_some()
        || session.providers_picker.is_some()
        || session.repository_picker.is_some()
        || session.rewind.is_some()
        || session.proj.picker.is_some()
        || session.approval_overlay.current_request().is_some()
        || session.pending_question.is_some()
        || session.pending_plan.is_some()
        || session.pending_trust.is_some()
    {
        return screen_height
            .saturating_sub(1)
            .max(composer_rows)
            .min(screen_height);
    }
    // Input frame: a rule above the composer plus the footer row,
    // the working line, and the live subagent list (D16) when it has agents.
    let chrome = COMPOSER_CHROME_ROWS
        + u16::from(session.working_started.is_some() || session.failed_hold.is_some())
        + session.subagents.rows();
    // The live tail — typed cells plus transcript — may use the viewport
    // height left after the composer and chrome, so a long streamed answer
    // shows in full; the composer always keeps its own rows.
    // One row is always left above the viewport: a viewport that fills the whole screen cannot
    // take the finished answer into scrollback (`Surface::can_insert_history`), and the long answer
    // that filled it would then be lost from the terminal's history.
    let tail_cap = screen_height
        .saturating_sub(composer_rows + chrome + 1)
        .max(4);
    let cells = session.live_cell_lines(width, theme).len() as u16
        + session.queue_list_lines(width, theme).len() as u16;
    let tail = transcript
        .live_tail_height(width, tail_cap.saturating_sub(cells))
        .saturating_add(cells)
        .min(tail_cap);
    composer_rows + chrome + tail
}

/// The view state the interactive loop's handlers work on together: the composer, the
/// navigation, the session, the transcript, the agent being viewed and the history paging.
pub(super) struct TuiView<'a> {
    pub(super) composer: &'a mut Composer,
    pub(super) nav: &'a mut NavView,
    pub(super) session: &'a mut SessionState,
    pub(super) transcript: &'a mut Transcript,
    pub(super) viewed_agent: &'a mut Option<AgentId>,
    pub(super) paging: &'a mut HistoryPaging,
}

/// The turn slots a prompt submission touches: the echoes still expected back from the host and
/// the handle of the turn in flight.
pub(super) struct TurnSlots<'a> {
    pub(super) pending_echoes: &'a mut std::collections::VecDeque<String>,
    pub(super) turn: &'a mut Option<JoinHandle<i32>>,
}

/// What an event handler may change about the loop itself: the turn slots and the request to
/// leave the loop.
pub(super) struct LoopState<'a> {
    pub(super) slots: TurnSlots<'a>,
    pub(super) should_exit: &'a mut bool,
}

/// What a frame is drawn with: the theme, the layout mode and the frame requester.
pub(super) struct RenderContext<'a> {
    pub(super) theme: &'a Theme,
    pub(super) layout: LayoutMode,
    pub(super) requester: &'a FrameRequester,
}

/// What the renderer last put on the screen, so a geometry transition can
/// reconcile old and new footprints exactly once instead of resizing the
/// terminal every frame and silently dropping the failure modes that matter.
#[derive(Default)]
pub(super) struct RenderState {
    /// The viewport rect ratatui last drew into (screen coordinates).
    pub(super) rect: Option<Rect>,
    /// The screen mode the last draw happened in.
    pub(super) mode: Option<ScreenMode>,
    /// The terminal size the last draw was against — distinguishes a pure
    /// viewport move (reclaim/erase released rows) from a terminal resize
    /// (the terminal itself already reflowed; only stale-band cleanup is ours).
    pub(super) screen: Option<(u16, u16)>,
    /// The last reported resize/draw failure; dedupes the notice so a
    /// persistently failing terminal produces one notice, not one per frame.
    pub(super) last_error: Option<String>,
    /// The launch welcome box has been written to scrollback.
    pub(super) welcome_shown: bool,
    /// Text of every row of the frame last drawn. A width-changing resize
    /// makes the terminal wrap those rows, pushing the old viewport's top up
    /// by the wrapped rows above the cursor; the stale-paint clear must start
    /// at that real top or the live tail is left painted twice. Only the Windows
    /// resize path reads it.
    #[cfg(windows)]
    pub(super) drawn_rows: Vec<String>,
    /// Plain text of the newest rows inserted into scrollback. A row that
    /// matches both the old frame and one of these is real history (the live
    /// tail it once was got flushed), never stale paint to erase.
    pub(super) recent_history: std::collections::VecDeque<String>,
}

/// Rows a width-shrinking reflow adds above the cursor: every row of the
/// previous frame above the cursor's row that is wider than `new_cols` wraps
/// onto `ceil(width / new_cols) - 1` more rows.
#[cfg(windows)] // called only from the #[cfg(windows)] resize path; dead on this target; see clippy sweep
pub(super) fn reflow_rows_above(drawn_rows: &[String], cursor_row: usize, new_cols: u16) -> u16 {
    use rightkit_terminal_ui::transcript::wrap::display_width;
    if new_cols == 0 {
        return 0;
    }
    drawn_rows
        .iter()
        .take(cursor_row)
        .map(|row| {
            let width = u16::try_from(display_width(row)).unwrap_or(u16::MAX);
            width.saturating_sub(1) / new_cols
        })
        .fold(0u16, u16::saturating_add)
}

/// Blank rows sitting between the transcript above and the viewport at `top`,
/// beyond the one spacer row a message leaves. A resize that moves the viewport
/// but not the history (the terminal keeps content top-anchored) opens this
/// gap; the caller slides the history down over it. Zero when nothing above is
/// blank-separated, when no transcript is above at all (a short session whose
/// top is empty), or when a row cannot be read.
#[cfg(windows)] // called only from the #[cfg(windows)] resize path; dead on this target; see clippy sweep
pub(super) fn blank_gap_above(top: u16, read_row: impl Fn(u16) -> Option<String>) -> u16 {
    let mut blank_run = 0u16;
    for row in (0..top).rev() {
        match read_row(row) {
            Some(text) if text.trim().is_empty() => blank_run += 1,
            Some(_) => return blank_run.saturating_sub(1),
            None => return 0,
        }
    }
    0
}

/// Rows the cursor-displacement estimate can miss: how a console wraps a row
/// that was written with trailing spaces is not knowable from the drawn
/// text, so the estimate can land below the real old top and leave the first
/// rows of the old viewport painted. Walk up from `estimate`, and extend the
/// top over every row that still shows a piece of the old frame (each old row
/// cut into `new_cols`-wide segments, which is how a reflow lays it out),
/// skipping blank rows, stopping at the first row that is something else.
#[cfg(windows)] // called only from the #[cfg(windows)] resize path; dead on this target; see clippy sweep
pub(super) fn stale_top_above(
    estimate: u16,
    old_rows: &[String],
    new_cols: u16,
    history: &std::collections::VecDeque<String>,
    read_row: impl Fn(u16) -> Option<String>,
) -> u16 {
    use rightkit_terminal_ui::transcript::wrap::display_width;
    const MAX_ROWS: u16 = 16;
    if new_cols == 0 {
        return estimate;
    }
    let mut segments: std::collections::HashSet<String> = std::collections::HashSet::new();
    for row in old_rows {
        let mut segment = String::new();
        let mut used = 0usize;
        for ch in row.chars() {
            let w = display_width(&ch.to_string());
            if used + w > usize::from(new_cols) {
                let piece = segment.trim().to_string();
                if !piece.is_empty() {
                    segments.insert(piece);
                }
                segment.clear();
                used = 0;
            }
            segment.push(ch);
            used += w;
        }
        let piece = segment.trim().to_string();
        if !piece.is_empty() {
            segments.insert(piece);
        }
    }
    let mut top = estimate;
    let mut row = estimate;
    for _ in 0..MAX_ROWS {
        if row == 0 {
            break;
        }
        row -= 1;
        let Some(text) = read_row(row) else {
            break;
        };
        let text = text.trim();
        if text.is_empty() {
            continue;
        }
        if history.iter().any(|h| h == text) {
            break;
        }
        if segments.contains(text) {
            top = row;
        } else {
            break;
        }
    }
    top
}

/// Blank the rows the previous footprint released but the new one does not
/// cover. Those rows still show the previous frame's painted cells; leaving
/// them is the "old prompt stays visible at the old position while a new one
/// draws at the new position" artifact. Row erases only: real scrollback
/// above the footprint belongs to the terminal and is never cleared by us.
///
/// Released rows exist on BOTH sides now that the viewport is not
/// bottom-anchored: moving up (growth overflow, screen shrink) releases a
/// band below the new footprint, and a history slide moving down releases a
/// band above it.
///
/// `history_slide` is how many rows a scroll-region history insertion
/// physically pushed the screen band down. The slide moves the old
/// footprint's paint with everything at and below `old.y`, so the stale
/// band's screen coordinates are `[old.y + slide, old.bottom() + slide)` --
/// not `old` itself. The `slide` rows at `old.y..old.y + slide` hold the
/// inserted history tail and are spared by starting the stale band there;
/// the slide-shifted rows at `old.bottom()..old.bottom() + slide` carry the
/// released tail (the streamed cell and composer prompt the settled frame
/// shrank off) and must be erased too.
pub(super) fn erase_released_rows(
    writer: &mut impl Write,
    old: Rect,
    new: Rect,
    history_slide: u16,
) -> io::Result<()> {
    // Screen coordinates of the stale paint band after the slide moved it.
    // With no pending slide this is `old` unchanged.
    let stale_top = old.y.saturating_add(history_slide);
    let stale_bottom = old.bottom().saturating_add(history_slide);
    // Rows above the new top the (slid) footprint painted.
    for row in stale_top..new.y.min(stale_bottom) {
        write!(writer, "\x1b[{};1H\x1b[K", row + 1)?;
    }
    // Rows below the new bottom the (slid) footprint painted (released when
    // the viewport moved up or shrank upward off them).
    for row in new.bottom().max(stale_top)..stale_bottom {
        write!(writer, "\x1b[{};1H\x1b[K", row + 1)?;
    }
    Ok(())
}

/// Surface a resize/draw failure in the transcript exactly once per distinct
/// message, then keep trying — a transient PTY stall must not kill the UI,
/// and a persistent one must not spin silently.
pub(super) fn note_render_fault(
    state: &mut RenderState,
    session: &mut SessionState,
    transcript: &mut Transcript,
    msg: String,
) {
    if state.last_error.as_deref() != Some(msg.as_str()) {
        session.notice(transcript, format!("render: {msg}"));
        state.last_error = Some(msg);
    }
}

/// Feed [`NavView`] from the session/agent state this host actually has.
///
/// There is no daemon feed yet, so the honest model is exactly one root
/// session (this one) and one agent (the local turn's root). Feeding it is
/// what makes `/sessions` and `/agents` render real content instead of an
/// empty list. Called whenever a picker is about to open, so the running/
/// done state always reflects whether a turn is in flight right now.
pub(super) fn refresh_nav(nav: &mut NavView, turn_in_flight: bool, model: &str) {
    let session = SessionSummary {
        id: SessionId(LOCAL_SESSION_ID.to_string()),
        name: "this session".to_string(),
    };
    nav.set_sessions(vec![session.clone()], Some(session));
    nav.set_tree(AgentNode {
        id: AgentId(LOCAL_AGENT_ID.to_string()),
        name: "root agent".to_string(),
        model: model.to_string(),
        elapsed_cost: String::new(),
        state: if turn_in_flight {
            AgentState::Running
        } else {
            AgentState::Done
        },
        children: Vec::new(),
    });
}

/// Public local-stub feed, so a daemon-backed host can fall back to it when
/// the daemon is unreachable (e.g. `EngineTurnHost::refresh_nav`). `model`
/// is the caller's truthful label — the resolved model when known, else the
/// configured provider — never a fabricated value.
pub fn feed_local_stub(nav: &mut NavView, turn_in_flight: bool, model: &str) {
    refresh_nav(nav, turn_in_flight, model);
}

/// S:I10 — local effect rows for the completion catalog, with their distinct
/// descriptions & disabled reasons. Shared grammar rows join these below.
pub(super) fn command_effect_catalog(busy: bool, redo_available: bool) -> Vec<CompletionCandidate> {
    CommandEffect::ALL
        .iter()
        .map(|effect| {
            let candidate = CompletionCandidate::new(effect.name(), effect.description())
                .with_aliases(effect.aliases().iter().copied());
            match effect {
                // Refused outright by `apply_command_effect`: the durable
                // turn ledger is readable from this host, not truncatable.
                CommandEffect::Rewind if busy => candidate.disabled("a turn is in flight"),
                // `/undo` needs a quiet session; `/redo` only exists until a
                // new turn runs.
                CommandEffect::Undo if busy => candidate.disabled("a turn is in flight"),
                CommandEffect::Redo if busy => candidate.disabled("a turn is in flight"),
                CommandEffect::Redo if !redo_available => {
                    candidate.disabled("nothing to redo: run /undo first")
                }
                // A turn in flight owns the session handle; `apply_command_effect`
                // refuses `New` while one is running.
                CommandEffect::New if busy => candidate.disabled("a turn is in flight"),
                _ => candidate,
            }
        })
        .collect()
}

/// CG-A01 — project interactive entries from shared grammar into popup rows.
///
/// Command effects retain ownership of their distinct session semantics, so
/// their names do not get a second row from the older `/clear` grammar entry.
pub(super) fn shared_command_catalog(busy: bool) -> Vec<CompletionCandidate> {
    crate::cli::command_registry::entries_for_surface(false)
        .filter(|entry| CommandEffect::resolve(entry.name.trim_start_matches('/')).is_none())
        .map(|entry| {
            let candidate =
                CompletionCandidate::new(entry.name.trim_start_matches('/'), entry.summary())
                    .with_aliases(
                        entry
                            .aliases
                            .iter()
                            .map(|alias| alias.trim_start_matches('/')),
                    );
            if busy && !entry.valid_mid_turn {
                candidate.disabled("unavailable while a turn is in flight")
            } else {
                candidate
            }
        })
        .collect()
}

/// S:I10 — rebuild popup catalog from shared grammar plus truthful effects.
///
/// Rebuilt (not merely re-filtered) whenever turn state changes, because a
/// command that cannot run right now has to carry the reason — the popup
/// keeps disabled rows visible rather than hiding them.
pub(super) fn refresh_completion_catalog(
    composer: &mut Composer,
    session: &SessionState,
    turn_in_flight: bool,
) {
    // `has_open_entry` covers work the timeline knows is still moving even
    // when this loop has no handle for it; the handle covers the turn the
    // loop itself spawned.
    let busy = turn_in_flight || session.timeline.has_open_entry();
    let mut catalog = command_effect_catalog(busy, session.redo_available);
    catalog.extend(shared_command_catalog(busy));
    // #132: custom slash commands (`.claude/commands`, `.{app}/commands`, user root).
    catalog.extend(
        crate::custom_commands::popup_rows()
            .into_iter()
            .map(|(name, summary)| CompletionCandidate::new(name, summary)),
    );
    composer.set_completion_catalog(catalog);
}

/// S:I6 — record a route decision whenever the attribution the nav model
/// reports differs from the timeline's latest one.
///
/// Nothing here invents a value: `active_session` is the session this host
/// started on or switched to, and the actor/model come from the agent tree
/// the daemon feed last refreshed. Comparing first keeps one route entry
/// per actual change — recording one per frame would flood the timeline and
/// could never mark a boundary.
pub(super) fn sync_route(nav: &NavView, session: &mut SessionState, transcript: &mut Transcript) {
    // Once daemon attribution arrives, it is authoritative. Nav refreshes may
    // describe a selected child or stale summary and must not manufacture a
    // model boundary over the persisted route decision.
    if session.authoritative_route {
        return;
    }
    let Some(agent) = nav.viewed_agent() else {
        return;
    };
    // "-" is `refresh_nav`'s honest placeholder for "this host does not know
    // the model"; recording it would paint a fabricated attribution.
    if agent.model.is_empty() || agent.model == "-" {
        return;
    }
    let changed = match session.timeline.latest_route() {
        Some((project, model, actor)) => {
            project != session.active_session.as_str()
                || model != agent.model.as_str()
                || actor != agent.name.as_str()
        }
        None => true,
    };
    if changed {
        let project = session.active_session.clone();
        session.record(
            transcript,
            DaemonEvent::RouteDecided {
                project,
                model: agent.model.clone(),
                actor: agent.name.clone(),
            },
        );
        // This route was inferred from nav fallback, not persisted by daemon;
        // keep fallback eligible until an authoritative RouteDecided arrives.
        session.authoritative_route = false;
    }
}

/// D5: the terminal background after the `[tui] theme` preference.
pub(super) fn effective_background(
    setting: &str,
    detected: rightkit_terminal_ui::terminal::Background,
) -> rightkit_terminal_ui::terminal::Background {
    match setting {
        "dark" => rightkit_terminal_ui::terminal::Background::Dark,
        "light" => rightkit_terminal_ui::terminal::Background::Light,
        _ => detected,
    }
}

/// D5: the notifier for the `[tui] notify` preference. An explicit
/// `<PREFIX>_NOTIFY` environment value (the host's own prefix) still wins over the file.
pub(super) fn build_notifier(
    setting: &str,
    cwd: &std::path::Path,
) -> rightkit_terminal_ui::terminal::notify::TerminalNotifier {
    use rightkit_terminal_ui::terminal::notify::{NotifyMethod, TerminalNotifier};
    let env_set = std::env::var(rightkit_agent_config::env_name("NOTIFY"))
        .map(|v| !v.trim().is_empty())
        .unwrap_or(false);
    let method = match setting {
        "bel" => Some(NotifyMethod::Bel),
        "osc9" => Some(NotifyMethod::Osc9),
        "off" => Some(NotifyMethod::Off),
        _ => None,
    };
    match (env_set, method) {
        (false, Some(method)) => {
            let title_enabled = !matches!(
                std::env::var(rightkit_agent_config::env_name("TERMINAL_TITLE"))
                    .ok()
                    .map(|v| v.trim().to_ascii_lowercase())
                    .as_deref(),
                Some("off" | "0" | "false" | "no")
            );
            TerminalNotifier::new(method, title_enabled, cwd)
        }
        _ => TerminalNotifier::from_env(cwd),
    }
}

/// Footer-sized degradation code: the reason's leading identifier (before any
/// `:` detail), capped so the route and model stay visible. The full reason
/// is in the one-time "Context is off (...)" notice.
/// The footer's degraded-context note. The bare code `off` would read
/// "context off · off", so it is said once.
pub(super) fn context_off_note(reason: &str) -> String {
    let code = context_off_code(reason);
    if code.eq_ignore_ascii_case("off") {
        "\u{26a0} context off".to_string()
    } else {
        format!("\u{26a0} context off \u{b7} {code}")
    }
}

/// The footer's note of who hosts Membrane's resident (R26).
pub(super) fn context_host_note(host: &str) -> String {
    format!("context host \u{b7} {host}")
}

pub(super) fn context_off_code(reason: &str) -> String {
    // R21: a typed reason (`off: absent: ...`) shows its token, not the bare `off`.
    if let Some(outcome) =
        rightkit_memory_client::membrane::MembraneOutcome::from_off_reason(reason)
    {
        return outcome.as_str().to_string();
    }
    let code = reason.split(':').next().unwrap_or(reason).trim();
    let code = if code.is_empty() { "unavailable" } else { code };
    code.chars().take(24).collect()
}

/// D14/D15: open the project home or sidebar over the host's catalog of ALL
/// projects and chats.
pub(super) async fn open_project_picker(
    host: &impl TurnHost,
    session: &mut SessionState,
    kind: crate::tui_projects::PickKind,
) {
    use crate::tui_projects::{build_home, build_sidebar, PickKind};
    let projects = host.project_catalog().await;
    let current_dir = host.active_directory();
    let current_session = host.current_session();
    session.proj.home_refresh =
        kind == PickKind::Home && projects.iter().all(|project| project.chats.is_empty());
    session.proj.picker = Some(match kind {
        PickKind::Sidebar => {
            build_sidebar(projects, current_dir.as_deref(), current_session.as_deref())
        }
        _ => build_home(projects, current_dir.as_deref(), current_session.as_deref()),
    });
}

/// Move the view onto whatever session the host now targets (after a project
/// switch or a new chat): fresh transcript and view state, per-session draft
/// isolation, nav re-read for the new scope.
pub(super) async fn rebind_view_to_active(
    host: &impl TurnHost,
    view: TuiView<'_>,
    interjections: &InterjectionBuffer,
    note: String,
) {
    let TuiView {
        composer,
        nav,
        session,
        transcript,
        viewed_agent,
        paging,
    } = view;
    let Some(id) = host.current_session() else {
        session.notice(transcript, note);
        return;
    };
    let _ = host.goal_op("get", None).await;
    let from = view_key(session, viewed_agent.as_ref());
    interjections.clear();
    transcript.clear();
    session.reset_view(&id);
    *viewed_agent = None;
    paging.rebind_session();
    session.active_session = id;
    let to = view_key(session, viewed_agent.as_ref());
    switch_view(composer, &from, &to);
    host.refresh_nav(nav, false).await;
    session.notice(transcript, note);
}

/// D15/D5: a configured chord (sidebar, projects, settings) opens its
/// overlay. Only when nothing else owns the keys.
pub(super) async fn try_open_overlay_chord(
    host: &impl TurnHost,
    event: &TuiEvent,
    session: &mut SessionState,
    transcript: &mut Transcript,
    requester: &FrameRequester,
) -> bool {
    use crate::tui_projects::{key_matches, PickKind};
    let TuiEvent::Key(key) = event else {
        return false;
    };
    if key.kind != KeyEventKind::Press
        || session.proj.picker.is_some()
        || session.model_picker.is_some()
        || session.providers_picker.is_some()
        || session.repository_picker.is_some()
        || session.rewind.is_some()
        || session.pending_question.is_some()
        || session.pending_plan.is_some()
        || session.pending_trust.is_some()
    {
        return false;
    }
    let sidebar = key_matches(&session.proj.settings.key_for("sidebar"), key);
    let projects = key_matches(&session.proj.settings.key_for("projects"), key);
    let config = key_matches(&session.proj.settings.key_for("config"), key);
    let model = key_matches(&session.proj.settings.key_for("model"), key);
    if model {
        open_route_picker(host, session, transcript, PickerRequest::Model, requester).await;
    } else if sidebar {
        open_project_picker(host, session, PickKind::Sidebar).await;
    } else if projects {
        open_project_picker(host, session, PickKind::Home).await;
    } else if config {
        session.proj.settings = host.tui_settings();
        open_settings(host, session, None, None).await;
    } else {
        return false;
    }
    requester.schedule_immediate();
    true
}

/// Build `/config` from what the settings files say now, keeping the typed filter and the row.
async fn open_settings(
    host: &impl TurnHost,
    session: &mut SessionState,
    notice: Option<&str>,
    at: Option<(String, usize)>,
) {
    session.proj.settings = host.tui_settings();
    let rows = host.settings_rows().await;
    let mut screen = crate::tui_projects::build_settings(rows, &session.proj.settings, notice);
    if let Some((query, row)) = at {
        screen.picker.push_query(&query);
        screen.picker.select(row);
    }
    session.proj.picker = Some(screen);
}

/// Drive the open project/sidebar/config overlay with one event. Returns
/// `true` when the overlay consumed it.
pub(super) async fn handle_action_picker(
    host: &impl TurnHost,
    event: &TuiEvent,
    view: TuiView<'_>,
    surface: &mut Surface,
    interjections: &InterjectionBuffer,
    turn_in_flight: bool,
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
    use crate::tui_projects::{
        expand_path, key_matches, looks_like_path, project_label, same_root, PickAction, PickKind,
    };
    // An address or a model name is pasted more often than typed.
    if let TuiEvent::Paste(text) = event {
        let Some(active) = session.proj.picker.as_mut() else {
            return false;
        };
        active.picker.push_query(text.trim());
        requester.schedule_immediate();
        return true;
    }
    let TuiEvent::Key(key) = event else {
        return false;
    };
    let Some(mut active) = session.proj.picker.take() else {
        return false;
    };
    if key.kind != KeyEventKind::Press {
        session.proj.picker = Some(active);
        return true;
    }
    let kind = active.kind;
    // The sidebar chord toggles it closed again.
    if kind == PickKind::Sidebar && key_matches(&session.proj.settings.key_for("sidebar"), key) {
        requester.schedule_immediate();
        return true;
    }
    let mut chosen: Option<PickAction> = None;
    let mut typed_path: Option<String> = None;
    if kind == PickKind::Home
        && key.code == KeyCode::Enter
        && active.picker.selected().is_none()
        && looks_like_path(active.picker.query())
    {
        typed_path = Some(expand_path(active.picker.query()));
    }
    let digit = match key.code {
        KeyCode::Char(c) if kind == PickKind::Prompt && c.is_ascii_digit() => Some(c),
        _ => None,
    };
    if let Some(digit) = digit {
        active.picker.push_query(&digit.to_string());
    } else if typed_path.is_none() {
        let _ = active.picker.handle(event);
        for action in active.picker.drain_actions() {
            if let rightkit_terminal_ui::nav::PickerAction::Accepted { index, .. }
            | rightkit_terminal_ui::nav::PickerAction::Toggled { index, .. } = action
            {
                chosen = active
                    .picker
                    .filtered_idx(index)
                    .and_then(|row| active.actions.get(row))
                    .cloned();
            }
        }
    }
    let typed = active.picker.query().trim().to_string();
    if !(active.picker.is_done() || chosen.is_some() || typed_path.is_some()) {
        session.proj.picker = Some(active);
        requester.schedule_immediate();
        return true;
    }
    if kind == PickKind::Home {
        host.home_closed();
    }
    let action = typed_path.map(PickAction::EnterProject).or(chosen);
    match action {
        Some(PickAction::EnterProject(root)) => {
            let same = host
                .active_directory()
                .is_some_and(|current| same_root(&current, &root));
            let label = project_label(&root);
            if same && kind == PickKind::Home {
                // Enter on the launch folder goes straight in.
            } else if same {
                match host.new_session().await {
                    Ok(_) => {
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
                            format!("Started a new chat in {label}."),
                        )
                        .await;
                    }
                    Err(reason) => session.notice(transcript, reason),
                }
            } else {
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
                            format!("Opened project {label} · new chat."),
                        )
                        .await;
                    }
                    Err(reason) => session.notice(transcript, reason),
                }
            }
        }
        Some(PickAction::OpenChat(id)) => {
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
                turn_in_flight,
            )
            .await;
        }
        Some(PickAction::SetConfig(key, value)) => {
            let outcome = match host.set_tui_setting(&key, &value).await {
                Ok(message) => {
                    session.proj.settings = host.tui_settings();
                    if key == "vim" {
                        composer.set_vim_enabled(session.proj.settings.vim);
                    }
                    session.proj.settings_dirty = true;
                    session.notice(transcript, message.clone());
                    message
                }
                Err(reason) => {
                    session.notice(transcript, reason.clone());
                    reason
                }
            };
            let at = (typed.clone(), active.picker.selected().unwrap_or(0));
            open_settings(host, session, Some(&outcome), Some(at)).await;
        }
        Some(PickAction::OpenModels) => {
            let rows = host.model_rows().await;
            session.proj.picker = Some(crate::tui_projects::build_models(&rows));
        }
        Some(PickAction::ModelSwitch(provider, model, on)) => {
            if let Err(reason) = host.switch_model(&provider, &model, on).await {
                session.notice(transcript, reason);
            }
            let row = active.picker.selected().unwrap_or(0);
            let rows = host.model_rows().await;
            let mut screen = crate::tui_projects::build_models(&rows);
            screen.picker.push_query(&typed);
            screen.picker.select(row);
            session.proj.picker = Some(screen);
        }
        Some(PickAction::ChooseModel(key)) => {
            let rows = host.model_rows().await;
            let title = match key.as_str() {
                "model.small-model" => "Helper model",
                "model.plan-model" => "Plan model",
                _ => "Default model",
            };
            session.proj.picker = Some(if key == "model.default-model" {
                crate::tui_projects::build_default_model(&rows, None)
            } else {
                crate::tui_projects::build_choose_model(&key, title, &rows)
            });
        }
        Some(PickAction::SetSetting(key, value)) => {
            let outcome = host
                .apply_setting(&key, value.as_deref())
                .await
                .unwrap_or_else(|reason| reason);
            let at = (kind == PickKind::Config)
                .then(|| (typed.clone(), active.picker.selected().unwrap_or(0)));
            open_settings(host, session, Some(&outcome), at).await;
        }
        Some(PickAction::Show(line)) => {
            let at = (typed.clone(), active.picker.selected().unwrap_or(0));
            open_settings(host, session, Some(&line), Some(at)).await;
        }
        Some(PickAction::ShowLog) => {
            session.notice(transcript, host.log_tail());
        }
        Some(PickAction::OpenProviders) => {
            open_route_picker(
                host,
                session,
                transcript,
                PickerRequest::Providers,
                requester,
            )
            .await;
        }
        Some(PickAction::SignInChatGpt) => {
            let message = host
                .provider_action(
                    "openai",
                    rightkit_terminal_ui::nav::ProviderAction::SignIn,
                    None,
                )
                .await
                .unwrap_or_else(|reason| reason);
            session.notice(transcript, message);
            session.notice(
                transcript,
                "After signing in, choose a model with /model.".to_string(),
            );
        }
        Some(PickAction::AddServer) => {
            session.proj.picker = Some(crate::tui_projects::build_prompt(
                "Name",
                "A short name for this provider (letters, digits, - and _)",
                PickAction::ServerName,
            ));
        }
        Some(PickAction::ServerName) => {
            session.proj.picker = Some(match host.check_server_name(&typed) {
                Ok(()) => server_address_prompt(
                    "An address such as http://10.0.0.5:8000/v1",
                    ServerDraft {
                        name: typed,
                        ..ServerDraft::default()
                    },
                ),
                Err(reason) => {
                    crate::tui_projects::build_prompt("Name", &reason, PickAction::ServerName)
                }
            });
        }
        Some(PickAction::ServerAddress(mut draft)) => {
            session.proj.picker = Some(
                if typed.starts_with("http://") || typed.starts_with("https://") {
                    draft.address = typed;
                    crate::tui_projects::build_server_protocol(draft)
                } else {
                    server_address_prompt("The address starts with http:// or https://", draft)
                },
            );
        }
        Some(PickAction::ServerKeyStep(draft)) => {
            session.proj.picker = Some(crate::tui_projects::build_prompt(
                "Key",
                "Hidden as you type. Leave empty if the server needs none",
                PickAction::ServerKey(draft),
            ));
        }
        Some(PickAction::ServerKey(mut draft)) => {
            draft.key =
                (!typed.is_empty()).then(|| rightkit_terminal_ui::nav::SecretText::new(typed));
            session.proj.picker = Some(match host.server_models(&draft).await {
                Ok(models) => {
                    draft.models = models.into_iter().map(|model| (model, true)).collect();
                    crate::tui_projects::build_server_models(draft, None)
                }
                Err(reason) => crate::tui_projects::build_prompt(
                    "Model name",
                    &format!("{reason} Type the model's name"),
                    PickAction::ServerModel(draft),
                ),
            });
        }
        Some(PickAction::ServerTick(mut draft, row)) => {
            if let Some(model) = draft.models.get_mut(row) {
                model.1 = !model.1;
            }
            session.proj.picker = Some(crate::tui_projects::build_server_models(draft, Some(row)));
        }
        Some(PickAction::ServerModel(mut draft)) => {
            if typed.is_empty() {
                session.proj.picker = Some(crate::tui_projects::build_prompt(
                    "Model name",
                    "Type the model's name",
                    PickAction::ServerModel(draft),
                ));
            } else {
                draft.models = vec![(typed, true)];
                save_server(host, session, transcript, draft).await;
            }
        }
        Some(PickAction::ServerSave(draft)) => {
            if draft.models.iter().any(|model| model.1) {
                save_server(host, session, transcript, draft).await;
            } else {
                session.proj.picker =
                    Some(crate::tui_projects::build_server_models(draft, Some(0)));
                session.notice(transcript, "Tick at least one model.".to_string());
            }
        }
        Some(PickAction::DefaultModel(provider, model)) => {
            let message = host
                .keep_default_model(&provider, &model)
                .await
                .unwrap_or_else(|reason| reason);
            session.notice(transcript, message);
        }
        Some(PickAction::Skip) | None => {
            // Esc on a list opened from `/config` goes back to it, one level.
            if matches!(kind, PickKind::Models) {
                open_settings(host, session, None, None).await;
            }
            if matches!(kind, PickKind::FirstRun) {
                session.proj.first_run = false;
                session.notice(
                    transcript,
                    "No provider yet: /providers adds one, /config shows every setting."
                        .to_string(),
                );
            }
        }
    }
    requester.schedule_immediate();
    true
}

/// S:I7 — the key the composer's draft store files unsent text under: the
/// active session, or that session plus the agent being viewed.
pub(super) fn view_key(session: &SessionState, viewed_agent: Option<&AgentId>) -> String {
    match viewed_agent {
        Some(id) => format!("{}/{}", session.active_session, id.0),
        None => session.active_session.clone(),
    }
}

/// S:I7 — per-view draft preservation: stash what is being typed for the
/// view we are leaving, restore what was being typed in the one we enter.
/// Silent either way — a restored draft is self-evident in the composer, and
/// an empty buffer simply clears the stash.
pub(super) fn switch_view(composer: &mut Composer, from: &str, to: &str) {
    if from == to {
        return;
    }
    composer.save_draft(from);
    // `restore_draft` deliberately leaves the buffer alone when the target
    // view has no draft; without this clear the previous view's text would
    // sit in the new view while also being stashed under the old one.
    if !composer.restore_draft(to) {
        composer.set_text("");
    } else {
        // Restore can happen after the event dispatcher's normal sync pass;
        // refresh here so a restored `/command` cannot inherit stale popup
        // rows from the view we just left.
        composer.sync_completion();
    }
}

/// Translate the documented Ctrl-Y/Ctrl-N approval bindings into the
/// overlay's own option-digit vocabulary. The translated key still passes
/// through the overlay's arming gate, so a buffered or racing keypress can
/// never decide a request it was not typed against.
pub(super) fn approval_overlay_key(
    key: &KeyEvent,
    request: &ApprovalRequest,
    settings: &crate::tui_projects::TuiSettings,
) -> TuiEvent {
    {
        use crate::tui_projects::key_matches;
        // A printable character typed with no Ctrl or Alt is draft text, never a
        // decision, whatever `[tui.keymap]` says: only a chord or a function key
        // can approve or deny from the keyboard.
        let typed_text = matches!(key.code, KeyCode::Char(_))
            && !key
                .modifiers
                .intersects(KeyModifiers::CONTROL | KeyModifiers::ALT);
        let target = if typed_text {
            None
        } else if key_matches(&settings.key_for("approve"), key) {
            Some(ApprovalDecision::Approved)
        } else if key_matches(&settings.key_for("deny"), key) {
            Some(ApprovalDecision::Denied)
        } else {
            None
        };
        if let Some(target) = target {
            if let Some(index) = request.options.iter().position(|d| *d == target) {
                if let Some(digit) = char::from_digit(index as u32 + 1, 10) {
                    return TuiEvent::Key(KeyEvent::new(KeyCode::Char(digit), KeyModifiers::NONE));
                }
            }
        }
    }
    TuiEvent::Key(*key)
}

/// Apply one route-selection intent through the host authority. Called for
/// intents from the model picker AND from `nav.drain_intents` — either
/// source lands on the same `select_model`/`select_effort` seam.
pub(super) async fn apply_route_intent(
    host: &impl TurnHost,
    session: &mut SessionState,
    transcript: &mut Transcript,
    intent: NavIntent,
) {
    match intent {
        NavIntent::SelectModel(id) => match host.select_model(&id).await {
            Ok(()) => session.notice(transcript, format!("Model set to {id}.")),
            Err(error) => session.notice(transcript, error),
        },
        NavIntent::SelectEffort(id) => match host.select_effort(&id).await {
            Ok(()) => session.notice(transcript, format!("Effort set to {id}.")),
            Err(error) => session.notice(transcript, error),
        },
        // Navigation intents are owned by the caller's match; reaching here
        // with one means a picker emitted something unexpected — record it
        // as a typed notice rather than dropping it silently.
        other => session.notice(
            transcript,
            format!("Ignored route-picker intent: {other:?}"),
        ),
    }
}

/// Service a one-shot picker request raised by a command: route pickers go
/// to `open_route_picker`; `/resume` opens the session list or switches in
/// place and replays that session's history.
/// True while a picker overlay owns the keyboard (R41: a queued startup gate
/// waits until none is open).
pub(super) fn picker_open(session: &SessionState) -> bool {
    session.model_picker.is_some()
        || session.providers_picker.is_some()
        || session.repository_picker.is_some()
        || session.proj.picker.is_some()
}

/// True while a picker, card or prompt that closes on its own Esc is open.
pub(super) fn esc_owned_by_overlay(session: &SessionState) -> bool {
    picker_open(session)
        || session.copy_picker.is_some()
        || session.rewind.is_some()
        || session.pending_question.is_some()
        || session.pending_plan.is_some()
        || session.pending_trust.is_some()
}

/// The card for a session whose workspace folder is gone (B-folderrgone): Continue here (keep the
/// chat, work in the current folder), Fork here (copy the chat into a new session that works in the
/// current folder), Cancel. It rides the session-action picker, so its keys are that picker's.
pub(super) fn open_folder_gone_card(session: &mut SessionState, id: &str, root: &str) {
    let items = vec![
        rightkit_terminal_ui::nav::SelectionItem::new("Continue here")
            .description("keep the chat and work in the current folder"),
        rightkit_terminal_ui::nav::SelectionItem::new("Fork here")
            .description("copy the chat into a new session that works in the current folder"),
        rightkit_terminal_ui::nav::SelectionItem::new("Cancel")
            .description("do not open this session"),
    ];
    let mut params =
        rightkit_terminal_ui::nav::PickerParams::picker(9503, "Session folder is gone", items);
    params.subtitle = Some(format!(
        "{} no longer exists. Choose how to open this session.",
        rightkit_terminal_ui::render::display_path_str(root)
    ));
    params.is_searchable = false;
    session.session_action_id = Some(id.to_string());
    session.session_action_kinds = vec!["gone-continue", "gone-fork", "gone-cancel"];
    session.session_action_picker = Some(rightkit_terminal_ui::nav::ListPicker::new(params));
}

pub(super) async fn service_picker_request(
    host: &impl TurnHost,
    request: PickerRequest,
    view: TuiView<'_>,
    surface: &mut Surface,
    turn_in_flight: bool,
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
    match request {
        PickerRequest::Sessions => {
            host.refresh_nav(nav, turn_in_flight).await;
            surface.enter_modal(ModalKind::SessionPicker);
            nav.open_sessions();
            nav.drain_intents();
            requester.schedule_immediate();
        }
        PickerRequest::Agents => {
            host.refresh_nav(nav, turn_in_flight).await;
            surface.enter_modal(ModalKind::AgentPicker);
            nav.open_agents();
            nav.drain_intents();
            requester.schedule_immediate();
        }
        PickerRequest::ResumeSession(id) => {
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
                turn_in_flight,
            )
            .await;
            requester.schedule_immediate();
        }
        PickerRequest::FolderGone { root } => {
            let id = host
                .current_session()
                .unwrap_or_else(|| session.active_session.clone());
            surface.enter_modal(ModalKind::SessionPicker);
            open_folder_gone_card(session, &id, &root);
            session.quit_on_gone_cancel = true;
            requester.schedule_immediate();
        }
        PickerRequest::Home => {
            open_project_picker(host, session, crate::tui_projects::PickKind::Home).await;
            requester.schedule_immediate();
        }
        PickerRequest::FirstRun => {
            session.proj.first_run = true;
            session.proj.picker = Some(crate::tui_projects::build_first_run());
            requester.schedule_immediate();
        }
        PickerRequest::Config => {
            session.proj.settings = host.tui_settings();
            open_settings(host, session, None, None).await;
            requester.schedule_immediate();
        }
        other => open_route_picker(host, session, transcript, other, requester).await,
    }
}

use crate::tui_projects::{PickAction, ServerDraft};

fn server_address_prompt(help: &str, draft: ServerDraft) -> crate::tui_projects::ActionPicker {
    crate::tui_projects::build_prompt("Server address", help, PickAction::ServerAddress(draft))
}

/// The wizard's last step: keep the provider and say what happened.
async fn save_server(
    host: &impl TurnHost,
    session: &mut SessionState,
    transcript: &mut Transcript,
    draft: ServerDraft,
) {
    let message = host
        .add_server(&draft)
        .await
        .unwrap_or_else(|reason| reason);
    session.proj.first_run = false;
    session.notice(transcript, message);
}
