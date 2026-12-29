//! Hook receipts: a hook run ends in one of six receipt states (`HookReceiptState`) and leaves a
//! per-session heartbeat under `membrane-hook-seen/` in the host app's format. A run that returns context
//! also leaves a durable receipt under `receipts/<session>/` (A5): `emitted` when the hook returned
//! the context, `delivered` only once `confirm_delivered` finds its marker in the host's own
//! transcript.

use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

/// How one hook run ended (A5). `Emitted`: the hook returned schema-valid context within its
/// deadline. `Delivered`: the context's marker was seen in the host's own record of the turn;
/// only `confirm_delivered` sets it. `Empty`: the run was fine and had nothing to deliver.
/// `Off`: Membrane is not serving this run (no store, schema mismatch, model-free refusal).
/// `Refused`: the input or request was rejected. `Unknown`: an internal error, so nothing can be
/// said about delivery.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum HookReceiptState {
    Emitted,
    Delivered,
    Empty,
    Off,
    Refused,
    Unknown,
}

impl HookReceiptState {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Emitted => "emitted",
            Self::Delivered => "delivered",
            Self::Empty => "empty",
            Self::Off => "off",
            Self::Refused => "refused",
            Self::Unknown => "unknown",
        }
    }
}

/// Content-free record of one hook run. `chars` is the length of the context emitted, never
/// the context itself. `id` is the receipt id carried by the context's marker; empty when the
/// run emitted nothing.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HookReceipt {
    pub state: HookReceiptState,
    pub reason: String,
    pub event: String,
    pub wire: String,
    pub chars: usize,
    pub id: String,
}

/// A receipt id a caller names: 1 to 128 letters, digits, `-` or `_`. Hook receipt ids are hex,
/// and a caller's own request id (`context pull --request-id`) may carry `-` or `_`.
pub fn valid_receipt_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 128
        && id
            .chars()
            .all(|ch| ch.is_ascii_alphanumeric() || ch == '-' || ch == '_')
}
