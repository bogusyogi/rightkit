//! A standing mandate: the owner says once what may be paid, and a payment inside it is not asked
//! about again; one above it is.
//!
//! A [`Mandate`] holds the owner's words, the action, the target, the currency, a limit per act, a
//! cumulative limit over a [`Period`], an expiry, the one executor computer and the owner's
//! signature (made and checked where the keys live, never here). [`Mandate::check`] answers a
//! proposed payment [`Verdict::Allowed`], [`Verdict::Exceeds`] or [`Verdict::Mismatch`]; action,
//! currency, target and computer are compared in code, never read by a model.
//!
//! The cumulative budget is reserved before a payment and settled after, in [`MandateLedger`], and
//! the ledger lives in the executor computer's journal only: no other computer spends against the
//! mandate, connected or not. It forwards the request to the executor, or the payment waits
//! ([`Mismatch::Computer`]). A reservation is keyed by the effect key (task and operation, never
//! worker or attempt), so a repeat of the same payment finds its reservation instead of taking a
//! second one. A payment whose outcome is unknown keeps its reservation until the outside service
//! has been read again ([`MandateLedger::settle`] or [`MandateLedger::release`]).
//!
//! Money is whole minor units (cents, paise); the currency is a three-letter upper-case code.
//! [`reserve_payment`] is the whole check in one call: the executor test, the owner's signature,
//! the verdict and the reservation, written to the executor's [`MandateStore`] before it returns
//! and before the payment runs. [`settle_payment`] and [`release_payment`] close the reservation.
//!
//! Confirmation goes through the same card as any approval: [`Mandate::request`] files it and
//! [`Mandate::preview`] gives the boundary examples; a changed mandate has a different digest and
//! voids the confirmation.

use std::sync::Mutex;

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::digest::bind_of;
use crate::error::Refusal;
use crate::model::{Binding, Example, Origin, Request, RulePreview};

/// The request kind a mandate is filed under.
pub const MANDATE_KIND: &str = "mandate";

/// The request kind of one payment. A scope-wide answer is refused for it, as for send, publish and
/// delete: a payment is approved one act at a time, or it falls under a signed mandate.
pub const SPEND_KIND: &str = "spend";

/// Whether `kind` names a payment (any letter case, surrounding space ignored).
pub fn is_spend(kind: &str) -> bool {
    kind.trim().eq_ignore_ascii_case(SPEND_KIND)
}

/// Domain tag of [`Mandate::digest`].
const MANDATE_DOMAIN: &[u8] = b"rightkit.approval.mandate.v1";

/// The span the cumulative limit counts over.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", tag = "type")]
pub enum Period {
    /// The last `window_ms` before the payment.
    Rolling { window_ms: u64 },
    /// One fixed span, `start_ms` to `end_ms` inclusive (Unix milliseconds); a payment outside it
    /// is a mismatch.
    Span { start_ms: u64, end_ms: u64 },
}

impl Period {
    fn tag(&self) -> Vec<u8> {
        match self {
            Period::Rolling { window_ms } => [&[1u8][..], &window_ms.to_be_bytes()[..]].concat(),
            Period::Span { start_ms, end_ms } => [
                &[2u8][..],
                &start_ms.to_be_bytes()[..],
                &end_ms.to_be_bytes()[..],
            ]
            .concat(),
        }
    }

    /// Whether a payment made at `at_ms` is counted when `now_ms` is the time of the check.
    fn counts(&self, at_ms: u64, now_ms: u64) -> bool {
        match self {
            Period::Rolling { window_ms } => at_ms > now_ms.saturating_sub(*window_ms),
            Period::Span { start_ms, end_ms } => at_ms >= *start_ms && at_ms <= *end_ms,
        }
    }
}

/// A standing instruction to pay.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Mandate {
    pub id: String,
    /// The owner's own words.
    pub words: String,
    /// What may be done (an app word, for example `buy` or `pay_bill`).
    pub action: String,
    /// Who may be paid: the seller's address or payee id, compared exactly.
    pub target: String,
    /// Three-letter upper-case code.
    pub currency: String,
    /// The most one payment may be, in minor units.
    pub per_act_minor: u64,
    /// The most all payments together may be over `period`, in minor units.
    pub cumulative_minor: u64,
    pub period: Period,
    /// The one computer that spends against this mandate (a device id).
    pub executor: String,
    pub created_ms: u64,
    /// Unix milliseconds after which the mandate pays nothing.
    pub expires_ms: u64,
    /// Bumped on every change; a different revision is a different mandate.
    pub revision: u64,
    /// The owner's signature over [`Mandate::digest`], set by the signer
    /// (`rightkit-owner-approvals`); empty until the owner has signed. Not part of the digest.
    #[serde(default)]
    pub signature: Option<String>,
}

/// A payment someone proposes to make under a mandate.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Proposal {
    pub action: String,
    pub target: String,
    pub currency: String,
    pub amount_minor: u64,
    /// The computer asking to spend (a device id).
    pub computer: String,
}

/// The mandate does not cover the payment at all.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Mismatch {
    /// The owner has not signed it.
    Unsigned,
    /// Its expiry has passed.
    Expired,
    /// Not the executor computer: forward the request to it, or wait.
    Computer,
    Action,
    Currency,
    /// Another seller or payee.
    Target,
    /// Outside the span of a fixed period.
    Period,
    /// Zero.
    Amount,
    /// The effect key was reserved before with a different amount.
    Key,
}

/// The mandate covers the payment but not this much.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Exceeds {
    /// Above the limit for one payment.
    PerAct,
    /// Above what is left of the cumulative limit.
    Cumulative,
}

/// Where a payment asked for on a computer goes.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", tag = "route")]
pub enum Route {
    /// This is the executor: check and reserve here.
    Here,
    /// Another computer asked and the executor is reachable: forward the request to it.
    Forward { executor: String },
    /// Another computer asked and the executor is not reachable: nothing is paid; the payment
    /// waits.
    Wait { executor: String },
}

/// The answer to a proposed payment.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", tag = "verdict", content = "why")]
pub enum Verdict {
    /// Inside the mandate: no new approval is asked.
    Allowed,
    /// Covered but too much: ask the owner.
    Exceeds(Exceeds),
    /// Not covered: never paid under this mandate.
    Mismatch(Mismatch),
}

impl Mandate {
    /// Refuses a mandate that cannot be confirmed (`mandate_invalid`): a blank field, a currency
    /// that is not three upper-case ASCII letters, a zero limit, a cumulative limit below the
    /// per-act limit, no expiry, or an empty period.
    pub fn validate(&self) -> Result<(), Refusal> {
        let blank = |text: &str| text.trim().is_empty();
        if blank(&self.id)
            || blank(&self.words)
            || blank(&self.action)
            || blank(&self.target)
            || blank(&self.executor)
        {
            return Err(invalid(
                "id, words, action, target and executor are required",
            ));
        }
        if self.currency.len() != 3 || !self.currency.bytes().all(|b| b.is_ascii_uppercase()) {
            return Err(invalid("the currency is a three-letter upper-case code"));
        }
        if self.per_act_minor == 0 || self.cumulative_minor < self.per_act_minor {
            return Err(invalid(
                "the per-act limit is above zero and the cumulative limit is at least as large",
            ));
        }
        if self.expires_ms == 0 {
            return Err(invalid("a mandate has an expiry"));
        }
        let empty_period = match self.period {
            Period::Rolling { window_ms } => window_ms == 0,
            Period::Span { start_ms, end_ms } => end_ms < start_ms,
        };
        if empty_period {
            return Err(invalid("the period is empty"));
        }
        Ok(())
    }

    /// One hex SHA-256 over every field but the signature (length-prefixed, domain-tagged): what
    /// the owner signs and what a confirmation binds to.
    pub fn digest(&self) -> String {
        bind_of(&[
            MANDATE_DOMAIN,
            self.id.as_bytes(),
            self.words.as_bytes(),
            self.action.as_bytes(),
            self.target.as_bytes(),
            self.currency.as_bytes(),
            &self.per_act_minor.to_be_bytes(),
            &self.cumulative_minor.to_be_bytes(),
            &self.period.tag(),
            self.executor.as_bytes(),
            &self.created_ms.to_be_bytes(),
            &self.expires_ms.to_be_bytes(),
            &self.revision.to_be_bytes(),
        ])
    }

    /// The binding of a confirmation: the digest, the executor as destination, the mandate's
    /// expiry and its revision.
    pub fn binding(&self) -> Binding {
        Binding {
            args: self.digest(),
            destination: self.executor.clone(),
            expires_ms: self.expires_ms,
            revision: self.revision,
        }
    }

    /// The request that puts this mandate on the approval card: kind [`MANDATE_KIND`], scope the
    /// action, bound to [`Mandate::binding`]. `summary` is what the owner is shown.
    pub fn request(
        &self,
        request_id: impl Into<String>,
        origin: Origin,
        summary: impl Into<String>,
        now_ms: u64,
        deadline_ms: u64,
    ) -> Request {
        Request {
            id: request_id.into(),
            kind: MANDATE_KIND.to_string(),
            scope: self.action.clone(),
            origin,
            binding: self.binding(),
            summary: summary.into(),
            detail: serde_json::to_value(self).unwrap_or(Value::Null),
            created_ms: now_ms,
            expires_ms: deadline_ms,
        }
    }

    /// The compiled rule with examples at its boundary values: a payment of exactly the per-act
    /// limit is allowed; one unit above it, and one above what the cumulative limit leaves
    /// (from nothing spent), ask; another currency or another seller is denied.
    pub fn preview(&self) -> RulePreview {
        let money = |amount: u64| format!("{amount} {} (minor units)", self.currency);
        let compiled = format!(
            "{} to {}: up to {} each, {} in all, on computer {}, until {} (Unix ms)",
            self.action,
            self.target,
            money(self.per_act_minor),
            money(self.cumulative_minor),
            self.executor,
            self.expires_ms,
        );
        let above = self.per_act_minor.saturating_add(1);
        RulePreview {
            words: self.words.clone(),
            compiled,
            revision: self.revision,
            allow: vec![Example {
                text: format!(
                    "{} to {} for {}",
                    self.action,
                    self.target,
                    money(self.per_act_minor)
                ),
                amount_minor: Some(self.per_act_minor),
            }],
            ask: vec![
                Example {
                    text: format!(
                        "{} to {} for {}: above the limit for one payment",
                        self.action,
                        self.target,
                        money(above)
                    ),
                    amount_minor: Some(above),
                },
                Example {
                    text: format!(
                        "a payment that would take the total above {}",
                        money(self.cumulative_minor)
                    ),
                    amount_minor: None,
                },
            ],
            deny: vec![
                Example {
                    text: format!("{} to another seller", self.action),
                    amount_minor: None,
                },
                Example {
                    text: format!("{} to {} in another currency", self.action, self.target),
                    amount_minor: None,
                },
            ],
        }
    }

    /// Where a payment asked for on `computer` goes: here when `computer` is the executor,
    /// otherwise forwarded to the executor when `executor_reachable`, else it waits. No other
    /// computer ever spends against the mandate.
    pub fn route(&self, computer: &str, executor_reachable: bool) -> Route {
        if computer == self.executor {
            Route::Here
        } else if executor_reachable {
            Route::Forward {
                executor: self.executor.clone(),
            }
        } else {
            Route::Wait {
                executor: self.executor.clone(),
            }
        }
    }

    /// The verdict on `proposal` when `spent_minor` has been reserved or settled over the period
    /// already. Mismatches come first (unsigned, expired, computer, action, currency, target,
    /// period, zero amount), then the limit for one payment, then the cumulative limit.
    pub fn check(&self, proposal: &Proposal, spent_minor: u64, now_ms: u64) -> Verdict {
        if self
            .signature
            .as_deref()
            .is_none_or(|s| s.trim().is_empty())
        {
            return Verdict::Mismatch(Mismatch::Unsigned);
        }
        if now_ms > self.expires_ms {
            return Verdict::Mismatch(Mismatch::Expired);
        }
        if proposal.computer != self.executor {
            return Verdict::Mismatch(Mismatch::Computer);
        }
        if proposal.action != self.action {
            return Verdict::Mismatch(Mismatch::Action);
        }
        if proposal.currency != self.currency {
            return Verdict::Mismatch(Mismatch::Currency);
        }
        if proposal.target != self.target {
            return Verdict::Mismatch(Mismatch::Target);
        }
        if let Period::Span { start_ms, end_ms } = self.period {
            if now_ms < start_ms || now_ms > end_ms {
                return Verdict::Mismatch(Mismatch::Period);
            }
        }
        if proposal.amount_minor == 0 {
            return Verdict::Mismatch(Mismatch::Amount);
        }
        if proposal.amount_minor > self.per_act_minor {
            return Verdict::Exceeds(Exceeds::PerAct);
        }
        match spent_minor.checked_add(proposal.amount_minor) {
            Some(total) if total <= self.cumulative_minor => Verdict::Allowed,
            _ => Verdict::Exceeds(Exceeds::Cumulative),
        }
    }
}

fn invalid(message: &str) -> Refusal {
    Refusal::new("mandate_invalid", message)
}

/// Where a reservation stands.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ReservationState {
    /// Taken before the payment; counts against the budget. A payment of unknown outcome stays
    /// here.
    Reserved,
    /// The payment happened, for the settled amount; counts.
    Settled,
    /// The payment did not happen; counts for nothing.
    Released,
}

/// A part of the cumulative budget set aside for one payment.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Reservation {
    /// The effect key of the payment (task and operation), also the provider's idempotency key.
    pub effect_key: String,
    pub amount_minor: u64,
    /// When it was reserved (Unix milliseconds); the period counts from this.
    pub at_ms: u64,
    pub state: ReservationState,
}

/// A mandate with its reservations. Kept in the executor computer's journal and nowhere else: one
/// writer is what makes a reservation atomic.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct MandateLedger {
    pub mandate: Mandate,
    #[serde(default)]
    pub reservations: Vec<Reservation>,
}

impl MandateLedger {
    /// A ledger for a valid mandate ([`Mandate::validate`]).
    pub fn new(mandate: Mandate) -> Result<MandateLedger, Refusal> {
        mandate.validate()?;
        Ok(MandateLedger {
            mandate,
            reservations: Vec::new(),
        })
    }

    /// Reserved and settled minor units that count at `now_ms` (saturating).
    pub fn spent_minor(&self, now_ms: u64) -> u64 {
        self.reservations
            .iter()
            .filter(|r| r.state != ReservationState::Released)
            .filter(|r| self.mandate.period.counts(r.at_ms, now_ms))
            .fold(0u64, |sum, r| sum.saturating_add(r.amount_minor))
    }

    /// What is left of the cumulative limit at `now_ms`.
    pub fn remaining_minor(&self, now_ms: u64) -> u64 {
        self.mandate
            .cumulative_minor
            .saturating_sub(self.spent_minor(now_ms))
    }

    /// Reserves `proposal`'s amount under `effect_key` when the mandate allows it. A repeat of
    /// the same key and amount returns the reservation already held (it takes nothing twice); the
    /// same key with another amount is [`Mismatch::Key`]. Anything but [`Verdict::Allowed`] is
    /// returned and nothing is reserved.
    pub fn reserve(
        &mut self,
        effect_key: &str,
        proposal: &Proposal,
        now_ms: u64,
    ) -> Result<Reservation, Verdict> {
        if let Some(held) = self
            .reservations
            .iter()
            .find(|r| r.effect_key == effect_key)
        {
            if held.amount_minor != proposal.amount_minor
                && held.state == ReservationState::Reserved
            {
                return Err(Verdict::Mismatch(Mismatch::Key));
            }
            if held.state != ReservationState::Released {
                return Ok(held.clone());
            }
        }
        match self
            .mandate
            .check(proposal, self.spent_minor(now_ms), now_ms)
        {
            Verdict::Allowed => {}
            other => return Err(other),
        }
        self.reservations.retain(|r| r.effect_key != effect_key);
        let reservation = Reservation {
            effect_key: effect_key.to_string(),
            amount_minor: proposal.amount_minor,
            at_ms: now_ms,
            state: ReservationState::Reserved,
        };
        self.reservations.push(reservation.clone());
        Ok(reservation)
    }

    /// Settles the reservation `effect_key` after the payment happened, for `actual_minor` (what
    /// was really charged, never above what was reserved: `mandate_overspend`). Only a reserved
    /// one settles (`mandate_unreserved`).
    pub fn settle(&mut self, effect_key: &str, actual_minor: u64) -> Result<Reservation, Refusal> {
        let held = self.reserved_mut(effect_key)?;
        if actual_minor > held.amount_minor {
            return Err(Refusal::new(
                "mandate_overspend",
                "the payment was more than was reserved for it",
            ));
        }
        held.amount_minor = actual_minor;
        held.state = ReservationState::Settled;
        Ok(held.clone())
    }

    /// Frees the reservation `effect_key` once the outside service shows the payment did not
    /// happen. Never call it for a payment whose outcome is unknown.
    pub fn release(&mut self, effect_key: &str) -> Result<Reservation, Refusal> {
        let held = self.reserved_mut(effect_key)?;
        held.state = ReservationState::Released;
        Ok(held.clone())
    }

    fn reserved_mut(&mut self, effect_key: &str) -> Result<&mut Reservation, Refusal> {
        self.reservations
            .iter_mut()
            .find(|r| r.effect_key == effect_key && r.state == ReservationState::Reserved)
            .ok_or_else(|| {
                Refusal::new(
                    "mandate_unreserved",
                    "nothing is reserved under this effect key",
                )
            })
    }
}

/// What [`reserve_payment`] decided.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Payment {
    /// Reserved and written to the journal: the payment may run, under this effect key.
    Reserved(Reservation),
    /// The verdict is not [`Verdict::Allowed`]; nothing was reserved.
    Refused(Verdict),
    /// Not the executor and the executor is reachable: send the request there.
    Forward { executor: String },
    /// Not the executor and the executor is not reachable: nothing is paid; the payment waits.
    Wait { executor: String },
}

fn unknown_mandate() -> Refusal {
    Refusal::new("mandate_unknown", "no such mandate in this journal")
}

/// Checks and reserves one payment under the mandate `mandate_id`, in the executor's journal.
///
/// `signed` re-verifies the owner's signature on the mandate as it stands now (the signer's
/// check, for example the one in `rightkit-owner-approvals`); a refusal there refuses the payment.
/// A proposal made on another computer is routed ([`Mandate::route`]) and touches nothing. On
/// the executor the verdict and the reservation are one step of [`MandateStore::update`]: the
/// journal holds the reservation when this returns [`Payment::Reserved`], and the payment runs
/// only then. A repeat of the same `effect_key` and amount returns the reservation already held.
pub fn reserve_payment<S: MandateStore + ?Sized>(
    store: &S,
    mandate_id: &str,
    effect_key: &str,
    proposal: &Proposal,
    executor_reachable: bool,
    signed: &dyn Fn(&Mandate) -> Result<(), Refusal>,
    now_ms: u64,
) -> Result<Payment, Refusal> {
    let Some(ledger) = store.get(mandate_id)? else {
        return Err(unknown_mandate());
    };
    match ledger.mandate.route(&proposal.computer, executor_reachable) {
        Route::Here => {}
        Route::Forward { executor } => return Ok(Payment::Forward { executor }),
        Route::Wait { executor } => return Ok(Payment::Wait { executor }),
    }
    signed(&ledger.mandate)?;
    let mut outcome = None;
    let found = store.update(mandate_id, &mut |ledger| {
        let reserved = ledger.reserve(effect_key, proposal, now_ms);
        let changed = reserved.is_ok();
        outcome = Some(reserved);
        changed
    })?;
    match (found, outcome) {
        (true, Some(Ok(reservation))) => Ok(Payment::Reserved(reservation)),
        (true, Some(Err(verdict))) => Ok(Payment::Refused(verdict)),
        _ => Err(unknown_mandate()),
    }
}

fn close_reservation<S: MandateStore + ?Sized>(
    store: &S,
    mandate_id: &str,
    close: &mut dyn FnMut(&mut MandateLedger) -> Result<Reservation, Refusal>,
) -> Result<Reservation, Refusal> {
    let mut outcome = None;
    let found = store.update(mandate_id, &mut |ledger| {
        let closed = close(ledger);
        let changed = closed.is_ok();
        outcome = Some(closed);
        changed
    })?;
    match (found, outcome) {
        (true, Some(closed)) => closed,
        _ => Err(unknown_mandate()),
    }
}

/// Settles the reservation `effect_key` of `mandate_id` after the payment happened, for
/// `actual_minor` ([`MandateLedger::settle`]), in the journal.
pub fn settle_payment<S: MandateStore + ?Sized>(
    store: &S,
    mandate_id: &str,
    effect_key: &str,
    actual_minor: u64,
) -> Result<Reservation, Refusal> {
    close_reservation(store, mandate_id, &mut |ledger| {
        ledger.settle(effect_key, actual_minor)
    })
}

/// Frees the reservation `effect_key` of `mandate_id` once the outside service shows the payment
/// did not happen ([`MandateLedger::release`]), in the journal. Never for an unknown outcome.
pub fn release_payment<S: MandateStore + ?Sized>(
    store: &S,
    mandate_id: &str,
    effect_key: &str,
) -> Result<Reservation, Refusal> {
    close_reservation(store, mandate_id, &mut |ledger| ledger.release(effect_key))
}

/// Where mandate ledgers live: the executor computer's journal, and only there. One writer is what
/// makes a reservation atomic, so an implementation keeps the ledgers on the executor and applies
/// [`MandateStore::update`] as one step.
pub trait MandateStore {
    /// Adds `ledger`. Its mandate id must be new (`mandate_exists`).
    fn insert(&self, ledger: &MandateLedger) -> std::result::Result<(), Refusal>;

    /// The ledger of the mandate `id`, or `None`.
    fn get(&self, id: &str) -> std::result::Result<Option<MandateLedger>, Refusal>;

    /// Applies `change` to the ledger of `id` as one step no other writer interleaves with, and
    /// makes the result durable before it returns when `change` returns `true` (a reservation is
    /// in the journal before the payment runs). `false` from `change` writes nothing. Returns
    /// whether the ledger exists.
    fn update(
        &self,
        id: &str,
        change: &mut dyn FnMut(&mut MandateLedger) -> bool,
    ) -> std::result::Result<bool, Refusal>;
}

/// Ledgers held in memory behind one lock: nothing on disk, and a restart forgets every
/// reservation. A host that must survive a restart implements [`MandateStore`] over its journal.
#[derive(Default)]
pub struct MemoryMandates {
    ledgers: Mutex<Vec<MandateLedger>>,
}

impl MemoryMandates {
    pub const fn new() -> MemoryMandates {
        MemoryMandates {
            ledgers: Mutex::new(Vec::new()),
        }
    }
}

impl MandateStore for MemoryMandates {
    fn insert(&self, ledger: &MandateLedger) -> std::result::Result<(), Refusal> {
        let mut ledgers = self.ledgers.lock().unwrap_or_else(|e| e.into_inner());
        if ledgers.iter().any(|l| l.mandate.id == ledger.mandate.id) {
            return Err(Refusal::new(
                "mandate_exists",
                "a mandate with this id is already in the journal",
            ));
        }
        ledgers.push(ledger.clone());
        Ok(())
    }

    fn get(&self, id: &str) -> std::result::Result<Option<MandateLedger>, Refusal> {
        let ledgers = self.ledgers.lock().unwrap_or_else(|e| e.into_inner());
        Ok(ledgers.iter().find(|l| l.mandate.id == id).cloned())
    }

    fn update(
        &self,
        id: &str,
        change: &mut dyn FnMut(&mut MandateLedger) -> bool,
    ) -> std::result::Result<bool, Refusal> {
        let mut ledgers = self.ledgers.lock().unwrap_or_else(|e| e.into_inner());
        let Some(ledger) = ledgers.iter_mut().find(|l| l.mandate.id == id) else {
            return Ok(false);
        };
        let mut working = ledger.clone();
        if change(&mut working) {
            *ledger = working;
        }
        Ok(true)
    }
}
