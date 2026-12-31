//! The `rightkit-tauri-shell` plugin as the mail shell installs it.
//!
//! Every option is set explicitly. The plugin owns the tray, the macOS menu bar, close-to-tray,
//! the quit gate (the renderer drains before the app exits), window reveal, the hardened webview
//! (DevTools denial, navigation policy) and the webview idle machine (suspend a hidden or
//! minimised WebView2 after 30 s, resume on show). Single-instance arbitration stays before the DB
//! opens ([`super::run`]). Notifications, autostart, the renderer log commands and renderer crash
//! capture are the shell's own commands and host services. The frameless module keeps the macOS
//! traffic-light inset, which `window` sets through the shell's `TrafficLights`.
use std::time::Duration;

use rightkit_mail_engine::{write_perf_diag, write_startup_diag};
use rightkit_tauri_shell::idle::{ControllerHide, IdleEvents, IdleOptions};
use rightkit_tauri_shell::watchdog::WatchdogConfig;
use rightkit_tauri_shell::{
    CloseBehavior, DevToolsPolicy, Hardening, HardeningScript, MenuSpec, Module, NavPolicy, Shell,
    ShellPlugin,
};
use tauri::plugin::TauriPlugin;
use tauri::Wry;

use super::ShellConfig;

/// The macOS menu bar. Windows and Linux draw their own titlebar and install no menu.
pub struct MenuConfig {
    pub spec: fn() -> MenuSpec,
    /// Items that open something in the window: a click reveals it, and the renderer receives the
    /// same click as `rightkit-shell://menu`.
    pub reveal_ids: &'static [&'static str],
    /// The item that prints the app window.
    pub print_id: &'static str,
}

/// Tray / minimize -> suspend delay (locked 2026-07-06: 30 s, not 15 s).
const SUSPEND_AFTER: Duration = Duration::from_secs(30);

/// Idle machine options. Hide triggers: the window hidden to the tray (the shell's close-to-tray
/// reports it) and a minimise (the shell watches the main window's resize and focus
/// events). The WebView2 controller is hidden at once on a minimise; the tray path passes
/// `controller_already_hidden` because the OS hid the window first. Events are limited to hosts
/// that really suspend, so macOS emits nothing.
fn idle_options() -> IdleOptions {
    IdleOptions::default()
        .suspend_after(SUSPEND_AFTER)
        .start_on_minimize(true)
        .controller_hide(ControllerHide::Immediate)
        .events(IdleEvents::NativeSuspendOnly)
}

/// No webview is inspectable in any build, debug included (RightKit D2).
const DEVTOOLS_POLICY: DevToolsPolicy = DevToolsPolicy::Denied;

/// Webview hardening. The shell's reload-key script stays off in every build (`block_reload`
/// false), so `harden.js` never cancels Ctrl/Cmd+P (print), Ctrl/Cmd+U (underline in the compose
/// editor), F5 or Ctrl/Cmd+R; the native per-key handler likewise passes Ctrl+P and Ctrl+F. History
/// keys are blocked except on macOS, where Option+arrow is word movement in text fields and the
/// app has no history to go back to. The context menu is left to the renderer (it suppresses it,
/// and the email reader keeps its native copy menu), external links are left to it too
/// (`open_external`, plus plain `target="_blank"` links), and zoom is left alone (`block_zoom`
/// false, so Ctrl +/-/0 reach the webview).
fn hardening() -> Hardening {
    Hardening {
        block_context_menu: false,
        allow_editable_menu: true,
        block_reload: false,
        block_print: false,
        block_view_source: true,
        block_zoom: false,
        block_history_nav: !cfg!(target_os = "macos"),
        block_drop_navigation: true,
        intercept_external_links: false,
        // Stays off: the shell's per-key rules above already decide each browser key.
        disable_browser_accelerators: false,
    }
}

pub(super) fn plugin(config: &'static ShellConfig) -> TauriPlugin<Wry> {
    let builder = Shell::builder(config.instance_id)
        .app_name(config.app_name)
        .main_label(config.main_label)
        .devtools_policy(DEVTOOLS_POLICY)
        .hardening(hardening())
        .hardening_script(HardeningScript::AllFrames)
        .nav_policy(NavPolicy::default())
        // The mail shell arbitrates before the DB opens; a second claim here would find the
        // first and exit.
        .single_instance(false)
        // Closing the window hides it to the tray; Quit (tray, or the last window going away)
        // asks the renderer to drain undo-send timers first and waits for `finish_quit`, which
        // drains the outbox in the core and stops it.
        // On macOS the Dock icon goes with the window; the menu bar icon stays.
        .close_behavior(CloseBehavior::HideToBackground)
        .quit_drain(true)
        .tray((config.tray)())
        .repair_cache(false)
        // A window that stops answering leaves one line in the diagnostics log per freeze.
        .watchdog(Some(WatchdogConfig {
            emit_event: false,
            ..WatchdogConfig::default()
        }))
        .on_stall(|stall| {
            write_perf_diag(&format!(
                "RTM warn ui_stall ms={} threshold={}",
                stall.stalled_ms, stall.threshold_ms
            ));
        })
        .webview_idle_options(idle_options())
        .webview_idle_on_error(|failure| {
            write_startup_diag(&format!(
                "webview {:?} failed on {}: {}",
                failure.phase, failure.window, failure.error
            ));
        })
        .webview_idle_on_transition(|transition| {
            write_startup_diag(&format!(
                "webview {:?} ({} ms)",
                transition.kind,
                transition.elapsed.as_millis()
            ));
        });
    #[cfg(target_os = "macos")]
    let builder = builder
        .menu((config.menu.spec)())
        .on_menu(move |app, id| on_menu(config, app, id));
    // While outside changes are held, the shell's own link routes open nothing.
    let builder = super::services::hold_external_links(builder);
    ShellPlugin::builder()
        .shell(builder.build())
        .without(Module::WindowState)
        .without(Module::Watchdog)
        .without(Module::Presence)
        .build()
}

#[cfg(target_os = "macos")]
fn on_menu(config: &ShellConfig, app: &tauri::AppHandle, id: &str) {
    use tauri::Manager;
    if config.menu.reveal_ids.contains(&id) {
        rightkit_tauri_shell::windows::reveal(app, None);
    }
    if id != config.menu.print_id {
        return;
    }
    // WKWebView has no print key of its own; WebView2 handles Ctrl+P itself.
    let Some(window) = app.get_webview_window(config.main_label) else {
        return;
    };
    if let Err(error) = window.print() {
        write_startup_diag(&format!("print failed: {error}"));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hidden_idle_suspend_timer_matches_tray_resident_policy() {
        // Locked 2026-07-06: tray / minimize -> suspend is 30s, not 15s.
        assert_eq!(SUSPEND_AFTER, Duration::from_secs(30));
        let options = idle_options();
        assert_eq!(options.suspend_after, SUSPEND_AFTER);
        assert!(options.start_on_minimize, "minimise must start the timer");
        assert_eq!(options.controller_hide, ControllerHide::Immediate);
        assert_eq!(options.events, IdleEvents::NativeSuspendOnly);
    }

    #[test]
    fn devtools_are_denied_and_hardening_matches_policy() {
        let h = hardening();
        assert_eq!(DEVTOOLS_POLICY, DevToolsPolicy::Denied);
        assert!(
            !h.block_reload,
            "the reload script would cancel Ctrl+P print and underline in compose"
        );
        assert!(!h.block_zoom, "the mail app keeps Ctrl +/-/0 zoom");
        assert_eq!(h.block_history_nav, !cfg!(target_os = "macos"));
        assert!(
            !h.intercept_external_links,
            "the renderer owns external links"
        );
        assert!(!h.block_context_menu, "the renderer owns the context menu");
    }
}
