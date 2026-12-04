//! The line an agent reads: who sees an event, how it is worded, and the 20 to 80 token budget. Only managed mode shows lines.

use serde::{Deserialize, Serialize};

use crate::change_baseline::{route_for, Route};
use crate::delivery_event::{DeliveryEvent, EventKind};
use crate::hook::Mode;

pub const MIN_LINE_TOKENS: usize = 20;
pub const MAX_LINE_TOKENS: usize = 80;
const CHARS_PER_TOKEN: usize = 4;

/// Lines are automatic context: they start when managed mode is live and never in shadow or off.
pub fn lines_enabled(effective_mode: Mode) -> bool {
    effective_mode == Mode::Managed
}

pub fn estimate_tokens(text: &str) -> usize {
    text.chars().count().div_ceil(CHARS_PER_TOKEN)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LineKind {
    Own,
    Shared,
    Resolved,
    Suppressed,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Recipient<'a> {
    pub session: &'a str,
    pub touches_inputs: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AgentLine {
    pub event_id: String,
    pub kind: LineKind,
    pub text: String,
    pub tokens: usize,
}

fn line_kind(event: &DeliveryEvent, recipient: &Recipient<'_>) -> Option<LineKind> {
    let is_origin = event.origin_session.as_deref() == Some(recipient.session);
    match event.kind {
        EventKind::DiagnosticAdded => {
            let attribution = event.attribution?;
            let confidence = event.confidence?;
            let route = route_for(attribution, confidence, event.origin_session.as_deref());
            match route {
                Route::OwnAgent { .. } if is_origin => Some(LineKind::Own),
                Route::OwnAgent { .. } => None,
                Route::Shared if recipient.touches_inputs || is_origin => Some(LineKind::Shared),
                Route::Shared => None,
            }
        }
        EventKind::DiagnosticResolved if is_origin || recipient.touches_inputs => {
            Some(LineKind::Resolved)
        }
        EventKind::DiagnosticSuppressed if is_origin => Some(LineKind::Suppressed),
        _ => None,
    }
}

fn truncate_chars(text: &str, limit: usize) -> String {
    if text.chars().count() <= limit {
        return text.to_owned();
    }
    let keep = limit.saturating_sub(3);
    let mut out: String = text.chars().take(keep).collect();
    out.push_str("...");
    out
}

fn compose(kind: LineKind, event: &DeliveryEvent, message: &str) -> String {
    let problem = event.problem.as_ref();
    let place = problem.map_or(String::new(), |p| {
        format!("{}:{} in {}", p.path, p.line, p.enclosing_symbol)
    });
    let code = problem.map_or(String::new(), |p| format!("{} {}", p.tool, p.code));
    match kind {
        LineKind::Own => format!("blueprint: your edit introduced {code} at {place}: {message}"),
        LineKind::Shared => format!(
            "blueprint: shared regression, not necessarily caused by your edit, {code} at {place}: {message}"
        ),
        LineKind::Resolved => format!("blueprint: resolved {code} at {place}"),
        LineKind::Suppressed => {
            format!("blueprint: {code} at {place} was suppressed, not fixed")
        }
    }
}

fn hint(kind: LineKind) -> &'static str {
    match kind {
        LineKind::Own => {
            " Fix it before you stop; it stays a condition on this work until resolved."
        }
        LineKind::Shared => " It stays a condition on this work until resolved or waived.",
        LineKind::Resolved | LineKind::Suppressed => "",
    }
}

/// Renders the line one recipient reads for an event, or none when the event is not theirs.
/// Problem lines are padded to the 20 token floor and every line is cut to the 80 token ceiling.
pub fn render(event: &DeliveryEvent, recipient: &Recipient<'_>) -> Option<AgentLine> {
    let kind = line_kind(event, recipient)?;
    let message = event
        .problem
        .as_ref()
        .map(|p| crate::diagnostic_problem::normalize_message(&p.message))
        .unwrap_or_default();
    let mut text = compose(kind, event, &message);
    if matches!(kind, LineKind::Own | LineKind::Shared) && estimate_tokens(&text) < MIN_LINE_TOKENS
    {
        text.push_str(hint(kind));
    }
    let limit = MAX_LINE_TOKENS * CHARS_PER_TOKEN;
    if text.chars().count() > limit {
        let overhead = text.chars().count() - message.chars().count();
        let room = limit.saturating_sub(overhead);
        text = if room > 3 {
            compose(kind, event, &truncate_chars(&message, room))
        } else {
            truncate_chars(&text, limit)
        };
    }
    let tokens = estimate_tokens(&text);
    Some(AgentLine {
        event_id: event.id.clone(),
        kind,
        text,
        tokens,
    })
}
