//! One approvals core for every app.
//!
//! An agent, a tool or a background job asks; the user decides in the app; the act runs once.
//! Every app keeps the same record and the same rules here and differs only in where records
//! are stored and how the decider is proven:
//!
//! * **Model** ([`Request`], [`Record`]): a request has an id, a kind, a scope, an [`Origin`]
//!   (door, filer, client), a [`Binding`], a summary the decider is shown, display-only detail,
//!   a creation time and a deadline. A record adds its [`State`] (pending, approved, claimed,
//!   denied, done, failed, expired), the [`Grant`] an approval gives (one act, idle session, until a
//!   time, until revoked), a reason code and a result.
//! * **Binding** (the reference rule): an approval is always bound to a digest of the exact
//!   arguments, the destination, the expiry and the revision ([`Binding`], [`bind_of`]). At use
//!   the act about to run must present the same binding ([`Binding::check`]).
//! * **Execution re-check** ([`authority::recheck`], [`authority::begin`]): immediately before the
//!   effect runs, the approval is still approved, unexpired and unrevoked, its binding matches the
//!   exact effect (a changed draft voids it), and the host's [`Authority`] re-verifies the signature
//!   and that the approver is the owner (an owner-paired device, never a guest).
//! * **Decision** ([`rules::decide`]): only a pending, unexpired request is decided; a decision
//!   carries the display digest of what the decider was shown ([`Request::display_digest`]) and,
//!   where the decision crosses a process boundary, a [`Proof`]. The move is one
//!   compare-and-set: two deciders never both win.
//! * **Use** ([`rules::take`], [`rules::session`]): an approval is spent by one act, for the
//!   kind, scope, door, filer and destination it was given for; a session grant lives until it
//!   idles out, its time ends or it is revoked.
//! * **Claim and settle** ([`rules::claim`], [`rules::settle`], [`rules::recover`]): an act whose
//!   outcome is known only after it ran claims the approval first (one claimant wins) and
//!   settles it done or failed; a claim nobody settles is settled after a crash or timeout as
//!   the app's reconciler says, or as an unknown outcome. Never retried.
//! * **Four answers** ([`Answer`], [`rules::answer`]): once, this conversation, always here, deny,
//!   mapped onto [`Grant`]. A conversation-wide or standing answer is refused for [`Class::PROTECTED`]
//!   (send, publish, delete).
//! * **Mandate** ([`mandate`]): a standing instruction to pay, with a per-act limit, a cumulative
//!   limit over a period, one executor computer and a reservation taken before a payment and
//!   settled after ([`MandateLedger`]); [`RulePreview`] holds the allow, ask and deny examples
//!   shown at confirmation.
//! * **Revoke** ([`rules::revoke`], [`rules::revoke_where`]): a pending or approved request is
//!   withdrawn before it is used.
//! * **Audit before effect** ([`Audited`]): a store wrapper that makes the app's [`Audit`] row
//!   durable before every filing and every move.
//! * **Stores** ([`Store`]): [`MemoryStore`] (nothing on disk approves; a restart forgets),
//!   [`FileStore`] (feature `file`: one file per request, marker files per move), or an app's
//!   database implementing the trait.
//!
//! No app names, wire tags or product words live here: the display digest takes the app's
//! domain tag, kinds and scopes are the app's words.

mod audit;
pub mod authority;
mod digest;
mod error;
#[cfg(feature = "file")]
mod file;
pub mod mandate;
mod memory;
mod model;
mod proof;
pub mod rules;
mod store;

pub use audit::{Audit, Audited};
pub use authority::{Approver, Authority, Rechecked};
pub use digest::{args_digest, bind_of, canonical_json, new_id, sha256_hex};
pub use error::{Error, Refusal, Result};
#[cfg(feature = "file")]
pub use file::FileStore;
pub use memory::{now_ms, MemoryStore, Retention};
pub use mandate::{
    Exceeds, Mandate, MandateLedger, Mismatch, Period, Proposal, Reservation, ReservationState,
    Verdict, MANDATE_KIND,
};
pub use model::{
    Answer, AnswerTerms, Binding, Change, Class, Example, Grant, Origin, Record, Request,
    RulePreview, State,
};
pub use proof::Proof;
pub use store::Store;
