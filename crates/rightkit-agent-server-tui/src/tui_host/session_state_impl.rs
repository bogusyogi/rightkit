use super::*;

impl SessionState {
    /// A new turn starts: drop the previous turn's held failure and status
    /// header state.
    pub(super) fn begin_turn_status(&mut self) {
        self.answer_before_user_row.clear();
        // A new turn voids the undo that `/redo` would re-apply.
        self.redo_available = false;
        self.turn_outcome_seen = false;
        self.failed_hold = None;
        self.reasoning_heading = None;
        self.reasoning_buf.clear();
        self.active_tools.clear();
        self.pending_tool_label = None;
        self.running_tools = Default::default();
    }

    /// Operation text for the working line when no runtime signal owns it:
    /// reasoning heading, else running tool, else "Thinking".
    pub(super) fn default_operation(&self) -> String {
        if let Some(label) = &self.pending_tool_label {
            return label.clone();
        }
        if let Some(heading) = &self.reasoning_heading {
            return heading.clone();
        }
        if let Some((_, label)) = self.active_tools.last() {
            return label.clone();
        }
        "Thinking".to_string()
    }

    pub(super) fn clear_interaction(&mut self) {
        self.timeline.cancel_pending_interactions();
        self.pending_question = None;
        self.pending_credential = None;
        self.pending_elicitation = None;
        self.pending_plan = None;
    }

    pub(super) fn interaction_text(&self) -> Option<String> {
        if let Some(root) = &self.pending_trust {
            return Some(format!(
                "Trust this folder? (yes/no)\n{}\n{} can read, edit and run commands here once trusted.\ny trust | n stay untrusted (/trust later) | Esc decline",
                rightkit_terminal_ui::render::display_path_str(root),
                rightkit_agent_config::app_name()
            ));
        }
        if let Some(pending) = &self.pending_credential {
            return Some(format!(
                "Credential needed · {}\n{}\n{} · Enter submit · Esc cancel",
                pending.provider,
                pending.reason,
                "•".repeat(pending.secret.chars().count().min(24))
            ));
        }
        if let Some(pending) = &self.pending_elicitation {
            return Some(match &pending.mode {
                rightkit_agent_engine_protocol::ElicitationRequest::Form { .. }
                    if pending.form.is_some() =>
                {
                    let form = pending.form.as_ref().map(|f| f.render_lines().join("\n"));
                    format!(
                        "MCP request · {}\n{}\n{}",
                        pending.server_name,
                        pending.message,
                        form.unwrap_or_default()
                    )
                }
                rightkit_agent_engine_protocol::ElicitationRequest::Form {
                    requested_schema,
                    ..
                } => format!(
                    "MCP request · {}\n{}\nSchema: {}\nJSON: {}\nEnter submit · Esc decline",
                    pending.server_name, pending.message, requested_schema, pending.content
                ),
                rightkit_agent_engine_protocol::ElicitationRequest::Url { url, .. } => format!(
                    "MCP request · {}\n{}\nOpen this URL: {}\nEnter accept · Esc cancel",
                    pending.server_name, pending.message, url
                ),
            });
        }
        if let Some(pending) = &self.pending_plan {
            let choice = match (pending.decision, pending.clear_context) {
                (Some(true), true) => "approve and clear context",
                (Some(true), false) => "approve",
                (Some(false), _) => "reject",
                (None, _) => "choose y/n or c (approve and clear context)",
            };
            return Some(format!(
                "Plan: {choice} | Enter submits | Esc cancels turn\n{}",
                pending.plan
            ));
        }
        let pending = self.pending_question.as_ref()?;
        let Some(prompt) = pending.prompts.get(pending.current) else {
            return Some("Answers ready: Enter retries submission | Esc declines".into());
        };
        // Same visual family as the approval card: numbered rows, `›` marks
        // the selection, dim-by-indent descriptions, then the free-text row.
        let mut lines: Vec<String> = Vec::new();
        let chip = if prompt.header.is_empty() {
            String::new()
        } else {
            format!("[{}] ", prompt.header)
        };
        lines.push(format!(
            "{chip}Question {}/{}: {}",
            pending.current + 1,
            pending.prompts.len(),
            prompt.question
        ));
        lines.push(String::new());
        let other = prompt.options.len();
        for (index, option) in prompt.options.iter().enumerate() {
            let marker = if pending.selected == index {
                "› "
            } else {
                "  "
            };
            let check = if prompt.multi_select {
                if pending.toggled.contains(&index) {
                    "[x] "
                } else {
                    "[ ] "
                }
            } else {
                ""
            };
            lines.push(format!("{marker}{}  {check}{option}", index + 1));
            if let Some(description) = prompt.descriptions.get(index).filter(|d| !d.is_empty()) {
                lines.push(format!("       {description}"));
            }
        }
        let marker = if pending.selected == other {
            "› "
        } else {
            "  "
        };
        lines.push(format!("{marker}{}  Type my own answer", other + 1));
        if pending.selected == other || !pending.answer_text.is_empty() {
            lines.push(format!("     Answer: {}", pending.answer_text));
        }
        lines.push(String::new());
        lines.push(format!(
            "↑↓ select · 1-{} pick{} · enter confirm · esc decline",
            other.max(1),
            if prompt.multi_select {
                " · space toggle"
            } else {
                ""
            }
        ));
        Some(lines.join("\n"))
    }

    pub(super) fn new(active_session: &str) -> Self {
        Self {
            theme: Theme::new(
                rightkit_terminal_ui::terminal::Background::Dark,
                rightkit_terminal_ui::terminal::ColorDepth::TrueColor,
            ),
            pending_approvals: std::collections::VecDeque::new(),
            approval_overlay: ApprovalOverlay::new(active_session),
            approval_allow_rules: std::collections::HashMap::new(),
            deny_rules: None,
            quarantine_input: false,
            composer_has_text: false,
            approval_input_safe: true,
            pending_question: None,
            pending_credential: None,
            pending_elicitation: None,
            pending_plan: None,
            pending_trust: None,
            clear_screen_requested: false,
            resumed_from_suspend: false,
            live_cells: Vec::new(),
            reasoning_started: None,
            turn_calls: Default::default(),
            turn_commands: Default::default(),
            turn_files: Default::default(),
            exec_started: std::collections::HashMap::new(),
            exec_output_streamed: std::collections::HashSet::new(),
            model_picker: None,
            providers_picker: None,
            repository_picker: None,
            repository_choices: Vec::new(),
            proj: crate::tui_projects::ProjUi::default(),
            subagents: LiveSubagentsPanel::default(),
            running_tools: Default::default(),
            subagents_focused: false,
            pty: None,
            pty_modal: false,
            active_agent: None,
            selection_area: None,
            selection_lines: Vec::new(),
            selection_anchor: None,
            selection_extent: None,
            last_selection_click: None,
            transcript_drag: false,
            copy_picker: None,
            selected_copy_message: None,
            inspection: None,
            session_action_picker: None,
            rewind: None,
            redo_available: false,
            session_action_id: None,
            session_action_kinds: Vec::new(),
            pending_rename: None,
            exec_cell_index: std::collections::HashMap::new(),
            timeline: Timeline::new(),
            reducer: TimelineReducer::new(),
            identity: IdentityStrip::new(),
            authoritative_route: false,
            active_session: active_session.to_string(),
            readiness: None,
            working_started: None,
            live_tail_until: None,
            working_signal: None,
            failed_hold: None,
            reasoning_heading: None,
            reasoning_buf: String::new(),
            active_tools: Vec::new(),
            pending_tool_label: None,
            queued_preview: Vec::new(),
            context_fraction: None,
            cost_usd: None,
            cost_billed: false,
            rate_limit: None,
            last_prompt: None,
            approval_subjects: std::collections::HashMap::new(),
            session_grants: std::collections::HashSet::new(),
            always_grants: std::collections::HashSet::new(),
            cast: None,
            approval_calls: std::collections::HashMap::new(),
            pending_permissions: std::collections::HashMap::new(),
            settled_tool_calls: std::collections::HashSet::new(),
            approval_cwd: None,
            swallow_interrupt_notice: false,
            answer_before_user_row: String::new(),
            started_at: Instant::now(),
            batch: None,
            expandable: None,
            tool_history: std::collections::VecDeque::new(),
            tool_serial: 0,
            expand_cursor: None,
            expandable_serial: None,
            todo_overlay: rightkit_terminal_ui::todo_overlay::TodoOverlay::default(),
            panes: crate::tui_panes::PaneState::default(),
            raw_toggle: false,
            fold_turns: false,
            pacer: rightkit_terminal_ui::transcript::pacer::StreamPacer::default(),
            quit_on_gone_cancel: false,
            status_script: crate::tui_status_script::StatusScript::default(),
            plugin_slots: crate::tui_plugin_slots::PluginSlotFeed::default(),
            image_candidates: std::collections::HashMap::new(),
            images_to_show: Vec::new(),
            reprint_request: false,
            turn_outcome_seen: true,
            width_hint: 100,
            divider_route: None,
        }
    }

    /// Take (and clear) the pre-modal input-quarantine flag.
    pub(super) fn take_input_quarantine(&mut self) -> bool {
        std::mem::take(&mut self.quarantine_input)
    }

    /// Reset every per-session view for a switch/new/clear. The approval
    /// overlay is rebound to `session` so a request keyed to the session
    /// being left can never be answered from the new one's view.
    pub(super) fn reset_view(&mut self, session: &str) {
        self.pacer = Default::default();
        self.active_agent = None;
        self.running_tools = Default::default();
        self.subagents_focused = false;
        self.pty = None;
        self.selection_anchor = None;
        self.selection_extent = None;
        self.last_selection_click = None;
        self.session_action_picker = None;
        self.rewind = None;
        self.session_action_id = None;
        self.session_action_kinds.clear();
        self.pending_rename = None;
        self.pending_approvals.clear();
        self.approval_subjects.clear();
        self.session_grants.clear();
        self.always_grants.clear();
        self.approval_calls.clear();
        self.pending_permissions.clear();
        self.settled_tool_calls.clear();
        self.swallow_interrupt_notice = false;
        self.answer_before_user_row.clear();
        self.approval_overlay = ApprovalOverlay::new(session);
        self.quarantine_input = false;
        self.approval_input_safe = true;
        self.pending_question = None;
        self.pending_plan = None;
        self.live_cells.clear();
        self.batch = None;
        self.expandable = None;
        self.tool_history.clear();
        self.expand_cursor = None;
        self.expandable_serial = None;
        self.divider_route = None;
        self.exec_cell_index.clear();
        self.exec_started.clear();
        self.exec_output_streamed.clear();
        self.model_picker = None;
        self.providers_picker = None;
        self.repository_picker = None;
        self.repository_choices.clear();
        self.working_started = None;
        self.live_tail_until = None;
        self.working_signal = None;
        self.timeline.clear();
        self.identity = IdentityStrip::new();
        self.authoritative_route = false;
        // The rate-limit state belongs to the chat that reported it (its account); the chat
        // being opened replays its own.
        self.rate_limit = None;
    }

    /// Push one bounded live cell, evicting the oldest settled entry first
    /// so capacity never silently drops a still-running call. `call_ids`
    /// registers the exec cell's contained ids (known at construction; the
    /// cell exposes no membership probe) for update routing. The
    /// `call_id` → index map is rebuilt on eviction since indices shift.
    pub(super) fn push_live_cell(&mut self, cell: LiveCell, call_ids: Vec<String>) {
        if self.live_cells.len() >= LIVE_CELL_MAX {
            let evict = self
                .live_cells
                .iter()
                .position(|c| match c {
                    LiveCell::Reasoning { settled, .. } => *settled,
                    LiveCell::Exec(exec) => !exec.is_active(),
                })
                .unwrap_or(0);
            self.live_cells.remove(evict);
            self.exec_cell_index.retain(|_, slot| *slot != evict);
            for slot in self.exec_cell_index.values_mut() {
                if *slot > evict {
                    *slot -= 1;
                }
            }
        }
        for call in call_ids {
            self.exec_cell_index.insert(call, self.live_cells.len());
        }
        self.live_cells.push(cell);
    }

    /// The open exec cell holding `call_id`, if any.
    pub(super) fn exec_cell_for(&mut self, call_id: &str) -> Option<&mut ExecCell> {
        let index = self.exec_cell_index.get(call_id).copied()?;
        match self.live_cells.get_mut(index) {
            Some(LiveCell::Exec(exec)) => Some(exec),
            _ => {
                self.exec_cell_index.remove(call_id);
                None
            }
        }
    }

    /// Settle the exec cell holding `call_id` into a transcript system
    /// message and drop it from the live set. Returns false when the id
    /// is unknown — an orphan settle must not attach to an unrelated cell.
    pub(super) fn settle_exec_cell(&mut self, transcript: &mut Transcript, call_id: &str) -> bool {
        let Some(index) = self.exec_cell_index.remove(call_id) else {
            return false;
        };
        if !matches!(self.live_cells.get(index), Some(LiveCell::Exec(_))) {
            return false;
        }
        let LiveCell::Exec(cell) = self.live_cells.remove(index) else {
            return false;
        };
        // Index bookkeeping: entries after the removed cell shift down.
        for slot in self.exec_cell_index.values_mut() {
            if *slot > index {
                *slot -= 1;
            }
        }
        let full = cell.transcript_lines(self.width_hint, &self.theme);
        self.tool_serial += 1;
        self.expandable_serial = Some(self.tool_serial);
        let mut kept = full.clone();
        if kept.len() > TOOL_HISTORY_MAX_LINES {
            let hidden = kept.len() - TOOL_HISTORY_MAX_LINES;
            kept.truncate(TOOL_HISTORY_MAX_LINES);
            kept.push(rightkit_terminal_ui::ratatui::text::Line::from(format!(
                "… {hidden} more lines hidden"
            )));
        }
        self.tool_history.push_back((self.tool_serial, kept));
        while self.tool_history.len() > TOOL_HISTORY_MAX_CELLS {
            self.tool_history.pop_front();
        }
        self.expandable = Some(full);
        transcript.push_cell(Box::new(cell), &self.theme);
        true
    }

    /// Settle the open reasoning block (always the last live cell) into the
    /// transcript as its one-line summary, so the live rail and the scrollback
    /// copy never paint the same text twice. The runtime streams reasoning
    /// without an end marker, so prose, a tool call and the end of the turn
    /// each settle it in the order things happened.
    pub(super) fn settle_reasoning(&mut self, transcript: &mut Transcript) {
        // The open block is normally the last live cell, but a tool row that
        // started after it must not strand it: settle wherever it sits.
        let Some(index) = self
            .live_cells
            .iter()
            .rposition(|c| matches!(c, LiveCell::Reasoning { settled: false, .. }))
        else {
            return;
        };
        if let LiveCell::Reasoning { text, .. } = self.live_cells.remove(index) {
            // Index bookkeeping: cells after the removed one shift down.
            for slot in self.exec_cell_index.values_mut() {
                if *slot > index {
                    *slot -= 1;
                }
            }
            if !text.trim().is_empty() {
                let took = self
                    .reasoning_started
                    .take()
                    .map(|started| started.elapsed());
                let cell = ReasoningCell::new(text, false).took(took);
                self.expandable = Some(cell.transcript_lines(self.width_hint, &self.theme));
                self.expandable_serial = None;
                transcript.push_cell(Box::new(cell), &self.theme);
            }
        }
    }

    /// Calls still shown as running once no turn is in flight (a stop that
    /// never delivered their results) are settled as failed and moved into the
    /// transcript, so a cancelled command does not keep a live `●` row.
    /// Returns whether anything was settled.
    pub(super) fn settle_stale_live_tools(&mut self, transcript: &mut Transcript) -> bool {
        if self.working_started.is_some() {
            return false;
        }
        self.settle_reasoning(transcript);
        let stale: Vec<String> = self
            .exec_cell_index
            .iter()
            .filter(|(_, index)| {
                matches!(self.live_cells.get(**index), Some(LiveCell::Exec(exec)) if exec.is_active())
            })
            .map(|(id, _)| id.clone())
            .collect();
        let mut settled = false;
        for id in stale {
            if let Some(exec) = self.exec_cell_for(&id) {
                exec.mark_failed();
            }
            settled |= self.settle_exec_cell(transcript, &id);
        }
        if settled {
            self.active_tools.clear();
            self.running_tools = Default::default();
        }
        settled
    }

    /// Display lines of all live cells at `width`, for the render path.
    /// The queue list: one pending row per message (last three) — a dashed
    /// dim rail `┆`, the text in the terminal's own colour and a right-aligned
    /// dim `queued · N` tag (N is the message's place in the queue) — then ONE
    /// hint row for the whole block.
    pub(super) fn queue_list_lines(
        &self,
        width: u16,
        theme: &Theme,
    ) -> Vec<rightkit_terminal_ui::ratatui::text::Line<'static>> {
        use rightkit_terminal_ui::component::Role;
        use rightkit_terminal_ui::ratatui::style::Style;
        use rightkit_terminal_ui::ratatui::text::{Line, Span};
        use rightkit_terminal_ui::transcript::wrap::display_width;
        if self.queued_preview.is_empty() {
            return Vec::new();
        }
        let dim = Style::default().fg(theme.color(Role::Dim));
        let total = self.queued_preview.len();
        let skip = total.saturating_sub(3);
        let w = usize::from(width);
        let mut lines: Vec<Line<'static>> = self
            .queued_preview
            .iter()
            .enumerate()
            .skip(skip)
            .map(|(index, text)| {
                let first =
                    rightkit_terminal_ui::render::sanitize(text.lines().next().unwrap_or(""));
                let tag = format!("queued · {}", index + 1);
                // Rail (2) + text + gap (2) + tag; drop the tag before
                // clipping the text when the row is too narrow for both.
                let show_tag = w >= 2 + 8 + 2 + display_width(&tag);
                let tag_w = if show_tag { display_width(&tag) + 2 } else { 0 };
                let room = w.saturating_sub(2 + tag_w).max(1);
                let mut body = first;
                if display_width(&body) > room {
                    let mut cut = String::new();
                    for ch in body.chars() {
                        if display_width(&cut) + display_width(ch.encode_utf8(&mut [0; 4])) + 1
                            > room
                        {
                            break;
                        }
                        cut.push(ch);
                    }
                    cut.push('…');
                    body = cut;
                }
                let pad = w.saturating_sub(2 + display_width(&body) + tag_w);
                let mut spans = vec![Span::styled("┆ ", dim), Span::raw(body)];
                if show_tag {
                    spans.push(Span::raw(" ".repeat(pad + 2)));
                    spans.push(Span::styled(tag, dim));
                }
                Line::from(spans)
            })
            .collect();
        // While a turn runs the queue sends when it ends; after a stop (an
        // Esc rejection) nothing is running, so say what actually happens.
        let running = self.working_started.is_some();
        let (variants, last): (&[&str], &str) = if running {
            (
                &[
                    "  ↳ sends when this turn ends · ↑ edit · ctrl+x remove · ⇥ push now",
                    "  ↳ sends at turn end · ↑ edit · ctrl+x remove · ⇥ push now",
                    "  ↳ ↑ edit · ctrl+x remove · ⇥ push now",
                    "  ↳ ↑ edit · ^x remove · ⇥ push",
                    "  ↳ ↑ edit · ⇥ push",
                ],
                "  ↳ ⇥ push",
            )
        } else {
            (
                &[
                    "  ↳ held · sends after your next message · ↑ edit · ctrl+x remove",
                    "  ↳ sends after your next message · ↑ edit · ctrl+x remove",
                    "  ↳ held · ↑ edit · ctrl+x remove",
                    "  ↳ ↑ edit · ^x remove",
                ],
                "  ↳ ↑ edit",
            )
        };
        let hint = variants
            .iter()
            .copied()
            .find(|h| display_width(h) <= w)
            .unwrap_or(last);
        lines.push(rightkit_terminal_ui::render::cell::clipped_line(
            Line::from(Span::styled(hint, dim)),
            width,
        ));
        lines
    }

    pub(super) fn live_cell_lines(
        &self,
        width: u16,
        theme: &Theme,
    ) -> Vec<rightkit_terminal_ui::ratatui::text::Line<'static>> {
        let mut lines = Vec::new();
        for live in &self.live_cells {
            match live {
                LiveCell::Reasoning { text, .. } => {
                    lines
                        .extend(ReasoningCell::streaming(text.clone()).display_lines(width, theme));
                }
                LiveCell::Exec(exec) => lines.extend(exec.display_lines(width, theme)),
            }
        }
        // The cast tree: only with sub-agents on another model, or several
        // running; a single-model session keeps the flat ledger.
        if let Some(root) = &self.cast {
            lines.extend(rightkit_terminal_ui::render::cast::cast_tree_lines(
                root, width, theme,
            ));
        }
        lines
    }

    /// Shared approval admission for both request event shapes: dedup on
    /// (session, request_id), bind the overlay request to this session's
    /// authority ids, and quarantine pre-modal input. `kind` is the typed
    /// preview the wire supplied — `Generic` when only a description exists.
    /// `call` is the true tool name and the host's own lines about the call.
    pub(super) fn enqueue_approval(
        &mut self,
        _transcript: &mut Transcript,
        request_id: String,
        subject: String,
        kind: ApprovalKind,
        policy_source: Option<&str>,
        call: Option<(&str, Vec<String>)>,
    ) {
        let key = (self.active_session.clone(), request_id.clone());
        if self.pending_approvals.contains(&key) {
            return;
        }
        self.pending_approvals.push_back(key);
        self.approval_subjects.insert(request_id.clone(), subject);
        // A command can be granted for the session: `ApprovedForSession`
        // reaches `resolve_tool_approval`, which records a session policy
        // rule on the exact command. Other kinds have no such grant.
        let mut options = vec![ApprovalDecision::Approved];
        // "Always allow" is offered only for an eligible request that no
        // known deny rule blocks; unknown rules withhold it.
        let allow_rule =
            rightkit_terminal_ui::render::allow_rule::derive_allow_rule(&kind, policy_source)
                .filter(|_| match &self.deny_rules {
                    Some(rules) => !request_denied_by_rules(&kind, rules),
                    None => false,
                })
                // The rule is written for `shell`; on another shell tool's card it would allow
                // something else than what is shown.
                .filter(|_| {
                    !matches!(kind, ApprovalKind::Exec { .. })
                        || call
                            .as_ref()
                            .is_none_or(|(name, _)| matches!(*name, "shell" | "Bash" | "bash"))
                });
        if allow_rule.is_some() {
            options.push(ApprovalDecision::ApprovedForPrefix);
        }
        if matches!(kind, ApprovalKind::Exec { .. }) {
            options.push(ApprovalDecision::ApprovedForSession);
        }
        if let Some(rule) = &allow_rule {
            self.approval_allow_rules
                .insert(request_id.clone(), (rule.clone(), kind.clone()));
        }
        options.push(ApprovalDecision::Denied);
        options.push(ApprovalDecision::Redirect);
        let policy_reason = approval_policy_reason(policy_source, &kind);
        // The overlay is bound to this session, so a request from any other
        // session is rejected inside `enqueue` and can never be answered
        // from this view.
        let mut request =
            ApprovalRequest::new(self.active_session.clone(), request_id, kind, options)
                .with_policy_reason(policy_reason)
                .with_allow_rule(allow_rule)
                .with_composer_had_text(self.composer_has_text);
        if let Some((tool_name, facts)) = call {
            request = request.with_tool_name(tool_name).with_facts(facts);
        }
        self.approval_overlay.enqueue(request);
        // Buffered keystrokes belong to the pre-modal screen: the drive
        // loop drains them before the first draw. The card itself is the
        // only approval prompt; nothing is echoed into the transcript.
        self.quarantine_input = true;
        self.approval_input_safe = false;
    }

    /// Settle the open answer before a user row: a user row ends the search for it, so it would
    /// otherwise stay open and hold back scrollback.
    pub(super) fn settle_before_user_row(&mut self, transcript: &mut Transcript) {
        let open = open_answer(transcript).is_some();
        transcript.finalize_last();
        if !open {
            return;
        }
        if let Some(answer) = transcript
            .live_messages()
            .filter(|m| m.speaker == Speaker::Assistant)
            .last()
        {
            self.answer_before_user_row.push_str(&answer.content);
        }
    }

    /// A viewed sub-agent's text is a cell of its own. As answer deltas it would join the root
    /// answer still being written.
    pub(super) fn show_agent_text(&mut self, transcript: &mut Transcript, text: String) {
        transcript.push_cell(Box::new(AssistantCell::new(text, true)), &self.theme);
    }

    /// Add assistant text to the open answer, opening one first when this turn has none. A notice
    /// that lands mid-answer does not end it, as in `Transcript::append_stream`.
    pub(super) fn apply_assistant_text(&mut self, transcript: &mut Transcript, text: &str) {
        if open_answer(transcript).is_none() {
            transcript.push(Message::assistant_streaming());
        }
        transcript.append_stream(text);
    }

    /// `✓ 5 steps · 1 file · 2 commands · 1m 12s`, or None for a turn that used no tool.
    pub(super) fn take_turn_summary(&mut self) -> Option<String> {
        let calls = std::mem::take(&mut self.turn_calls).len();
        let commands = std::mem::take(&mut self.turn_commands).len();
        let files = std::mem::take(&mut self.turn_files).len();
        if calls == 0 {
            return None;
        }
        let plural = |n: usize, one: &str| format!("{n} {one}{}", if n == 1 { "" } else { "s" });
        let mut parts = vec![plural(calls, "step")];
        if files > 0 {
            parts.push(plural(files, "file"));
        }
        if commands > 0 {
            parts.push(plural(commands, "command"));
        }
        if let Some(secs) = self.working_started.map(|at| at.elapsed().as_secs()) {
            parts.push(if secs < 60 {
                format!("{secs}s")
            } else {
                format!("{}m {:02}s", secs / 60, secs % 60)
            });
        }
        Some(format!("\u{2713} {}", parts.join(" \u{b7} ")))
    }

    pub(super) fn record(&mut self, transcript: &mut Transcript, event: DaemonEvent) {
        // Anything but another delta ends the pacing: queued answer text goes first, so order holds.
        if !matches!(event, DaemonEvent::AssistantDelta { .. }) && self.pacer.pending() {
            let queued = self.pacer.flush();
            self.apply_assistant_text(transcript, &queued);
        }
        if let DaemonEvent::TaskGraph { todos } = &event {
            // Durable plan state: rebuilds the list on resume after compaction.
            let items: Vec<serde_json::Value> = todos
                .iter()
                .map(|(title, status)| serde_json::json!({"content": title, "status": status}))
                .collect();
            self.todo_overlay
                .apply_todo_write(&serde_json::json!({ "todos": items }));
        }
        if let DaemonEvent::ToolStarted {
            call_id,
            name,
            args_preview,
        } = &event
        {
            if matches!(name.as_str(), "read_file" | "view_image") {
                if let Ok(args) = serde_json::from_str::<serde_json::Value>(args_preview) {
                    let path = ["path", "file_path", "image_path"]
                        .iter()
                        .find_map(|key| args.get(key).and_then(serde_json::Value::as_str));
                    if let Some(path) = path.filter(|p| p.to_ascii_lowercase().ends_with(".png")) {
                        if self.image_candidates.len() < 32 {
                            self.image_candidates
                                .insert(call_id.clone(), path.to_string());
                        }
                    }
                }
            }
            if name == "todo_write" {
                if let Ok(args) = serde_json::from_str::<serde_json::Value>(args_preview) {
                    self.todo_overlay.apply_todo_write(&args);
                }
            }
        }
        // #136 panes: usage and live tool timings (replayed events carry no
        // live turn, so they never record a timing).
        // The latest unexpected cache miss and its cause also go on the observability pane.
        if let DaemonEvent::System { text } = &event {
            if let Some((reason, tokens)) =
                rightkit_terminal_ui::observability_pane::parse_cache_miss_notice(text)
            {
                self.panes.obs.set_last_cache_miss(reason, tokens);
            } else if let Some((reason, tokens)) =
                rightkit_terminal_ui::observability_pane::parse_expected_cache_break_notice(text)
            {
                self.panes.obs.set_last_expected_cache_break(reason, tokens);
            }
        }
        if let DaemonEvent::ToolUpdated {
            call_id, status, ..
        } = &event
        {
            if *status != rightkit_terminal_ui::transcript::timeline::ToolStatus::Running {
                if let Some(path) = self.image_candidates.remove(call_id) {
                    self.images_to_show.push(path);
                }
            }
        }
        match &event {
            DaemonEvent::Usage {
                context_size,
                context_permille,
                cache_read,
                prompt,
                completion,
                cost_micros,
                cost_reported,
                rate_limit,
                cache_ttl_ms,
                ..
            } => {
                self.panes.on_usage(
                    *context_size,
                    *context_permille,
                    *cache_read,
                    *prompt,
                    *completion,
                    crate::tui_panes::UsageCost {
                        micros: *cost_micros,
                        reported: *cost_reported,
                    },
                );
                // Only a live turn's figures count down from now; a replayed event is history.
                if self.working_started.is_some()
                    || self
                        .live_tail_until
                        .is_some_and(|until| Instant::now() < until)
                {
                    if let Some(limit) = rate_limit {
                        self.panes.obs.set_rate_limit(*limit);
                    }
                    if let Some(ms) = cache_ttl_ms {
                        self.panes.obs.set_cache_ttl_ms(*ms);
                    }
                }
                if self.working_started.is_some() {
                    self.panes
                        .poll_ci(&std::env::current_dir().unwrap_or_default(), false);
                }
            }
            DaemonEvent::ToolStarted {
                call_id,
                name,
                args_preview,
            } if self.working_started.is_some() => {
                self.panes.tool_started(call_id, name);
                self.turn_calls.insert(call_id.clone());
                if matches!(previewed_tool(name), Some(PreviewedTool::Shell)) {
                    self.turn_commands.insert(call_id.clone());
                }
                if let Some(
                    PreviewedTool::Write { path_key }
                    | PreviewedTool::Edit { path_key }
                    | PreviewedTool::MultiEdit { path_key },
                ) = previewed_tool(name)
                {
                    if let Some(path) = serde_json::from_str::<serde_json::Value>(args_preview)
                        .ok()
                        .and_then(|args| args.get(path_key)?.as_str().map(str::to_string))
                    {
                        self.turn_files.insert(path);
                    }
                }
            }
            DaemonEvent::ToolUpdated {
                call_id, status, ..
            } if *status != rightkit_terminal_ui::transcript::timeline::ToolStatus::Running => {
                self.panes.tool_finished(call_id);
            }
            _ => {}
        }
        if matches!(&event, DaemonEvent::RouteDecided { .. }) {
            self.authoritative_route = true;
        }
        let was_route = matches!(&event, DaemonEvent::RouteDecided { .. });
        match &event {
            DaemonEvent::CredentialRequested {
                tool_call_id,
                provider,
            } => {
                self.pending_credential = Some(PendingCredential {
                    session_id: self.active_session.clone(),
                    request_id: tool_call_id.clone(),
                    provider: provider.clone(),
                    reason: credential_prompt_for_provider(provider),
                    secret: String::new(),
                });
                self.quarantine_input = true;
                self.approval_input_safe = false;
            }
            DaemonEvent::CredentialResolved { tool_call_id, .. } => {
                if self
                    .pending_credential
                    .as_ref()
                    .is_some_and(|pending| pending.request_id == *tool_call_id)
                {
                    if let Some(mut pending) = self.pending_credential.take() {
                        pending.secret.clear();
                    }
                    self.approval_input_safe = true;
                }
            }
            DaemonEvent::McpElicitationRequested {
                server_name,
                request_id,
                mode,
                message,
                requested_schema,
                url,
                elicitation_id,
            } => {
                let mode = match mode.as_str() {
                    "form" => rightkit_agent_engine_protocol::ElicitationRequest::Form {
                        message: message.clone(),
                        requested_schema: requested_schema
                            .as_deref()
                            .and_then(|json| serde_json::from_str(json).ok())
                            .unwrap_or_else(|| serde_json::json!({})),
                    },
                    _ => rightkit_agent_engine_protocol::ElicitationRequest::Url {
                        message: message.clone(),
                        url: url.clone().unwrap_or_default(),
                        elicitation_id: elicitation_id.clone().unwrap_or_default(),
                    },
                };
                let form = match &mode {
                    rightkit_agent_engine_protocol::ElicitationRequest::Form {
                        requested_schema, ..
                    } => rightkit_terminal_ui::render::elicitation_form::ElicitationForm::from_schema(
                        requested_schema,
                    )
                    .ok(),
                    _ => None,
                };
                self.pending_elicitation = Some(PendingElicitation {
                    form,
                    session_id: self.active_session.clone(),
                    request_id: format!("{server_name}:{request_id}"),
                    server_name: server_name.clone(),
                    message: message.clone(),
                    mode,
                    content: String::new(),
                });
                self.quarantine_input = true;
                self.approval_input_safe = false;
            }
            DaemonEvent::Usage {
                context_permille,
                cache_read,
                prompt,
                cost_micros,
                cost_reported,
                cost_billed,
                ..
            } => {
                // The gauge reads the runtime's own figures; nothing is
                // computed here. A zero fraction means "window unknown".
                self.context_fraction =
                    (*context_permille > 0).then(|| *context_permille as f64 / 1000.0);
                self.last_prompt = (*prompt > 0).then_some((*prompt, *cache_read));
                if *cost_reported {
                    self.cost_usd = cost_micros.map(|micros| micros as f64 / 1_000_000.0);
                    self.cost_billed = *cost_billed && cost_micros.is_some();
                }
            }
            DaemonEvent::ReasoningDelta { token } => {
                if self.reasoning_buf.len() < 8192 {
                    self.reasoning_buf.push_str(token);
                }
                if let Some(heading) = reasoning_heading_of(&self.reasoning_buf) {
                    self.reasoning_heading = Some(heading);
                }
            }
            DaemonEvent::ReasoningSettled => self.reasoning_buf.clear(),
            DaemonEvent::ToolArgumentsPartial {
                name,
                arguments_json,
                ..
            } if self.working_started.is_some() => {
                self.pending_tool_label = Some(tool_activity_label(name, arguments_json));
            }
            DaemonEvent::ToolStarted {
                call_id,
                name,
                args_preview,
            } => {
                // Prose that came before a tool call is complete: settle it so
                // it flushes above the live tool rows, in the order it was said.
                transcript.finalize_last();
                self.answer_before_user_row.clear();
                // A tool phase replaces the reasoning heading as the header.
                self.reasoning_heading = None;
                self.pending_tool_label = None;
                self.active_tools
                    .push((call_id.clone(), tool_activity_label(name, args_preview)));
                self.running_tools.start(
                    rightkit_terminal_ui::running_panel::WorkKind::Tool,
                    call_id,
                    name,
                    Instant::now(),
                );
            }
            DaemonEvent::ToolUpdated {
                call_id, status, ..
            } if *status != rightkit_terminal_ui::transcript::timeline::ToolStatus::Running => {
                self.active_tools.retain(|(id, _)| id != call_id);
                self.running_tools
                    .finish(rightkit_terminal_ui::running_panel::WorkKind::Tool, call_id);
            }
            _ => {}
        }
        // An interrupted turn leaves its partial answer open ("Assistant …");
        // the stop notice that follows is the point it settles.
        if matches!(&event, DaemonEvent::System { text } if text.starts_with("Turn interrupted")) {
            transcript.finalize_last();
            self.answer_before_user_row.clear();
        }
        // The runtime marks no end of reasoning: prose or a tool call is it.
        // Any other visible transcript row (a completed answer replayed from
        // durable history without deltas, a user message, a notice, a failure)
        // also ends it, so the Thought row never lands after what followed it.
        if matches!(
            &event,
            DaemonEvent::AssistantDelta { .. }
                | DaemonEvent::AssistantCompleted { .. }
                | DaemonEvent::AssistantSettled
                | DaemonEvent::ToolStarted { .. }
                | DaemonEvent::UserMessage { .. }
                | DaemonEvent::System { .. }
                | DaemonEvent::Status(_)
        ) {
            self.settle_reasoning(transcript);
        }
        if match &event {
            DaemonEvent::AssistantDelta { token } => !token.trim().is_empty(),
            DaemonEvent::AssistantCompleted { text } => !text.trim().is_empty(),
            DaemonEvent::System { text } => !is_internal_wire_label(text),
            DaemonEvent::ToolStarted { .. } | DaemonEvent::Status(_) => true,
            _ => false,
        } {
            self.turn_outcome_seen = true;
        }
        match &event {
            // These are represented by request cards/state above; the timeline
            // reducer records their durable form without a duplicate transcript row.
            DaemonEvent::McpElicitationRequested { .. }
            | DaemonEvent::CredentialRequested { .. }
            | DaemonEvent::TaskGraph { .. }
            | DaemonEvent::ToolArgumentsPartial { .. }
            | DaemonEvent::CredentialResolved { .. } => {}
            DaemonEvent::UserMessage { text } => {
                self.swallow_interrupt_notice = false;
                // Ctrl+O expands the latest cell of the current turn only; a
                // cell from an earlier turn would be re-appended out of order.
                self.expandable = None;
                self.expand_cursor = None;
                self.settle_before_user_row(transcript);
                transcript.push(Message::user(text.clone()));
            }
            // An Esc rejection already printed its own stop notice; the
            // runtime's matching `Turn interrupted` is the same stop, so it
            // is recorded in the timeline but not shown a second time.
            DaemonEvent::System { text }
                if self.swallow_interrupt_notice && text.starts_with("Turn interrupted") =>
            {
                self.swallow_interrupt_notice = false;
            }
            // Internal wire events that fell through to a `[camelCaseName]`
            // diagnostic carry no user-facing content; never print the name.
            DaemonEvent::System { text } if is_internal_wire_label(text) => {}
            DaemonEvent::System { text } => transcript.push(Message::system(text.clone())),
            DaemonEvent::Status(signal) => {
                let view = rightkit_terminal_ui::render::status::signal_view(signal);
                transcript.push(Message::system(view.notice));
                if let rightkit_terminal_ui::transcript::timeline::RunSignal::Failed { .. } = signal
                {
                    let elapsed = self.working_started.map_or(0, |s| s.elapsed().as_secs());
                    self.failed_hold = Some((signal.clone(), elapsed));
                }
                self.working_signal = Some(signal.clone());
            }
            DaemonEvent::AssistantDelta { token } => {
                // Whole lines are paced (one per tick, a big backlog at once); a token with no
                // newline goes straight through when nothing waits.
                let ready = self.pacer.push(token, Instant::now());
                if !ready.is_empty() {
                    self.apply_assistant_text(transcript, &ready);
                }
            }
            // Folded into the gauge above; usage is never a transcript line.
            DaemonEvent::Usage { .. } => {}
            // Vendor rate-limit telemetry: footer state plus one notice per
            // status change. Never working-line, outcome or reasoning state.
            // An event without a status carries nothing to show.
            DaemonEvent::RateLimit { status, .. } if status.is_empty() => {}
            DaemonEvent::RateLimit {
                status,
                account,
                window,
                resets_at,
                utilization_permille,
            } => {
                let next = (status != "allowed").then(|| RateLimitState {
                    status: status.clone(),
                    account: account.clone(),
                    window: window.clone(),
                    resets_at: *resets_at,
                    utilization_permille: *utilization_permille,
                });
                let changed = self.rate_limit.as_ref().map(|state| state.status.as_str())
                    != next.as_ref().map(|state| state.status.as_str());
                // A replayed row whose window has already reset (resume) is
                // history: keep it out of the transcript as well as the footer.
                let stale = resets_at.is_some_and(|at| at <= rate_limit_now());
                if let (true, false, Some(state)) = (changed, stale, next.as_ref()) {
                    transcript.push(Message::system(rate_limit_notice(state)));
                }
                self.rate_limit = next;
            }
            DaemonEvent::AssistantSettled => {
                self.answer_before_user_row.clear();
                transcript.finalize_last();
            }
            DaemonEvent::AssistantCompleted { text } => {
                let shown = std::mem::take(&mut self.answer_before_user_row);
                let text = rightkit_terminal_ui::render::sanitize(text);
                // A retried answer streams a blank line first that the completed text lacks.
                let rest = text.trim_start().strip_prefix(shown.trim_start());
                transcript.complete_assistant(rest.unwrap_or(&text));
            }
            DaemonEvent::ReasoningDelta { token } => match self.live_cells.last_mut() {
                Some(LiveCell::Reasoning {
                    text,
                    settled: false,
                }) => text.push_str(token),
                _ => {
                    // A replayed block arrives outside a turn: its duration is not known.
                    self.reasoning_started = self.working_started.map(|_| Instant::now());
                    self.push_live_cell(
                        LiveCell::Reasoning {
                            text: token.clone(),
                            settled: false,
                        },
                        Vec::new(),
                    )
                }
            },
            DaemonEvent::ReasoningSettled => self.settle_reasoning(transcript),
            DaemonEvent::ToolStarted {
                call_id,
                name,
                args_preview,
            } => {
                self.exec_started.insert(call_id.clone(), Instant::now());
                self.exec_output_streamed.remove(call_id);
                // Calls that start within one batch (same instant, no output
                // yet) are drawn as one parallel block.
                let merge = match (&self.batch, self.live_cells.last()) {
                    (Some((at, ids)), Some(LiveCell::Exec(_))) => {
                        at.elapsed() < Duration::from_millis(400)
                            && ids.iter().all(|(id, _, _)| {
                                !self.exec_output_streamed.contains(id)
                                    && self.exec_cell_index.contains_key(id)
                            })
                    }
                    _ => false,
                };
                if merge {
                    let (at, mut ids) = self.batch.take().expect("batch");
                    ids.push((call_id.clone(), name.clone(), args_preview.clone()));
                    let calls = ids
                        .iter()
                        .map(|(id, n, a)| ExecCall::tool(id.clone(), n.clone(), a.clone()))
                        .collect();
                    let slot = self.live_cells.len() - 1;
                    self.live_cells[slot] = LiveCell::Exec(ExecCell::parallel(calls));
                    self.exec_cell_index.insert(call_id.clone(), slot);
                    // The rebuilt block starts from argv-free calls; reapply
                    // every outcome already known for its members.
                    let known: Vec<(String, String)> = ids
                        .iter()
                        .filter_map(|(id, _, _)| {
                            self.pending_permissions
                                .get(id)
                                .map(|label| (id.clone(), label.clone()))
                        })
                        .collect();
                    if let Some(exec) = self.exec_cell_for(call_id) {
                        for (id, label) in &known {
                            exec.set_permission(id, label);
                        }
                    }
                    self.batch = Some((at, ids));
                } else {
                    let mut call =
                        ExecCall::tool(call_id.clone(), name.clone(), args_preview.clone());
                    call.permission = self.pending_permissions.get(call_id).cloned();
                    self.batch = Some((
                        Instant::now(),
                        vec![(call_id.clone(), name.clone(), args_preview.clone())],
                    ));
                    self.push_live_cell(LiveCell::Exec(ExecCell::new(call)), vec![call_id.clone()]);
                }
            }
            DaemonEvent::ToolUpdated {
                call_id,
                status,
                output_preview,
            } => {
                use rightkit_terminal_ui::transcript::timeline::ToolStatus;
                match status {
                    ToolStatus::Running => {
                        if let Some(exec) = self.exec_cell_for(call_id) {
                            exec.append_output(call_id, output_preview);
                        }
                        if !output_preview.is_empty() {
                            self.exec_output_streamed.insert(call_id.clone());
                        }
                    }
                    ToolStatus::Succeeded | ToolStatus::Failed => {
                        // A196: the engine appends a `[file collision: ...]`
                        // note when another session edited the same file.
                        for line in output_preview
                            .lines()
                            .filter(|line| line.starts_with("[file collision:"))
                        {
                            transcript.push(Message::system(
                                line.trim_start_matches('[')
                                    .trim_end_matches(']')
                                    .to_string(),
                            ));
                        }
                        let exit_code = if *status == ToolStatus::Succeeded {
                            0
                        } else {
                            tool_exit_code(output_preview)
                        };
                        let duration = self
                            .exec_started
                            .remove(call_id)
                            .map(|started| started.elapsed())
                            .unwrap_or(Duration::ZERO);
                        let mut unplaced =
                            Some(CommandOutput::new(exit_code, output_preview.clone()));
                        if let Some(exec) = self.exec_cell_for(call_id) {
                            if let Some(output) = unplaced.take() {
                                exec.complete_call(call_id, output, duration);
                            }
                        }
                        if let Some(output) =
                            unplaced.filter(|_| !self.settled_tool_calls.contains(call_id))
                        {
                            // No live row holds this call: its start never
                            // arrived (a session-granted run is auto-approved
                            // and can reach the result without a request
                            // card) or the row was evicted. Rebuild the row
                            // from the timeline so the run is never invisible.
                            let (name, args) = self
                                .timeline
                                .entries()
                                .iter()
                                .rev()
                                .find_map(|e| match e {
                                    rightkit_terminal_ui::transcript::timeline::TimelineEntry::Tool {
                                        call_id: id,
                                        name,
                                        args_preview,
                                        ..
                                    } if id == call_id => {
                                        Some((name.clone(), args_preview.clone()))
                                    }
                                    _ => None,
                                })
                                .unwrap_or_else(|| ("tool".to_string(), String::new()));
                            let mut rebuilt = ExecCall::tool(call_id.clone(), name, args);
                            rebuilt.permission = self.pending_permissions.get(call_id).cloned();
                            let mut cell = ExecCell::new(rebuilt);
                            cell.complete_call(call_id, output, duration);
                            self.push_live_cell(LiveCell::Exec(cell), vec![call_id.clone()]);
                        }
                        self.exec_output_streamed.remove(call_id);
                        if self.settle_exec_cell(transcript, call_id) {
                            if self.settled_tool_calls.len() > 512 {
                                self.settled_tool_calls.clear();
                            }
                            self.settled_tool_calls.insert(call_id.clone());
                        }
                    }
                }
            }
            DaemonEvent::ApprovalRequested {
                request_id,
                summary,
            } => {
                self.enqueue_approval(
                    transcript,
                    request_id.clone(),
                    summary.clone(),
                    ApprovalKind::Generic {
                        description: summary.clone(),
                    },
                    None,
                    None,
                );
            }
            DaemonEvent::ToolApprovalRequested {
                request_id,
                call_name,
                arguments_json,
                policy_source,
                proposed_change,
                facts,
                ..
            } => {
                // Rich wire payload: the nested call's name/argumentsJson
                // become the Codex Exec/Patch preview instead of a flattened
                // Generic description. Identity, dedup, session binding and
                // the input quarantine are identical to the free-text path.
                let (kind, note) = approval_kind_for_call(
                    call_name,
                    arguments_json,
                    proposed_change.as_deref(),
                    self.approval_cwd.as_deref(),
                );
                let subject = approval_subject(&kind, call_name);
                let facts = note.into_iter().chain(facts.iter().cloned()).collect();
                self.approval_calls.insert(
                    request_id.clone(),
                    (call_name.clone(), arguments_json.clone()),
                );
                self.enqueue_approval(
                    transcript,
                    request_id.clone(),
                    subject,
                    kind,
                    policy_source.as_deref(),
                    Some((call_name.as_str(), facts)),
                );
            }
            DaemonEvent::ApprovalResolved {
                request_id,
                approved,
            } => {
                self.pending_approvals
                    .retain(|(session, id)| session != &self.active_session || id != request_id);
                self.approval_overlay
                    .resolve_external(&self.active_session, request_id);
                // Settled approvals get the Codex approval-decision cell in
                // the transcript; the summary is read back off the timeline
                // entry the request event already folded in.
                let (timeline_summary, already_recorded) = self
                    .timeline
                    .entries()
                    .iter()
                    .rev()
                    .find_map(|e| match e {
                        rightkit_terminal_ui::transcript::timeline::TimelineEntry::Approval {
                            request_id: id,
                            summary,
                            resolution,
                            ..
                        } if id == request_id => Some((summary.clone(), resolution.is_some())),
                        _ => None,
                    })
                    .unwrap_or_default();
                // The local decision and the durable `toolApprovalResolved`
                // event both land here; only the first paints a cell. The
                // subject is the human one captured with the request
                // (`shell · echo hi`), never the raw `name {json}` summary.
                let summary = self
                    .approval_subjects
                    .remove(request_id)
                    .unwrap_or(timeline_summary);
                let granted_for_session = self.session_grants.remove(request_id);
                let granted_always = self.always_grants.remove(request_id);
                let call_info = self.approval_calls.remove(request_id);
                // One action, one line: the outcome becomes a dim field on
                // the tool's own row. Only a request with no call to attach
                // to (free-text approvals) keeps its own decision row.
                if !already_recorded {
                    let label = match (*approved, granted_always, granted_for_session) {
                        (false, _, _) => "denied",
                        (true, true, _) => "always allowed",
                        (true, false, true) => "allowed for session",
                        (true, false, false) => "allowed once",
                    };
                    if let Some((name, args)) = call_info {
                        if self.pending_permissions.len() > 512 {
                            self.pending_permissions.clear();
                        }
                        self.pending_permissions
                            .insert(request_id.clone(), label.to_string());
                        let attached = self
                            .exec_cell_for(request_id)
                            .is_some_and(|exec| exec.set_permission(request_id, label));
                        // A denied call may never start: give it its one row now.
                        if !attached && !*approved && !self.settled_tool_calls.contains(request_id)
                        {
                            let mut call = ExecCall::tool(request_id.clone(), name, args);
                            call.permission = Some(label.to_string());
                            let mut cell = ExecCell::new(call);
                            cell.complete_call(
                                request_id,
                                CommandOutput::new(1, String::new()),
                                Duration::ZERO,
                            );
                            self.push_live_cell(LiveCell::Exec(cell), vec![request_id.clone()]);
                            if self.settle_exec_cell(transcript, request_id) {
                                self.settled_tool_calls.insert(request_id.clone());
                            }
                        }
                    } else {
                        transcript.push_cell(
                            approval_decision_cell(
                                &summary,
                                if *approved && granted_for_session {
                                    DecisionOutcome::ApprovedForSession
                                } else if *approved {
                                    DecisionOutcome::Approved
                                } else {
                                    DecisionOutcome::Denied
                                },
                                DecisionActor::User,
                            ),
                            &self.theme,
                        );
                    }
                }
            }
            DaemonEvent::UserQuestionAsked {
                question_id,
                questions,
            } => {
                if !questions.is_empty() {
                    self.pending_question = Some(PendingQuestion {
                        question_id: question_id.clone(),
                        prompts: questions.clone(),
                        current: 0,
                        answers: serde_json::Map::new(),
                        answer_text: String::new(),
                        selected: 0,
                        toggled: Vec::new(),
                    });
                    self.quarantine_input = true;
                    self.approval_input_safe = false;
                }
                let lines = questions
                    .iter()
                    .enumerate()
                    .map(|(index, question)| {
                        let options = question
                            .options
                            .iter()
                            .enumerate()
                            .map(|(option, label)| format!("{}:{label}", option + 1))
                            .collect::<Vec<_>>()
                            .join(" ");
                        format!("{}. {} [{}]", index + 1, question.question, options)
                    })
                    .collect::<Vec<_>>()
                    .join("\n");
                transcript.push(Message::system(format!("Question: {lines}")));
            }
            DaemonEvent::UserQuestionAnswered { question_id } => {
                if self
                    .pending_question
                    .as_ref()
                    .is_some_and(|pending| pending.question_id == *question_id)
                {
                    self.pending_question = None;
                }
            }
            DaemonEvent::PlanPresented { plan_id, plan } => {
                self.pending_plan = Some(PendingPlan {
                    plan_id: plan_id.clone(),
                    plan: plan.clone(),
                    decision: None,
                    clear_context: false,
                });
                self.quarantine_input = true;
                self.approval_input_safe = false;
                transcript.push(Message::system(format!("Plan awaiting approval:\n{plan}\nPress y (approve), c (approve and clear context) or n (reject), Enter submit, Esc cancel.")));
            }
            DaemonEvent::PlanResolved { plan_id, .. } => {
                if self
                    .pending_plan
                    .as_ref()
                    .is_some_and(|pending| pending.plan_id == *plan_id)
                {
                    self.pending_plan = None;
                }
            }
            DaemonEvent::RouteDecided { model, actor, .. } => {
                // The first route only seeds the identity strip; a later
                // change of model or actor draws one dim divider.
                let now = (model.clone(), actor.clone());
                if let Some(previous) = &self.divider_route {
                    if *previous != now && !model.is_empty() {
                        transcript.push_cell(
                            Box::new(NoticeCell::new(
                                format!(
                                    "\u{2500}\u{2500} now {actor} \u{b7} {model} \u{2500}\u{2500}"
                                ),
                                Role::Dim,
                            )),
                            &self.theme,
                        );
                    }
                }
                if !model.is_empty() {
                    self.divider_route = Some(now);
                }
            }
            DaemonEvent::TaskUpdated { label, status, .. } => {
                transcript.push_cell(
                    Box::new(NoticeCell::new(
                        format!("Task {label}: {status:?}"),
                        Role::Dim,
                    )),
                    &self.theme,
                );
            }
            DaemonEvent::SubagentUpdated { label, status, .. } => {
                transcript.push_cell(
                    Box::new(NoticeCell::new(
                        format!("Subagent {label}: {status:?}"),
                        Role::Dim,
                    )),
                    &self.theme,
                );
            }
            DaemonEvent::CheckReported {
                label,
                passed,
                detail,
                ..
            } => {
                let mut text = format!(
                    "Check {label}: {}",
                    if *passed { "passed" } else { "failed" }
                );
                if !detail.is_empty() {
                    text.push_str(&format!(" — {detail}"));
                }
                let role = if *passed {
                    Role::Success
                } else {
                    Role::Failure
                };
                transcript.push_cell(Box::new(NoticeCell::new(text, role)), &self.theme);
            }
        }
        self.reducer.apply(&mut self.timeline, event);
        if was_route {
            let before = self.identity.attribution().map(|a| a.model.clone());
            self.identity.sync(&self.timeline);
            if self.identity.boundary_crossed() {
                // The route changed mid-session: mark the boundary in the
                // transcript so earlier output stays attributed to the
                // earlier model.
                let after = self
                    .identity
                    .attribution()
                    .map(|a| a.model.clone())
                    .unwrap_or_default();
                let text = match before {
                    Some(before) if !before.is_empty() => {
                        format!("\u{2500}\u{2500} route changed: {before} \u{2192} {after} \u{2500}\u{2500}")
                    }
                    _ => format!("\u{2500}\u{2500} route: {after} \u{2500}\u{2500}"),
                };
                transcript.push_cell(Box::new(NoticeCell::new(text, Role::Dim)), &self.theme);
            }
        }
    }

    /// S:I3 — the common case: one host-side notice, recorded in both
    /// structures so the timeline is never a subset of the transcript.
    pub(super) fn notice(&mut self, transcript: &mut Transcript, text: impl Into<String>) {
        // A stop notice reads after the call it stopped, so settle any row
        // the stop left running before the notice lands.
        self.settle_stale_live_tools(transcript);
        self.record(transcript, DaemonEvent::System { text: text.into() });
    }
}

/// S:I7 — read the `--plain` / `--reduced-motion` pair the CLI would pass,
/// combined with the environment conventions `LayoutMode::resolve` expects.
///
/// `NO_COLOR` and `TERM=dumb` are read here rather than in the TUI crate so
/// this binary keeps owning process-environment access; the crate stays a
/// pure function of the four booleans it is given.
pub(super) fn resolve_layout_mode(host: &impl TurnHost) -> LayoutMode {
    let (no_color, term_dumb) = env_layout_signals(
        std::env::var("NO_COLOR").ok().as_deref(),
        std::env::var("TERM").ok().as_deref(),
    );
    LayoutMode::resolve(
        host.plain_output(),
        host.reduced_motion(),
        no_color,
        term_dumb,
    )
}

/// `NO_COLOR` set to anything non-empty, and `TERM=dumb`. Pure (the raw
/// values are passed in) so the resolution is testable without mutating
/// the process environment.
pub(super) fn env_layout_signals(no_color: Option<&str>, term: Option<&str>) -> (bool, bool) {
    // NO_COLOR is a presence convention: an explicitly empty value still
    // means the user opted out. Match terminal capability detection rather
    // than silently re-enabling motion for `NO_COLOR=`.
    let no_color = no_color.is_some();
    let term_dumb = term
        .map(|value| value.eq_ignore_ascii_case("dumb"))
        .unwrap_or(false);
    (no_color, term_dumb)
}

/// Restores the terminal on every exit path: normal quit, error, or panic.
///
/// Armed as soon as raw mode is enabled and dropped exactly once, at the very
/// end of [`drive`]. A panic anywhere after `engage()` still runs `Drop`
/// during unwind; the panic hook installed alongside it covers output
/// written before the default hook prints, so the message itself is not
/// swallowed by a broken terminal.
pub(super) struct TerminalGuard {
    pub(super) active: Arc<AtomicBool>,
}

impl TerminalGuard {
    pub(super) fn engage() -> io::Result<Self> {
        Self::engage_with(rightkit_terminal_ui::terminal::session::set_modes)
    }

    pub(super) fn engage_with(set_modes: impl FnOnce() -> io::Result<()>) -> io::Result<Self> {
        if let Err(error) = set_modes() {
            restore_terminal();
            return Err(error);
        }
        let active = Arc::new(AtomicBool::new(true));
        install_panic_hook(active.clone());
        stderr_guard::silence();
        Ok(Self { active })
    }
}

/// While the live viewport owns the terminal, raw writes to the process's
/// stderr (a library `eprintln!`, a child's diagnostic) land on the same
/// screen as the painted frame and corrupt it. The guard points stderr at
/// `<state root>/logs/stderr.log` for the lifetime of the viewport (the null
/// device when that file cannot be opened) and puts the original back in
/// [`restore_terminal`], so errors printed after the TUI exits (and the panic
/// message, which prints after the hook restores the terminal) still reach the
/// user. Compiled out of unit-test binaries, where fd 2 belongs to the harness.
pub(super) mod stderr_guard {
    #[cfg(windows)]
    mod imp {
        use std::sync::atomic::{AtomicIsize, Ordering};

        static SAVED: AtomicIsize = AtomicIsize::new(0);
        const STD_ERROR_HANDLE: u32 = -12i32 as u32;

        #[link(name = "kernel32")]
        unsafe extern "system" {
            fn GetStdHandle(which: u32) -> isize;
            fn SetStdHandle(which: u32, handle: isize) -> i32;
        }

        pub fn silence() {
            if SAVED.load(Ordering::SeqCst) != 0 {
                return;
            }
            // Raw stderr goes to the log file under the state root (D4); the
            // null device only when that file cannot be opened.
            let Some(null) = crate::cli_log::open_stderr_sink()
                .or_else(|| std::fs::OpenOptions::new().write(true).open("NUL").ok())
            else {
                return;
            };
            // SAFETY: plain handle queries/swaps on this process's own std handle.
            let saved = unsafe { GetStdHandle(STD_ERROR_HANDLE) };
            if saved == 0 || saved == -1 {
                return;
            }
            use std::os::windows::io::IntoRawHandle;
            let null = null.into_raw_handle() as isize;
            if unsafe { SetStdHandle(STD_ERROR_HANDLE, null) } != 0 {
                SAVED.store(saved, Ordering::SeqCst);
            }
        }

        pub fn restore() {
            let saved = SAVED.swap(0, Ordering::SeqCst);
            if saved != 0 {
                // SAFETY: `saved` is the handle this process owned before `silence`.
                unsafe { SetStdHandle(STD_ERROR_HANDLE, saved) };
            }
        }
    }

    #[cfg(unix)]
    mod imp {
        use std::sync::atomic::{AtomicI32, Ordering};

        static SAVED: AtomicI32 = AtomicI32::new(-1);

        pub fn silence() {
            if SAVED.load(Ordering::SeqCst) >= 0 {
                return;
            }
            // SAFETY: duplicating/redirecting this process's own fd 2.
            unsafe {
                let saved = libc::dup(2);
                if saved < 0 {
                    return;
                }
                // Raw stderr goes to the log file under the state root (D4); the
                // null device only when that file cannot be opened.
                let null = match crate::cli_log::open_stderr_sink() {
                    Some(file) => std::os::fd::IntoRawFd::into_raw_fd(file),
                    None => libc::open(c"/dev/null".as_ptr(), libc::O_WRONLY),
                };
                if null < 0 {
                    libc::close(saved);
                    return;
                }
                if libc::dup2(null, 2) < 0 {
                    libc::close(saved);
                } else {
                    SAVED.store(saved, Ordering::SeqCst);
                }
                libc::close(null);
            }
        }

        pub fn restore() {
            let saved = SAVED.swap(-1, Ordering::SeqCst);
            if saved >= 0 {
                // SAFETY: `saved` is the duplicate of the original fd 2.
                unsafe {
                    libc::dup2(saved, 2);
                    libc::close(saved);
                }
            }
        }
    }

    pub fn silence() {
        imp::silence();
    }

    pub fn restore() {
        imp::restore();
    }
}

impl Drop for TerminalGuard {
    fn drop(&mut self) {
        restore_terminal();
        self.active.store(false, Ordering::SeqCst);
    }
}

/// Best-effort terminal restoration: leave raw mode, leave any alternate
/// screen, show the cursor, reset any leaked scroll region. Safe to call more
/// than once and safe to call from a panic hook (no allocation beyond the
/// escape-sequence writes, no locking beyond `Stdout`'s own internal lock).
pub(super) fn restore_terminal() {
    stderr_guard::restore();
    let mut out = io::stdout();
    let _ = execute!(out, DisableMouseCapture, DisableFocusChange);
    let _ = rightkit_terminal_ui::terminal::session::restore_after_exit();
    // Also reset VT mouse/focus explicitly: Crossterm may take its Win32
    // fallback, which restores console flags without emitting protocol resets.
    // `\x1b[r` clears any scroll region left set by `terminal::history`;
    // `\x1b[?1049l` leaves the alternate screen if a modal was open;
    // `\x1b[?25h` guarantees the cursor is visible.
    let _ = out.write_all(b"\x1b[?1000l\x1b[?1002l\x1b[?1003l\x1b[?1006l\x1b[?1015l\x1b[r\x1b[?1049l\x1b[?25h\x1b[?1004l");
    let _ = out.flush();
}

#[cfg(unix)]
pub(super) fn suspend_tui() {
    restore_terminal();
    // `suspend_current_process` raises SIGTSTP on this process and returns once it is
    // continued (SIGCONT).
    let _ = rightkit_child_process::suspend_current_process();
    let _ = rightkit_terminal_ui::terminal::session::set_modes();
    stderr_guard::silence();
}

/// RAII guard that runs a resume closure on drop. A host surface that pauses
/// TUI input (e.g. onboarding's line prompts) wraps its work in this guard so
/// the input thread is always resumed — even on panic/early return.
pub struct InputPauseGuard<F: FnOnce()> {
    pub(super) resume: Option<F>,
}

impl<F: FnOnce()> InputPauseGuard<F> {
    pub fn new(resume: F) -> Self {
        Self {
            resume: Some(resume),
        }
    }
}

impl<F: FnOnce()> Drop for InputPauseGuard<F> {
    fn drop(&mut self) {
        if let Some(resume) = self.resume.take() {
            resume();
        }
    }
}

/// Put the terminal back under TUI control after the panic hook restored it
/// for a panic the event loop then survived (a turn task caught by tokio).
pub(super) fn rearm_terminal() {
    let _ = rightkit_terminal_ui::terminal::session::set_modes();
    stderr_guard::silence();
}

/// Install a panic hook that restores the terminal before the default hook
/// prints, so a panicking component leaves a usable shell instead of one
/// stuck in raw mode with the cursor hidden and a stale scroll region.
///
/// Installed once per [`TerminalGuard::engage`] call; chains to whatever hook
/// was previously registered so panic output (backtraces, `RUST_BACKTRACE`)
/// is unaffected.
pub(super) fn install_panic_hook(active: Arc<AtomicBool>) {
    let previous = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        if active.load(Ordering::SeqCst) {
            restore_terminal();
        }
        previous(info);
    }));
}

/// The one root session this host actually owns.
///
/// This host runs a single local session against the engine directly; there
/// is no daemon feed yet, so the session list and agent tree are exactly one
/// entry each. The ids are stable strings so [`NavIntent::SwitchSession`] and
/// [`NavIntent::Stop`] can tell "the thing I control" from "a stale or
/// remote id nobody here can reach".
pub(super) const LOCAL_SESSION_ID: &str = "local";

pub(super) const LOCAL_AGENT_ID: &str = "local-root";

/// Reader-acknowledged exclusive-pause handshake (P1-10).
///
/// The old mechanism was a bare `AtomicBool` the reader checked only BETWEEN
/// poll cycles: a keystroke arriving while a pause was being requested could
/// still be consumed, and the pausing surface got no acknowledgement that the
/// reader had actually exited `poll`/`read`. The handshake closes both holes:
///
/// - [`InputPause::request`] blocks until the reader has observed the
///   request at a cycle boundary — i.e. AFTER its last `poll`/`read`
///   completed — and has acknowledged it will not touch the tty again until
///   resume. When `request` returns, the tty is exclusively the requester's.
/// - [`InputPause::resume`] releases the reader; it re-enters `poll` on its
///   next cycle.
///
/// Stale events that were queued in the window between the last reader cycle
/// and the acknowledgement are drained by the host (`take_input_drain`) and,
/// belt-and-braces, dropped by the drive loop while [`Self::is_paused`].
#[derive(Debug)]
pub struct InputPause {
    pub(super) state: Mutex<PauseState>,
    pub(super) signal: Condvar,
    pub(super) quarantine: AtomicBool,
    pub(super) quarantine_result: Mutex<Result<(), String>>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum PauseState {
    /// Reader is polling/reading normally.
    Running,
    /// A pause was requested; the reader may still be inside poll/read.
    Requested,
    /// The reader exited poll/read and is parked; the tty is exclusive.
    Acknowledged,
}

impl InputPause {
    pub fn new() -> Arc<Self> {
        Arc::new(Self {
            state: Mutex::new(PauseState::Running),
            signal: Condvar::new(),
            quarantine: AtomicBool::new(false),
            quarantine_result: Mutex::new(Ok(())),
        })
    }

    pub(super) fn lock(&self) -> std::sync::MutexGuard<'_, PauseState> {
        self.state.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Request an exclusive pause and BLOCK until the input reader confirms
    /// it has exited poll/read and will not touch the tty until resume.
    /// Idempotent when a pause is already acknowledged.
    pub fn request(&self) {
        let mut state = self.lock();
        if *state == PauseState::Running {
            *state = PauseState::Requested;
            self.signal.notify_all();
        }
        while *state != PauseState::Acknowledged {
            state = self.signal.wait(state).unwrap_or_else(|e| e.into_inner());
        }
    }

    /// [`Self::request`] with a deadline, for callers (and tests) that must
    /// not block forever if the reader thread is gone. Returns whether the
    /// acknowledgement arrived in time.
    pub fn request_with_deadline(&self, deadline: Duration) -> bool {
        let started = std::time::Instant::now();
        let mut state = self.lock();
        if *state == PauseState::Running {
            *state = PauseState::Requested;
            self.signal.notify_all();
        }
        while *state != PauseState::Acknowledged {
            let elapsed = started.elapsed();
            if elapsed >= deadline {
                return false;
            }
            let (next, _timed_out) = self
                .signal
                .wait_timeout(state, deadline - elapsed)
                .unwrap_or_else(|e| e.into_inner());
            state = next;
        }
        true
    }

    /// Release an acknowledged pause; the reader resumes on its next cycle.
    pub fn resume(&self) {
        let mut state = self.lock();
        self.quarantine.store(false, Ordering::Release);
        if *state != PauseState::Running {
            *state = PauseState::Running;
            self.signal.notify_all();
        }
    }

    /// Ask the sole reader to discard terminal input before acknowledging.
    /// Success leaves it parked until the drive loop drains its FIFO & resumes.
    pub(super) fn quarantine_and_park(&self) -> Result<(), String> {
        {
            let mut state = self.lock();
            if *state != PauseState::Running {
                return Err("terminal input is already owned by another interaction".into());
            }
            *self
                .quarantine_result
                .lock()
                .unwrap_or_else(|e| e.into_inner()) = Ok(());
            self.quarantine.store(true, Ordering::Release);
            *state = PauseState::Requested;
            self.signal.notify_all();
        }
        if !self.request_with_deadline(Duration::from_secs(2)) {
            return Err("terminal input quarantine acknowledgement timed out".into());
        }
        self.quarantine_result
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
    }

    /// Whether a pause has been requested or acknowledged (the window in
    /// which queued events are stale from the composer's point of view).
    pub fn is_paused(&self) -> bool {
        matches!(
            *self.lock(),
            PauseState::Requested | PauseState::Acknowledged
        )
    }

    pub(super) fn reader_park_with(&self, discard: impl FnOnce() -> io::Result<()>) -> bool {
        let mut state = self.lock();
        if *state == PauseState::Running {
            return false;
        }
        if self.quarantine.swap(false, Ordering::AcqRel) {
            *self
                .quarantine_result
                .lock()
                .unwrap_or_else(|e| e.into_inner()) = discard().map_err(|error| error.to_string());
        }
        // Acknowledge: we are out of poll/read and will not touch the tty.
        *state = PauseState::Acknowledged;
        self.signal.notify_all();
        // Park until resumed; a fresh request arriving between resume and here
        // parks us again before any read.
        while matches!(*state, PauseState::Acknowledged | PauseState::Requested) {
            state = self.signal.wait(state).unwrap_or_else(|e| e.into_inner());
        }
        true
    }
}

/// Runs a dedicated OS thread reading crossterm's synchronous, disambiguating
/// input API and forwarding every event over a fixed-capacity FIFO channel.
/// See the module doc for why this thread exists instead of `EventStream`.
///
/// P1-10: each cycle starts with the [`InputPause`] checkpoint, so the thread
/// never enters poll/read once a pause has been requested, and a pausing
/// surface's `request()` returns only after this thread has acknowledged from
/// outside poll/read. The thread stays alive while parked so crossterm's
/// incomplete-ESC disambiguation never has to re-learn the terminal state.
pub(super) const INPUT_QUEUE_CAPACITY: usize = 32;

// Draw notifications carry no frame payload: the renderer always reads the
// current state, so stale notifications may be dropped by this bounded ring.
// The scheduler owns rate limiting/coalescing before notifications reach it.
pub(super) const DRAW_QUEUE_CAPACITY: usize = 8;

#[derive(Debug, PartialEq, Eq)]
pub(super) enum InputSendOutcome {
    Delivered,
    DiscardedForPause,
    ReceiverClosed,
}

pub(super) fn send_input_event(
    pause: &InputPause,
    tx: &mpsc::Sender<io::Result<ct_event::Event>>,
    mut event: io::Result<ct_event::Event>,
) -> InputSendOutcome {
    loop {
        match tx.try_send(event) {
            Ok(()) => return InputSendOutcome::Delivered,
            Err(mpsc::error::TrySendError::Closed(_)) => return InputSendOutcome::ReceiverClosed,
            Err(mpsc::error::TrySendError::Full(returned)) => {
                event = returned;
                // A pause must interrupt backpressure. The event just read is
                // the only stale item held outside the bounded FIFO; events
                // already accepted remain FIFO and are drained by the host.
                if pause.is_paused() {
                    return InputSendOutcome::DiscardedForPause;
                }
                std::thread::yield_now();
            }
        }
    }
}

/// Tracks pressed chars so a `Release`-kind `Char` event with no matching
/// Press can be promoted: ConPTY encodes input chars that exist in the
/// console's OEM codepage but not on the keyboard layout as Alt-numpad
/// sequences, and the char then arrives ONLY on the Alt key-release record.
/// Crossterm reports that as a Release-kind `Char` event with no preceding
/// Press; consumers drop Release events, so the char would be lost. An
/// orphan unmodified release is exactly that case and becomes a Press.
pub(super) fn normalize_alt_code_release(
    pressed_chars: &mut std::collections::HashSet<char>,
    event: ct_event::Event,
) -> ct_event::Event {
    // Windows releases can report the unshifted character after Shift is up.
    // Match the physical ASCII key instead of promoting that release twice.
    fn physical_char(c: char) -> char {
        match c {
            '?' => '/',
            '!' => '1',
            '@' => '2',
            '#' => '3',
            '$' => '4',
            '%' => '5',
            '^' => '6',
            '&' => '7',
            '*' => '8',
            '(' => '9',
            ')' => '0',
            '_' => '-',
            '+' => '=',
            '{' => '[',
            '}' => ']',
            '|' => '\\',
            ':' => ';',
            '"' => '\'',
            '<' => ',',
            '>' => '.',
            '~' => '`',
            _ => c.to_ascii_lowercase(),
        }
    }
    match event {
        ct_event::Event::Key(mut key) => {
            match (key.kind, key.code) {
                (KeyEventKind::Press | KeyEventKind::Repeat, KeyCode::Char(c)) => {
                    pressed_chars.insert(physical_char(c));
                }
                (KeyEventKind::Release, KeyCode::Char(c))
                    if !pressed_chars.remove(&physical_char(c)) && key.modifiers.is_empty() =>
                {
                    key.kind = KeyEventKind::Press;
                }
                _ => {}
            }
            ct_event::Event::Key(key)
        }
        other => other,
    }
}

pub(super) fn discard_protected_input() -> io::Result<()> {
    // Only the sole reader calls this, before acknowledging its protected pause.
    rightkit_terminal_ui::terminal::session::discard_pending_terminal_input()
}

pub(super) fn quarantine_approval_input(
    pause: &InputPause,
    input_rx: &mut mpsc::Receiver<io::Result<ct_event::Event>>,
    session: &mut SessionState,
    transcript: &mut Transcript,
) {
    let result = pause.quarantine_and_park();
    while input_rx.try_recv().is_ok() {}
    session.approval_input_safe = result.is_ok();
    pause.resume();
    if let Err(error) = result {
        session.notice(transcript, format!("Approval input unavailable: {error}"));
    }
}

/// How long the reader holds an Alt+`]` back to see whether a late OSC 11
/// reply follows it. Only while a reply is still owed (issue #537).
pub(super) const LATE_REPLY_HOLD: Duration = Duration::from_millis(30);

/// `late_reply` is the recogniser [`launch_background_query`] left armed when
/// the terminal had not answered yet: every event passes through it, so a
/// reply that arrives after launch is swallowed here and never typed into the
/// composer. `typed` is what the person typed while the question was open; it
/// is delivered first.
pub(super) fn spawn_input_thread(
    pause: Arc<InputPause>,
    mut late_reply: rightkit_terminal_ui::terminal::Osc11ReplyFilter,
    typed: Vec<ct_event::Event>,
) -> mpsc::Receiver<io::Result<ct_event::Event>> {
    let (tx, rx) = mpsc::channel(INPUT_QUEUE_CAPACITY);
    let mut pressed_chars = std::collections::HashSet::<char>::new();
    std::thread::Builder::new()
        .name(crate::host_identity::prefixed("tui-input"))
        .spawn(move || {
            let mut pass = typed;
            loop {
                for event in pass.drain(..) {
                    let event = normalize_alt_code_release(&mut pressed_chars, event);
                    if matches!(
                        send_input_event(&pause, &tx, Ok(event)),
                        InputSendOutcome::ReceiverClosed
                    ) {
                        return;
                    }
                }
                if pause.reader_park_with(discard_protected_input) {
                    pressed_chars.clear();
                    // Held keys predate the protected screen like the rest of
                    // the discarded input.
                    late_reply.release(&mut pass);
                    pass.clear();
                    continue;
                }
                let wait = if late_reply.holding() {
                    LATE_REPLY_HOLD
                } else {
                    Duration::from_millis(50)
                };
                match ct_event::poll(wait) {
                    Ok(true) => match ct_event::read() {
                        Ok(event) => {
                            if late_reply.feed(event, &mut pass).is_some() {
                                tracing::debug!("discarded a late OSC 11 background reply");
                            }
                        }
                        Err(e) => {
                            let _ = send_input_event(&pause, &tx, Err(e));
                            return;
                        }
                    },
                    Ok(false) => late_reply.release(&mut pass),
                    Err(e) => {
                        let _ = send_input_event(&pause, &tx, Err(e));
                        return;
                    }
                }
            }
        })
        .unwrap_or_else(|error| {
            panic!(
                "spawn {}-tui-input thread: {error}",
                crate::host_identity::app()
            )
        });
    rx
}

/// Ask the terminal for its background colour once, at launch (issue #537).
///
/// Asked only when the answer can matter and cannot do harm: `[tui] theme`
/// does not force `dark` or `light`, the terminal was not inherited in raw
/// mode from a parent that is still reading it (`inherited_raw`, taken before
/// this process entered raw mode), stdin and stdout are terminals, and the
/// terminal is not one known to stay silent. Unix only: a Windows console
/// delivers a reply as separate key records the recogniser does not know.
/// Must run in raw mode and before `spawn_input_thread`. Bounded by
/// `BACKGROUND_QUERY_TIMEOUT`; a silent or failing terminal yields no answer.
pub(super) fn launch_background_query(
    theme_setting: &str,
    inherited_raw: bool,
) -> rightkit_terminal_ui::terminal::BackgroundQuery {
    use rightkit_terminal_ui::terminal::{
        background_query_supported, query_background, BackgroundQuery, Osc11ReplyFilter,
        BACKGROUND_QUERY_TIMEOUT,
    };
    let ask = cfg!(unix)
        && !matches!(theme_setting, "dark" | "light")
        && !inherited_raw
        && terminal_available()
        && background_query_supported(&SystemEnv);
    if !ask {
        return BackgroundQuery::default();
    }
    query_background(&mut io::stdout(), BACKGROUND_QUERY_TIMEOUT).unwrap_or_else(|error| {
        tracing::warn!("background colour query failed, using the fallback theme: {error}");
        // The question may have gone out before the write failed.
        BackgroundQuery {
            late_reply: Osc11ReplyFilter::armed(),
            ..BackgroundQuery::default()
        }
    })
}

/// Translate every crossterm event the terminal delivers into the library's
/// event contract. Mouse/focus are retained for modal navigation & focus
/// state; inline scrollback selection remains terminal-native.
pub(super) fn translate(event: ct_event::Event) -> Option<TuiEvent> {
    match event {
        ct_event::Event::Key(key) => Some(TuiEvent::Key(key)),
        ct_event::Event::Paste(text) => Some(TuiEvent::Paste(text)),
        ct_event::Event::Resize(width, height) => Some(TuiEvent::Resize { width, height }),
        ct_event::Event::Mouse(mouse) => Some(TuiEvent::Mouse(mouse)),
        ct_event::Event::FocusGained => Some(TuiEvent::Focus(true)),
        ct_event::Event::FocusLost => Some(TuiEvent::Focus(false)),
    }
}

/// Whether a real interactive terminal is available at all.
///
/// `false` for a pipe, a CI runner, or anything else stdin/stdout are
/// redirected from/to -- raw mode either fails outright or succeeds against
/// a non-tty and then behaves like nothing a user would recognize.
/// `main_runtime_interactive_session.rs::run` checks this before calling
/// [`drive`] and falls back to the older line-oriented loop when it is
/// false, rather than this module silently degrading mid-session.
pub fn terminal_available() -> bool {
    use std::io::IsTerminal;
    io::stdin().is_terminal() && io::stdout().is_terminal()
}

pub(super) fn is_ctrl_c(key: &KeyEvent) -> bool {
    key.kind != KeyEventKind::Release
        && key.modifiers.contains(KeyModifiers::CONTROL)
        && matches!(key.code, KeyCode::Char('c') | KeyCode::Char('C'))
}
