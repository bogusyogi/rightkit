//! The card provider behind the vault (Prana VLT-3, R5 B-05, blueprint AG-14): a one-time card capped
//! at the mandate's limit, or an agent-only card with its own ceiling.
//!
//! **No type in this module has a field that can hold a card number, a security code or a key.** A
//! provider answers an opaque card id, the last four digits at most and a ceiling; the number itself
//! stays in the provider's page and the vault's [`crate::vault_request::Actuator`]. Payment-method
//! setup happens on the provider's own page (a hosted form, see
//! [`crate::vault_request::ProtectedPurpose::PaymentMethodSetup`]); nothing here collects it. Your own
//! card number is never stored for this.
//!
//! This is the decision core of issuing and closing a card. It performs no I/O and names no provider:
//! the host supplies a [`CardProvider`] (the provider's API), a [`PaymentLedger`] (the mandate journal,
//! over `reserve_payment`, `settle_payment` and `release_payment` in `rightkit-approvals`) and a
//! [`SpendAuthority`] (the approval records). The provider is switched off by default
//! ([`CardProviderConfig::enabled`]).
//!
//! # Rules the core carries
//!
//! * Nothing moves money without a verified spend: [`CardIssuer::issue`] checks the approval through
//!   the [`SpendAuthority`] and reserves the amount in the mandate before the provider is asked to
//!   mint anything. Setup of a payment method alone permits no spend.
//! * One effect key is one card. A repeat of the same order returns the card already issued; a lost
//!   response leaves the slot unresolved and is never answered by minting a second card.
//! * A one-time card must be single use and capped at the approved limit; a card the provider returns
//!   outside that is deactivated and its reservation released only once the deactivation succeeded.
//! * A reservation is released only when the provider shows no charge happened and the card is
//!   deactivated. An unknown outcome stays reserved ([`Reconciled::Pending`]).
//! * A charge above the reservation is refused by the ledger and reported
//!   ([`CardProviderError::Overcharge`]); it is never settled as if it were fine.
//! * Errors carry no field value.

use std::collections::HashMap;
use std::sync::{Mutex, PoisonError};

use crate::vault_request::{
    CallerBinding, CardKind, CredentialKind, Destination, HandleAction, MoneyCap, PaymentMethodRef,
    SpendAuthority, SpendBinding, SpendVerdict, VaultHandle,
};

/// Most orders the issuer tracks at once. When full it refuses new orders rather than forget one.
pub const MAX_TRACKED_ORDERS: usize = 4096;
/// Longest id, in bytes.
pub const MAX_CARD_ID_BYTES: usize = 128;

/// The switch of the card provider. Off by default; the integration owner turns it on only after the
/// P-12 and P-42 journeys have a real provider decision (O10).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct CardProviderConfig {
    /// Whether any card is issued at all.
    pub enabled: bool,
}

/// Why an operation was refused. No variant carries a field value.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum CardProviderError {
    /// The card provider is switched off.
    #[error("the card provider is switched off")]
    Disabled,
    /// A field is missing or out of range. Names the field, never its value.
    #[error("invalid {what}: {reason}")]
    Invalid {
        what: &'static str,
        reason: &'static str,
    },
    /// The approval record does not exist.
    #[error("the spend approval is missing")]
    ApprovalMissing,
    /// The approval record does not match the order.
    #[error("the spend approval does not match the order")]
    ApprovalMismatch,
    /// The mandate refused the amount (over the limit, expired, wrong computer or not signed).
    #[error("the mandate refused the payment: {0}")]
    MandateRefused(&'static str),
    /// The provider declined to issue a card; nothing was issued and the reservation was released.
    #[error("the provider did not issue a card")]
    NotIssued,
    /// The provider's answer was lost or its card could not be made safe; the amount stays reserved
    /// and no further card is minted for this order.
    #[error("the order is unresolved; the amount stays reserved")]
    Unresolved,
    /// The provider returned a card outside the order (not single use, or a ceiling that is not
    /// the approved one). It was deactivated.
    #[error("the provider's card does not fit the order")]
    CardRejected,
    /// This effect key was already used for another order, or is already closed.
    #[error("this order was already handled")]
    AlreadyHandled,
    /// No such order is held.
    #[error("no such order")]
    UnknownOrder,
    /// The tracker is full of live orders.
    #[error("too many orders are open")]
    Busy,
    /// The provider charged more than was reserved; the ledger refused to settle it.
    #[error("the charge is above the reservation")]
    Overcharge,
    /// The ledger refused to record the outcome.
    #[error("the mandate ledger refused: {0}")]
    LedgerRefused(&'static str),
}

fn invalid(what: &'static str, reason: &'static str) -> CardProviderError {
    CardProviderError::Invalid { what, reason }
}

/// An id: 1 to 128 bytes of `A-Z a-z 0-9 - _ . :`. Ids are opaque random values.
fn check_id(what: &'static str, s: &str) -> Result<(), CardProviderError> {
    if s.is_empty() {
        return Err(invalid(what, "is empty"));
    }
    if s.len() > MAX_CARD_ID_BYTES {
        return Err(invalid(what, "is longer than 128 bytes"));
    }
    if !s
        .bytes()
        .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b':'))
    {
        return Err(invalid(what, "has a character outside A-Z a-z 0-9 - _ . :"));
    }
    Ok(())
}

fn check_cap(what: &'static str, cap: &MoneyCap) -> Result<(), CardProviderError> {
    if cap.currency.len() != 3 || !cap.currency.bytes().all(|b| b.is_ascii_uppercase()) {
        return Err(invalid(what, "currency is not three uppercase letters"));
    }
    if cap.max_minor_units == 0 {
        return Err(invalid(what, "is zero"));
    }
    Ok(())
}

fn check_last4(last4: &Option<String>) -> Result<(), CardProviderError> {
    match last4 {
        Some(l) if l.len() != 4 || !l.bytes().all(|b| b.is_ascii_digit()) => {
            Err(invalid("card last four", "is not four digits"))
        }
        _ => Ok(()),
    }
}

/// One purchase to pay for with a card.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CardOrder {
    /// Idempotency key of the effect: one key, one card, one charge. The mandate reservation and the
    /// provider both use it.
    pub effect_key: String,
    pub kind: CardKind,
    /// The approval, the merchant and the limit the person approved.
    pub spend: SpendBinding,
    /// The total to reserve, in minor units of the limit's currency. Not above the limit.
    pub amount: MoneyCap,
}

impl CardOrder {
    fn check(&self) -> Result<(), CardProviderError> {
        check_id("effect key", &self.effect_key)?;
        check_id("approval id", &self.spend.approval_id)?;
        let d = &self.spend.approval_digest;
        if d.len() != 64 || !d.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f')) {
            return Err(invalid("approval digest", "is not a SHA-256 hex digest"));
        }
        check_cap("spend limit", &self.spend.limit)?;
        check_cap("amount", &self.amount)?;
        if self.amount.currency != self.spend.limit.currency {
            return Err(invalid("amount", "is in another currency than the limit"));
        }
        if self.amount.max_minor_units > self.spend.limit.max_minor_units {
            return Err(invalid("amount", "is above the approved limit"));
        }
        Ok(())
    }
}

/// What the provider is asked to mint. No card data goes in; the provider holds the number.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ProviderIssue {
    /// The provider's own idempotency key: asking twice with it returns one card.
    pub effect_key: String,
    pub kind: CardKind,
    /// The ceiling to set on the card.
    pub cap: MoneyCap,
    /// The merchant the card is restricted to, where the provider can restrict it.
    pub merchant: Destination,
}

/// A card the provider issued. It holds an opaque id, the last four digits at most and the limits;
/// never a number or a code.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ProviderCard {
    /// The provider's opaque id for the card.
    pub provider_card_id: String,
    pub last4: Option<String>,
    /// The most the card can ever be charged.
    pub ceiling: MoneyCap,
    /// True when the provider closes the card after one charge.
    pub single_use: bool,
    pub expires_at_ms: u64,
}

/// Why the provider failed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ProviderFailure {
    /// Nothing was issued (declined, refused before sending, or the provider says it has no card).
    NotIssued,
    /// The outcome is not known (a lost response, a timeout).
    Unknown,
}

/// What the provider shows of the charges on a card.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ChargeState {
    /// The provider shows no charge and no pending authorisation.
    NotCharged,
    /// Charged once, for this many minor units of the order's currency.
    Charged { minor_units: u64 },
    /// The provider does not know, or did not answer.
    Unknown,
}

/// The provider's API. The host implements it; the implementation never returns a card number.
pub trait CardProvider: Send + Sync {
    /// Mint a card. Asking again with the same [`ProviderIssue::effect_key`] returns the same card.
    fn issue(&self, order: &ProviderIssue) -> Result<ProviderCard, ProviderFailure>;
    /// The card minted for `effect_key`, if one exists, after a lost response.
    fn find_card(&self, effect_key: &str) -> Result<Option<ProviderCard>, ProviderFailure>;
    /// Close the card so no later charge can succeed.
    fn deactivate(&self, provider_card_id: &str) -> Result<(), ProviderFailure>;
    /// The charges the provider shows for the card minted under `effect_key`.
    fn charge_state(&self, effect_key: &str) -> ChargeState;
}

/// Why the mandate ledger refused. A static code only.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct LedgerRefusal(pub &'static str);

/// The mandate journal. The host implements it over `reserve_payment`, `settle_payment` and
/// `release_payment` in `rightkit-approvals`.
pub trait PaymentLedger: Send + Sync {
    /// Reserve `amount` for `effect_key` under the mandate. Repeating the same key and amount returns
    /// the reservation already held. A refusal means the payment must ask the person.
    fn reserve(
        &self,
        caller: &CallerBinding,
        effect_key: &str,
        merchant: &Destination,
        amount: &MoneyCap,
    ) -> Result<(), LedgerRefusal>;
    /// Settle the reservation for what was actually charged.
    fn settle(&self, effect_key: &str, actual_minor_units: u64) -> Result<(), LedgerRefusal>;
    /// Free the reservation; only once the provider shows the payment did not happen.
    fn release(&self, effect_key: &str) -> Result<(), LedgerRefusal>;
}

/// A card ready for the vault to store behind a handle. It holds no number.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct IssuedCard {
    pub effect_key: String,
    pub kind: CardKind,
    pub provider_card_id: String,
    pub last4: Option<String>,
    pub ceiling: MoneyCap,
    pub expires_at_ms: u64,
}

impl IssuedCard {
    /// The agent-visible reference for this card under the vault handle `handle_id`. It is not an
    /// approval to spend: filling it still needs a [`SpendBinding`].
    pub fn payment_method_ref(
        &self,
        handle_id: &str,
    ) -> Result<PaymentMethodRef, CardProviderError> {
        check_id("handle id", handle_id)?;
        let display = match &self.last4 {
            Some(l) => format!("Card ending {l}"),
            None => "Card".to_string(),
        };
        Ok(PaymentMethodRef {
            handle: VaultHandle {
                id: handle_id.to_string(),
                kind: CredentialKind::PaymentMethod,
                label: display.clone(),
                allowed_action: HandleAction::FillCard,
            },
            kind: self.kind,
            display,
            last4: self.last4.clone(),
            ceiling: self.ceiling.clone(),
        })
    }
}

/// How a card's order ended.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Reconciled {
    /// Charged once; the reservation was settled to the actual amount.
    Settled {
        minor_units: u64,
        /// False when the provider did not confirm the card closed; retry [`CardIssuer::close_card`].
        card_deactivated: bool,
    },
    /// No charge happened and the card is closed; the reservation was released.
    Released,
    /// The outcome is not known, or the card could not be closed; the amount stays reserved.
    Pending,
}

#[derive(Clone, Debug)]
enum Slot {
    Issuing,
    Unresolved(CardOrder),
    Live {
        card: ProviderCard,
        order: CardOrder,
    },
    /// Charged and settled, but the provider has not confirmed the card closed.
    SettledOpen(ProviderCard),
    Closed,
}

/// Issues and closes cards for approved, reserved purchases.
pub struct CardIssuer {
    config: CardProviderConfig,
    provider: Box<dyn CardProvider>,
    ledger: Box<dyn PaymentLedger>,
    spend: Box<dyn SpendAuthority>,
    slots: Mutex<HashMap<String, Slot>>,
}

impl std::fmt::Debug for CardIssuer {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("CardIssuer")
            .field("enabled", &self.config.enabled)
            .finish_non_exhaustive()
    }
}

impl CardIssuer {
    pub fn new(
        config: CardProviderConfig,
        provider: Box<dyn CardProvider>,
        ledger: Box<dyn PaymentLedger>,
        spend: Box<dyn SpendAuthority>,
    ) -> Self {
        Self {
            config,
            provider,
            ledger,
            spend,
            slots: Mutex::new(HashMap::new()),
        }
    }

    fn slots(&self) -> std::sync::MutexGuard<'_, HashMap<String, Slot>> {
        self.slots.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn set(&self, key: &str, slot: Slot) {
        self.slots().insert(key.to_string(), slot);
    }

    /// Issue the card for one approved purchase: verify the approval, reserve the amount in the
    /// mandate, then mint. A repeat of the same order returns the card already issued.
    pub fn issue(
        &self,
        caller: &CallerBinding,
        order: &CardOrder,
        now_ms: u64,
    ) -> Result<IssuedCard, CardProviderError> {
        if !self.config.enabled {
            return Err(CardProviderError::Disabled);
        }
        order.check()?;
        match self.spend.verify(caller, &order.spend, now_ms) {
            SpendVerdict::Valid => {}
            SpendVerdict::Missing => return Err(CardProviderError::ApprovalMissing),
            SpendVerdict::Mismatch => return Err(CardProviderError::ApprovalMismatch),
        }
        {
            let mut slots = self.slots();
            match slots.get(&order.effect_key) {
                Some(Slot::Live { card, order: held }) if held == order => {
                    return Ok(issued(order, card));
                }
                Some(Slot::Unresolved(_)) => return Err(CardProviderError::Unresolved),
                Some(_) => return Err(CardProviderError::AlreadyHandled),
                None => {}
            }
            // A closed order stays, so its key can never mint again; it does not count as open.
            let open = slots
                .values()
                .filter(|s| !matches!(s, Slot::Closed))
                .count();
            if open >= MAX_TRACKED_ORDERS {
                return Err(CardProviderError::Busy);
            }
            slots.insert(order.effect_key.clone(), Slot::Issuing);
        }
        if let Err(LedgerRefusal(code)) = self.ledger.reserve(
            caller,
            &order.effect_key,
            &order.spend.merchant,
            &order.amount,
        ) {
            self.slots().remove(&order.effect_key);
            return Err(CardProviderError::MandateRefused(code));
        }
        let request = ProviderIssue {
            effect_key: order.effect_key.clone(),
            kind: order.kind,
            cap: order.amount.clone(),
            merchant: order.spend.merchant.clone(),
        };
        match self.provider.issue(&request) {
            Ok(card) => self.accept(order, card),
            Err(ProviderFailure::NotIssued) => self.release_unissued(order),
            Err(ProviderFailure::Unknown) => {
                self.set(&order.effect_key, Slot::Unresolved(order.clone()));
                Err(CardProviderError::Unresolved)
            }
        }
    }

    fn release_unissued(&self, order: &CardOrder) -> Result<IssuedCard, CardProviderError> {
        if self.ledger.release(&order.effect_key).is_ok() {
            self.set(&order.effect_key, Slot::Closed);
            Err(CardProviderError::NotIssued)
        } else {
            self.set(&order.effect_key, Slot::Unresolved(order.clone()));
            Err(CardProviderError::Unresolved)
        }
    }

    fn card_fits(order: &CardOrder, card: &ProviderCard) -> bool {
        if check_id("provider card id", &card.provider_card_id).is_err()
            || check_last4(&card.last4).is_err()
            || check_cap("card ceiling", &card.ceiling).is_err()
            || card.ceiling.currency != order.amount.currency
            || card.ceiling.max_minor_units < order.amount.max_minor_units
        {
            return false;
        }
        match order.kind {
            CardKind::OneTime => {
                card.single_use && card.ceiling.max_minor_units <= order.spend.limit.max_minor_units
            }
            CardKind::AgentOnly => true,
        }
    }

    fn accept(
        &self,
        order: &CardOrder,
        card: ProviderCard,
    ) -> Result<IssuedCard, CardProviderError> {
        if Self::card_fits(order, &card) {
            let out = issued(order, &card);
            self.set(
                &order.effect_key,
                Slot::Live {
                    card,
                    order: order.clone(),
                },
            );
            return Ok(out);
        }
        let closable = check_id("provider card id", &card.provider_card_id).is_ok()
            && self.provider.deactivate(&card.provider_card_id).is_ok();
        if closable && self.ledger.release(&order.effect_key).is_ok() {
            self.set(&order.effect_key, Slot::Closed);
            Err(CardProviderError::CardRejected)
        } else {
            self.set(&order.effect_key, Slot::Unresolved(order.clone()));
            Err(CardProviderError::Unresolved)
        }
    }

    /// Settle an unresolved order after a lost response: ask the provider whether it minted a card.
    /// A card found goes through the same checks as a fresh one; none found releases the amount.
    pub fn recover(&self, effect_key: &str) -> Result<IssuedCard, CardProviderError> {
        if !self.config.enabled {
            return Err(CardProviderError::Disabled);
        }
        let order = match self.slots().get(effect_key) {
            Some(Slot::Unresolved(order)) => order.clone(),
            _ => return Err(CardProviderError::UnknownOrder),
        };
        match self.provider.find_card(effect_key) {
            Ok(Some(card)) => self.accept(&order, card),
            Ok(None) => self.release_unissued(&order),
            Err(_) => Err(CardProviderError::Unresolved),
        }
    }

    /// Close the card of a live order, or of a settled one whose card is still open, so no later
    /// charge can succeed.
    pub fn close_card(&self, effect_key: &str) -> Result<(), CardProviderError> {
        let (id, settled) = match self.slots().get(effect_key) {
            Some(Slot::Live { card, .. }) => (card.provider_card_id.clone(), false),
            Some(Slot::SettledOpen(card)) => (card.provider_card_id.clone(), true),
            _ => return Err(CardProviderError::UnknownOrder),
        };
        self.provider
            .deactivate(&id)
            .map_err(|_| CardProviderError::Unresolved)?;
        if settled {
            self.set(effect_key, Slot::Closed);
        }
        Ok(())
    }

    /// End a live order from what the provider shows. A charge settles the reservation to the actual
    /// amount; no charge releases it once the card is closed; anything else leaves it reserved.
    pub fn reconcile(&self, effect_key: &str) -> Result<Reconciled, CardProviderError> {
        let (card, order) = match self.slots().get(effect_key) {
            Some(Slot::Live { card, order }) => (card.clone(), order.clone()),
            _ => return Err(CardProviderError::UnknownOrder),
        };
        // The card is closed before the answer is final, then read again: a charge can land between
        // the first read and the close.
        let (state, card_deactivated) = match self.provider.charge_state(effect_key) {
            ChargeState::Unknown => return Ok(Reconciled::Pending),
            first => {
                if self.provider.deactivate(&card.provider_card_id).is_err() {
                    (first, false)
                } else {
                    match (first, self.provider.charge_state(effect_key)) {
                        (ChargeState::Charged { .. }, ChargeState::NotCharged) => {
                            return Ok(Reconciled::Pending)
                        }
                        (_, last) => (last, true),
                    }
                }
            }
        };
        match state {
            ChargeState::Charged { minor_units } => {
                if minor_units > order.amount.max_minor_units {
                    return Err(CardProviderError::Overcharge);
                }
                self.ledger
                    .settle(effect_key, minor_units)
                    .map_err(|LedgerRefusal(code)| CardProviderError::LedgerRefused(code))?;
                let slot = if card_deactivated {
                    Slot::Closed
                } else {
                    Slot::SettledOpen(card)
                };
                self.set(effect_key, slot);
                Ok(Reconciled::Settled {
                    minor_units,
                    card_deactivated,
                })
            }
            ChargeState::NotCharged if card_deactivated => {
                self.ledger
                    .release(effect_key)
                    .map_err(|LedgerRefusal(code)| CardProviderError::LedgerRefused(code))?;
                self.set(effect_key, Slot::Closed);
                Ok(Reconciled::Released)
            }
            ChargeState::NotCharged | ChargeState::Unknown => Ok(Reconciled::Pending),
        }
    }
}

fn issued(order: &CardOrder, card: &ProviderCard) -> IssuedCard {
    IssuedCard {
        effect_key: order.effect_key.clone(),
        kind: order.kind,
        provider_card_id: card.provider_card_id.clone(),
        last4: card.last4.clone(),
        ceiling: card.ceiling.clone(),
        expires_at_ms: card.expires_at_ms,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;

    /// What the provider shows before and after the card is closed.
    #[derive(Clone)]
    struct Shown {
        charges: Arc<Mutex<(ChargeState, ChargeState)>>,
        closed: Arc<Mutex<Vec<String>>>,
        released: Arc<Mutex<Vec<String>>>,
        /// The provider refuses to close a card.
        stuck: Arc<Mutex<bool>>,
    }

    impl CardProvider for Shown {
        fn issue(&self, order: &ProviderIssue) -> Result<ProviderCard, ProviderFailure> {
            Ok(ProviderCard {
                provider_card_id: order.effect_key.clone(),
                last4: None,
                ceiling: order.cap.clone(),
                single_use: true,
                expires_at_ms: 10,
            })
        }
        fn find_card(&self, _: &str) -> Result<Option<ProviderCard>, ProviderFailure> {
            Ok(None)
        }
        fn deactivate(&self, id: &str) -> Result<(), ProviderFailure> {
            if *self.stuck.lock().unwrap() {
                return Err(ProviderFailure::Unknown);
            }
            self.closed.lock().unwrap().push(id.to_string());
            Ok(())
        }
        fn charge_state(&self, key: &str) -> ChargeState {
            let shown = *self.charges.lock().unwrap();
            if self.closed.lock().unwrap().iter().any(|id| id == key) {
                shown.1
            } else {
                shown.0
            }
        }
    }

    impl PaymentLedger for Shown {
        fn reserve(
            &self,
            _: &CallerBinding,
            _: &str,
            _: &Destination,
            _: &MoneyCap,
        ) -> Result<(), LedgerRefusal> {
            Ok(())
        }
        fn settle(&self, _: &str, _: u64) -> Result<(), LedgerRefusal> {
            Ok(())
        }
        fn release(&self, key: &str) -> Result<(), LedgerRefusal> {
            self.released.lock().unwrap().push(key.to_string());
            Ok(())
        }
    }

    impl SpendAuthority for Shown {
        fn verify(&self, _: &CallerBinding, _: &SpendBinding, _: u64) -> SpendVerdict {
            SpendVerdict::Valid
        }
    }

    fn rig(before: ChargeState, after: ChargeState) -> (CardIssuer, Shown) {
        let shown = Shown {
            charges: Arc::new(Mutex::new((before, after))),
            closed: Arc::default(),
            released: Arc::default(),
            stuck: Arc::default(),
        };
        let issuer = CardIssuer::new(
            CardProviderConfig { enabled: true },
            Box::new(shown.clone()),
            Box::new(shown.clone()),
            Box::new(shown.clone()),
        );
        (issuer, shown)
    }

    fn issue(issuer: &CardIssuer, key: &str) -> Result<IssuedCard, CardProviderError> {
        let cap = MoneyCap {
            currency: "USD".into(),
            max_minor_units: 500,
        };
        let caller = CallerBinding {
            owner: "o".into(),
            agent_id: "a".into(),
            task_id: "t".into(),
            attempt: 1,
            policy_epoch: 1,
        };
        let order = CardOrder {
            effect_key: key.into(),
            kind: CardKind::OneTime,
            spend: SpendBinding {
                approval_id: "approval".into(),
                approval_digest: "a".repeat(64),
                merchant: Destination::new("shop.example.com", None, None).unwrap(),
                limit: cap.clone(),
            },
            amount: cap,
        };
        issuer.issue(&caller, &order, 1)
    }

    #[test]
    fn a_charge_that_lands_before_the_close_is_not_released() {
        let (issuer, shown) = rig(
            ChargeState::NotCharged,
            ChargeState::Charged { minor_units: 400 },
        );
        issue(&issuer, "k").unwrap();
        assert_eq!(
            issuer.reconcile("k"),
            Ok(Reconciled::Settled {
                minor_units: 400,
                card_deactivated: true
            })
        );
        assert!(shown.released.lock().unwrap().is_empty());
    }

    #[test]
    fn an_overcharged_card_is_closed() {
        let over = ChargeState::Charged { minor_units: 501 };
        let (issuer, shown) = rig(over, over);
        issue(&issuer, "k").unwrap();
        assert_eq!(issuer.reconcile("k"), Err(CardProviderError::Overcharge));
        assert_eq!(*shown.closed.lock().unwrap(), vec!["k".to_string()]);
    }

    #[test]
    fn a_settled_card_that_did_not_close_can_be_closed_later() {
        let paid = ChargeState::Charged { minor_units: 400 };
        let (issuer, shown) = rig(paid, paid);
        issue(&issuer, "k").unwrap();
        *shown.stuck.lock().unwrap() = true;
        assert_eq!(
            issuer.reconcile("k"),
            Ok(Reconciled::Settled {
                minor_units: 400,
                card_deactivated: false
            })
        );
        assert_eq!(issuer.close_card("k"), Err(CardProviderError::Unresolved));
        *shown.stuck.lock().unwrap() = false;
        assert_eq!(issuer.close_card("k"), Ok(()));
        assert_eq!(*shown.closed.lock().unwrap(), vec!["k".to_string()]);
        // Settled once: the order cannot be reconciled again.
        assert_eq!(issuer.reconcile("k"), Err(CardProviderError::UnknownOrder));
    }

    #[test]
    fn closed_orders_free_the_tracker_and_keep_their_keys() {
        let (issuer, _) = rig(ChargeState::NotCharged, ChargeState::NotCharged);
        for n in 0..MAX_TRACKED_ORDERS {
            issue(&issuer, &format!("k{n}")).unwrap();
            issuer.reconcile(&format!("k{n}")).unwrap();
        }
        issue(&issuer, "one-more").unwrap();
        assert_eq!(issue(&issuer, "k0"), Err(CardProviderError::AlreadyHandled));
    }
}
