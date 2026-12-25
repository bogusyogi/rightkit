//! Push-to-talk commands over [`rightkit_speech_client::dictation`] (feature `dictation`). The app
//! calls [`install`] once with its names, registers the five `voice_*` commands and allowlists them.

use std::sync::Arc;

use rightkit_logs::Level;
use rightkit_speech_client::dictation::{
    settings, Availability, Dictation, VoiceEvent, VoiceEvents, VoiceFailure,
};
use tauri::{AppHandle, Emitter, Manager, State, Webview, Wry};

use crate::logs_commands;

/// The event that reports each phase of a stop to the window that asked for it.
pub const PHASE_EVENT: &str = "voice-dictation-phase";

/// What only the app knows about its dictation.
#[derive(Debug, Clone, Copy)]
pub struct DictationSpec {
    /// The folder recordings are kept in until they are read.
    pub recording_folder: &'static str,
    /// The name of the capture threads.
    pub capture_thread: &'static str,
    /// What the ids of speech requests start with.
    pub request_prefix: &'static str,
    /// What `voice_availability` answers when the speech host is not installed.
    pub needs_host: &'static str,
    /// Whether the window `label` may call `command`.
    pub allowed: fn(&str, &str) -> bool,
}

/// The managed state [`install`] adds.
pub struct DictationHost {
    dictation: Option<Arc<Dictation>>,
    needs_host: &'static str,
    allowed: fn(&str, &str) -> bool,
}

impl DictationHost {
    fn authorize(&self, label: &str, command: &str) -> Result<(), VoiceFailure> {
        if (self.allowed)(label, command) {
            Ok(())
        } else {
            Err(VoiceFailure::refused_caller())
        }
    }

    fn held(&self) -> Result<Arc<Dictation>, VoiceFailure> {
        Dictation::held(self.dictation.as_ref())
    }
}

fn availability_name(availability: Availability, needs_host: &'static str) -> &'static str {
    match availability {
        Availability::Hidden => "hidden",
        Availability::NeedsHost => needs_host,
        Availability::Ready => "ready",
    }
}

fn level_of(event: &VoiceEvent) -> Level {
    if event.is_failure() {
        Level::Warn
    } else {
        Level::Info
    }
}

struct LogSink(AppHandle<Wry>);

impl VoiceEvents for LogSink {
    fn emit(&self, event: &VoiceEvent) {
        logs_commands::record_fields(&self.0, level_of(event), event.name(), event.fields());
    }
}

/// Build this computer's dictation, clear old recordings off the main thread and manage it.
pub fn install(app: &AppHandle<Wry>, spec: DictationSpec) {
    let dictation = Dictation::system(
        spec.recording_folder,
        spec.capture_thread,
        spec.request_prefix,
        Arc::new(LogSink(app.clone())),
    );
    if let Some(dictation) = dictation.clone() {
        tauri::async_runtime::spawn_blocking(move || {
            dictation.sweep_at_launch();
        });
    }
    app.manage(DictationHost {
        dictation,
        needs_host: spec.needs_host,
        allowed: spec.allowed,
    });
}

#[tauri::command]
pub fn voice_availability(
    webview: Webview<Wry>,
    host: State<'_, DictationHost>,
) -> Result<&'static str, VoiceFailure> {
    host.authorize(webview.label(), "voice_availability")?;
    Ok(availability_name(
        Dictation::availability_of(host.dictation.as_deref()),
        host.needs_host,
    ))
}

#[tauri::command]
pub async fn voice_dictation_start(
    webview: Webview<Wry>,
    host: State<'_, DictationHost>,
) -> Result<(), VoiceFailure> {
    host.authorize(webview.label(), "voice_dictation_start")?;
    let dictation = host.held()?;
    VoiceFailure::joined_start(
        tauri::async_runtime::spawn_blocking(move || dictation.start()).await,
    )
}

#[tauri::command]
pub async fn voice_dictation_stop(
    webview: Webview<Wry>,
    app: AppHandle<Wry>,
    host: State<'_, DictationHost>,
) -> Result<String, VoiceFailure> {
    host.authorize(webview.label(), "voice_dictation_stop")?;
    let dictation = host.held()?;
    let label = webview.label().to_string();
    let stopped = tauri::async_runtime::spawn_blocking(move || {
        dictation.stop(move |phase| {
            if let Err(error) = app.emit_to(label.as_str(), PHASE_EVENT, phase) {
                eprintln!("[voice] emit_to failed and was ignored: {error:?}");
            }
        })
    })
    .await;
    VoiceFailure::joined_stop(stopped)
}

#[tauri::command]
pub fn voice_dictation_cancel(
    webview: Webview<Wry>,
    host: State<'_, DictationHost>,
) -> Result<(), VoiceFailure> {
    host.authorize(webview.label(), "voice_dictation_cancel")?;
    host.held()?.cancel();
    Ok(())
}

#[tauri::command]
pub fn voice_open_mic_settings(
    webview: Webview<Wry>,
    host: State<'_, DictationHost>,
) -> Result<(), VoiceFailure> {
    host.authorize(webview.label(), "voice_open_mic_settings")?;
    settings::open_mic_privacy(crate::os_settings::launch_settings_command)
}

#[cfg(test)]
mod tests {
    use super::*;
    use rightkit_speech_client::dictation::VoiceCode;

    #[test]
    fn only_a_failure_is_logged_as_a_warning() {
        assert_eq!(level_of(&VoiceEvent::SessionStart), Level::Info);
        assert_eq!(
            level_of(&VoiceEvent::Failed {
                code: VoiceCode::MicBusy
            }),
            Level::Warn
        );
    }

    #[test]
    fn a_missing_speech_host_is_named_as_the_app_names_it() {
        for (availability, name) in [
            (Availability::Hidden, "hidden"),
            (Availability::NeedsHost, "needs_it"),
            (Availability::Ready, "ready"),
        ] {
            assert_eq!(availability_name(availability, "needs_it"), name);
        }
    }

    #[test]
    fn a_window_that_may_not_call_is_refused() {
        let host = DictationHost {
            dictation: None,
            needs_host: "needs_it",
            allowed: |label, _| label == "main",
        };
        assert_eq!(host.authorize("main", "voice_availability"), Ok(()));
        assert_eq!(
            host.authorize("other", "voice_availability"),
            Err(VoiceFailure::refused_caller())
        );
        assert!(host.held().is_err());
    }
}
