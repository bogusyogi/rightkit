mod accessors;
mod blob;
mod patch;
#[cfg(feature = "settings-store")]
mod store;

pub use accessors::{
    normalize_pill_visibility, pill_position_key, screenshot_destination_patch,
    validate_close_behavior, AUDIO_POLICY_CONDITIONED, AUDIO_POLICY_RAW, CLOSE_BEHAVIORS,
    MODEL_CHOICE_KEY,
};

pub use blob::{
    configure_legal_contract, legal_accepted_at_is_canonical_utc, migrate,
    required_legal_acceptance_version, required_legal_material_sha256, resolve_sync_provider,
    SettingsBlob, CURRENT_SCHEMA_VERSION, DEFAULT_AI_POLISH_ENABLED, DEFAULT_AI_POLISH_MODE,
    DEFAULT_APP_FONT, DEFAULT_APP_THEME, DEFAULT_ASR_BACKEND, DEFAULT_AUDIO_CONDITIONING,
    DEFAULT_CLOSE_BEHAVIOR, DEFAULT_DELIVERY_METHOD, DEFAULT_DIAGNOSTICS_ENABLED,
    DEFAULT_HISTORY_RETENTION, DEFAULT_HOTKEY_CANCEL, DEFAULT_HOTKEY_OPEN_HUB,
    DEFAULT_HOTKEY_TOGGLE, DEFAULT_MAC_PUSH_TO_TALK_KEY, DEFAULT_MEDIA_DUCKING_ON,
    DEFAULT_PILL_VISIBILITY, DEFAULT_PUSH_TO_TALK_KEY, DEFAULT_SCREENSHOT_DESTINATION,
    DEFAULT_SOUND_EFFECTS_ON, DEFAULT_SOUND_EFFECTS_VOLUME, DEFAULT_TELEMETRY_USAGE,
    DEFAULT_TRANSCRIPT_CLEANUP, REQUIRED_ONBOARDING_VERSION,
};
pub use patch::{apply_patch_to, patch_requires_engine_restart};
#[cfg(feature = "settings-store")]
pub use store::{default_blob, store_options, DictationSettingsWrites};

#[cfg(test)]
mod tests;
