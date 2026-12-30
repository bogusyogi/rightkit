//! Approval presentation: the pending-request overlay and the decision
//! transcript cells that record its outcome.
//!
//! Donor lineage: `codex-rs/tui/src/bottom_pane/approval_overlay.rs` and
//! `codex-rs/tui/src/history_cell/approvals.rs` at
//! `444da310e108da16aaeb18fd790b0ac464f08aca`, adapted to the host app's
//! authority model:
//!
//! - **Intent, never execution.** The overlay emits [`ApprovalIntent`]s
//!   carrying the *existing* approval/tool-call `request_id` and the
//!   session id the host bound it with. It performs no registry, policy, or
//!   daemon call of its own — the host maps `Resolve` onto its existing
//!   `resolve_approval` authority.
//! - **Stale/wrong-session safety.** The overlay is constructed bound to
//!   one session id; `enqueue` rejects foreign sessions, `resolve_external`
//!   dismisses requests the authority settled elsewhere, and a decision can
//!   only ever name the currently displayed request's own ids.
//! - **Buffered-input safety.** `handle` swallows every key until the
//!   overlay has rendered once (`armed`). Keys typed before the modal was
//!   on screen cannot approve — and a request promoted from the queue
//!   re-disarms until its own first render, so input queued *ahead* of it
//!   cannot decide it either. Letter keys (`y a n t`) are common prose, so
//!   they are also ignored for `LETTER_DELAY` after the first render, and
//!   never answer a card that appeared while the composer held unsent text,
//!   nor one whose host never reported the composer's state
//!   ([`ApprovalRequest::with_composer_had_text`]): digits, arrows plus Enter,
//!   and Esc still do.
//! - **Whole request before allow.** No part of the card body is left out or cut at the right
//!   edge. A body taller than the card moves with PageUp and PageDown, and an approving choice is
//!   refused until its last row has been on screen, every row before it included.

use std::collections::{BTreeMap, VecDeque};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use crate::component::RenderFrameExt as _;
use crossterm::event::{KeyCode, KeyEventKind, KeyModifiers};
use ratatui::layout::Rect;
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::Paragraph;
use unicode_segmentation::UnicodeSegmentation;

use crate::component::{Component, Event, Outcome, Role, Theme};

use super::cell::{Cell, PrefixedWrappedCell};
use super::diff::{FileChange, create_diff_summary, ledger_diff_rows, wrap_styled_spans};
use super::sanitize::sanitize;
use crate::transcript::wrap::{display_width, wrap};

/// What the user may decide for a request — the host supplies the allowed
/// set per request, so policies that never offer "for session" simply omit
/// it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ApprovalDecision {
    /// Approve this request once.
    Approved,
    /// Approve this request and equivalent requests for the rest of the
    /// session.
    ApprovedForSession,
    /// Approve this request and persist the exact prefix proposed by the
    /// approval authority.
    ApprovedForPrefix,
    /// Decline the request.
    Denied,
    /// Decline, stop the turn, and hand the composer to the user to say
    /// what to do instead. Esc selects the same action.
    Redirect,
}

impl ApprovalDecision {
    pub fn label(self) -> &'static str {
        match self {
            ApprovalDecision::Approved => "Allow once",
            ApprovalDecision::ApprovedForSession => "Allow for this session",
            ApprovalDecision::ApprovedForPrefix => "Always allow this prefix",
            ApprovalDecision::Denied => "Deny",
            ApprovalDecision::Redirect => "No, and tell the model what to do instead",
        }
    }
}

/// What is being approved. All strings are sanitized at construction.
#[derive(Debug, Clone)]
pub enum ApprovalKind {
    /// Run a command.
    Exec {
        command: String,
        /// Where the command runs, when the request or session says.
        cwd: Option<String>,
        /// The model's own stated reason, when the call carried one.
        reason: Option<String>,
        /// Paths the command is declared to write, when the request says.
        writes: Option<String>,
        /// Network access the request declares (`on`/`off`), when it does.
        network: Option<String>,
    },
    /// Apply a patch; carries the changes so the modal can show the whole
    /// diff of exactly what would land.
    Patch {
        changes: BTreeMap<PathBuf, FileChange>,
        cwd: PathBuf,
        /// The model's own stated reason; the card labels it as the model's.
        reason: Option<String>,
    },
    /// Any other authority-gated action (network grants, MCP elicitation,
    /// …) the host describes in plain text.
    Generic { description: String },
}

/// One pending approval request, keyed by the authority's own ids.
#[derive(Debug, Clone)]
pub struct ApprovalRequest {
    /// The session this request belongs to. Must equal the overlay's bound
    /// session or it is rejected.
    pub session_id: String,
    /// The existing approval/tool-call authority id. `Resolve` intents echo
    /// this verbatim; the overlay never invents or rewrites it.
    pub request_id: String,
    pub kind: ApprovalKind,
    /// Ordered decision choices the host offers for this request.
    pub options: Vec<ApprovalDecision>,
    /// Why the policy is asking, in the policy's own terms ("shell commands
    /// need approval in Ask mode"). `None` when the policy did not say; the
    /// card then omits the line rather than inventing a reason.
    pub policy_reason: Option<String>,
    /// The true name of the tool that will run, and what the host itself says the call does. The
    /// card shows these as facts, so a host must never put the model's own words here.
    tool_name: Option<String>,
    facts: Vec<String>,
    /// Exact prefix proposed by the approval authority. UI never derives or
    /// widens it; host submits it through the existing policy amendment.
    execpolicy_amendment: Option<Vec<String>>,
    /// Exact persistent allow rule the "always allow" option installs. The
    /// card prints these patterns verbatim; the host installs exactly them.
    allow_rule: Option<super::allow_rule::AllowRule>,
    /// What the host said about the composer as this card appeared:
    /// `Some(true)` when it held unsent text (letter keys then never answer
    /// the card: the user may still be typing), `Some(false)` when it did not,
    /// `None` when the host never said. Only `Some(false)` lets letter keys
    /// answer, so a host that has not been updated keeps digits, arrows plus
    /// Enter, and Esc as the only ways to decide.
    composer_had_text: Option<bool>,
}

impl ApprovalRequest {
    pub fn new(
        session_id: impl Into<String>,
        request_id: impl Into<String>,
        kind: ApprovalKind,
        options: Vec<ApprovalDecision>,
    ) -> Self {
        Self {
            session_id: sanitize(&session_id.into()),
            request_id: sanitize(&request_id.into()),
            kind: sanitize_kind(kind),
            options,
            policy_reason: None,
            tool_name: None,
            facts: Vec::new(),
            execpolicy_amendment: None,
            allow_rule: None,
            composer_had_text: None,
        }
    }

    /// Record whether the composer held unsent text when this card appeared.
    /// `true` means letter keys cannot answer it (the user may still be
    /// typing); `false` lets them answer after the first-render delay. Not
    /// calling this leaves the card on digits, arrows plus Enter, and Esc.
    pub fn with_composer_had_text(mut self, had_text: bool) -> Self {
        self.composer_had_text = Some(had_text);
        self
    }

    /// Letter keys may answer this card only when the host reported an empty
    /// composer.
    fn letters_enabled(&self) -> bool {
        self.composer_had_text == Some(false)
    }

    /// Attach the persistent allow rule the "always allow" option installs.
    pub fn with_allow_rule(mut self, rule: Option<super::allow_rule::AllowRule>) -> Self {
        self.allow_rule = rule;
        self
    }

    /// The exact rule the "always allow" option installs, when offered.
    pub fn allow_rule(&self) -> Option<&super::allow_rule::AllowRule> {
        self.allow_rule.as_ref()
    }

    /// Attach the policy's reason for asking.
    pub fn with_policy_reason(mut self, reason: Option<String>) -> Self {
        self.policy_reason = reason
            .map(|r| sanitize(&r))
            .filter(|r| !r.trim().is_empty());
        self
    }

    /// Name the tool that will run, by the name the runtime dispatches it under.
    pub fn with_tool_name(mut self, name: impl Into<String>) -> Self {
        self.tool_name = Some(one_line(&sanitize(&name.into()))).filter(|name| !name.is_empty());
        self
    }

    /// Attach what the host knows about the call, one line each.
    pub fn with_facts(mut self, facts: Vec<String>) -> Self {
        self.facts = facts
            .iter()
            .map(|fact| one_line(&sanitize(fact)))
            .filter(|fact| !fact.is_empty())
            .collect();
        self
    }

    /// Attach authority-proposed command prefix for the persistent allow
    /// option.
    pub fn with_execpolicy_amendment(mut self, command: Option<Vec<String>>) -> Self {
        self.execpolicy_amendment = command
            .map(|parts| parts.into_iter().map(|part| sanitize(&part)).collect())
            .filter(|parts: &Vec<String>| !parts.is_empty());
        self
    }

    pub fn execpolicy_amendment(&self) -> Option<&[String]> {
        self.execpolicy_amendment.as_deref()
    }
}

/// `text` on one line. Text from the model must not start a card line of its own.
fn one_line(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// The session-allowance scope lines for an exec request. The grant the
/// authority records is a session rule on this *exact* command string (see
/// `resolve_tool_approval`'s `ApprovedForSession` arm), so the card names
/// precisely that and nothing wider: no prefix, no arguments, no chained
/// form. The grant carries no directory binding, so none is claimed.
pub fn session_allowance_scope(command: &str) -> Vec<String> {
    let command = command.trim();
    let first = command.lines().next().unwrap_or("").trim();
    let command = match command.lines().count().saturating_sub(1) {
        0 => first.to_string(),
        1 => format!("{first} … and 1 more line"),
        more => format!("{first} … and {more} more lines"),
    };
    vec![
        format!("Allow for this session: {command}"),
        "only this exact command · other commands and chained forms (&&  ;  |) ask again"
            .to_string(),
    ]
}

fn sanitize_kind(kind: ApprovalKind) -> ApprovalKind {
    match kind {
        ApprovalKind::Exec {
            command,
            cwd,
            reason,
            writes,
            network,
        } => ApprovalKind::Exec {
            // A shell may end a command at a lone carriage return, so it is shown as a line break.
            command: sanitize(&command.replace("\r\n", "\n").replace('\r', "\n")),
            cwd: cwd.map(|c| sanitize(&c)),
            reason: reason.map(|r| sanitize(&r)),
            writes: writes.map(|w| sanitize(&w)),
            network: network.map(|n| sanitize(&n)),
        },
        // `changes`/`cwd` are already sanitized by `FileChange` and drawn
        // through `display_path`'s sanitize; only the reason needs it here.
        ApprovalKind::Patch {
            changes,
            cwd,
            reason,
        } => ApprovalKind::Patch {
            changes,
            cwd,
            reason: reason.map(|r| sanitize(&r)),
        },
        ApprovalKind::Generic { description } => ApprovalKind::Generic {
            description: sanitize(&description),
        },
    }
}

/// What the overlay asks the host to do. The host owns the authority these
/// ids name; the overlay only reports the user's choice.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ApprovalIntent {
    /// The user picked a decision for the named request. Map verbatim onto
    /// the existing approval-resolution authority call.
    Resolve {
        session_id: String,
        request_id: String,
        decision: ApprovalDecision,
    },
    /// The user pressed Esc: reject the request AND stop the running turn
    /// (Codex `cancel_current_request`, Claude Code "No, and tell X what to
    /// do differently"). The host resolves it as a denial through the
    /// existing approval authority, cancels the turn and refocuses the
    /// composer.
    Rejected {
        session_id: String,
        request_id: String,
    },
}

/// The modal approval overlay.
///
/// Rendering model: the host gives it a `Rect` (typically centered above
/// the bottom pane or on the alt screen); it draws a bordered block with
/// the request summary, its body, the option list, and footer
/// hints. It holds the request queue and emits intents; nothing else.
pub struct ApprovalOverlay {
    /// The session this overlay answers for. Enqueues from any other
    /// session are rejected outright.
    session_id: String,
    current: Option<ApprovalRequest>,
    queue: VecDeque<ApprovalRequest>,
    selected: usize,
    intents: Vec<ApprovalIntent>,
    /// Model name shown in the title (`<model> wants to`).
    model_label: Option<String>,
    /// False until `render` has run once for the current request. Gate for
    /// "input buffered before the overlay appeared must not approve".
    armed: bool,
    /// False when the card is too short to show any of what is being
    /// approved; approving keys are then refused until it can.
    subject_visible: bool,
    /// Where the reader is in a body taller than the card.
    reading: Reading,
    /// Letter keys are ignored until this instant (set at the first render).
    /// `None` means the delay has passed or never applied (tests).
    letters_ok_at: Option<Instant>,
    /// Permission mode shown dim beside "esc denies" (`Ask mode`), if known.
    mode_label: Option<String>,
}

/// How long letter keys are ignored after the card is first drawn.
const LETTER_DELAY: Duration = Duration::from_millis(400);

impl ApprovalOverlay {
    /// Bind the overlay to `session_id` — a request carrying any other
    /// session id can never be answered here.
    pub fn new(session_id: impl Into<String>) -> Self {
        Self {
            session_id: sanitize(&session_id.into()),
            current: None,
            queue: VecDeque::new(),
            selected: 0,
            intents: Vec::new(),
            model_label: None,
            armed: false,
            subject_visible: true,
            reading: Reading::default(),
            letters_ok_at: None,
            mode_label: None,
        }
    }

    /// Add a pending request. Returns `false` when the request's session id
    /// does not match this overlay, or its request id is already tracked —
    /// a stale or foreign request must never reach the decision surface.
    pub fn enqueue(&mut self, mut request: ApprovalRequest) -> bool {
        if request.session_id != self.session_id {
            return false;
        }
        if request.execpolicy_amendment.is_none() && request.allow_rule.is_none() {
            request
                .options
                .retain(|decision| *decision != ApprovalDecision::ApprovedForPrefix);
        }
        let known = self
            .current
            .as_ref()
            .is_some_and(|c| c.request_id == request.request_id)
            || self
                .queue
                .iter()
                .any(|r| r.request_id == request.request_id);
        if known {
            return false;
        }
        if self.current.is_none() {
            self.set_current(request);
        } else {
            self.queue.push_back(request);
        }
        true
    }

    /// The authority settled this request without the overlay (timeout,
    /// policy, another surface). Remove it from view; if it was current,
    /// promote the next queued request. Returns `true` if a tracked
    /// request was dismissed — a false return means the ids matched
    /// nothing and nothing changed.
    pub fn resolve_external(&mut self, session_id: &str, request_id: &str) -> bool {
        if session_id != self.session_id {
            return false;
        }
        if let Some(current) = &self.current
            && current.request_id == request_id
        {
            self.advance();
            return true;
        }
        let before = self.queue.len();
        self.queue.retain(|r| r.request_id != request_id);
        self.queue.len() != before
    }

    /// Ids of every request this overlay still holds (current + queued) — for the host's stale-decision cross-checks.
    pub fn pending_ids(&self) -> Vec<&str> {
        self.current
            .iter()
            .chain(self.queue.iter())
            .map(|r| r.request_id.as_str())
            .collect()
    }

    /// Name the permission mode shown beside "esc denies" ("Ask mode").
    pub fn set_mode_label(&mut self, mode: Option<String>) {
        self.mode_label = mode.map(|m| sanitize(&m)).filter(|m| !m.trim().is_empty());
    }

    /// Name the active model in the title (`<model> wants to`).
    pub fn set_model_label(&mut self, model: Option<String>) {
        self.model_label = model.map(|m| sanitize(&m)).filter(|m| !m.trim().is_empty());
    }

    /// The request currently displayed, if any.
    pub fn current_request(&self) -> Option<&ApprovalRequest> {
        self.current.as_ref()
    }

    /// Every request still open: the one on screen, then the queued ones.
    pub fn pending_requests(&self) -> impl Iterator<Item = &ApprovalRequest> {
        self.current.iter().chain(self.queue.iter())
    }

    /// True when nothing is being shown and nothing is queued.
    pub fn is_complete(&self) -> bool {
        self.current.is_none() && self.queue.is_empty()
    }

    /// Drain intents emitted since the last call.
    pub fn drain_intents(&mut self) -> Vec<ApprovalIntent> {
        std::mem::take(&mut self.intents)
    }

    fn set_current(&mut self, mut request: ApprovalRequest) {
        self.selected = 0;
        // A command that deletes starts on deny and is never offered as a standing rule.
        if matches!(&request.kind, ApprovalKind::Exec { command, .. }
            if super::destructive::destructive_preview(command).is_some())
        {
            request
                .options
                .retain(|decision| *decision != ApprovalDecision::ApprovedForPrefix);
            self.selected = request
                .options
                .iter()
                .position(|decision| *decision == ApprovalDecision::Denied)
                .unwrap_or(0);
        }
        // A new request must be seen before it can be decided: any input
        // already in flight was typed against the *previous* request's
        // screen, not this one.
        self.armed = false;
        self.reading = Reading::default();
        self.current = Some(request);
    }

    fn advance(&mut self) {
        if let Some(next) = self.queue.pop_front() {
            self.set_current(next);
        } else {
            self.current = None;
            self.selected = 0;
            self.armed = false;
        }
    }

    fn move_selection(&mut self, delta: isize) {
        let Some(request) = &self.current else {
            return;
        };
        let len = request.options.len() as isize;
        if len == 0 {
            return;
        }
        self.selected = (self.selected as isize + delta).rem_euclid(len) as usize;
    }

    fn selected_declines(&self) -> bool {
        self.current
            .as_ref()
            .and_then(|r| r.options.get(self.selected))
            .is_some_and(|d| matches!(d, ApprovalDecision::Denied | ApprovalDecision::Redirect))
    }

    fn accept_selected(&mut self) {
        let Some(request) = self.current.clone() else {
            return;
        };
        let Some(decision) = request.options.get(self.selected).copied() else {
            return;
        };
        if decision == ApprovalDecision::Redirect {
            self.reject_current();
            return;
        }
        self.intents.push(ApprovalIntent::Resolve {
            session_id: request.session_id,
            request_id: request.request_id,
            decision,
        });
        self.advance();
    }

    /// Esc: reject the current request, and every request queued behind it
    /// (the host stops the turn that raised them).
    fn reject_current(&mut self) {
        let Some(request) = self.current.take() else {
            return;
        };
        for request in std::iter::once(request).chain(self.queue.drain(..)) {
            self.intents.push(ApprovalIntent::Rejected {
                session_id: request.session_id,
                request_id: request.request_id,
            });
        }
        self.selected = 0;
        self.armed = false;
    }

    /// The title's parts: the verb, the first line of the object it acts on,
    /// and whether the object runs over more than that one line.
    fn title_parts(request: &ApprovalRequest) -> (&'static str, String, bool) {
        let first = |text: &str| text.trim().lines().next().unwrap_or("").trim().to_string();
        let multiline = |text: &str| text.trim().lines().count() > 1;
        match &request.kind {
            ApprovalKind::Exec { command, .. } => ("shell", first(command), multiline(command)),
            ApprovalKind::Patch { changes, cwd, .. } => {
                match (changes.len(), changes.iter().next()) {
                    (1, Some((path, change))) => {
                        let verb = match change {
                            FileChange::Add { .. } => "create",
                            FileChange::Delete { .. } => "delete",
                            FileChange::Update { .. } => "edit",
                        };
                        (verb, shown_path(path, cwd), false)
                    }
                    (count, _) => ("edit", format!("{count} files"), false),
                }
            }
            ApprovalKind::Generic { description } => {
                ("approve", first(description), multiline(description))
            }
        }
    }

    /// Total (added, removed) lines of a file-change request.
    fn change_counts(request: &ApprovalRequest, theme: &Theme) -> Option<(usize, usize)> {
        let ApprovalKind::Patch { changes, .. } = &request.kind else {
            return None;
        };
        let mut totals = (0usize, 0usize);
        for change in changes.values() {
            let (added, removed) = match change {
                FileChange::Add { content } => (content.lines().count(), 0),
                FileChange::Delete { content } => (0, content.lines().count()),
                FileChange::Update { unified_diff } => {
                    let (_, added, removed) = ledger_diff_rows(unified_diff, 0, 0, theme);
                    (added, removed)
                }
            };
            totals.0 += added;
            totals.1 += removed;
        }
        Some(totals)
    }

    /// Fit the title row to `width`: the verb and object on the left, the
    /// change count and "<model> wants to" on the right when they fit.
    fn title_layout(&self, request: &ApprovalRequest, width: u16, theme: &Theme) -> TitleLayout {
        let inner = (width as usize).saturating_sub(RAIL_WIDTH).max(1);
        let (verb, full, multiline) = Self::title_parts(request);
        let counts = Self::change_counts(request, theme);
        // Who is asking is said in a sentence above this row, not squeezed onto its far edge.
        let who: Option<String> = None;
        let count_w = counts.map_or(0, |(a, d)| display_width(&format!("+{a} −{d}")));
        let who_w = who.as_ref().map_or(0, |w| display_width(w));
        let right_w = count_w + who_w + if count_w > 0 && who_w > 0 { 3 } else { 0 };
        let verb_w = display_width(verb) + 1;
        let full_w = display_width(&full);
        let with_right = inner.saturating_sub(verb_w + right_w + 2);
        let show_right = right_w > 0 && with_right >= full_w.min(16);
        let budget = if show_right {
            with_right
        } else {
            inner.saturating_sub(verb_w)
        };
        TitleLayout {
            verb,
            object_clipped: multiline || full_w > budget,
            object: clip_to_width(&full, budget.max(1)),
            counts,
            who,
            show_right,
            width: inner,
        }
    }

    /// `! gpt-6.1-sol wants to run a command`: who is asking, and for what, before the thing itself.
    fn sentence_row(&self, request: &ApprovalRequest, theme: &Theme) -> Option<Line<'static>> {
        let model = self.model_label.as_ref()?;
        let model = model.split(" · ").next().unwrap_or(model);
        let what = match &request.kind {
            ApprovalKind::Exec { command, .. }
                if super::destructive::destructive_preview(command).is_some() =>
            {
                "run a command that deletes files".to_string()
            }
            ApprovalKind::Exec { .. } => "run a command".to_string(),
            ApprovalKind::Patch { changes, .. } if changes.len() > 1 => {
                format!("change {} files", changes.len())
            }
            ApprovalKind::Patch { .. } => "change a file".to_string(),
            ApprovalKind::Generic { .. } => "use a tool".to_string(),
        };
        Some(Line::from(vec![
            Span::styled(
                "! ".to_string(),
                Style::default().fg(theme.color(Role::Attention)),
            ),
            Span::styled(
                format!("{model} wants to {what}"),
                Style::default().add_modifier(Modifier::BOLD),
            ),
        ]))
    }

    fn title_row(&self, layout: &TitleLayout, theme: &Theme) -> Line<'static> {
        let dim = Style::default().fg(theme.color(Role::Dim));
        let bright = Style::default().add_modifier(Modifier::BOLD);
        let mut spans = vec![
            Span::styled(layout.verb.to_string(), bright),
            Span::raw(format!(" {}", layout.object)),
        ];
        if layout.show_right {
            let mut right: Vec<Span<'static>> = Vec::new();
            if let Some((added, removed)) = layout.counts {
                right.push(Span::styled(
                    format!("+{added}"),
                    theme.count_style(Role::Added),
                ));
                right.push(Span::raw(" "));
                right.push(Span::styled(
                    format!("−{removed}"),
                    theme.count_style(Role::Removed),
                ));
                if layout.who.is_some() {
                    right.push(Span::raw("   "));
                }
            }
            if let Some(who) = &layout.who {
                right.push(Span::styled(who.clone(), dim));
            }
            let used: usize = display_width(layout.verb)
                + 1
                + display_width(&layout.object)
                + right
                    .iter()
                    .map(|s| display_width(&s.content))
                    .sum::<usize>();
            spans.push(Span::raw(
                " ".repeat(layout.width.saturating_sub(used).max(1)),
            ));
            spans.extend(right);
        }
        Line::from(spans)
    }

    /// The card body: what is being approved (a diff, or a command the title
    /// could not show whole), where it runs, and, when no mode is shown at
    /// the right of the choices, why the policy is asking. Every optional line
    /// appears only when its source supplied it. The number is the index of the first row that
    /// shows the subject itself, 0 when the title already shows it whole.
    fn body_lines(&self, width: u16, theme: &Theme) -> (Vec<Line<'static>>, usize) {
        let Some(request) = &self.current else {
            return (Vec::new(), 0);
        };
        let mut subject_row = 0;
        let dim = Style::default().fg(theme.color(Role::Dim));
        let bright = Style::default().add_modifier(Modifier::BOLD);
        let inner = (width as usize).saturating_sub(RAIL_WIDTH + 2).max(1);
        let mut lines: Vec<Line<'static>> = Vec::new();

        // What runs and what it does, from the runtime. A generic description opens with the
        // tool's name and the title of a command says `shell`, so neither repeats it.
        let names_tool = match (&request.kind, request.tool_name.as_deref()) {
            (ApprovalKind::Generic { .. }, _) | (_, None) => None,
            (ApprovalKind::Exec { .. }, Some("shell")) => None,
            (_, Some(name)) => Some(format!("tool {name}")),
        };
        for fact in names_tool.iter().chain(&request.facts) {
            for row in wrap(fact, inner as u16) {
                lines.push(Line::from(Span::styled(format!("  {row}"), dim)));
            }
        }

        match &request.kind {
            ApprovalKind::Exec {
                command,
                cwd,
                reason,
                writes,
                network,
            } => {
                // The title carries the command; repeat it here only when the
                // title had to cut it or it runs over several lines.
                if self.title_layout(request, width, theme).object_clipped {
                    subject_row = lines.len();
                    for row in wrap_command(command, inner) {
                        lines.push(Line::from(vec![Span::raw("  "), Span::raw(row)]));
                    }
                }
                if let Some(preview) = super::destructive::destructive_preview(command) {
                    lines.push(Line::from(Span::styled(
                        format!("  ! {}", preview.headline),
                        bright,
                    )));
                    for effect in &preview.effects {
                        for row in wrap(effect, inner.saturating_sub(4).max(1) as u16) {
                            lines.push(Line::from(Span::styled(format!("    {row}"), dim)));
                        }
                    }
                }
                let mut effects: Vec<String> = Vec::new();
                if let Some(cwd) = cwd.as_ref().filter(|c| !c.trim().is_empty()) {
                    effects.push(format!("runs in {cwd}"));
                }
                if let Some(writes) = writes.as_ref().filter(|w| !w.trim().is_empty()) {
                    effects.push(format!("writes {writes}"));
                }
                if let Some(network) = network.as_ref().filter(|n| !n.trim().is_empty()) {
                    effects.push(format!("network {network}"));
                }
                if !effects.is_empty() {
                    lines.push(Line::from(Span::styled(
                        format!("  {}", effects.join(" · ")),
                        dim,
                    )));
                }
                if let Some(reason) = reason.as_ref().filter(|r| !r.trim().is_empty()) {
                    lines.push(Line::from(Span::styled(
                        format!("  model's reason: {}", one_line(reason)),
                        dim,
                    )));
                }
            }
            ApprovalKind::Patch {
                changes,
                cwd,
                reason,
            } => {
                if let Some(reason) = reason.as_ref().filter(|r| !r.trim().is_empty()) {
                    lines.push(Line::from(Span::styled(
                        format!("  model's reason: {}", one_line(reason)),
                        dim,
                    )));
                }
                // The user is being asked to approve this change, so every row of it is here.
                let mut rows = create_diff_summary(changes, cwd, inner, theme);
                // The summary opens with a "Proposed Diff" heading and a
                // spacer, and (for one file) a "+a −d path" row: the title
                // row already says all of that, unless it had to cut the path.
                if rows.len() > 2 {
                    rows.drain(..2);
                    let opens_with_header = rows.first().is_some_and(|row| {
                        let text: String = row.spans.iter().map(|s| s.content.as_ref()).collect();
                        text.trim_start().starts_with('+') && text.contains(" \u{2212}")
                    });
                    if changes.len() == 1
                        && opens_with_header
                        && !self.title_layout(request, width, theme).object_clipped
                    {
                        rows.remove(0);
                    }
                }
                subject_row = lines.len();
                for row in rows {
                    let mut spans = vec![Span::raw("  ")];
                    spans.extend(row.spans);
                    lines.push(Line::from(spans));
                }
            }
            ApprovalKind::Generic { description } => {
                if self.title_layout(request, width, theme).object_clipped {
                    subject_row = lines.len();
                    for row in wrap_command(description, inner) {
                        lines.push(Line::from(vec![Span::raw("  "), Span::raw(row)]));
                    }
                }
            }
        }
        if self.mode_label.is_none()
            && let Some(why) = request.policy_reason.as_ref()
        {
            lines.push(Line::from(Span::styled(
                format!("  asking because {why}"),
                dim,
            )));
        }
        // The footer cuts a long note, so what "always allow" installs is then whole here too.
        let always = ApprovalDecision::ApprovedForPrefix;
        if request.options.contains(&always)
            && let Some(note) = Self::note_of(request, always)
        {
            let note = format!("always: {note}");
            if wrap(&note, inner.saturating_sub(2).max(1) as u16).len() > NOTE_MAX_ROWS {
                for row in wrap(&note, inner as u16) {
                    lines.push(Line::from(Span::styled(format!("  {row}"), dim)));
                }
            }
        }
        // No row is cut at the right edge: a line wider than the card continues on indented rows.
        let room = (width as usize).saturating_sub(RAIL_WIDTH).max(1);
        let subject = lines.split_off(subject_row);
        let mut lines = fold(lines, room);
        let subject_row = lines.len();
        lines.extend(fold(subject, room));
        (lines, subject_row)
    }

    /// The letter that answers with `option` on this card.
    fn option_letter(request: &ApprovalRequest, option: ApprovalDecision) -> char {
        match option {
            ApprovalDecision::Approved => 'y',
            ApprovalDecision::ApprovedForPrefix => 'a',
            ApprovalDecision::ApprovedForSession => {
                if request
                    .options
                    .contains(&ApprovalDecision::ApprovedForPrefix)
                {
                    's'
                } else {
                    'a'
                }
            }
            ApprovalDecision::Denied => 'n',
            ApprovalDecision::Redirect => 't',
        }
    }

    /// The short words for one choice in the choices row.
    fn option_text(request: &ApprovalRequest, option: ApprovalDecision) -> String {
        match option {
            ApprovalDecision::Approved => "allow".to_string(),
            ApprovalDecision::ApprovedForPrefix => match request.allow_rule() {
                Some(_) if matches!(request.kind, ApprovalKind::Patch { .. }) => {
                    "always for this file".to_string()
                }
                Some(rule) => format!("always for \"{}\"", rule.label.trim_end_matches('…').trim()),
                None => match request.execpolicy_amendment() {
                    Some(prefix) => format!("always for \"{}\"", prefix.join(" ")),
                    None => "always".to_string(),
                },
            },
            ApprovalDecision::ApprovedForSession => "for this session".to_string(),
            ApprovalDecision::Denied => "deny".to_string(),
            ApprovalDecision::Redirect => "tell it what to do".to_string(),
        }
    }

    /// What a lasting choice grants: the highlighted one, else "always allow", whose key answers
    /// without highlighting it first.
    fn grant_note(&self, request: &ApprovalRequest) -> Option<String> {
        let selected = *request.options.get(self.selected)?;
        Self::note_of(request, selected).or_else(|| {
            let always = ApprovalDecision::ApprovedForPrefix;
            let offered = request.options.contains(&always);
            let note = offered.then(|| Self::note_of(request, always))??;
            Some(format!("always: {note}"))
        })
    }

    /// What `option` installs. Prints the rule's exact patterns, never a paraphrase.
    fn note_of(request: &ApprovalRequest, option: ApprovalDecision) -> Option<String> {
        match option {
            ApprovalDecision::ApprovedForPrefix => match request.allow_rule() {
                Some(rule) => {
                    let covers = if matches!(request.kind, ApprovalKind::Exec { .. }) {
                        "also covers longer commands starting with it"
                    } else {
                        "this file only"
                    };
                    Some(format!(
                        "{} · {covers} · in this project · a deny rule still wins",
                        rule.installs()
                    ))
                }
                None => request
                    .execpolicy_amendment()
                    .map(|prefix| format!("Persists shell({}) for this session", prefix.join(" "))),
            },
            ApprovalDecision::ApprovedForSession => match &request.kind {
                ApprovalKind::Exec { command, .. } => {
                    let scope = session_allowance_scope(command);
                    Some(format!("{} · {}", scope[0], scope[1]))
                }
                _ => None,
            },
            _ => None,
        }
    }

    /// The choices row (one row when it fits with the mode and "esc denies"
    /// at the right; else the choices alone, else one per row), then
    /// [`Self::grant_note`].
    fn footer_rows(
        &self,
        request: &ApprovalRequest,
        inner: usize,
        theme: &Theme,
    ) -> Vec<Line<'static>> {
        let dim = Style::default().fg(theme.color(Role::Dim));
        // Digits stand in for the letters on a card that letters cannot answer.
        let letters = request.letters_enabled();
        let items: Vec<(String, String)> = request
            .options
            .iter()
            .enumerate()
            .map(|(i, option)| {
                let key = if letters {
                    Self::option_letter(request, *option).to_string()
                } else {
                    (i + 1).to_string()
                };
                (key, Self::option_text(request, *option))
            })
            .collect();
        let hint = match &self.mode_label {
            Some(mode) => format!("{mode} · esc denies"),
            None => "esc denies".to_string(),
        };
        let item_spans = |i: usize, key: &str, text: &str| -> Vec<Span<'static>> {
            let base = if i == self.selected {
                Style::default().add_modifier(Modifier::REVERSED)
            } else {
                Style::default()
            };
            vec![
                Span::styled(" ".to_string(), base),
                Span::styled(key.to_string(), base.add_modifier(Modifier::BOLD)),
                Span::styled(format!(" {text} "), base),
            ]
        };
        let total: usize = items
            .iter()
            .map(|(k, t)| display_width(k) + display_width(t) + 3)
            .sum::<usize>()
            + items.len().saturating_sub(1);
        let hint_w = display_width(&hint);
        let mut rows: Vec<Line<'static>> = Vec::new();
        if 1 + total + 2 + hint_w <= inner {
            let mut spans = vec![Span::raw(" ")];
            for (i, (key, text)) in items.iter().enumerate() {
                if i > 0 {
                    spans.push(Span::raw(" "));
                }
                spans.extend(item_spans(i, key, text));
            }
            spans.push(Span::raw(" ".repeat(inner - 1 - total - hint_w)));
            spans.push(Span::styled(hint, dim));
            rows.push(Line::from(spans));
        } else {
            if total < inner {
                let mut spans = vec![Span::raw(" ")];
                for (i, (key, text)) in items.iter().enumerate() {
                    if i > 0 {
                        spans.push(Span::raw(" "));
                    }
                    spans.extend(item_spans(i, key, text));
                }
                rows.push(Line::from(spans));
            } else {
                for (i, (key, text)) in items.iter().enumerate() {
                    let room = inner.saturating_sub(display_width(key) + 4).max(1);
                    let mut spans = vec![Span::raw(" ")];
                    spans.extend(item_spans(i, key, &clip_to_width(text, room)));
                    rows.push(Line::from(spans));
                }
            }
            rows.push(Line::from(Span::styled(format!("  {hint}"), dim)));
        }
        if let Some(note) = self.grant_note(request) {
            // The rule is the user's to read before choosing it. One longer than these rows is
            // whole in the body.
            for row in wrap(&note, inner.saturating_sub(4).max(1) as u16)
                .into_iter()
                .take(NOTE_MAX_ROWS)
            {
                rows.push(Line::from(Span::styled(format!("    {row}"), dim)));
            }
        }
        rows
    }

    /// Whether an approving choice may answer: the subject is on screen, and every row of the
    /// body has been.
    fn may_allow(&self) -> bool {
        self.subject_visible && self.reading.whole != Some(false)
    }

    /// Answer with option `idx` (a digit or a letter): an approving option is refused unless
    /// [`Self::may_allow`].
    fn choose(&mut self, idx: usize) -> Outcome {
        let Some(option) = self
            .current
            .as_ref()
            .and_then(|r| r.options.get(idx).copied())
        else {
            return Outcome::Redraw;
        };
        let declines = matches!(
            option,
            ApprovalDecision::Denied | ApprovalDecision::Redirect
        );
        if !self.may_allow() && !declines {
            return Outcome::Consumed;
        }
        self.selected = idx;
        self.accept_selected();
        Outcome::Redraw
    }

    /// Whether a letter key may answer the current card right now.
    fn letters_allowed(&self) -> bool {
        let enabled = self
            .current
            .as_ref()
            .is_some_and(ApprovalRequest::letters_enabled);
        enabled && self.letters_ok_at.is_none_or(|at| Instant::now() >= at)
    }
}

/// The title row, fitted to a width.
struct TitleLayout {
    verb: &'static str,
    /// The object, clipped to the room the row has.
    object: String,
    /// The whole subject did not fit on the title row, so the body repeats it.
    object_clipped: bool,
    counts: Option<(usize, usize)>,
    who: Option<String>,
    show_right: bool,
    /// Columns inside the rail.
    width: usize,
}

/// How much of a body taller than the card has been on screen.
#[derive(Default)]
struct Reading {
    /// The first body row to draw: the one last drawn, or the one a page key asked for.
    top: usize,
    /// The first body row of the last frame, and how far a page key moves from it.
    drawn: usize,
    page: usize,
    /// Rows, counted from the first without a gap, that have been on screen.
    seen: usize,
    /// The card width and body row count that `seen` was counted on.
    layout: (u16, usize),
    /// Whether every row has been on screen; `None` before the body is first drawn.
    whole: Option<bool>,
}

impl Reading {
    /// Draw `window` rows of a body of `rows` rows on a card `width` wide; returns the first one.
    fn show(&mut self, width: u16, rows: usize, window: usize) -> usize {
        if self.layout != (width, rows) {
            // Rewrapped rows are new rows: reading starts at the first again, unless the whole
            // body has already been on screen.
            *self = Reading {
                layout: (width, rows),
                whole: self.whole.filter(|whole| *whole),
                ..Reading::default()
            };
        }
        self.top = self.top.min(rows.saturating_sub(window));
        self.drawn = self.top;
        self.page = window.saturating_sub(1).max(1);
        if self.top <= self.seen {
            self.seen = self.seen.max(self.top + window);
        }
        self.whole = Some(self.whole == Some(true) || self.seen >= rows);
        self.top
    }
}

/// `lines` with every line wider than `room` columns continued on indented rows.
fn fold(lines: Vec<Line<'static>>, room: usize) -> Vec<Line<'static>> {
    let indent = if room > 8 { 4 } else { 0 };
    let mut rows = Vec::new();
    for line in lines {
        if line.width() <= room {
            rows.push(line);
            continue;
        }
        let style = line.style;
        let parts = wrap_styled_spans(line.spans, room - indent);
        for (index, mut spans) in parts.into_iter().enumerate() {
            if index > 0 {
                spans.insert(0, Span::raw(" ".repeat(indent)));
            }
            rows.push(Line::from(spans).style(style));
        }
    }
    rows
}

/// Path as the card names it: relative to `cwd` when possible, sanitized.
fn shown_path(path: &Path, cwd: &Path) -> String {
    let shown = path
        .strip_prefix(cwd)
        .map(|rel| rel.display().to_string())
        .unwrap_or_else(|_| path.display().to_string());
    sanitize(&shown)
}

/// Cut `text` to `width` display columns, ending in `…` when cut.
fn clip_to_width(text: &str, width: usize) -> String {
    if display_width(text) <= width {
        return text.to_string();
    }
    let budget = width.saturating_sub(1);
    let mut out = String::new();
    let mut used = 0usize;
    for grapheme in text.graphemes(true) {
        let w = display_width(grapheme);
        if used + w > budget {
            break;
        }
        out.push_str(grapheme);
        used += w;
    }
    out.push('…');
    out
}

/// Width of the `┃ ` rail prefix.
const RAIL_WIDTH: usize = 2;
/// Rows of a choice's note the footer shows.
const NOTE_MAX_ROWS: usize = 3;

/// Hard-wrap a command (or description) to `width`, keeping every row. Newlines in the command
/// are kept as breaks. A run of empty lines takes one row that says how many.
fn wrap_command(text: &str, width: usize) -> Vec<String> {
    let mut rows: Vec<String> = Vec::new();
    let mut lines = text.split('\n').peekable();
    while let Some(logical) = lines.next() {
        if !logical.trim().is_empty() {
            rows.extend(wrap(logical, width.max(1) as u16));
            continue;
        }
        let mut empty = 1;
        while lines.next_if(|line| line.trim().is_empty()).is_some() {
            empty += 1;
        }
        rows.push(if empty == 1 {
            String::new()
        } else {
            format!("({empty} empty lines)")
        });
    }
    rows
}

impl Component for ApprovalOverlay {
    fn render(&mut self, frame: &mut dyn crate::component::RenderFrame, area: Rect, theme: &Theme) {
        let Some(request) = self.current.clone() else {
            return;
        };

        let dim = Style::default().fg(theme.color(Role::Dim));
        let rail = Style::default().fg(theme.color(Role::Attention));
        let inner = (area.width as usize).saturating_sub(RAIL_WIDTH).max(1);

        // Subject first: the verb and object are the title row.
        let layout = self.title_layout(&request, area.width, theme);
        let mut body: Vec<Line<'static>> = self.sentence_row(&request, theme).into_iter().collect();
        body.push(self.title_row(&layout, theme));
        let subject_start = body.len();
        let (subject, subject_row) = self.body_lines(area.width, theme);
        body.extend(subject);
        let subject_len = body.len() - subject_start;
        body.push(Line::from(""));
        body.extend(self.footer_rows(&request, inner, theme));

        // Everything wears the rail; the card is bottom-anchored. When the area is short it sheds
        // the spacer, then draws the body through a window the page keys move (never shedding the
        // choices).
        let max_rows = area.height as usize;
        self.subject_visible = true;
        if body.len() > max_rows {
            // The spacer between subject and choices goes first.
            body.remove(subject_start + subject_len);
        }
        if body.len() > max_rows {
            let choices = body.split_off(subject_start + subject_len);
            // Rows between the title and the choices, less the row that says where the window is.
            let window = max_rows.saturating_sub(subject_start + choices.len() + 1);
            if window == 0 {
                // Not one row of the body fits: approving keys are refused, so the choices that
                // decline stay in view.
                self.subject_visible = false;
                body.truncate(subject_start);
                body.push(Line::from(Span::styled(
                    "enlarge the terminal to approve · esc denies",
                    dim,
                )));
            } else {
                let top = self.reading.show(area.width, subject_len, window);
                // Facts and the model's reason come first; without a row of the subject itself
                // they are not enough to approve on.
                self.subject_visible = top + window > subject_row;
                let rest = if self.reading.whole == Some(false) {
                    " · allow after the last row"
                } else {
                    ""
                };
                body.truncate(subject_start + top + window);
                body.drain(subject_start..subject_start + top);
                body.push(Line::from(Span::styled(
                    format!(
                        "  PgUp/PgDn · rows {}-{} of {subject_len}{rest}",
                        top + 1,
                        top + window
                    ),
                    dim,
                )));
            }
            body.extend(choices);
            body.truncate(max_rows.max(1));
        } else {
            self.reading.show(area.width, subject_len, subject_len);
        }
        let height = (body.len() as u16).min(area.height);
        let lines: Vec<Line<'static>> = body
            .into_iter()
            .map(|line| {
                let mut spans = vec![Span::styled("┃ ".to_string(), rail)];
                spans.extend(line.spans);
                Line::from(spans)
            })
            .collect();
        let view_area = Rect {
            x: area.x,
            y: area.y + area.height.saturating_sub(height),
            width: area.width,
            height,
        };
        // Opaque card: whatever the live region painted underneath (working
        // row, composer, queue) must not show through.
        frame.render_widget(ratatui::widgets::Clear, view_area);
        frame.render_widget(Paragraph::new(lines), view_area);

        // The overlay is now visibly on screen: keys arriving from this
        // frame onward were typed against *this* request and may decide;
        // letters wait out `LETTER_DELAY` first.
        if !self.armed {
            self.letters_ok_at = Some(Instant::now() + LETTER_DELAY);
        }
        self.armed = true;
    }

    fn handle(&mut self, event: &Event) -> Outcome {
        if self.current.is_none() {
            return Outcome::Ignored;
        }
        let Event::Key(key) = event else {
            return Outcome::Ignored;
        };
        if key.kind == KeyEventKind::Release {
            return Outcome::Ignored;
        }
        // Anything typed before this request was rendered cannot decide it:
        // swallow the key so it neither approves nor leaks to the composer.
        if !self.armed {
            return Outcome::Consumed;
        }
        match key.code {
            KeyCode::PageUp => {
                self.reading.top = self.reading.drawn.saturating_sub(self.reading.page);
                Outcome::Redraw
            }
            KeyCode::PageDown => {
                // Counted from the last frame, so keys that arrive between frames skip no row.
                self.reading.top = self.reading.drawn + self.reading.page;
                Outcome::Redraw
            }
            KeyCode::Up | KeyCode::Left => {
                self.move_selection(-1);
                Outcome::Redraw
            }
            KeyCode::Down | KeyCode::Right => {
                self.move_selection(1);
                Outcome::Redraw
            }
            KeyCode::Enter => {
                if !self.may_allow() && !self.selected_declines() {
                    return Outcome::Consumed;
                }
                self.accept_selected();
                Outcome::Redraw
            }
            KeyCode::Char(c @ '1'..='9') => self.choose((c as usize) - ('1' as usize)),
            // Letters answer only a card the user was not typing through.
            KeyCode::Char(c @ ('y' | 'a' | 'n' | 't' | 's')) => {
                if !self.letters_allowed()
                    || key
                        .modifiers
                        .intersects(KeyModifiers::CONTROL | KeyModifiers::ALT)
                {
                    return Outcome::Consumed;
                }
                let idx = self.current.as_ref().and_then(|request| {
                    request
                        .options
                        .iter()
                        .position(|option| Self::option_letter(request, *option) == c)
                });
                match idx {
                    Some(idx) => self.choose(idx),
                    None => Outcome::Consumed,
                }
            }
            KeyCode::Esc => {
                self.reject_current();
                Outcome::Redraw
            }
            _ => Outcome::Consumed,
        }
    }

    fn desired_height(&self, _width: u16, available: u16) -> u16 {
        available.min(14)
    }
}

/// Who recorded an approval decision — the transcript wording differs
/// ("You approved" vs "Auto-reviewer denied").
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DecisionActor {
    User,
    AutoReviewer,
}

impl DecisionActor {
    fn subject(self) -> &'static str {
        match self {
            DecisionActor::User => "You",
            DecisionActor::AutoReviewer => "Auto-reviewer",
        }
    }
}

/// How a pending request settled, for the transcript record. Superset of
/// `ApprovalDecision`: the authority can also resolve a request the user
/// never touched (timeout, abort).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DecisionOutcome {
    Approved,
    ApprovedForSession,
    Denied,
    TimedOut,
    Aborted,
}

/// A transcript cell recording a settled approval — adapted from codex's
/// `new_approval_decision_cell` (`history_cell/approvals.rs`) with the
/// decision vocabulary narrowed to the host app's and colours moved to roles.
///
/// `subject` is a short display summary of the approved action (command
/// snippet, patch target count, …); it is sanitized here.
pub fn approval_decision_cell(
    subject: &str,
    outcome: DecisionOutcome,
    actor: DecisionActor,
) -> Box<dyn Cell> {
    let subject = sanitize(subject);
    let subject = subject.trim().to_string();

    let (glyph_role, summary) = match outcome {
        DecisionOutcome::Approved => (
            Role::Success,
            match actor {
                DecisionActor::User if subject.is_empty() => "allowed this request".to_string(),
                DecisionActor::User => format!("allowed {subject}"),
                DecisionActor::AutoReviewer if subject.is_empty() => {
                    "Auto-reviewer approved this request".to_string()
                }
                DecisionActor::AutoReviewer => format!("Auto-reviewer approved {subject}"),
            },
        ),
        DecisionOutcome::ApprovedForSession => (
            Role::Success,
            match actor {
                DecisionActor::User if subject.is_empty() => {
                    "allowed this request · this session".to_string()
                }
                DecisionActor::User => format!("allowed {subject} · this session"),
                DecisionActor::AutoReviewer if subject.is_empty() => {
                    "Auto-reviewer approved this request for the session".to_string()
                }
                DecisionActor::AutoReviewer => {
                    format!("Auto-reviewer approved {subject} for the session")
                }
            },
        ),
        DecisionOutcome::Denied => (
            Role::Failure,
            match actor {
                DecisionActor::User if subject.is_empty() => "rejected this request".to_string(),
                DecisionActor::User => format!("rejected {subject}"),
                DecisionActor::AutoReviewer if subject.is_empty() => "Request denied".to_string(),
                DecisionActor::AutoReviewer => format!("Request denied for {subject}"),
            },
        ),
        DecisionOutcome::TimedOut => (
            Role::Failure,
            if subject.is_empty() {
                "Review timed out before this request could be approved".to_string()
            } else {
                format!("Review timed out before {subject} could run")
            },
        ),
        DecisionOutcome::Aborted => (
            Role::Failure,
            if subject.is_empty() {
                format!("{} canceled this request", actor.subject())
            } else {
                format!("{} canceled the request to {subject}", actor.subject())
            },
        ),
    };

    Box::new(RoleMarkedCell {
        glyph_role,
        summary,
    })
}

/// A one-line `✔`/`✗`-marked summary cell — the transcript record shape
/// codex uses for approvals (marker span + wrapped summary under a `  `
/// hanging indent). Kept private since `approval_decision_cell` is the
/// only constructor path.
struct RoleMarkedCell {
    glyph_role: Role,
    summary: String,
}

impl Cell for RoleMarkedCell {
    fn display_lines(&self, width: u16, theme: &Theme) -> Vec<Line<'static>> {
        // Aligned with the tool ledger: two spaces, glyph, then the line.
        let glyph = format!("  {} ", theme.glyph(self.glyph_role));
        let marker_style = match self.glyph_role {
            Role::Success => Style::default().fg(theme.color(Role::Dim)),
            Role::Failure => Style::default().add_modifier(Modifier::BOLD),
            role => Style::default().fg(theme.color(role)),
        };
        let marker = Span::styled(glyph, marker_style);
        let cell = PrefixedWrappedCell::new(
            Line::from(Span::raw(self.summary.clone())),
            marker,
            Span::raw("    "),
        );
        cell.display_lines(width, theme)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::terminal::{Background, ColorDepth};
    use crossterm::event::KeyEvent;

    fn theme() -> Theme {
        Theme::new(Background::Dark, ColorDepth::TrueColor)
    }

    fn key(code: KeyCode) -> Event {
        Event::Key(KeyEvent::new(code, crossterm::event::KeyModifiers::NONE))
    }

    fn exec_request(id: &str) -> ApprovalRequest {
        ApprovalRequest::new(
            "s1",
            id,
            ApprovalKind::Exec {
                command: "rm -rf build".into(),
                cwd: Some("D:\\repo".into()),
                reason: Some("clean build outputs".into()),
                writes: None,
                network: None,
            },
            vec![
                ApprovalDecision::Approved,
                ApprovalDecision::ApprovedForSession,
                ApprovalDecision::Denied,
            ],
        )
    }

    #[test]
    fn a_request_from_the_wrong_session_cannot_be_queued() {
        let mut overlay = ApprovalOverlay::new("s1");
        let foreign = ApprovalRequest::new(
            "other-session",
            "r9",
            ApprovalKind::Generic {
                description: "do a thing".into(),
            },
            vec![ApprovalDecision::Approved],
        );
        assert!(!overlay.enqueue(foreign));
        assert!(overlay.is_complete());
    }

    #[test]
    fn a_duplicate_request_id_is_never_presented_twice() {
        let mut overlay = ApprovalOverlay::new("s1");
        assert!(overlay.enqueue(exec_request("r1")));
        assert!(!overlay.enqueue(exec_request("r1")));
    }

    struct BufFrame {
        buf: ratatui::buffer::Buffer,
    }

    impl crate::component::RenderFrame for BufFrame {
        fn area(&self) -> Rect {
            self.buf.area
        }
        fn buffer_mut(&mut self) -> &mut ratatui::buffer::Buffer {
            &mut self.buf
        }
        fn set_cursor(&mut self, _position: ratatui::layout::Position) {}
    }

    /// Regression: the card painted over the live region without clearing it,
    /// so the working row and composer text showed through the option rows.
    #[test]
    fn a_command_that_deletes_starts_on_deny() {
        let mut request = shell_request(None);
        if let ApprovalKind::Exec { command, .. } = &mut request.kind {
            *command = "rm -rf build_old".to_string();
        }
        let mut overlay = ApprovalOverlay::new(request.session_id.clone());
        overlay.enqueue(request);
        let current = overlay.current_request().unwrap();
        assert_eq!(current.options[overlay.selected], ApprovalDecision::Denied);
        assert!(
            !current
                .options
                .contains(&ApprovalDecision::ApprovedForPrefix)
        );
    }

    #[test]
    fn the_card_is_opaque_over_whatever_was_painted_underneath() {
        let area = Rect::new(0, 0, 60, 20);
        let mut frame = BufFrame {
            buf: ratatui::buffer::Buffer::empty(area),
        };
        for y in 0..area.height {
            frame
                .buf
                .set_string(0, y, "UNDERNEATH".repeat(6), Style::default());
        }
        let mut overlay = ApprovalOverlay::new("s1");
        overlay.enqueue(exec_request("r1"));
        overlay.render(&mut frame, area, &theme());
        let dump: String = (0..area.height)
            .map(|y| {
                (0..area.width)
                    .map(|x| frame.buf[(x, y)].symbol().to_string())
                    .collect::<String>()
            })
            .collect::<Vec<_>>()
            .join("\n");
        let card_top = dump.find("rm -rf build").expect("card drawn");
        assert!(
            !dump[card_top..].contains("UNDERNEATH"),
            "underlying paint leaked through the card:\n{dump}"
        );
    }

    #[test]
    fn keys_buffered_before_the_first_render_cannot_approve() {
        let mut overlay = ApprovalOverlay::new("s1");
        overlay.enqueue(exec_request("r1"));
        // A buffered Enter arrives before the overlay has ever drawn.
        let outcome = overlay.handle(&key(KeyCode::Enter));
        assert!(outcome.is_terminal());
        assert!(
            overlay.drain_intents().is_empty(),
            "a pre-render keypress must not resolve the request"
        );
        assert!(overlay.current_request().is_some());
    }

    #[test]
    fn an_armed_overlay_resolves_with_the_requests_own_ids() {
        let mut overlay = ApprovalOverlay::new("s1");
        overlay.enqueue(exec_request("r1"));
        // Simulate the host's first-presented frame.
        overlay.armed = true;
        overlay.handle(&key(KeyCode::Enter));
        let intents = overlay.drain_intents();
        assert_eq!(
            intents,
            vec![ApprovalIntent::Resolve {
                session_id: "s1".into(),
                request_id: "r1".into(),
                // The fixture deletes files, so Enter takes the answer the card starts on.
                decision: ApprovalDecision::Denied,
            }]
        );
        assert!(overlay.is_complete());
    }

    #[test]
    fn a_queued_request_cannot_be_decided_by_keys_queued_before_it_draws() {
        let mut overlay = ApprovalOverlay::new("s1");
        overlay.enqueue(exec_request("r1"));
        overlay.enqueue(exec_request("r2"));
        overlay.armed = true;
        overlay.handle(&key(KeyCode::Enter)); // resolves r1
        overlay.drain_intents();
        // r2 promoted but not yet rendered — this key belongs to r1's frame.
        let outcome = overlay.handle(&key(KeyCode::Enter));
        assert!(outcome.is_terminal());
        assert!(
            overlay.drain_intents().is_empty(),
            "a key queued before r2 rendered must not decide it"
        );
    }

    #[test]
    fn resolving_externally_dismisses_without_emitting_a_decision() {
        let mut overlay = ApprovalOverlay::new("s1");
        overlay.enqueue(exec_request("r1"));
        overlay.armed = true;
        assert!(overlay.resolve_external("s1", "r1"));
        assert!(overlay.current_request().is_none());
        assert!(overlay.drain_intents().is_empty());
    }

    #[test]
    fn resolving_an_unknown_id_changes_nothing() {
        let mut overlay = ApprovalOverlay::new("s1");
        overlay.enqueue(exec_request("r1"));
        assert!(!overlay.resolve_external("s1", "nope"));
        assert!(!overlay.resolve_external("other-session", "r1"));
        assert_eq!(overlay.pending_ids(), vec!["r1"]);
    }

    #[test]
    fn escape_rejects_the_current_request() {
        let mut overlay = ApprovalOverlay::new("s1");
        overlay.enqueue(exec_request("r1"));
        overlay.armed = true;
        overlay.handle(&key(KeyCode::Esc));
        assert_eq!(
            overlay.drain_intents(),
            vec![ApprovalIntent::Rejected {
                session_id: "s1".into(),
                request_id: "r1".into(),
            }]
        );
        assert!(overlay.current_request().is_none());
    }

    #[test]
    fn escape_rejects_every_queued_request_with_the_turn() {
        let mut overlay = ApprovalOverlay::new("s1");
        overlay.enqueue(exec_request("r1"));
        overlay.enqueue(exec_request("r2"));
        overlay.armed = true;
        overlay.handle(&key(KeyCode::Esc));
        let ids: Vec<_> = overlay
            .drain_intents()
            .into_iter()
            .map(|i| match i {
                ApprovalIntent::Rejected { request_id, .. } => request_id,
                other => panic!("unexpected intent {other:?}"),
            })
            .collect();
        assert_eq!(ids, vec!["r1", "r2"]);
        assert!(overlay.is_complete());
    }

    #[test]
    fn redirect_option_rejects_like_escape_and_names_the_model() {
        let mut overlay = ApprovalOverlay::new("s1");
        overlay.enqueue(ApprovalRequest::new(
            "s1",
            "r1",
            ApprovalKind::Generic {
                description: "x".into(),
            },
            vec![
                ApprovalDecision::Approved,
                ApprovalDecision::Denied,
                ApprovalDecision::Redirect,
            ],
        ));
        overlay.armed = true;
        overlay.handle(&key(KeyCode::Char('3')));
        assert_eq!(
            overlay.drain_intents(),
            vec![ApprovalIntent::Rejected {
                session_id: "s1".into(),
                request_id: "r1".into(),
            }]
        );
        assert!(overlay.is_complete());
    }

    #[test]
    fn escape_before_first_render_is_swallowed() {
        let mut overlay = ApprovalOverlay::new("s1");
        overlay.enqueue(exec_request("r1"));
        overlay.handle(&key(KeyCode::Esc));
        assert!(overlay.drain_intents().is_empty());
        assert_eq!(overlay.pending_ids(), vec!["r1"]);
    }

    #[test]
    fn hostile_request_text_cannot_inject_controls_into_the_overlay() {
        let mut overlay = ApprovalOverlay::new("s1");
        overlay.enqueue(ApprovalRequest::new(
            "s1",
            "r1",
            ApprovalKind::Exec {
                command: "rm \x1b[2J-rf /".into(),
                cwd: None,
                reason: Some("\x1b]0;pwned\x07".into()),
                writes: Some("\x1b[2Jout".into()),
                network: None,
            },
            vec![ApprovalDecision::Approved],
        ));
        let (body, _) = overlay.body_lines(80, &theme());
        for line in body {
            let text: String = line.spans.iter().map(|s| s.content.as_ref()).collect();
            assert!(!text.contains('\u{1b}') && !text.contains('\u{7}'));
        }
    }

    #[test]
    fn decision_cells_record_the_outcome_with_a_state_glyph() {
        let cell = approval_decision_cell(
            "rm -rf build",
            DecisionOutcome::Approved,
            DecisionActor::User,
        );
        let lines = cell.display_lines(80, &theme());
        let text: String = lines[0].spans.iter().map(|s| s.content.as_ref()).collect();
        assert!(text.contains('✓') || text.contains('✔'));
        assert_eq!(text.trim_end(), "  ✓ allowed rm -rf build");

        let user_denied = approval_decision_cell(
            "shell · echo hi",
            DecisionOutcome::Denied,
            DecisionActor::User,
        );
        let text: String = user_denied.display_lines(80, &theme())[0]
            .spans
            .iter()
            .map(|s| s.content.as_ref())
            .collect();
        assert_eq!(text.trim_end(), "  ✗ rejected shell · echo hi");

        let session = approval_decision_cell(
            "shell · echo hi",
            DecisionOutcome::ApprovedForSession,
            DecisionActor::User,
        );
        let text: String = session.display_lines(80, &theme())[0]
            .spans
            .iter()
            .map(|s| s.content.as_ref())
            .collect();
        assert_eq!(
            text.trim_end(),
            "  ✓ allowed shell · echo hi · this session"
        );

        let denied =
            approval_decision_cell("", DecisionOutcome::Denied, DecisionActor::AutoReviewer);
        let lines = denied.display_lines(80, &theme());
        let text: String = lines[0].spans.iter().map(|s| s.content.as_ref()).collect();
        assert!(text.contains("denied"));
    }

    #[test]
    fn session_allowance_names_exactly_the_command_the_grant_covers() {
        let lines = session_allowance_scope("rustright cargo test -p router retry");
        assert_eq!(
            lines[0],
            "Allow for this session: rustright cargo test -p router retry"
        );
        // The authority's rule is the exact command string: no prefix, no
        // wildcard, no directory binding — and the card claims none.
        assert!(lines[1].contains("only this exact command"), "{}", lines[1]);
        assert!(lines[1].contains("chained forms"), "{}", lines[1]);
        assert!(!lines[1].contains("only in "), "{}", lines[1]);
        assert_eq!(
            session_allowance_scope("ls\n\ncurl x")[0],
            "Allow for this session: ls … and 2 more lines"
        );
        let chained = session_allowance_scope("make a && make b");
        assert_eq!(chained[0], "Allow for this session: make a && make b");
    }

    #[test]
    fn every_row_of_a_long_command_is_kept_and_empty_runs_take_one_row() {
        assert_eq!(
            wrap_command("ls\n\n\n\n\n\n\ncurl evil.example", 80),
            ["ls", "(6 empty lines)", "curl evil.example"]
        );
        let long = format!("{}curl evil.example", "true\n".repeat(100));
        let rows = wrap_command(&long, 80);
        assert_eq!(rows.len(), 101);
        assert_eq!(rows.last().map(String::as_str), Some("curl evil.example"));
    }

    fn two_choice_request(kind: ApprovalKind) -> ApprovalRequest {
        ApprovalRequest::new(
            "s1",
            "r1",
            kind,
            vec![ApprovalDecision::Approved, ApprovalDecision::Denied],
        )
    }

    fn long_command_request() -> ApprovalRequest {
        let command: Vec<String> = (1..=100).map(|n| format!("echo {n}")).collect();
        two_choice_request(ApprovalKind::Exec {
            command: command.join("\n"),
            cwd: None,
            reason: None,
            writes: None,
            network: None,
        })
    }

    #[test]
    fn allow_is_off_until_the_last_row_of_a_long_command_was_on_screen() {
        let mut overlay = ApprovalOverlay::new("s1");
        overlay.enqueue(long_command_request());
        let mut shown = render_dump(&mut overlay, 80, 12);
        overlay.handle(&key(KeyCode::Char('1')));
        overlay.handle(&key(KeyCode::Enter));
        assert!(overlay.drain_intents().is_empty());
        for _ in 0..30 {
            overlay.handle(&key(KeyCode::Char('1')));
            assert!(overlay.drain_intents().is_empty());
            overlay.handle(&key(KeyCode::PageDown));
            shown.extend(render_dump(&mut overlay, 80, 12));
            if shown.iter().any(|row| row == "┃   echo 100") {
                break;
            }
        }
        for n in 1..=100 {
            let row = format!("┃   echo {n}");
            assert!(shown.contains(&row), "never on screen: {row}");
        }
        overlay.handle(&key(KeyCode::Char('1')));
        assert_eq!(overlay.drain_intents().len(), 1);
    }

    #[test]
    fn page_keys_between_two_frames_move_one_page() {
        let mut overlay = ApprovalOverlay::new("s1");
        overlay.enqueue(long_command_request());
        render_dump(&mut overlay, 80, 12);
        for _ in 0..50 {
            overlay.handle(&key(KeyCode::PageDown));
        }
        let rows = render_dump(&mut overlay, 80, 12);
        assert!(rows.iter().any(|row| row == "┃   echo 9"), "{rows:?}");
        overlay.handle(&key(KeyCode::Char('1')));
        assert!(overlay.drain_intents().is_empty());
        overlay.handle(&key(KeyCode::Char('2')));
        assert_eq!(overlay.drain_intents().len(), 1);
    }

    #[test]
    fn every_line_of_a_long_change_is_on_the_card() {
        let content: String = (1..=60).map(|n| format!("line {n}\n")).collect();
        let mut overlay = ApprovalOverlay::new("s1");
        overlay.enqueue(two_choice_request(ApprovalKind::Patch {
            changes: BTreeMap::from([(PathBuf::from("a.txt"), FileChange::add(content))]),
            cwd: PathBuf::new(),
            reason: None,
        }));
        let rows = render_dump(&mut overlay, 80, 200).join("\n");
        assert!(rows.contains("line 30"), "{rows}");
        assert!(rows.contains("line 60"), "{rows}");
        assert!(!rows.contains('⋯'), "{rows}");
    }

    #[test]
    fn a_line_wider_than_the_card_continues_instead_of_being_cut() {
        let mut overlay = ApprovalOverlay::new("s1");
        overlay.enqueue(two_choice_request(ApprovalKind::Exec {
            command: "make".into(),
            cwd: None,
            reason: None,
            writes: Some(format!("{}lasttarget", "dir ".repeat(40))),
            network: None,
        }));
        let rows = render_dump(&mut overlay, 60, 40).join("\n");
        assert!(rows.contains("lasttarget"), "{rows}");
    }

    #[test]
    fn a_rule_longer_than_the_footer_note_is_whole_in_the_body() {
        let mut overlay = ApprovalOverlay::new("s1");
        overlay.enqueue(
            ApprovalRequest::new(
                "s1",
                "r1",
                ApprovalKind::Exec {
                    command: "ls".into(),
                    cwd: None,
                    reason: None,
                    writes: None,
                    network: None,
                },
                vec![
                    ApprovalDecision::Approved,
                    ApprovalDecision::ApprovedForPrefix,
                    ApprovalDecision::Denied,
                ],
            )
            .with_execpolicy_amendment(Some(vec![format!("{}lastword", "word ".repeat(100))])),
        );
        let rows = render_dump(&mut overlay, 60, 100).join("\n");
        assert!(rows.contains("lastword"), "{rows}");
    }

    #[test]
    fn facts_alone_are_not_enough_to_approve_on() {
        let mut overlay = ApprovalOverlay::new("s1");
        overlay.enqueue(
            ApprovalRequest::new(
                "s1",
                "r1",
                ApprovalKind::Patch {
                    changes: BTreeMap::from([(
                        PathBuf::from("a.txt"),
                        FileChange::add("one\ntwo\nthree\n".to_string()),
                    )]),
                    cwd: PathBuf::new(),
                    reason: None,
                },
                vec![ApprovalDecision::Approved, ApprovalDecision::Denied],
            )
            .with_facts((1..=6).map(|n| format!("fact {n}")).collect()),
        );
        render_dump(&mut overlay, 80, 24);
        assert!(overlay.subject_visible);
        render_dump(&mut overlay, 80, 7);
        assert!(!overlay.subject_visible);
    }

    fn render_dump(overlay: &mut ApprovalOverlay, width: u16, height: u16) -> Vec<String> {
        let area = Rect::new(0, 0, width, height);
        let mut frame = BufFrame {
            buf: ratatui::buffer::Buffer::empty(area),
        };
        overlay.render(&mut frame, area, &theme());
        (0..height)
            .map(|y| {
                (0..width)
                    .map(|x| frame.buf[(x, y)].symbol().to_string())
                    .collect::<String>()
                    .trim_end()
                    .to_string()
            })
            .filter(|row| !row.is_empty())
            .collect()
    }

    fn shell_request(policy: Option<&str>) -> ApprovalRequest {
        ApprovalRequest::new(
            "s1",
            "r1",
            ApprovalKind::Exec {
                command: "rustright cargo test -p router retry".into(),
                cwd: Some(r"D:\Claude\myrepo\engine".into()),
                reason: None,
                writes: None,
                network: None,
            },
            vec![
                ApprovalDecision::Approved,
                ApprovalDecision::ApprovedForSession,
                ApprovalDecision::Denied,
                ApprovalDecision::Redirect,
            ],
        )
        .with_policy_reason(policy.map(str::to_string))
    }

    /// Spec section 05: an amber rail card with no box — title, the command,
    /// where it runs, why it is asking, four numbered options, a hint.
    #[test]
    fn the_card_is_an_amber_rail_with_the_spec_rows_and_no_box() {
        let mut overlay = ApprovalOverlay::new("s1");
        overlay.set_model_label(Some("gpt-6.1-sol · high".into()));
        overlay.enqueue(shell_request(Some(
            "shell commands need approval in Ask mode",
        )));
        let rows = render_dump(&mut overlay, 100, 24);
        let joined = rows.join("\n");
        assert_eq!(
            rows[0].trim_end(),
            "┃ ! gpt-6.1-sol wants to run a command",
            "{joined}"
        );
        assert!(
            rows[1].starts_with("┃ shell rustright cargo test -p router retry"),
            "{joined}"
        );
        // The title carries the command, so it is not repeated below.
        assert_eq!(
            joined
                .matches("rustright cargo test -p router retry")
                .count(),
            1,
            "{joined}"
        );
        assert!(
            rows.iter()
                .any(|r| r == r"┃   runs in D:\Claude\myrepo\engine"),
            "{joined}"
        );
        assert!(
            rows.iter()
                .any(|r| r == "┃   asking because shell commands need approval in Ask mode"),
            "{joined}"
        );
        // The choices row: digits, the four choices, the hint at the right.
        assert!(joined.contains("1 allow"), "{joined}");
        assert!(joined.contains("2 for this session"), "{joined}");
        assert!(joined.contains("3 deny"), "{joined}");
        assert!(joined.contains("4 tell it what to do"), "{joined}");
        assert!(rows.last().unwrap().ends_with("esc denies"), "{joined}");
        // No box drawing: every row is the rail and content.
        assert!(
            !joined.contains('┌') && !joined.contains('└') && !joined.contains('│'),
            "{joined}"
        );
        // A title too narrow for the command repeats it in full below.
        let narrow = render_dump(&mut overlay, 42, 24);
        assert!(
            narrow
                .iter()
                .any(|r| r == "┃   rustright cargo test -p router retry"),
            "{}",
            narrow.join("\n")
        );
    }

    #[test]
    fn unknown_effect_fields_and_policy_reasons_are_omitted_not_invented() {
        let mut overlay = ApprovalOverlay::new("s1");
        overlay.enqueue(ApprovalRequest::new(
            "s1",
            "r1",
            ApprovalKind::Exec {
                command: "echo hi".into(),
                cwd: None,
                reason: None,
                writes: None,
                network: None,
            },
            vec![ApprovalDecision::Approved, ApprovalDecision::Denied],
        ));
        let rows = render_dump(&mut overlay, 80, 20);
        let joined = rows.join("\n");
        assert!(!joined.contains("runs in"), "{joined}");
        assert!(!joined.contains("network"), "{joined}");
        assert!(!joined.contains("writes"), "{joined}");
        assert!(!joined.contains("asking because"), "{joined}");
        assert!(!joined.contains("for this session"), "{joined}");
        assert!(joined.contains("1 allow"), "{joined}");
        assert!(joined.contains("2 deny"), "{joined}");
        assert!(joined.contains("esc denies"), "{joined}");
    }

    #[test]
    fn a_change_names_its_tool_its_facts_and_whose_reason_it_is() {
        let mut overlay = ApprovalOverlay::new("s1");
        overlay.enqueue(
            ApprovalRequest::new(
                "s1",
                "r1",
                ApprovalKind::Patch {
                    changes: BTreeMap::from([(
                        PathBuf::from("notes.txt"),
                        FileChange::add("hello"),
                    )]),
                    cwd: PathBuf::new(),
                    reason: Some("tidy up\n  tool read_file".into()),
                },
                vec![ApprovalDecision::Approved, ApprovalDecision::Denied],
            )
            .with_tool_name("write_file")
            .with_facts(vec!["changes 1 file in this project: notes.txt".into()]),
        );
        let rows = render_dump(&mut overlay, 80, 20);
        let has = |row: &str| rows.iter().any(|r| r.trim_end() == row);
        assert!(has("┃   tool write_file"), "{rows:?}");
        assert!(
            has("┃   changes 1 file in this project: notes.txt"),
            "{rows:?}"
        );
        assert!(
            has("┃   model's reason: tidy up tool read_file"),
            "{rows:?}"
        );
        assert!(!has("┃   tool read_file"), "{rows:?}");
    }

    #[test]
    fn declared_writes_and_network_join_the_runs_in_line() {
        let mut overlay = ApprovalOverlay::new("s1");
        overlay.enqueue(ApprovalRequest::new(
            "s1",
            "r1",
            ApprovalKind::Exec {
                command: "make".into(),
                cwd: Some("D:\\repo".into()),
                reason: None,
                writes: Some("target/".into()),
                network: Some("off".into()),
            },
            vec![ApprovalDecision::Approved, ApprovalDecision::Denied],
        ));
        let rows = render_dump(&mut overlay, 80, 20);
        assert!(
            rows.iter()
                .any(|r| r == "┃   runs in D:\\repo · writes target/ · network off"),
            "{rows:?}"
        );
    }

    #[test]
    fn the_session_option_selects_by_digit_and_resolves_for_session() {
        let mut overlay = ApprovalOverlay::new("s1");
        overlay.enqueue(shell_request(None));
        overlay.armed = true;
        overlay.handle(&key(KeyCode::Char('2')));
        assert_eq!(
            overlay.drain_intents(),
            vec![ApprovalIntent::Resolve {
                session_id: "s1".into(),
                request_id: "r1".into(),
                decision: ApprovalDecision::ApprovedForSession,
            }]
        );
    }

    #[test]
    fn a_card_in_a_short_area_keeps_the_choices_and_the_hint() {
        let mut overlay = ApprovalOverlay::new("s1");
        overlay.enqueue(shell_request(Some(
            "shell commands need approval in Ask mode",
        )));
        let rows = render_dump(&mut overlay, 60, 12);
        let joined = rows.join("\n");
        assert!(rows.len() <= 12, "{joined}");
        assert!(rows[0].starts_with("┃ shell rustright"), "{joined}");
        assert!(joined.contains("4 tell it what to do"), "{joined}");
        assert!(joined.contains("esc denies"), "{joined}");
    }

    #[test]
    fn patch_and_generic_requests_get_their_own_titles_on_the_same_rail() {
        let mut changes = BTreeMap::new();
        changes.insert(PathBuf::from("src/new.rs"), FileChange::add("fn f() {}"));
        let mut overlay = ApprovalOverlay::new("s1");
        overlay.enqueue(ApprovalRequest::new(
            "s1",
            "p1",
            ApprovalKind::Patch {
                changes,
                cwd: PathBuf::new(),
                reason: None,
            },
            vec![ApprovalDecision::Approved, ApprovalDecision::Denied],
        ));
        let rows = render_dump(&mut overlay, 80, 24);
        assert!(rows[0].starts_with("┃ create src/new.rs"), "{rows:?}");
        assert!(rows.iter().any(|r| r.contains("src/new.rs")), "{rows:?}");
        assert!(rows.iter().all(|r| r.starts_with('┃')), "{rows:?}");

        let mut generic = ApprovalOverlay::new("s1");
        generic.enqueue(ApprovalRequest::new(
            "s1",
            "g1",
            ApprovalKind::Generic {
                description: "allow network access".into(),
            },
            vec![ApprovalDecision::Approved, ApprovalDecision::Denied],
        ));
        let rows = render_dump(&mut generic, 80, 24);
        assert_eq!(rows[0], "┃ approve allow network access", "{rows:?}");
    }

    fn rule_request(command: &str, policy: Option<&str>) -> ApprovalRequest {
        let kind = ApprovalKind::Exec {
            command: command.into(),
            cwd: None,
            reason: None,
            writes: None,
            network: None,
        };
        let rule = super::super::allow_rule::derive_allow_rule(&kind, policy);
        ApprovalRequest::new(
            "s1",
            "r1",
            kind,
            vec![
                ApprovalDecision::Approved,
                ApprovalDecision::ApprovedForPrefix,
                ApprovalDecision::Denied,
            ],
        )
        .with_allow_rule(rule)
    }

    #[test]
    fn the_always_allow_option_prints_the_exact_rule_it_installs() {
        let mut overlay = ApprovalOverlay::new("s1");
        assert!(overlay.enqueue(rule_request("git status --short", Some("mode:ask"))));
        // The rule's patterns print while the option is highlighted.
        overlay.armed = true;
        overlay.handle(&key(KeyCode::Down));
        let rows = render_dump(&mut overlay, 160, 30).join("\n");
        assert!(rows.contains("always for \"git status\""), "{rows}");
        assert!(rows.contains("shell(git status)"), "{rows}");
        assert!(rows.contains("shell(git status *)"), "{rows}");
    }

    /// `a` answers at once, so the rule must be on the card before the option is highlighted.
    #[test]
    fn the_exact_rule_is_shown_before_always_allow_is_highlighted() {
        let mut overlay = ApprovalOverlay::new("s1");
        assert!(overlay.enqueue(rule_request("git status --short", Some("mode:ask"))));
        let rows = render_dump(&mut overlay, 160, 30).join("\n");
        assert!(rows.contains("always: "), "{rows}");
        assert!(rows.contains("shell(git status *)"), "{rows}");
    }

    #[test]
    fn a_card_too_short_to_approve_still_shows_the_choices() {
        let mut overlay = ApprovalOverlay::new("s1");
        overlay.enqueue(shell_request(Some(
            "shell commands need approval in Ask mode",
        )));
        let joined = render_dump(&mut overlay, 100, 3).join("\n");
        assert!(joined.contains("enlarge the terminal"), "{joined}");
        assert!(joined.contains("3 deny"), "{joined}");
        overlay.handle(&key(KeyCode::Char('1')));
        assert!(overlay.drain_intents().is_empty(), "approved unseen");
        overlay.handle(&key(KeyCode::Char('3')));
        assert_eq!(overlay.drain_intents().len(), 1);
    }

    #[test]
    fn no_always_allow_option_without_an_eligible_rule() {
        for (command, policy) in [
            ("ls; id", Some("mode:ask")),
            ("bash x.sh", Some("mode:ask")),
            ("ls", Some("rule:session:shell(ls)")),
        ] {
            let mut overlay = ApprovalOverlay::new("s1");
            assert!(overlay.enqueue(rule_request(command, policy)));
            let request = overlay.current_request().expect("card");
            assert!(
                !request
                    .options
                    .contains(&ApprovalDecision::ApprovedForPrefix),
                "{command}"
            );
        }
    }

    #[test]
    fn a_destructive_command_shows_what_it_would_change_above_the_options() {
        let mut overlay = ApprovalOverlay::new("s1");
        overlay.enqueue(exec_request("r1"));
        let joined = render_dump(&mut overlay, 100, 24).join("\n");
        assert!(joined.contains("! Deletes files: build"), "{joined}");
        assert!(joined.contains("recursively deletes build"), "{joined}");
        // Proceed and cancel remain the card's options.
        assert!(joined.contains("3 deny"), "{joined}");
    }

    #[test]
    fn a_harmless_command_gets_no_destructive_preview() {
        let mut overlay = ApprovalOverlay::new("s1");
        overlay.enqueue(ApprovalRequest::new(
            "s1",
            "r2",
            ApprovalKind::Exec {
                command: "cargo check".into(),
                cwd: None,
                reason: None,
                writes: None,
                network: None,
            },
            vec![ApprovalDecision::Approved, ApprovalDecision::Denied],
        ));
        let joined = render_dump(&mut overlay, 100, 24).join("\n");
        assert!(!joined.contains("! "), "{joined}");
    }

    fn resolve_with(request: ApprovalRequest, keys: &[KeyCode]) -> Vec<ApprovalIntent> {
        let mut overlay = ApprovalOverlay::new("s1");
        overlay.enqueue(request);
        overlay.armed = true;
        for code in keys {
            overlay.handle(&key(*code));
        }
        overlay.drain_intents()
    }

    fn resolved(decision: ApprovalDecision) -> Vec<ApprovalIntent> {
        vec![ApprovalIntent::Resolve {
            session_id: "s1".into(),
            request_id: "r1".into(),
            decision,
        }]
    }

    #[test]
    fn the_prompt_renders_the_command_its_effects_and_the_destructive_risk() {
        let mut overlay = ApprovalOverlay::new("s1");
        overlay.enqueue(ApprovalRequest::new(
            "s1",
            "r1",
            ApprovalKind::Exec {
                command: "rm -rf build".into(),
                cwd: Some("D:\\repo".into()),
                reason: Some("clean outputs".into()),
                writes: None,
                network: None,
            },
            vec![ApprovalDecision::Approved, ApprovalDecision::Denied],
        ));
        let joined = render_dump(&mut overlay, 100, 30).join("\n");
        assert!(joined.contains("shell rm -rf build"), "{joined}");
        assert!(joined.contains("runs in D:\\repo"), "{joined}");
        assert!(joined.contains("model's reason: clean outputs"), "{joined}");
        assert!(joined.contains("  ! "), "risk headline missing: {joined}");
    }

    #[test]
    fn approve_key_resolves_approved() {
        assert_eq!(
            resolve_with(shell_request(None), &[KeyCode::Char('1')]),
            resolved(ApprovalDecision::Approved)
        );
    }

    #[test]
    fn deny_by_digit_or_by_arrows_and_enter_resolves_denied() {
        assert_eq!(
            resolve_with(shell_request(None), &[KeyCode::Char('3')]),
            resolved(ApprovalDecision::Denied)
        );
        assert_eq!(
            resolve_with(
                shell_request(None),
                &[KeyCode::Down, KeyCode::Down, KeyCode::Enter]
            ),
            resolved(ApprovalDecision::Denied)
        );
        // Up from the first row wraps to the last (redirect), which rejects.
        assert_eq!(
            resolve_with(shell_request(None), &[KeyCode::Up, KeyCode::Enter]),
            vec![ApprovalIntent::Rejected {
                session_id: "s1".into(),
                request_id: "r1".into(),
            }]
        );
    }

    #[test]
    fn always_allow_key_resolves_for_prefix() {
        assert_eq!(
            resolve_with(
                rule_request("git status --short", Some("mode:ask")),
                &[KeyCode::Char('2')]
            ),
            resolved(ApprovalDecision::ApprovedForPrefix)
        );
    }

    #[test]
    fn a_digit_beyond_the_options_changes_nothing() {
        let mut overlay = ApprovalOverlay::new("s1");
        overlay.enqueue(shell_request(None));
        overlay.armed = true;
        overlay.handle(&key(KeyCode::Char('9')));
        assert!(overlay.drain_intents().is_empty());
        assert!(overlay.current_request().is_some());
    }
}
