//! The bridge between the engine's events (`RuntimeEvent`) and the window (`app.emit`), and the
//! shell's half of the health snapshot. Every event is forwarded as it arrives, in order; nothing
//! is held back, merged or replayed. The bridge never owns runtime truth.

use rightkit_mail_engine::events::{wire_message, EventSink, RuntimeEvent};
use rightkit_mail_engine::health::{SubsystemStatus, WebviewHealth};
use tauri::{AppHandle, Emitter, Manager};

use crate::MailTauriConfig;

/// Owns the `AppHandle` so it can call `emit` from the sink.
pub(crate) struct ShellEventBridge {
    app: AppHandle,
    config: MailTauriConfig,
}

impl ShellEventBridge {
    pub(crate) fn new(app: AppHandle, config: MailTauriConfig) -> Self {
        Self { app, config }
    }
}

impl EventSink for ShellEventBridge {
    fn emit(&self, event: RuntimeEvent) {
        if let RuntimeEvent::ApprovalCreated { approval_id } = &event {
            // The user must see the card even with the window hidden
            // and the renderer suspended: emit, show, notify at once.
            crate::approval::announce(&self.app, &self.config, approval_id);
            return;
        }
        match &event {
            RuntimeEvent::NewMail {
                account_id,
                count,
                from,
                subject,
            } => crate::new_mail::announce(account_id, *count, from, subject),
            RuntimeEvent::SnoozeDue {
                account_id,
                subject,
            } => crate::new_mail::announce_snooze(account_id, subject),
            // A replaced engine starts as unfocused: say it again while the window has focus.
            RuntimeEvent::SyncCompleted { .. } => crate::focus::resend(&self.app),
            _ => {}
        }
        let (name, payload) = wire_message(&event);
        // Best effort: the UI reads the store again on its next refresh.
        if let Err(e) = self.app.emit(name, payload) {
            rightkit_mail_engine::write_perf_diag(&format!(
                "event_emit_failed name={name} reason={e}"
            ));
        }
    }
}

/// Helper used by the `runtime_health` command. The shell knows whether the
/// WebView is hidden/suspended at any moment; the command reads those bits
/// from the rightkit-tauri-shell idle machine (`rightkit_tauri_shell::idle::status`).
pub(crate) fn read_shell_webview(app: &AppHandle) -> WebviewHealth {
    // The idle machine lives in the shell plugin's state; before the plugin is set up there is
    // nothing hidden or suspended to report.
    if app
        .try_state::<rightkit_tauri_shell::ShellState>()
        .is_some()
    {
        let status = rightkit_tauri_shell::idle::status(app);
        webview_health(status.hidden, status.suspended, status.suspends)
    } else {
        webview_health(false, false, 0)
    }
}

/// A suspended WebView is idle; otherwise it is running.
fn webview_health(hidden: bool, suspended: bool, suspends: u32) -> WebviewHealth {
    WebviewHealth {
        status: if suspended {
            SubsystemStatus::Idle
        } else {
            SubsystemStatus::Running
        },
        reason: None,
        hidden,
        suspended,
        hide_show_cycles: u64::from(suspends),
    }
}
