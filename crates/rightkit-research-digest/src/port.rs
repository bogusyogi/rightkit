//! The host's side of research digests: the digest, application and slot-reservation tables. The host also
//! implements [`CalendarStore`], which the calendar calls and the taken-slot read need.
use rightkit_content_plan::calendar::CalendarStore;
use rightkit_social_publish::protocol::Scope;
use rightkit_social_publish::Fail;

use crate::protocol::{DigestApplication, DigestRecord, DigestSlotReservation};

/// What the host app provides. Methods that run inside [`rightkit_social_publish::util::WriteTxn::write_txn`]
/// (through `in_txn`) act on that transaction; the others are plain reads or single writes.
///
/// Ordering contracts: [`digests`](Self::digests) is ordered by digest date then digest id;
/// [`applications`](Self::applications) by apply time then digest entry id; [`reservations`](Self::reservations)
/// by scheduled instant then digest entry id.
pub trait DigestStore: CalendarStore {
    /// The digest in scope, if stored. The returned record carries `scope`.
    fn digest(&self, scope: &Scope, digest_id: &str) -> Result<Option<DigestRecord>, Fail>;

    /// `(entry_id, scheduled_at)` of every calendar entry in scope. Read those two columns only: an entry
    /// whose stored media or settings cannot be decoded must not stop a plan.
    fn entry_times(&self, scope: &Scope) -> Result<Vec<(String, String)>, Fail>;

    /// Every digest in scope, each with `scope` set. Entries are stored as JSON text and read back as the
    /// same values.
    fn digests(&self, scope: &Scope) -> Result<Vec<DigestRecord>, Fail>;

    /// Stores a new digest. The digest id is not stored yet (the caller checked).
    fn insert_digest(&self, digest: &DigestRecord) -> Result<(), Fail>;

    /// Every application of one digest in scope.
    fn applications(&self, scope: &Scope, digest_id: &str) -> Result<Vec<DigestApplication>, Fail>;

    /// Records an application. Returns `true` when the row was new. A row that clashes with a stored
    /// application (the same digest entry, or the same calendar entry) is ignored and returns `false`.
    fn insert_application(
        &self,
        scope: &Scope,
        application: &DigestApplication,
    ) -> Result<bool, Fail>;

    /// Reserves the slot an application took. A reservation already held for the same instant is kept.
    fn insert_reservation(
        &self,
        scope: &Scope,
        reservation: &DigestSlotReservation,
    ) -> Result<(), Fail>;

    /// Removes the reservation of one digest entry. Returns `true` when a row was removed.
    fn delete_reservation(
        &self,
        scope: &Scope,
        digest_id: &str,
        digest_entry_id: &str,
    ) -> Result<bool, Fail>;

    /// The reservations in scope, or only those of `digest_id` when it is given.
    fn reservations(
        &self,
        scope: &Scope,
        digest_id: Option<&str>,
    ) -> Result<Vec<DigestSlotReservation>, Fail>;
}
