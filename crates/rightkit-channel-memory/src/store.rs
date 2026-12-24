//! The port the claim review and the approval policy read and write through, and their error.
//!
//! The application owns the database. Implementations keep the stored table names and SQL.

use std::fmt;

use crate::model::Scope;

/// A failure with its stable code: `foreign_scope`, `bad_input`, `db_error`, `internal`, an `E_` code of the
/// proof contract, or a code the store returned.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReviewError {
    pub code: &'static str,
    pub message: String,
}

impl ReviewError {
    pub fn new(code: &'static str, message: impl Into<String>) -> Self {
        Self {
            code,
            message: message.into(),
        }
    }
}

impl fmt::Display for ReviewError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}: {}", self.code, self.message)
    }
}

impl std::error::Error for ReviewError {}

/// One stored proof row: the row's status column and the record as it was serialised.
#[derive(Debug, Clone)]
pub struct ProofRow {
    pub proof_id: String,
    pub status: String,
    pub record_json: String,
}

/// A claim review about to be stored.
#[derive(Debug, Clone, Copy)]
pub struct NewReview<'a> {
    pub brief_id: &'a str,
    pub epoch: u32,
    pub text_hash: &'a str,
    pub disposition: &'a str,
    pub findings_json: &'a str,
    pub reviewed_at: &'a str,
}

/// A stored claim review.
#[derive(Debug, Clone)]
pub struct ReviewRow {
    pub review_id: i64,
    pub epoch: i64,
    pub text_hash: String,
    pub disposition: String,
    pub findings_json: String,
    pub reviewed_at: String,
}

/// The proof bank, its marks and the review records of the application. Every call is limited to `scope`,
/// except [`ProofStore::exists_in_other_scope`].
pub trait ProofStore {
    /// Errs (`foreign_scope`) unless the scope is exactly a stored channel.
    fn require_scope(&self, scope: &Scope) -> Result<(), ReviewError>;
    /// The document of the latest channel-memory revision, when there is one.
    fn latest_memory_document(&self, scope: &Scope) -> Result<Option<String>, ReviewError>;
    /// The stored record of one proof; `None` when the proof or its record is absent.
    fn proof_record(&self, scope: &Scope, proof_id: &str) -> Result<Option<String>, ReviewError>;
    /// True when another scope stores this proof id.
    fn exists_in_other_scope(&self, scope: &Scope, proof_id: &str) -> Result<bool, ReviewError>;
    /// Every proof row that has a record, ordered by proof id.
    fn proof_rows(&self, scope: &Scope) -> Result<Vec<ProofRow>, ReviewError>;
    /// Kept claim texts `(proof_id, text)` of proofs whose row is now superseded or withdrawn.
    fn retired_claims(&self, scope: &Scope) -> Result<Vec<(String, String)>, ReviewError>;
    /// Keeps one claim text of a proof. Keeping it twice is not an error.
    fn keep_retired_claim(
        &self,
        scope: &Scope,
        proof_id: &str,
        text: &str,
    ) -> Result<(), ReviewError>;
    /// True when the proof carries the collected-expiry mark.
    fn is_marked_expired(&self, scope: &Scope, proof_id: &str) -> Result<bool, ReviewError>;
    fn mark_expired(&self, scope: &Scope, proof_id: &str, at: &str) -> Result<(), ReviewError>;
    /// Proofs of this scope that carry the mark.
    fn expired_count(&self, scope: &Scope) -> Result<u64, ReviewError>;
    fn has_open_conflict(&self, scope: &Scope, proof_id: &str) -> Result<bool, ReviewError>;
    /// The review epoch of a brief; 0 when none is stored.
    fn review_epoch(&self, scope: &Scope, brief_id: &str) -> Result<u32, ReviewError>;
    fn set_review_epoch(
        &self,
        scope: &Scope,
        brief_id: &str,
        epoch: u32,
    ) -> Result<(), ReviewError>;
    /// Stores a review and returns its id.
    fn insert_review(&self, scope: &Scope, review: &NewReview<'_>) -> Result<i64, ReviewError>;
    /// The reviews of one brief, newest first.
    fn reviews(&self, scope: &Scope, brief_id: &str) -> Result<Vec<ReviewRow>, ReviewError>;
}
