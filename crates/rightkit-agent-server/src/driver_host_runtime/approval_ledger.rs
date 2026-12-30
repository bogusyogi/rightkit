//! What happened to each control request a vendor process sent, so every one is answered at
//! most once and a withdrawn approval is never approved.

use std::collections::{HashMap, VecDeque};
use std::sync::{Arc, Mutex, MutexGuard};
use tokio::sync::watch;

/// Withdrawn call ids kept for refusing late decisions.
const MAX_WITHDRAWN_CALLS: usize = 4096;

#[derive(Clone, Copy, PartialEq, Eq)]
enum State {
    Open,
    Answered,
    Withdrawn,
}

pub(crate) struct Request {
    state: State,
    /// The approval card's call id, once a card was asked for.
    call_id: Option<String>,
    withdrawn: watch::Sender<bool>,
}

impl Request {
    fn open() -> Self {
        Self {
            state: State::Open,
            call_id: None,
            withdrawn: watch::channel(false).0,
        }
    }
}

#[derive(Default)]
struct Inner {
    /// `(binding id, control request id)`.
    requests: HashMap<(String, String), Request>,
    withdrawn_calls: VecDeque<String>,
}

impl Inner {
    fn refuse_call(&mut self, call_id: String) {
        if !self.withdrawn_calls.contains(&call_id) {
            self.withdrawn_calls.push_back(call_id);
            if self.withdrawn_calls.len() > MAX_WITHDRAWN_CALLS {
                self.withdrawn_calls.pop_front();
            }
        }
    }
}

fn key(binding_id: &str, request_id: &str) -> (String, String) {
    (binding_id.to_string(), request_id.to_string())
}

#[derive(Clone, Default)]
pub(crate) struct ApprovalLedger(Arc<Mutex<Inner>>);

impl ApprovalLedger {
    fn lock(&self) -> MutexGuard<'_, Inner> {
        self.0
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    /// Note a request. `false` when this id was already seen: it gets no second card or answer.
    pub(crate) fn register(&self, binding_id: &str, request_id: &str) -> bool {
        let mut inner = self.lock();
        let key = key(binding_id, request_id);
        if inner.requests.contains_key(&key) {
            return false;
        }
        inner.requests.insert(key, Request::open());
        true
    }

    /// Tie the request to its card. The receiver turns `true` when the CLI withdraws it.
    pub(crate) fn bind_call(
        &self,
        binding_id: &str,
        request_id: &str,
        call_id: &str,
    ) -> watch::Receiver<bool> {
        let mut inner = self.lock();
        let request = inner
            .requests
            .entry(key(binding_id, request_id))
            .or_insert_with(Request::open);
        request.call_id = Some(call_id.to_string());
        let (state, receiver) = (request.state, request.withdrawn.subscribe());
        match state {
            State::Withdrawn => inner.refuse_call(call_id.to_string()),
            // The CLI asks again about a call it withdrew earlier: a new, open card.
            State::Open => inner.withdrawn_calls.retain(|id| id != call_id),
            State::Answered => {}
        }
        receiver
    }

    /// The CLI withdrew the request. An answered or unknown id is ignored.
    pub(crate) fn withdraw(&self, binding_id: &str, request_id: &str) {
        let mut inner = self.lock();
        let Some(request) = inner.requests.get_mut(&key(binding_id, request_id)) else {
            return;
        };
        if request.state != State::Open {
            return;
        }
        request.state = State::Withdrawn;
        request.withdrawn.send_replace(true);
        if let Some(call_id) = request.call_id.clone() {
            inner.refuse_call(call_id);
        }
    }

    /// Take the right to write the one answer to a request.
    pub(crate) fn claim_answer(&self, binding_id: &str, request_id: &str) -> bool {
        let mut inner = self.lock();
        let request = inner
            .requests
            .entry(key(binding_id, request_id))
            .or_insert_with(Request::open);
        if request.state != State::Open {
            return false;
        }
        request.state = State::Answered;
        true
    }

    /// Run `decide` (a user decision taking the pending card) unless the card was withdrawn.
    /// Both happen under one lock, so a withdrawal cannot slip between them.
    pub(crate) fn unless_withdrawn<T>(
        &self,
        call_id: &str,
        decide: impl FnOnce() -> T,
    ) -> Option<T> {
        let inner = self.lock();
        if inner.withdrawn_calls.iter().any(|id| id == call_id) {
            return None;
        }
        Some(decide())
    }

    /// A new process for this binding: what the old one asked has expired.
    pub(crate) fn forget_binding(&self, binding_id: &str) {
        let mut inner = self.lock();
        let gone: Vec<(String, String)> = inner
            .requests
            .keys()
            .filter(|(binding, _)| binding == binding_id)
            .cloned()
            .collect();
        for key in gone {
            if let Some(request) = inner.requests.remove(&key) {
                if request.state == State::Open {
                    if let Some(call_id) = request.call_id {
                        inner.refuse_call(call_id);
                    }
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_withdrawn_request_gets_no_answer_and_no_late_decision() {
        let ledger = ApprovalLedger::default();
        assert!(ledger.register("b", "r1"));
        let withdrawn = ledger.bind_call("b", "r1", "call-1");
        ledger.withdraw("b", "r1");
        assert!(*withdrawn.borrow());
        assert!(!ledger.claim_answer("b", "r1"));
        assert_eq!(ledger.unless_withdrawn("call-1", || ()), None);
    }

    #[test]
    fn a_withdrawal_before_the_card_still_refuses_it() {
        let ledger = ApprovalLedger::default();
        assert!(ledger.register("b", "r1"));
        ledger.withdraw("b", "r1");
        assert!(*ledger.bind_call("b", "r1", "call-1").borrow());
        assert_eq!(ledger.unless_withdrawn("call-1", || ()), None);
    }

    #[test]
    fn each_control_request_is_answered_once() {
        let ledger = ApprovalLedger::default();
        assert!(ledger.register("b", "r1"));
        assert!(!ledger.register("b", "r1"));
        assert!(ledger.claim_answer("b", "r1"));
        assert!(!ledger.claim_answer("b", "r1"));
        ledger.withdraw("b", "r1");
        assert_eq!(ledger.unless_withdrawn("call-1", || ()), Some(()));
    }
}
