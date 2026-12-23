//! Quick Access fill (feature `quick-fill`): a global hotkey opens a native picker that fills the app in front.
//!
//! The order, the browser trust table, the page-origin decision, the engine methods and the reply reading are
//! `rightkit_automation::desktop::quick_fill`'s. This module joins that flow to the shell: it registers the chord,
//! runs each fill on a worker thread, calls the shell's engine, verifies the browser's signature, shows the menu and
//! the one-line refusal, reveals the main window and unregisters at exit. The app gives the chord, the item cap and
//! every word ([`QuickFillConfig`]). Windows only; elsewhere the plugin does nothing.
//!
//! Add [`plugin`] after the shell plugin, so a second launch has already handed over before a hotkey is registered.

use tauri::plugin::{Builder as PluginBuilder, TauriPlugin};
use tauri::Wry;

/// What the app decides about quick fill.
#[derive(Debug, Clone, Copy)]
pub struct QuickFillConfig {
    /// The global chord, as `rightkit_hotkeys::parse_chord` reads it.
    pub chord: &'static str,
    /// Logins listed at most; the rest are reached through the app.
    pub max_items: usize,
    pub words: QuickFillWords,
}

/// The words of the menu and of every notice. The app writes all of them.
#[derive(Debug, Clone, Copy)]
pub struct QuickFillWords {
    /// Menu: the line shown while the vault is locked.
    pub locked: &'static str,
    /// Menu: the entry that opens the app.
    pub open: &'static str,
    /// Menu: a page with no saved login, from the page's host.
    pub no_login: fn(&str) -> String,
    /// Menu: the count of logins past the cap.
    pub more: fn(usize) -> String,
    /// Menu: a login's line, from its title and username.
    pub login: fn(Option<&str>, Option<&str>) -> String,
    pub untrusted_browser: &'static str,
    pub not_web_page: &'static str,
    pub engine_not_ready: &'static str,
    pub lookup_failed: &'static str,
    pub locked_notice: &'static str,
    pub no_username: &'static str,
    pub reveal_failed: &'static str,
    pub password_unusable: &'static str,
    /// The app in front is the app itself.
    pub own_process: &'static str,
    /// The app in front runs elevated.
    pub elevated_target: &'static str,
}

/// The quick fill plugin. A hotkey that cannot register (another program owns it) is reported on stderr and the app
/// runs without it.
pub fn plugin(config: QuickFillConfig) -> TauriPlugin<Wry> {
    PluginBuilder::<Wry>::new("rightkit-quick-fill")
        .setup(move |app, _api| {
            if let Err(error) = imp::install(app, config) {
                eprintln!("rightkit-tauri-shell: quick fill is unavailable: {error}");
            }
            Ok(())
        })
        .build()
}

/// Gives the hotkey back. The shell calls it at exit before it stops the engine, so no press asks an engine that is gone.
pub(crate) fn release(app: &tauri::AppHandle<Wry>) {
    imp::shutdown(app);
}

#[cfg(not(windows))]
mod imp {
    use tauri::{AppHandle, Wry};

    pub(super) fn install(
        _app: &AppHandle<Wry>,
        _config: super::QuickFillConfig,
    ) -> Result<(), String> {
        Ok(())
    }

    pub(super) fn shutdown(_app: &AppHandle<Wry>) {}
}

#[cfg(windows)]
mod imp {
    use std::path::Path;
    use std::sync::Mutex;

    use rightkit_automation::desktop::quick_fill::{
        self, End, Failure, Menu, MenuWords, Notice, Offer, Pick, QuickFillPorts,
    };
    use rightkit_automation::desktop::verified_fill::{
        capture_foreground, pick_native, FillRefusal, PickerEntry,
    };
    use rightkit_hotkeys::parse_chord;
    use rightkit_hotkeys::windows::GlobalHotkeys;
    use serde_json::Value;
    use tauri::{AppHandle, Manager, Wry};

    use super::{QuickFillConfig, QuickFillWords};
    use crate::ShellState;

    /// Keeps the hotkey registration alive for the life of the app.
    struct Hotkey(Mutex<Option<GlobalHotkeys>>);

    /// The shell's side of the fill: the engine, the menu, the notices.
    struct Desk<'a> {
        app: &'a AppHandle<Wry>,
        words: QuickFillWords,
    }

    /// Start the focus observer and register the hotkey. The hotkey callback only hands off to a worker thread:
    /// the picker is a modal loop and the engine call can take a moment.
    pub(super) fn install(app: &AppHandle<Wry>, config: QuickFillConfig) -> Result<(), String> {
        rightkit_automation::desktop::start_focus_observer();
        let chord = parse_chord(config.chord).map_err(|e| format!("quick fill chord: {e:?}"))?;
        let handle = app.clone();
        let hotkeys = GlobalHotkeys::new(move |_id| {
            let app = handle.clone();
            let spawned = std::thread::Builder::new()
                .name("rightkit-quick-fill".into())
                .spawn(move || run_fill(&app, config));
            if let Err(error) = spawned {
                eprintln!("rightkit-tauri-shell: quick fill could not start a worker: {error}");
            }
        })?;
        hotkeys.register(&chord).map_err(|e| e.to_string())?;
        app.manage(Hotkey(Mutex::new(Some(hotkeys))));
        Ok(())
    }

    /// Unregister the hotkey (app exit).
    pub(super) fn shutdown(app: &AppHandle<Wry>) {
        if let Some(hotkey) = app.try_state::<Hotkey>() {
            if let Ok(mut held) = hotkey.0.lock() {
                held.take();
            }
        }
    }

    fn run_fill(app: &AppHandle<Wry>, config: QuickFillConfig) {
        // RightKit runs one fill at a time and pins the target before any window of ours exists.
        let mut desk = Desk {
            app,
            words: config.words,
        };
        if quick_fill::fill(&mut desk, capture_foreground, config.max_items) == End::OpenRequested {
            crate::windows::reveal(app, None);
        }
    }

    impl Desk<'_> {
        /// The shell's engine, by method name. `Err(None)`: there is none; else the engine's error code.
        fn call(&self, method: &str, params: Value) -> Result<Value, Option<String>> {
            let engine = self
                .app
                .try_state::<ShellState>()
                .and_then(|state| state.engine.clone())
                .ok_or(None)?;
            engine
                .call(self.app, method, params)
                .map_err(|error| Some(error.code))
        }
    }

    impl QuickFillPorts for Desk<'_> {
        fn signed_by(&self, image: &Path, signer: &str) -> bool {
            rightkit_daemon::verify_authenticode(image, Some(signer)).is_ok()
        }

        fn matches(&mut self, origin: &str) -> Result<Value, Failure> {
            quick_fill::engine_matches(&|method, params| self.call(method, params), origin)
        }

        fn pick(&mut self, offer: &Offer<'_>) -> Pick {
            let menu = Menu::of(
                offer,
                &MenuWords {
                    locked: self.words.locked,
                    open: self.words.open,
                    no_login: self.words.no_login,
                    more: self.words.more,
                    login: self.words.login,
                },
            );
            menu.choice(pick_native(&menu.entries))
        }

        fn reveal(&mut self, id: &str) -> Result<Value, Failure> {
            quick_fill::engine_reveal(&|method, params| self.call(method, params), id)
        }

        fn notify(&mut self, notice: Notice) {
            show_notice(notice_text(&self.words, &notice));
        }
    }

    /// A one-line, unselectable menu: the way a refusal is told without a window that could take typing.
    fn show_notice(message: String) {
        let _chosen = pick_native(&[PickerEntry {
            label: message,
            enabled: false,
        }]);
    }

    fn notice_text(words: &QuickFillWords, notice: &Notice) -> String {
        let text = match notice {
            Notice::UntrustedBrowser => words.untrusted_browser,
            Notice::NotWebPage => words.not_web_page,
            Notice::EngineNotReady => words.engine_not_ready,
            Notice::LookupFailed => words.lookup_failed,
            Notice::Locked => words.locked_notice,
            Notice::NoUsername => words.no_username,
            Notice::RevealFailed => words.reveal_failed,
            Notice::PasswordUnusable => words.password_unusable,
            Notice::Refused(FillRefusal::OwnProcess) => words.own_process,
            Notice::Refused(FillRefusal::ElevatedTarget) => words.elevated_target,
            Notice::Refused(refusal) => return refusal.to_string(),
        };
        text.to_string()
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        #[test]
        fn each_refusal_is_told_in_the_apps_words_or_the_refusals_own() {
            let words = QuickFillWords {
                locked: "a",
                open: "b",
                no_login: |host| host.to_string(),
                more: |count| count.to_string(),
                login: |_, _| String::new(),
                untrusted_browser: "c",
                not_web_page: "d",
                engine_not_ready: "e",
                lookup_failed: "f",
                locked_notice: "g",
                no_username: "h",
                reveal_failed: "i",
                password_unusable: "j",
                own_process: "k",
                elevated_target: "l",
            };
            for (notice, text) in [
                (Notice::UntrustedBrowser, "c"),
                (Notice::Locked, "g"),
                (Notice::Refused(FillRefusal::OwnProcess), "k"),
                (Notice::Refused(FillRefusal::ElevatedTarget), "l"),
            ] {
                assert_eq!(notice_text(&words, &notice), text);
            }
            assert_eq!(
                notice_text(&words, &Notice::Refused(FillRefusal::NotATextField)),
                FillRefusal::NotATextField.to_string()
            );
        }
    }
}
