//! Limit windows to the account book's saved windows ([`crate::book`]) and back.

use super::engine::SavedReading;
use super::model::{LimitWindow, unknown_past_reset};
use crate::book::{self, Window};

/// Saves the account's plan windows that are known and say when they reset.
pub fn record_reading(
    id: &str,
    email: Option<&str>,
    plan: Option<&str>,
    windows: &[LimitWindow],
    captured_at: u64,
) {
    let kept: Vec<Window> = windows
        .iter()
        .filter(|window| window.group.is_none() && !window.unknown)
        .filter_map(|window| {
            Some(Window {
                label: window.label.clone(),
                used: f64::from(window.fraction),
                resets_at: window.resets_at?,
                seconds: book::window_seconds(&window.key),
            })
        })
        .collect();
    book::record(id, email, plan, kept, captured_at);
}

/// The window key a saved window stood for: the book keeps its length and label only.
/// `all_models` is every label the host has saved the whole-week window under.
fn window_key(window: &Window, all_models: &[&str]) -> String {
    let slug = || window.label.to_lowercase().replace(' ', "_");
    match window.seconds {
        Some(book::SESSION_SECONDS) => "session".to_string(),
        Some(book::WEEK_SECONDS) if all_models.contains(&window.label.as_str()) => {
            "weekly_all".to_string()
        }
        Some(book::WEEK_SECONDS) => format!("weekly_{}", slug()),
        _ => slug(),
    }
}

/// The account's saved reading at `now`, windows past their reset marked unknown. `None` when the
/// book has no window still in force.
pub fn last_saved_reading(id: &str, all_models: &[&str], now: u64) -> Option<SavedReading> {
    let saved = book::last_reading(id)?;
    let windows: Vec<LimitWindow> = saved
        .windows
        .iter()
        .map(|window| LimitWindow {
            unknown: false,
            length: window.seconds,
            key: window_key(window, all_models),
            group: None,
            label: window.label.clone(),
            fraction: window.used.clamp(0.0, 1.0) as f32,
            resets_at: Some(window.resets_at),
        })
        .collect();
    let windows = unknown_past_reset(windows, now);
    windows.iter().any(|w| !w.unknown).then_some(SavedReading {
        plan: saved.plan,
        windows,
        captured_at: saved.captured_at,
    })
}
