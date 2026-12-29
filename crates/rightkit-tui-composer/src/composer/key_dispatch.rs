//! Key dispatch for the popup and plain-input states of [`Composer`].
use super::*;

impl Composer {
    /// Handle key events when the `/` command popup is visible — donor
    /// `handle_key_event_with_slash_popup` reduced to the catalog seam.
    pub(super) fn handle_key_event_with_slash_popup(
        &mut self,
        key_event: KeyEvent,
    ) -> (InputResult, bool) {
        if key_event.code == KeyCode::Esc {
            // Always dismiss the popup without changing the draft.
            let first_line = self.draft.textarea.text().lines().next().unwrap_or("");
            self.popups.dismissed_command_token =
                slash_input::command_popup_filter_text(first_line, /*cursor*/ 0);
            self.popups.active = ActivePopup::None;
            return (InputResult::None, true);
        }
        let ActivePopup::Command(popup) = &mut self.popups.active else {
            unreachable!();
        };

        match key_event {
            KeyEvent {
                code: KeyCode::Up, ..
            }
            | KeyEvent {
                code: KeyCode::Char('p'),
                modifiers: KeyModifiers::CONTROL,
                ..
            } => {
                popup.move_up();
                (InputResult::None, true)
            }
            KeyEvent {
                code: KeyCode::Down,
                ..
            }
            | KeyEvent {
                code: KeyCode::Char('n'),
                modifiers: KeyModifiers::CONTROL,
                ..
            } => {
                popup.move_down();
                (InputResult::None, true)
            }
            KeyEvent {
                code: KeyCode::Tab, ..
            } => {
                // Ensure popup filtering/selection reflects the latest
                // composer text before applying completion.
                let text = self.draft.textarea.text();
                let first_line = text.lines().next().unwrap_or("").to_owned();
                let cursor = self.draft.textarea.cursor();
                let filter_text = slash_input::command_popup_filter_text(&first_line, cursor)
                    .unwrap_or_else(|| first_line.clone());
                popup.on_composer_text_change(&filter_text);
                let selected = popup.selected_candidate().map(|c| c.name.clone());
                if let Some(name) = selected
                    && self
                        .completion_catalog
                        .iter()
                        .find(|c| c.name == name)
                        .and_then(|c| c.disabled_reason.as_ref())
                        .is_none()
                {
                    self.insert_selected_command_name(&name);
                    self.popups.active = ActivePopup::None;
                    return (InputResult::None, true);
                }
                if self.streaming {
                    return self.handle_submission(true, Instant::now());
                }
                (InputResult::None, true)
            }
            KeyEvent {
                code: KeyCode::Char('/'),
                modifiers: KeyModifiers::NONE,
                ..
            } => {
                // Treat "/" as accepting the highlighted command as text
                // completion while the slash-command popup is active.
                let text = self.draft.textarea.text();
                let first_line = text.lines().next().unwrap_or("").to_owned();
                let cursor = self.draft.textarea.cursor();
                let filter_text = slash_input::command_popup_filter_text(&first_line, cursor)
                    .unwrap_or_else(|| first_line.clone());
                popup.on_composer_text_change(&filter_text);
                let selected = popup.selected_candidate().map(|c| c.name.clone());
                if let Some(name) = selected
                    && self
                        .completion_catalog
                        .iter()
                        .find(|c| c.name == name)
                        .and_then(|c| c.disabled_reason.as_ref())
                        .is_none()
                {
                    self.insert_selected_command_name(&name);
                }
                (InputResult::None, true)
            }
            KeyEvent {
                code: KeyCode::Enter,
                modifiers: KeyModifiers::NONE,
                ..
            } => {
                // Enter dispatches the highlighted command — the donor
                // returns `InputResult::Command`; this seam completes the
                // `/name` token then submits so the shared grammar resolves
                // `CommandEffect` vs `Intent::Submit`. Disabled rows are
                // visible but not acceptable.
                let selected = popup.selected_candidate().map(|c| c.name.clone());
                if let Some(name) = selected
                    && self
                        .completion_catalog
                        .iter()
                        .find(|c| c.name == name)
                        .and_then(|c| c.disabled_reason.as_ref())
                        .is_none()
                {
                    self.insert_selected_command_name(&name);
                    return self.handle_submission(false, Instant::now());
                }
                // Fallback to default newline handling if no command selected.
                self.handle_key_event_without_popup(key_event)
            }
            input => self.handle_input_basic(input),
        }
    }

    /// Handle key events when the `@` file-search popup is visible — donor
    /// `handle_key_event_with_file_popup` verbatim minus footer plumbing.
    pub(super) fn handle_key_event_with_file_popup(
        &mut self,
        key_event: KeyEvent,
    ) -> (InputResult, bool) {
        let ActivePopup::File(popup) = &mut self.popups.active else {
            unreachable!();
        };

        match key_event {
            KeyEvent {
                code: KeyCode::Up, ..
            }
            | KeyEvent {
                code: KeyCode::Char('p'),
                modifiers: KeyModifiers::CONTROL,
                ..
            } => {
                popup.move_up();
                (InputResult::None, true)
            }
            KeyEvent {
                code: KeyCode::Down,
                ..
            }
            | KeyEvent {
                code: KeyCode::Char('n'),
                modifiers: KeyModifiers::CONTROL,
                ..
            } => {
                popup.move_down();
                (InputResult::None, true)
            }
            KeyEvent {
                code: KeyCode::Esc, ..
            } => {
                if let Some((range, query)) = completion_target::current_prefixed_token_range(
                    &self.draft.textarea,
                    '@',
                    /*allow_empty*/ false,
                ) {
                    self.popups.dismissed_file_token =
                        Some(DismissedToken::new(&self.draft.textarea, range, query));
                }
                self.popups.active = ActivePopup::None;
                (InputResult::None, true)
            }
            KeyEvent {
                code: KeyCode::Tab, ..
            }
            | KeyEvent {
                code: KeyCode::Enter,
                modifiers: KeyModifiers::NONE,
                ..
            } => {
                let Some(sel) = popup.selected_match() else {
                    self.popups.active = ActivePopup::None;
                    return if key_event.code == KeyCode::Enter {
                        self.handle_key_event_without_popup(key_event)
                    } else {
                        (InputResult::None, true)
                    };
                };

                let sel_path = if cfg!(windows) {
                    sel.to_string_lossy().replace('\\', "/")
                } else {
                    sel.to_string_lossy().into_owned()
                };
                if let Some((token_range, _)) =
                    self.current_editable_at_token_range_with_options(/*allow_empty*/ false)
                {
                    self.insert_selected_path(token_range, &sel_path);
                }
                self.popups.active = ActivePopup::None;
                (InputResult::None, true)
            }
            input => self.handle_input_basic(input),
        }
    }

    /// Handle key events when no popup is visible — donor
    /// `handle_key_event_without_popup` reduced at the host app seams:
    /// submit keys emit intents, Up/Down drive local history recall, and the
    /// escape priority chain is the host app's.
    pub(super) fn handle_key_event_without_popup(
        &mut self,
        key_event: KeyEvent,
    ) -> (InputResult, bool) {
        if self.draft.is_bash_mode && key_event.code == KeyCode::Esc {
            if let Some(pasted) = self.draft.paste_burst.flush_before_modified_input() {
                self.apply_paste(pasted);
            }
            if self.draft.textarea.is_empty() {
                self.draft.is_bash_mode = false;
                return (InputResult::None, true);
            }
        }
        if self
            .draft
            .textarea
            .should_handle_vim_insert_escape(key_event)
            || (self.draft.textarea.is_vim_normal_mode()
                && self.draft.textarea.is_vim_operator_pending())
        {
            return self.handle_input_basic(key_event);
        }
        // Donor `!` shell-mode entry: `!` on an empty composer in Vim normal
        // mode switches to shell prompt state and drops into insert mode.
        if self.draft.textarea.is_vim_normal_mode()
            && self.is_empty()
            && matches!(
                key_event,
                KeyEvent {
                    code: KeyCode::Char('!'),
                    modifiers: KeyModifiers::NONE,
                    kind: KeyEventKind::Press | KeyEventKind::Repeat,
                    ..
                }
            )
        {
            self.draft.is_bash_mode = true;
            self.draft.textarea.enter_vim_insert_mode();
            return (InputResult::None, true);
        }
        if let Some(result) = self.handle_escape_chain(key_event) {
            return result;
        }

        // Donor `queue` binding: dispatches while a task is running or when
        // the draft is not a `!` shell command. The donor's
        // `Queued`/`Submitted` distinction collapses to `Intent::Submit`;
        // whether a running turn queues it is host-owned. `should_queue`
        // is `streaming` so burst Enter suppression is skipped exactly when
        // the result would queue rather than submit.
        // Tab pushes the text into the running turn (`Intent::Push`); while
        // idle it does nothing. Enter (below) is the queue/send key.
        if self.composer_keymap.queue.is_pressed(key_event) {
            if let Some(pasted) = self.draft.paste_burst.flush_before_modified_input() {
                self.apply_paste(pasted);
            }
            if !self.streaming || self.is_empty() {
                return (InputResult::None, true);
            }
            let result = self.handle_submission_with_time(true, Instant::now());
            if let Some(Intent::Submit(text)) = self.intents.last().cloned() {
                self.intents.pop();
                self.intents.push(Intent::Push(text));
            }
            return result;
        }
        // Empty prompt with queued messages: up edits the last queued one.
        if self.queued > 0
            && self.is_empty()
            && matches!(
                key_event,
                KeyEvent {
                    code: KeyCode::Up,
                    modifiers: KeyModifiers::NONE,
                    kind: KeyEventKind::Press | KeyEventKind::Repeat,
                    ..
                }
            )
        {
            self.intents.push(Intent::EditLastQueued);
            return (InputResult::None, true);
        }
        // Donor default `queue_submissions = false`: Enter keeps paste-burst
        // suppression even while streaming (the host decides queueing).
        if self.composer_keymap.submit.is_pressed(key_event) {
            return self.handle_submission_with_time(false, Instant::now());
        }

        let (history_up_pressed, history_down_pressed) = if self.draft.textarea.is_vim_normal_mode()
        {
            if self.draft.textarea.is_vim_operator_pending() {
                (false, false)
            } else {
                (
                    self.vim_normal_keymap.move_up.is_pressed(key_event),
                    self.vim_normal_keymap.move_down.is_pressed(key_event),
                )
            }
        } else {
            (
                self.editor_keymap.move_up.is_pressed(key_event),
                self.editor_keymap.move_down.is_pressed(key_event),
            )
        };
        if history_up_pressed || history_down_pressed {
            if self.draft.textarea.mouse_selection_range().is_none()
                && self
                    .history
                    .should_handle_navigation(&self.current_text(), self.draft.textarea.cursor())
            {
                let replace_entry = if history_up_pressed {
                    self.history.navigate_up()
                } else {
                    self.history.navigate_down()
                };
                if let Some(entry) = replace_entry {
                    self.apply_history_entry(entry);
                    return (InputResult::None, true);
                }
            }
            return self.handle_input_basic(key_event);
        }

        self.handle_input_basic(key_event)
    }

    /// Handles keys that mutate the textarea, including paste-burst
    /// detection — verbatim donor `handle_input_basic` reduced at the
    /// attachment/mention seams.
    ///
    /// Ordering is important:
    ///
    /// - Always flush any *due* paste burst first so buffered text does not
    ///   lag behind unrelated edits.
    /// - Then handle the incoming key, intercepting only text-producing
    ///   character input.
    /// - For non-text keys, flush via `flush_before_modified_input()` before
    ///   applying the key; otherwise `clear_window_after_non_char()` can
    ///   leave buffered text waiting without a timestamp to time out against.
    pub(super) fn handle_input_basic(&mut self, input: KeyEvent) -> (InputResult, bool) {
        // Ignore key releases here to avoid treating them as additional input
        // (e.g., appending the same character twice via paste-burst logic).
        if !matches!(input.kind, KeyEventKind::Press | KeyEventKind::Repeat) {
            return (InputResult::None, false);
        }

        self.handle_input_basic_with_time(input, Instant::now())
    }

    pub(super) fn handle_input_basic_with_time(
        &mut self,
        input: KeyEvent,
        now: Instant,
    ) -> (InputResult, bool) {
        if !self.draft.textarea.is_vim_normal_mode() {
            self.begin_vim_edit(input);
        }
        // If we have a buffered non-bracketed paste burst and enough time has
        // elapsed since the last char, flush it before handling a new input.
        self.handle_paste_burst_flush(now);

        // If we're capturing a burst and receive Enter, accumulate it instead
        // of inserting.
        if matches!(input.code, KeyCode::Enter)
            && !self.draft.disable_paste_burst
            && self.draft.paste_burst.is_active()
            && self
                .draft
                .paste_burst
                .append_control_char_if_active('\n', now)
        {
            return (InputResult::None, true);
        }

        let has_non_text_modifier = key_hint::has_ctrl_or_alt(input.modifiers)
            || input
                .modifiers
                .intersects(KeyModifiers::SUPER | KeyModifiers::HYPER | KeyModifiers::META);

        // Intercept text-producing Char inputs to optionally accumulate into
        // a burst buffer.
        //
        // This preserves plain, Shift, and Windows AltGr input while keeping
        // shortcut modifiers out of the burst detector and flushing any
        // in-flight text before a non-text key.
        if let KeyEvent {
            code: KeyCode::Char(ch),
            ..
        } = input
        {
            if !has_non_text_modifier
                && !self.draft.disable_paste_burst
                && self.draft.textarea.allows_paste_burst()
            {
                // Non-ASCII characters (e.g., from IMEs) can arrive in quick
                // bursts, so avoid holding the first char while still
                // allowing burst detection for paste input.
                if !ch.is_ascii() {
                    return self.handle_non_ascii_char(input, now);
                }

                match self.draft.paste_burst.on_plain_char(ch, now) {
                    paste_burst::CharDecision::BufferAppend => {
                        self.draft.paste_burst.append_char_to_buffer(ch, now);
                        return (InputResult::None, true);
                    }
                    paste_burst::CharDecision::BeginBuffer { retro_chars } => {
                        let cur = self.draft.textarea.cursor();
                        let txt = self.draft.textarea.text();
                        let safe_cur = Self::clamp_to_char_boundary(txt, cur);
                        let before = &txt[..safe_cur];
                        if let Some(grab) = self.draft.paste_burst.decide_begin_buffer(
                            now,
                            before,
                            retro_chars as usize,
                        ) {
                            if grab.grabbed.is_empty()
                                || self.draft.textarea.retract_paste_burst(grab.start_byte)
                            {
                                self.draft.paste_burst.append_char_to_buffer(ch, now);
                                return (InputResult::None, true);
                            }
                            self.draft.paste_burst.clear_after_explicit_paste();
                        }
                        // If decide_begin_buffer opted not to start
                        // buffering, fall through to normal insertion below.
                    }
                    paste_burst::CharDecision::BeginBufferFromPending => {
                        // First char was held; now append the current one.
                        self.draft.paste_burst.append_char_to_buffer(ch, now);
                        return (InputResult::None, true);
                    }
                    paste_burst::CharDecision::RetainFirstChar => {
                        // Keep the first fast char pending momentarily.
                        return (InputResult::None, true);
                    }
                }
            }
            if let Some(pasted) = self.draft.paste_burst.flush_before_modified_input() {
                self.apply_paste(pasted);
            }
        }

        // Flush any buffered burst before applying a non-char input (arrow
        // keys, etc).
        //
        // `clear_window_after_non_char()` clears `last_plain_char_time`. If
        // we cleared that while `PasteBurst.buffer` is non-empty,
        // `flush_if_due()` would no longer have a timestamp to time out
        // against, and the buffered paste could remain stuck until another
        // plain char arrives.
        if !matches!(input.code, KeyCode::Char(_) | KeyCode::Enter)
            && let Some(pasted) = self.draft.paste_burst.flush_before_modified_input()
        {
            self.apply_paste(pasted);
        }
        // For non-char inputs (or after flushing), handle normally.
        // Track element removals so we can drop any corresponding
        // placeholders without scanning the full text. (Placeholders are
        // atomic elements; when deleted, the element disappears.)
        let elements_before = if self.draft.pending_pastes.is_empty() {
            None
        } else {
            Some(self.draft.textarea.element_payloads())
        };

        if self.draft.is_bash_mode
            && self.draft.textarea.vim_query().is_none()
            && matches!(input.code, KeyCode::Backspace)
            && self.draft.textarea.cursor() == 0
        {
            let started_vim_edit = self.begin_direct_vim_edit();
            self.draft.is_bash_mode = false;
            if started_vim_edit {
                self.finish_vim_edit();
            }
            return (InputResult::None, true);
        }

        self.begin_vim_edit(input);
        self.draft.textarea.input(input);
        self.sync_bash_mode_from_text();

        if let Some(elements_before) = elements_before {
            self.reconcile_deleted_elements(elements_before);
        }
        self.finish_vim_edit();

        // Update the paste-burst heuristic for text, shortcut, and non-char
        // events.
        match input.code {
            KeyCode::Char(_) => {
                if has_non_text_modifier {
                    self.draft.paste_burst.clear_window_after_non_char();
                }
            }
            KeyCode::Enter => {
                // Keep burst window alive (supports blank lines in paste).
            }
            _ => {
                // Other keys: clear burst window (buffer should have been
                // flushed above if needed).
                self.draft.paste_burst.clear_window_after_non_char();
            }
        }

        (InputResult::None, true)
    }

    /// Handle non-ASCII character input (often IME) while still supporting
    /// paste-burst detection — verbatim donor `handle_non_ascii_char`.
    pub(super) fn handle_non_ascii_char(
        &mut self,
        input: KeyEvent,
        now: Instant,
    ) -> (InputResult, bool) {
        if self.draft.disable_paste_burst {
            // When burst detection is disabled, treat IME/non-ASCII input as
            // normal typing. In particular, do not retro-capture or buffer
            // already-inserted prefix text.
            self.draft.textarea.input(input);
            let text_after = self.draft.textarea.text();
            self.draft
                .pending_pastes
                .retain(|(placeholder, _)| text_after.contains(placeholder));
            return (InputResult::None, true);
        }
        if let KeyEvent {
            code: KeyCode::Char(ch),
            ..
        } = input
        {
            if self.draft.paste_burst.try_append_char_if_active(ch, now) {
                return (InputResult::None, true);
            }
            if let Some(pasted) = self.draft.paste_burst.flush_before_modified_input() {
                self.apply_paste(pasted);
            }
            if let Some(decision) = self.draft.paste_burst.on_plain_char_no_hold(now) {
                match decision {
                    paste_burst::CharDecision::BufferAppend => {
                        self.draft.paste_burst.append_char_to_buffer(ch, now);
                        return (InputResult::None, true);
                    }
                    paste_burst::CharDecision::BeginBuffer { retro_chars } => {
                        let cur = self.draft.textarea.cursor();
                        let txt = self.draft.textarea.text();
                        let safe_cur = Self::clamp_to_char_boundary(txt, cur);
                        let before = &txt[..safe_cur];
                        if let Some(grab) = self.draft.paste_burst.decide_begin_buffer(
                            now,
                            before,
                            retro_chars as usize,
                        ) {
                            if grab.grabbed.is_empty()
                                || self.draft.textarea.retract_paste_burst(grab.start_byte)
                            {
                                self.draft.paste_burst.append_char_to_buffer(ch, now);
                                return (InputResult::None, true);
                            }
                            self.draft.paste_burst.clear_after_explicit_paste();
                        }
                    }
                    _ => unreachable!("on_plain_char_no_hold returned unexpected variant"),
                }
            }
        }
        if let Some(pasted) = self.draft.paste_burst.flush_before_modified_input() {
            self.apply_paste(pasted);
        }
        let elements_before = self.draft.textarea.element_payloads();
        self.draft.textarea.input(input);
        self.reconcile_deleted_elements(elements_before);
        (InputResult::None, true)
    }
}
