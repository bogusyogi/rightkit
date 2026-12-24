//! Payload shapes of the `memory.*` commands. One document per channel scope, stored as immutable revisions.
//! The document is `channel-memory.v1` (this crate) without proofs, which the host keeps in its own records, and
//! without conflicts, which are daemon-owned. `now` stamps `createdAt` and nothing else reads a clock.

use serde::{Deserialize, Serialize};
use serde_json::Value;

/// The request scope every channel store shares. Not [`crate::Scope`], the document's own scope, which refuses
/// unknown fields.
pub use rightkit_social_publish::protocol::Scope;

/// `memory.put` input. `document` is the channel-memory document (contract, contractVersion, memoryId, scope,
/// brandCode, voice, visualSystem, pillars, cadence, guidance, bannedMoves, bannedPhrases, licenceScope,
/// observations, lessons, performanceNotes, references, provenance). The store sets `revision`, `supersedes`,
/// `createdAt`, `proofs` and `conflicts`; a document that carries any of them is `bad_input`.
/// `expected_revision` is the revision the caller read (0 when none). It must equal the latest stored revision,
/// else `revision_conflict`. `author` is `adrian`, `skill` or `daemon`. Over a stored revision, only `adrian` may
/// change anything but observations and lessons; see [`crate::commands`] for the first revision.
#[derive(Debug, Clone, Deserialize)]
pub struct MemoryPutInput {
    pub scope: Scope,
    pub document: Value,
    pub author: String,
    pub expected_revision: i64,
    #[serde(default)]
    pub now: Option<String>,
}

/// `memory.put` output. `unchanged` is true when the content equals the latest revision: nothing was stored, and
/// `revision`, `author` and `created_at` describe the stored revision.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MemoryPutOutput {
    pub scope: Scope,
    pub revision: i64,
    pub unchanged: bool,
    pub content_hash: String,
    pub author: String,
    pub created_at: String,
}

/// `memory.get` input. `revision` absent means the latest revision.
#[derive(Debug, Clone, Deserialize)]
pub struct MemoryGetInput {
    pub scope: Scope,
    #[serde(default)]
    pub revision: Option<i64>,
}

/// `memory.get` output: one stored revision with its full document.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MemoryGetOutput {
    pub scope: Scope,
    pub revision: i64,
    pub supersedes: Option<i64>,
    pub author: String,
    pub created_at: String,
    pub content_hash: String,
    pub document: Value,
}

/// `memory.history` input.
#[derive(Debug, Clone, Deserialize)]
pub struct MemoryHistoryInput {
    pub scope: Scope,
}

/// One revision in the history, without its document.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MemoryRevisionRow {
    pub revision: i64,
    pub supersedes: Option<i64>,
    pub author: String,
    pub created_at: String,
    pub content_hash: String,
}

/// `memory.history` output, newest revision first. Empty when nothing is stored.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MemoryHistoryOutput {
    pub scope: Scope,
    pub revisions: Vec<MemoryRevisionRow>,
}

/// `memory.banned` input.
#[derive(Debug, Clone, Deserialize)]
pub struct MemoryBannedInput {
    pub scope: Scope,
}

/// One banned move of the latest revision: `applies_to` is `hook`, `script`, `caption`, `carousel` or `any`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MemoryBannedMove {
    pub id: String,
    pub applies_to: String,
    pub description: String,
    pub phrases: Vec<String>,
}

/// `memory.banned` output: the latest revision's banned moves and its flat banned phrases.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MemoryBannedOutput {
    pub scope: Scope,
    pub revision: i64,
    pub moves: Vec<MemoryBannedMove>,
    pub banned_phrases: Vec<String>,
}
