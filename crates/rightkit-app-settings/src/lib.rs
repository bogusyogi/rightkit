//! Versioned per-app settings persistence. See README.md.

mod atomic;
mod backend;
mod checked;
pub mod cli;
mod command_channel;
#[cfg(feature = "credentials-probe")]
mod credentials_probe;
mod document;
pub mod fields;
mod handle;
mod hub_commands;
mod manifest;
mod notch_commands;
mod notch_state;
mod options;
mod owner_change;
mod published;
mod request;
mod request_params;
mod secret;
#[cfg(feature = "sql")]
mod sql;
mod store;
mod view;
pub use view::SettingsView;
pub mod table;
// The settings bridge (feature `bridge`): the key allowlist, size caps and revision check that the
// desktop shell and an engine both use. Plain Rust, no UI-framework types.
#[cfg(feature = "bridge")]
pub mod bridge;

#[cfg(feature = "sql")]
pub use sql::{SqlError, SqlSettings};

pub use atomic::{atomic_write, atomic_write_with};
pub use backend::{
    read_rebuildable_snapshot, replace_rebuildable_snapshot, Edit, FileBackend, KeyLayout,
    SettingsBackend, Stored,
};
pub use checked::{persist_change, CheckedFile, LoadOutcome, Persisted, SettingsPaths};
pub use command_channel::{
    ChannelFault, CommandChannel, CommandHost, CommandPolicy, CommandQueues, Outcome, StateFile,
};
pub use document::{Document, DocumentState};
pub use fields::{FileStoreError, ParseError};
pub use handle::{
    error_tag, parse_revision, EventSink, HandleConfig, PublishedCopy, RevisionedSnapshot,
    StoreHandle, EVENT_LOCK_ERROR, EVENT_UNREADABLE_AT_LOAD, MAX_OPEN_ATTEMPTS,
    MAX_OPEN_RETRY_DELAY, REVISION_CONFLICT_PREFIX,
};
pub use hub_commands::{
    close_matches, command_stamp_is_fresh, edit_distance, has_duplicate_keys, is_command_stamp,
    parse_hub_command, parse_value_like, same_value, show_value, wait_for_setting, wake_owner,
    CommandArg, CommandFolder, CommandLimits, HubCommand, PendingCommand, SendError,
};
pub use hub_commands::{is_hidden_char, CommandQueue, QueueHost, QueueRefusal, Safer};
pub use manifest::{Kind, Manifest, ManifestError, Mismatch, Setting, Target};
pub use notch_commands::{
    apply_switches, parse_drive_alert, NotchCommand, NotchEffects, SettingsChange, SwitchEffects,
    SystemSwitches, VoiceNotice, NOTCH_OWNER_COMMANDS,
};
pub use notch_state::{GaugeRow, Members, NotchState, PermissionRow, NOTCH_STATE_LIVE_MARKER};
pub use options::{
    migrated_default, DefaultsProvider, FileFormat, FlatMigration, KeyOrder, KeyValidator,
    NullMeans, OnCorrupt, OnRefused, QuarantineName, ReadOptions, ReplaceMode, SharingRetry,
    StoreOptions, Validator, WriteSecurity,
};
pub use owner_change::{
    check_order, handed_from_reply, in_saved_order, insert_after, is_hidden, known_order, leading,
    published_gauges, quoted_value, save_order, set_shown, settle_shown, settle_value,
    shown_in_saved_order, BadOrder, ChangeOutcome, Gauge, Handed,
};
pub use published::{
    document_snapshot, load_frontend_document, needs_confirmation, open_frontend_document,
    open_published_state, patch_frontend_document, push_json_named, push_json_optional,
    push_json_string, push_json_strings, read_published_as, read_published_state,
    read_published_state_of, read_published_state_strict, FileChanges, StatePublisher,
    PUBLISHED_MAX_BYTES,
};
pub use published::{on_unless_off, switched_off, FrontendDocuments};
pub use request::{ChangeRequest, ChangeRequestQueue, RequestOutcome, RequestPolicy};
pub use request_params::{expected_revision, patch_removing_held_nulls};
pub use rightkit_fs::PublicationDurability;
pub use secret::{Presence, SecretProbe, SecretRef};
pub use store::{
    read_with_defaults, read_with_options, Change, Error, Migration, PatchPreview, PreserveStep,
    Refusal, Schema, Store, Subscription,
};

// Check branch only: selects this crate for a hosted run; never merged.
