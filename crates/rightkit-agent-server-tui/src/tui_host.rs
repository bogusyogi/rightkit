//! The TUI host (R6 / CR-20): the real terminal session that actually runs
//! `engine/crates/tui`.
//!
//! Everything in `{app}-tui` -- the composer, the transcript, session/agent
//! navigation, the frame scheduler, terminal capability detection -- was
//! shipped with 189 passing tests and reachable from nothing. This module is
//! the thing that reaches it: it owns the event loop, feeds `Event`s to
//! components in focus order, drives the scheduler, and renders frames.
//!
//! # Why this file does not call `run_session` directly
//!
//! `RunArgs` and `run_session` are private items of the `main_runtime` module
//! tree (defined via `include!` inside `main_runtime_run_session.rs`, reached
//! from sibling modules only through `super::` from *within* that tree --
//! see `main_runtime_interactive_session.rs`). `tui_host` is a normal sibling
//! module declared from `main.rs`, so it cannot name either type. Rather than
//! pull `main_runtime_run_session.rs` into this lane's allowlist, this module
//! stays engine-agnostic: it defines [`TurnHost`], a small trait the caller
//! implements once (in `main_runtime_interactive_session.rs`, which already
//! has `super::run_session` in scope) to bridge a submitted prompt to a real
//! turn. `TurnHost` methods take `&self`, not `&mut self` -- an
//! implementation holds whatever session state it needs (a `SessionTurnModel`,
//! provider id, session id) behind interior mutability, so [`TurnHost::spawn_turn`]
//! can hand back a genuine `tokio::spawn`'d, `'static` task instead of a
//! borrowed future this loop would otherwise have to poll inline and block
//! the input thread on.
//!
//! # Why input is not `crossterm::event::EventStream`
//!
//! The constraint this lane was given is real and is honored: input must come
//! from crossterm's own timed read, never a hand-rolled byte reader, because
//! only crossterm's parser knows to hold an incomplete `ESC` sequence open
//! long enough to tell a bare Escape from the first byte of an arrow key
//! (`component.rs:20-28`). What changed is *which* crossterm entry point.
//! `EventStream` needs crossterm's `event-stream` cargo feature, which is not
//! enabled anywhere in this workspace (checked `engine/Cargo.lock`: no crate
//! unifies it in), and this lane is forbidden from touching any `Cargo.toml`.
//! `crossterm::event::poll` / `crossterm::event::read` -- the synchronous API
//! `EventStream` itself is built on -- do the exact same buffered
//! disambiguation and need no extra feature. This module runs them on a
//! dedicated OS thread and forwards results over a channel, which gets the
//! same input-correctness guarantee into an async `select!` loop without an
//! `EventStream` in sight. If `event-stream` is ever enabled workspace-wide,
//! swapping this thread for a real `EventStream` is a same-shape change
//! entirely local to [`spawn_input_thread`].

#[path = "tui_render_metrics.rs"]
mod render_metrics_export;
mod rewind;

use std::io::{self, Write};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

use rightkit_terminal_ui::app::{dispatch, ModalKind, ScreenMode, Surface};
use rightkit_terminal_ui::bots_panel::{LiveSubagentsIntent, LiveSubagentsPanel};
use rightkit_terminal_ui::command_effects::CommandEffect;
use rightkit_terminal_ui::component::{Component, Event as TuiEvent, Outcome, Role};
use rightkit_terminal_ui::composer::completion::CompletionCandidate;
use rightkit_terminal_ui::composer::{Composer, Intent as ComposerIntent};
use rightkit_terminal_ui::identity_strip::IdentityStrip;
use rightkit_terminal_ui::interject::{Directive, InterjectionBuffer, Kind as InterjectKind};
use rightkit_terminal_ui::layout_mode::LayoutMode;
use rightkit_terminal_ui::nav::{
    AgentId, AgentNode, AgentState, ModelPicker, NavIntent, NavView, ProvidersPicker, SessionId,
    SessionSummary,
};
use rightkit_terminal_ui::render::approval::{
    approval_decision_cell, ApprovalDecision, ApprovalIntent, ApprovalKind, ApprovalOverlay,
    ApprovalRequest, DecisionActor, DecisionOutcome,
};
use rightkit_terminal_ui::render::cell::{AssistantCell, Cell, NoticeCell, ReasoningCell};
use rightkit_terminal_ui::render::exec::{CommandOutput, ExecCall, ExecCell};
use rightkit_terminal_ui::render::RenderClass;
use rightkit_terminal_ui::terminal::capability::SystemEnv;
use rightkit_terminal_ui::terminal::TerminalProfile;
use rightkit_terminal_ui::transcript::timeline::{DaemonEvent, Timeline, TimelineReducer};
use rightkit_terminal_ui::transcript::{Message, Speaker, Transcript};
use rightkit_terminal_ui::{FrameRequester, Theme};

use rightkit_terminal_ui::crossterm::cursor as ct_cursor;
use rightkit_terminal_ui::crossterm::terminal as ct_terminal;
use rightkit_terminal_ui::crossterm::{
    event::{
        self as ct_event, DisableFocusChange, DisableMouseCapture, KeyCode, KeyEvent, KeyEventKind,
        KeyModifiers,
    },
    execute,
};
use rightkit_terminal_ui::ratatui::backend::CrosstermBackend;
use rightkit_terminal_ui::ratatui::layout::Rect;
use rightkit_terminal_ui::terminal::custom_terminal::Terminal;
use rightkit_terminal_ui::terminal::history::HistoryLineWrapPolicy;
use rightkit_terminal_ui::terminal::hyperlinks::HyperlinkLine;

use tokio::sync::{broadcast, mpsc};
use tokio::task::JoinHandle;

#[path = "tui_host/permission_rule_view.rs"]
mod permission_rule_view;
pub use permission_rule_view::*;

#[path = "tui_host/session_state_impl.rs"]
mod session_state_impl;
pub use session_state_impl::*;

#[path = "tui_host/tool_render_class_to_tui.rs"]
mod tool_render_class_to_tui;
pub use tool_render_class_to_tui::*;

#[path = "tui_host/open_route_picker.rs"]
mod open_route_picker;
use open_route_picker::*;

#[path = "tui_host/handle_event.rs"]
mod handle_event;
use handle_event::*;

#[path = "tui_host/apply_command_effect.rs"]
mod apply_command_effect;
use apply_command_effect::*;

#[path = "tui_host/footer_line.rs"]
mod footer_line;
pub(crate) use footer_line::*;
