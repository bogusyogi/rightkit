//! [`StandardHost`]: a [`DictationHost`] whose methods join RightKit calls. The application gives
//! its delivery and streaming hosts, its stores and the few functions that read or name its own
//! objects; it has no method bodies to write.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};

use rightkit_dictation_command_host::paste_delivery::{self, DeliveryHost, RealDeliveryBackend};
use rightkit_dictation_command_host::streaming::{self, StreamingHost};
use rightkit_dictation_core::engine::LastPasteCase;
use rightkit_dictation_core::pill::PillEvent;
use rightkit_dictation_core::settings::SettingsBlob;
use rightkit_dictation_core::state::AppState;
use rightkit_text_polish::vocab_learn::Suggestion;
use rightkit_text_polish::vocabulary::VocabularyEntry;
use rightkit_text_polish::vocabulary_store::PersistedVocabulary;
use rightkit_transcript_library::delivery::{DeliveryBackend, DeliveryRecord, TargetSnapshot};
use rightkit_transcript_library::export::ExportLabels;
use rightkit_transcript_library::file_store::{AtomicWrite, FileHistoryStore};
use rightkit_transcript_library::history::{HistoryRetention, HistoryStore};

use crate::host::{
    DictationHost, FinalDelivery, FinalOutcome, HostPin, SidecarRestartTiming, StreamingFinal,
    WakeLabProfile,
};
#[cfg(target_os = "macos")]
use crate::host::{HotkeyAction, HotkeyFnAction};
use crate::model_host::ModelHost;
use crate::pill_looks::{self, PillLabels};
use crate::shell::PillCue;
use crate::{final_delivery, hotkey_gates, start_destination};

/// History settings and stores.
#[derive(Clone, Copy)]
pub struct HostHistoryStores {
    pub retention: fn() -> HistoryRetention,
    pub set_retention: fn(HistoryRetention) -> Result<(), String>,
    pub export_labels: fn() -> ExportLabels,
    pub recovery_diagnostics: fn() -> String,
    /// The JSON history file.
    pub json_path: fn() -> PathBuf,
    pub open_encrypted: fn() -> Result<Box<dyn HistoryStore>, String>,
}

/// Takes the process name and window title of a delivered destination.
pub type DeliveryTip = fn(Option<&str>, Option<&str>);

/// The application's pill.
#[derive(Clone, Copy)]
pub struct HostPill {
    pub labels: &'static PillLabels,
    pub show: fn(PillEvent),
    /// Native overlay windows delivery must not treat as the destination.
    pub overlay_handles: Option<fn() -> Vec<isize>>,
    /// Told the process name and window title of a delivered destination, for a tip.
    pub delivery_tip: Option<DeliveryTip>,
}

/// Told a delivered destination: its process name and its window title.
pub type DeliveryTip = fn(Option<&str>, Option<&str>);

/// Cross-device sync of history, on the platforms that have it.
#[derive(Clone, Copy)]
pub struct HostSync {
    pub notify_local_change: fn(),
    pub enqueue_deleted_ids: fn(&[String]) -> Result<(), String>,
    pub notify_runtime_idle: fn(),
}

/// The macOS input taps and permission reads.
#[cfg(target_os = "macos")]
#[derive(Clone, Copy)]
pub struct HostMacInput {
    pub accessibility_trusted: fn() -> bool,
    pub focus_coverage_start_begin: fn(),
    pub focus_coverage_start_finish: fn(Option<&AppState>),
    pub fn_hotkey: &'static rightkit_hotkeys::macos::holders::FnHotkeyHolder,
    pub middle_mouse: &'static rightkit_hotkeys::macos::holders::MiddleMouseHolder,
    pub push_to_talk: fn() -> bool,
    pub push_to_talk_key: fn() -> String,
    pub middle_mouse_recording: fn() -> bool,
}

/// The standard [`DictationHost`]. Every field is required: there is no default value.
#[derive(Clone, Copy)]
pub struct StandardHost {
    pub settings_snapshot: fn() -> SettingsBlob,
    /// The gate that opens the product surfaces and hotkeys.
    pub onboarding_complete: fn() -> bool,
    /// Onboarding itself is finished; until then the Hub consumes the recording level.
    pub onboarding_done: fn() -> bool,
    pub onboarding_test_active: &'static AtomicBool,
    pub launch_finished: fn() -> bool,
    pub engine_is_pro: fn() -> bool,
    pub effective_asr_backend: fn(&str, bool) -> String,
    pub history: HostHistoryStores,
    pub vocabulary: &'static PersistedVocabulary,
    pub delivery: &'static DeliveryHost,
    pub streaming: &'static StreamingHost,
    pub sync: Option<HostSync>,
    pub pill: HostPill,
    pub require_voice_controls: fn() -> Result<(), String>,
    pub models: &'static ModelHost,
    pub selected_model_missing: fn() -> bool,
    pub sidecar_restart_timing: SidecarRestartTiming,
    pub wake_lab_profile: WakeLabProfile,
    pub wake_lab_marker_path: fn() -> PathBuf,
    pub wake_lab_config_path: fn() -> PathBuf,
    pub replace_file_atomically: AtomicWrite,
    #[cfg(target_os = "windows")]
    pub set_recording_active: fn(bool),
    #[cfg(target_os = "macos")]
    pub mac: HostMacInput,
}

impl DictationHost for StandardHost {
    fn settings_snapshot(&self) -> SettingsBlob {
        (self.settings_snapshot)()
    }

    fn onboarding_complete(&self) -> bool {
        (self.onboarding_complete)()
    }

    fn engine_is_pro(&self) -> bool {
        (self.engine_is_pro)()
    }

    fn effective_asr_backend(&self, stored: &str, is_pro: bool) -> String {
        (self.effective_asr_backend)(stored, is_pro)
    }

    fn history_retention(&self) -> HistoryRetention {
        (self.history.retention)()
    }

    fn open_json_history(&self) -> Result<Box<dyn HistoryStore>, String> {
        FileHistoryStore::open((self.history.json_path)(), self.replace_file_atomically)
            .map(|store| Box::new(store) as Box<dyn HistoryStore>)
            .map_err(|err| err.to_string())
    }

    fn open_encrypted_history(&self) -> Result<Box<dyn HistoryStore>, String> {
        (self.history.open_encrypted)()
    }

    fn vocabulary_list(&self) -> Vec<VocabularyEntry> {
        self.vocabulary.list()
    }

    fn suggest_vocabulary(&self, candidates: Vec<Suggestion>) -> Result<(), String> {
        self.vocabulary.suggest_all(candidates)
    }

    fn delivery_backend(&self) -> Box<dyn DeliveryBackend> {
        Box::new(RealDeliveryBackend::new(self.delivery))
    }

    fn deliver_empty(&self) -> Result<DeliveryRecord, String> {
        final_delivery::deliver_empty(self.delivery)
    }

    fn deliver_final(&self, request: FinalDelivery<'_>) -> Result<FinalOutcome, String> {
        final_delivery::deliver_final_for_host(self.delivery, request)
    }

    fn transform_last_paste(
        &self,
        transcript: &str,
        transform: LastPasteCase,
    ) -> Result<String, String> {
        rightkit_dictation_command_host::command_dispatch::transform_last_paste(
            self.delivery,
            transcript,
            transform,
        )
        .map(|outcome| outcome.detail)
        .map_err(|error| error.message)
    }

    fn resolve_start_target(&self, target: &TargetSnapshot) -> Option<TargetSnapshot> {
        start_destination::resolve_start_target(target)
    }

    fn supports_start_capture(&self) -> bool {
        cfg!(any(target_os = "macos", target_os = "windows"))
    }

    #[cfg(any(target_os = "macos", target_os = "windows"))]
    fn capture_start_destination_late(
        &self,
        frozen: Option<TargetSnapshot>,
    ) -> (
        TargetSnapshot,
        Option<HostPin>,
        rightkit_dictation_core::engine::RecordingContext,
        Option<u64>,
    ) {
        start_destination::capture_start_destination_late_for_host(self.delivery, frozen)
    }

    fn capture_stop_destination(&self) -> (TargetSnapshot, Option<HostPin>) {
        start_destination::capture_stop_destination_for_host(self.delivery)
    }

    fn release_pending_accessibility_observation(&self) {
        final_delivery::release_pending_accessibility_observation();
    }

    fn notify_local_change(&self) {
        if let Some(sync) = &self.sync {
            (sync.notify_local_change)();
        }
    }

    fn enqueue_deleted_ids(&self, ids: &[String]) -> Result<(), String> {
        match &self.sync {
            Some(sync) => (sync.enqueue_deleted_ids)(ids),
            None => Ok(()),
        }
    }

    fn media_begin_for_session(&self, session_id: &str) {
        rightkit_media_control::begin_for_session(session_id);
    }

    fn media_restore_for_session(&self, session_id: &str, reason: &str) {
        rightkit_media_control::restore_for_session(session_id, reason);
    }

    fn media_restore_any(&self, reason: &str) {
        rightkit_media_control::restore_any(reason);
    }

    fn streaming_take_for_final(&self, session_id: &str, transcript: &str) -> StreamingFinal {
        crate::engine_cache::streaming_final_from(streaming::take_for_final(
            self.streaming,
            session_id,
            transcript,
        ))
    }

    fn streaming_on_committed(&self, session_id: &str, text: &str) {
        streaming::on_committed(self.streaming, session_id, text);
    }

    fn streaming_press_enter(&self) -> bool {
        streaming::press_enter(self.streaming)
    }

    fn streaming_erase_on_cancel(&self, session_id: &str) {
        streaming::erase_on_cancel(self.streaming, session_id);
    }

    fn launch_finished(&self) -> bool {
        (self.launch_finished)()
    }

    fn onboarding_dictation_test_active(&self) -> bool {
        self.onboarding_test_active.load(Ordering::SeqCst)
    }

    fn onboarding_dictation_hotkeys_enabled(&self) -> bool {
        hotkey_gates::dictation_hotkeys_enabled(
            (self.onboarding_complete)(),
            self.onboarding_test_active.load(Ordering::SeqCst),
            (self.launch_finished)(),
        )
    }

    fn onboarding_shortcut_test_hotkeys_enabled(&self) -> bool {
        hotkey_gates::shortcut_test_hotkeys_enabled(
            self.onboarding_test_active.load(Ordering::SeqCst),
        )
    }

    fn recording_level_meter_active(&self) -> bool {
        !(self.onboarding_done)()
    }

    fn show_pill_cue(&self, cue: PillCue) {
        (self.pill.show)(pill_looks::event_for_cue(cue, self.pill.labels));
    }

    fn show_pill_for_state(&self, state: &AppState) {
        (self.pill.show)(pill_looks::event_for_state(state, self.pill.labels));
    }

    fn note_delivery_recorded(&self, target: Option<&TargetSnapshot>) {
        if let Some(tip) = self.pill.delivery_tip {
            tip(
                target.and_then(|t| t.process_name.as_deref()),
                target.and_then(|t| t.window_title.as_deref()),
            );
        }
    }

    fn notify_runtime_idle(&self) {
        if let Some(sync) = &self.sync {
            (sync.notify_runtime_idle)();
        }
    }

    #[cfg(feature = "tauri")]
    fn spawn_blocking(&self, job: Box<dyn FnOnce() + Send + 'static>) {
        tauri::async_runtime::spawn_blocking(job);
    }

    fn pill_overlay_handles(&self) -> Vec<isize> {
        self.pill
            .overlay_handles
            .map(|handles| handles())
            .unwrap_or_default()
    }

    fn observe_start_target(&self) -> TargetSnapshot {
        start_destination::observe_start_target(self.delivery)
    }

    fn set_pill_clipboard_override(&self, text: Option<String>) -> Result<(), String> {
        rightkit_dictation_pill::clip_override::set(text)
    }

    fn copy_text_to_clipboard(&self, text: &str) -> Result<(), String> {
        paste_delivery::copy_text(text).map_err(|err| err.to_string())
    }

    fn require_voice_controls(&self) -> Result<(), String> {
        (self.require_voice_controls)()
    }

    fn ensure_shared_model_active(&self) -> Result<(), String> {
        self.models
            .ensure_active()
            .map_err(|error| error.to_string())
    }

    fn prepare_shared_model(&self) -> Result<(), String> {
        self.models.prepare_shared().map(|_| ())
    }

    fn parakeet_model_missing(&self) -> bool {
        (self.selected_model_missing)()
    }

    fn splash_note_progress(&self) {
        crate::splash::note_progress();
    }

    fn splash_note_failure(&self) {
        crate::splash::note_failure();
    }

    fn sidecar_restart_timing(&self) -> SidecarRestartTiming {
        self.sidecar_restart_timing
    }

    fn wake_lab_profile(&self) -> WakeLabProfile {
        self.wake_lab_profile
    }

    fn wake_lab_marker_path(&self) -> PathBuf {
        (self.wake_lab_marker_path)()
    }

    fn wake_lab_config_path(&self) -> PathBuf {
        (self.wake_lab_config_path)()
    }

    fn replace_file_atomically(&self, path: &Path, bytes: &[u8]) -> std::io::Result<()> {
        (self.replace_file_atomically)(path, bytes)
    }

    fn history_export_labels(&self) -> ExportLabels {
        (self.history.export_labels)()
    }

    fn set_history_retention(&self, retention: HistoryRetention) -> Result<(), String> {
        (self.history.set_retention)(retention)
    }

    fn history_recovery_diagnostics(&self) -> String {
        (self.history.recovery_diagnostics)()
    }

    #[cfg(target_os = "windows")]
    fn set_recording_active_hook(&self, active: bool) {
        (self.set_recording_active)(active);
    }

    #[cfg(target_os = "macos")]
    fn focus_coverage_start_begin(&self) {
        (self.mac.focus_coverage_start_begin)();
    }

    #[cfg(target_os = "macos")]
    fn focus_coverage_start_finish(&self, outcome: Option<&AppState>) {
        (self.mac.focus_coverage_start_finish)(outcome);
    }

    #[cfg(target_os = "macos")]
    fn accessibility_trusted(&self) -> bool {
        (self.mac.accessibility_trusted)()
    }

    #[cfg(target_os = "macos")]
    fn fn_hotkey_set_enabled(&self, enabled: bool) {
        self.mac.fn_hotkey.set_enabled(enabled);
    }

    #[cfg(target_os = "macos")]
    fn fn_hotkey_set_chord_callbacks(
        &self,
        toggle: HotkeyAction,
        stop_send: HotkeyAction,
        cancel: HotkeyAction,
        fn_change: HotkeyFnAction,
    ) {
        self.mac
            .fn_hotkey
            .set_chord_callbacks(toggle, stop_send, cancel, fn_change);
    }

    #[cfg(target_os = "macos")]
    fn fn_hotkey_set_ptt_callbacks(
        &self,
        start: HotkeyAction,
        stop: HotkeyAction,
        stop_send: HotkeyAction,
        cancel: HotkeyAction,
    ) {
        self.mac
            .fn_hotkey
            .set_ptt_callbacks(start, stop, stop_send, cancel);
    }

    #[cfg(target_os = "macos")]
    fn fn_hotkey_set_ptt_release_callback(
        &self,
        callback: Option<rightkit_hotkeys::macos::fn_hotkey::PttReleaseAction>,
    ) -> bool {
        self.mac.fn_hotkey.set_ptt_release_callback(callback);
        true
    }

    #[cfg(target_os = "macos")]
    fn fn_hotkey_apply_ptt_settings(&self) {
        self.mac
            .fn_hotkey
            .set_ptt_key(&(self.mac.push_to_talk_key)());
        self.mac
            .fn_hotkey
            .set_ptt_enabled((self.mac.push_to_talk)());
    }

    #[cfg(target_os = "macos")]
    fn fn_hotkey_start(&self) {
        self.mac.fn_hotkey.start();
    }

    #[cfg(target_os = "macos")]
    fn push_to_talk_enabled(&self) -> bool {
        (self.mac.push_to_talk)()
    }

    #[cfg(target_os = "macos")]
    fn middle_mouse_recording_enabled(&self) -> bool {
        (self.mac.middle_mouse_recording)()
    }

    #[cfg(target_os = "macos")]
    fn middle_mouse_set_toggle_callback(&self, callback: HotkeyAction) {
        self.mac.middle_mouse.set_toggle_callback(callback);
    }

    #[cfg(target_os = "macos")]
    fn middle_mouse_start(&self) {
        self.mac
            .middle_mouse
            .set_enabled((self.mac.middle_mouse_recording)());
        self.mac.middle_mouse.spawn();
    }

    fn assert_ui_dispatch_unlocked(&self) {
        rightkit_dictation_pill::dispatch_queue::assert_not_locked();
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Mutex;

    use rightkit_dictation_command_host::evidence_gate::{AppTargetPolicy, UnclassifiedPaste};
    use rightkit_dictation_command_host::paste_delivery::{DeliveryConfig, TerminalPaneSecurity};
    use rightkit_dictation_command_host::streaming::StreamingConfig;
    use rightkit_text_polish::vocabulary_store::VocabularyHost;

    use super::*;
    use crate::model_host::ModelPolicy;

    static SHOWN: Mutex<Vec<PillEvent>> = Mutex::new(Vec::new());
    static TEST_ACTIVE: AtomicBool = AtomicBool::new(false);

    static POLICY: AppTargetPolicy = match AppTargetPolicy::new(&[], &[], UnclassifiedPaste::Allow)
    {
        Ok(policy) => policy,
        Err(_) => panic!("empty application policy is invalid"),
    };

    static DELIVERY: DeliveryHost = DeliveryHost {
        config: DeliveryConfig {
            write_evidence_budget_ms: 800,
            write_modifier_settle_cap_ms: 400,
            paste_receipt_timeout_ms: 1_500,
            restore_quiet_cap_ms: 1_000,
            clipboard_restore_wait_ms: 1_500,
            enter_insertion_settle_ms: 400,
            enter_blind_settle_ms: 60,
            enter_settle_interval_ms: 10,
            paste_readback_timeout_ms: 650,
            readback_retry_interval_ms: 5,
            probe_extra_ms: 250,
            probe_max_events: 8,
            probe_ready_timeout_ms: 250,
            probe_max_lifetime_ms: 2_000,
            probe_poll_interval_ms: 10,
            secure_retry_deadline_ms: 240,
            secure_retry_interval_ms: 40,
            settle_max_retries: 3,
            settle_retry_interval_ms: 60,
            terminal_paste_readback_timeout_ms: 2_500,
            wezterm_dispatch_probe_ms: 400,
            terminal_no_baseline_receipt_grace_ms: 300,
            terminal_readback_poll_ms: 400,
            readback_poll_ms: 100,
            receipt_poll_ms: 5,
            enter_settle_poll_budget_ms: 50,
            late_receipt_wait_ms: 5_000,
            late_receipt_poll_ms: 50,
            uia_text_read_ms: 600,
            wezterm_validate_budget_ms: 600,
            start_capture_budget_ms: 1_500,
            start_proof_wait_ms: 400,
            start_proof_poll_ms: 10,
            start_continuity_wait_ms: 150,
            pin_retry_max_attempts: 4,
            pin_retry_interval_ms: 120,
            editor_read_max_chars: 1_500,
            editor_read_max_attempts: 4,
            editor_read_retry_interval_ms: 120,
            bound_read_budget_ms: 150,
            bound_read_attempts: 3,
            bound_read_retry_interval_ms: 25,
            uia_request_timeout_ms: 600,
            uia_max_proof_utf16_units: 32_768,
            uia_max_proof_utf8_bytes: 32_768,
            uia_max_retained_stop_targets: 8,
            uia_retained_stop_target_ttl_ms: 300_000,
            uia_transient_retry_delay_ms: 140,
            uia_web_walk_budget_ms: 400,
            uia_web_walk_max_hops: 40,
            uia_membership_max_hops: 64,
            uia_terminal_max_rows: 256,
            uia_max_abandoned_workers: 3,
            uia_abandon_grace_ms: 200,
            uia_provider_connection_timeout_ms: 500,
            uia_provider_transaction_timeout_ms: 1_000,
            wezterm_pin_resolve_budget_ms: 3_000,
            wezterm_max_output_bytes: 32 * 1024,
            opaque_process_names: &[],
            wezterm_gui_process_names: &[],
            terminal_pane_security: TerminalPaneSecurity::RequireEvidence,
            macos_app_policy: &POLICY,
        },
        event_sink: |_, _| {},
        delivery_method: String::new,
        mark_delivery_started: || {},
        mark_paste_issued: || {},
        #[cfg(target_os = "windows")]
        profile_dir: || None,
        #[cfg(target_os = "macos")]
        focused_text_input: || None,
        #[cfg(target_os = "macos")]
        focused_target_identity: || None,
        #[cfg(target_os = "macos")]
        focused_window_title: |_| None,
    };

    static STREAMING: StreamingHost = StreamingHost {
        destination_security: |_| None,
        focused_control: |_| None,
        event_sink: |_, _| {},
        config: StreamingConfig {
            probe_budget_ms: 400,
            min_write_interval_ms: 250,
        },
        terminal_process_names: &[],
        app_policy: &POLICY,
        focused_caret: None,
    };

    static VOCABULARY: PersistedVocabulary = PersistedVocabulary::new(VocabularyHost {
        path: || scratch("vocabulary.json"),
        write: |path, bytes| std::fs::write(path, bytes),
    });

    static MODELS: ModelHost = ModelHost(ModelPolicy {
        launch_backend: String::new,
        shared_backend: "shared",
        finalize_retired_switch: || Ok(()),
        model_present: |_| false,
        reclaim_superseded: || {},
        busy: "busy",
        not_installed: "not installed",
    });

    const LABELS: PillLabels = PillLabels {
        pasted: "pasted",
        sent: "sent",
        pasted_unverified: "unverified",
        cancelled: "cancelled",
        ready_to_copy: "ready",
        copied: "copied",
        command_accessibility_denied: "denied",
        command_failed: "failed",
        command_succeeded: |_, _| String::new(),
    };

    #[cfg(target_os = "macos")]
    static FN_HOTKEY: rightkit_hotkeys::macos::holders::FnHotkeyHolder =
        rightkit_hotkeys::macos::holders::FnHotkeyHolder::new(|_, _| {});
    #[cfg(target_os = "macos")]
    static MIDDLE_MOUSE: rightkit_hotkeys::macos::holders::MiddleMouseHolder =
        rightkit_hotkeys::macos::holders::MiddleMouseHolder::new(|_, _| {});

    fn scratch(name: &str) -> PathBuf {
        std::env::temp_dir().join(format!(
            "rightkit-standard-host-{}-{name}",
            std::process::id()
        ))
    }

    fn host() -> StandardHost {
        StandardHost {
            settings_snapshot: SettingsBlob::default,
            onboarding_complete: || true,
            onboarding_done: || false,
            onboarding_test_active: &TEST_ACTIVE,
            launch_finished: || false,
            engine_is_pro: || false,
            effective_asr_backend: |stored, _| stored.to_string(),
            history: HostHistoryStores {
                retention: HistoryRetention::default,
                set_retention: |_| Ok(()),
                export_labels: ExportLabels::default,
                recovery_diagnostics: String::new,
                json_path: || scratch("history.json"),
                open_encrypted: || Err("no encrypted store".to_string()),
            },
            vocabulary: &VOCABULARY,
            delivery: &DELIVERY,
            streaming: &STREAMING,
            sync: None,
            pill: HostPill {
                labels: &LABELS,
                show: |event| SHOWN.lock().unwrap().push(event),
                overlay_handles: None,
                delivery_tip: None,
            },
            require_voice_controls: || Err("missing".to_string()),
            models: &MODELS,
            selected_model_missing: || true,
            sidecar_restart_timing: SidecarRestartTiming {
                poll: std::time::Duration::from_secs(2),
                give_up_after: std::time::Duration::from_secs(300),
            },
            wake_lab_profile: WakeLabProfile {
                model: "model",
                default_threshold: 0.25,
                threshold_min: 0.01,
                threshold_max: 0.99,
                marker_absent: "absent",
                enable_access_failed: "enable",
                config_write_failed: "write",
                config_serialize_failed: "serialize",
            },
            wake_lab_marker_path: || scratch("marker"),
            wake_lab_config_path: || scratch("wake.json"),
            replace_file_atomically: |path, bytes| std::fs::write(path, bytes),
            #[cfg(target_os = "windows")]
            set_recording_active: |_| {},
            #[cfg(target_os = "macos")]
            mac: HostMacInput {
                accessibility_trusted: || false,
                focus_coverage_start_begin: || {},
                focus_coverage_start_finish: |_| {},
                fn_hotkey: &FN_HOTKEY,
                middle_mouse: &MIDDLE_MOUSE,
                push_to_talk: || false,
                push_to_talk_key: String::new,
                middle_mouse_recording: || false,
            },
        }
    }

    #[test]
    fn gates_follow_the_application_values() {
        let host = host();
        assert!(host.onboarding_surfaces_enabled());
        assert!(host.recording_level_meter_active());
        assert!(!host.onboarding_dictation_hotkeys_enabled());
        assert!(!host.onboarding_shortcut_test_hotkeys_enabled());
        assert!(host.parakeet_model_missing());
        assert_eq!(host.require_voice_controls(), Err("missing".to_string()));
        assert_eq!(host.enqueue_deleted_ids(&["id".to_string()]), Ok(()));
        assert!(host.pill_overlay_handles().is_empty());
    }

    #[test]
    fn a_cue_reaches_the_application_pill() {
        host().show_pill_cue(PillCue::Recording);
        assert!(matches!(
            SHOWN.lock().unwrap().last(),
            Some(PillEvent::Recording)
        ));
    }

    #[test]
    fn json_history_opens_at_the_application_path() {
        let host = host();
        let mut store = host.open_json_history().expect("open");
        store
            .push(DeliveryRecord::new(
                rightkit_transcript_library::delivery::next_delivery_id(0),
                "kept",
                rightkit_transcript_library::delivery::DeliveryOutcome::Pasted,
                TargetSnapshot::empty(),
            ))
            .expect("push");
        let reopened = host.open_json_history().expect("reopen");
        assert_eq!(reopened.recent()[0].transcript, "kept");
        std::fs::remove_file(scratch("history.json")).expect("remove");
    }
}
