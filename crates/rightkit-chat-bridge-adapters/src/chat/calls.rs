//! Durable chat calls: the owner calls another chat, a new model chat or a registered agent, and
//! the answer lands on the card it was asked from.
//!
//! Every call is one [`CallRecord`] under one call id, kept in `calls/calls.json` in Chat folder
//! (atomic writes under the store's cross-process lock). A call is marked `running` on disk before
//! its adapter is asked, so it is sent at most once: after a restart or an unclear answer it is
//! `unknown` until a result for the same id arrives ([`Calls::settle`]).
//!
//! First slice: only the owner's calls run. A call an agent asks for is a proposal until the owner
//! approves it, the only authorities are read-only and no-tools (the adapter enforces them), a
//! call made from inside a call is refused, and nothing fans out.

use super::call_adapters::REPLY_TTL;
use super::store::Store;
use serde::Deserialize;
use serde::Serialize;
use std::collections::BTreeMap;
use std::io;

/// The version of [`CallTarget`] this build writes and reads.
pub const TARGET_VERSION: u32 = 1;

/// The longest brief, in bytes.
pub const MAX_BRIEF_BYTES: usize = 64 * 1024;

/// Finished and landed calls kept; older ones are dropped.
pub const KEPT_FINISHED: usize = 500;

pub const FILE: &str = "calls.json";

/// What a call goes to.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Target {
    /// That exact conversation; never replaced by another one.
    ExistingSession {
        device: String,
        session_id: String,
        generation: String,
    },
    /// A fresh side chat on a configured model.
    NewModelChat {
        provider: String,
        profile: String,
        model: String,
    },
    /// A registered agent at a pinned configuration revision.
    RegisteredAgent { agent_id: String, revision: String },
}

/// A [`Target`] with its format version: `{"version":1,"kind":"existing_session",...}`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CallTarget {
    pub version: u32,
    #[serde(flatten)]
    pub target: Target,
}

impl CallTarget {
    pub fn new(target: Target) -> CallTarget {
        CallTarget {
            version: TARGET_VERSION,
            target,
        }
    }

    /// What may have only one call in flight. A session's generation and an agent's revision are
    /// left out: they are still the same session and the same agent.
    pub fn busy_key(&self) -> String {
        match &self.target {
            Target::ExistingSession {
                device, session_id, ..
            } => format!("s\0{device}\0{session_id}"),
            Target::NewModelChat {
                provider,
                profile,
                model,
            } => format!("m\0{provider}\0{profile}\0{model}"),
            Target::RegisteredAgent { agent_id, .. } => format!("a\0{agent_id}"),
        }
    }
}

/// Who asked for a call. The host sets this from how the request reached it, never from text.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Requester {
    Owner,
    Agent,
}

/// The conversation a call was made from.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Origin {
    pub device: String,
    pub session_id: String,
    pub requester: Requester,
}

/// What the called side may do. Nothing wider exists in this slice.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Authority {
    NoTools,
    ReadOnly,
}

/// The call as asked for. Asking again with the same id and the same contents is the same call.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CallIntent {
    pub call_id: String,
    pub origin: Origin,
    pub parent_thread: String,
    /// The message whose card shows the answer.
    pub parent_message: String,
    pub target: CallTarget,
    pub brief: String,
    /// Only what was explicitly shared; no transcript or memory goes along.
    pub context: Vec<String>,
    pub expires_ms: u64,
    pub authority: Authority,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CallState {
    Proposed,
    Queued,
    Running,
    Answered,
    Refused,
    Expired,
    Unknown,
}

impl CallState {
    pub fn is_final(self) -> bool {
        matches!(self, Self::Answered | Self::Refused | Self::Expired)
    }
}

/// The conversation that actually did the work, as the adapter reports it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Execution {
    pub device: String,
    pub session_id: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CallRecord {
    #[serde(flatten)]
    pub intent: CallIntent,
    pub created_ms: u64,
    pub state: CallState,
    pub execution: Option<Execution>,
    /// The answer of an `answered` call.
    pub answer: Option<String>,
    /// Why a call was refused or is unknown.
    pub reason: Option<String>,
    /// The final state has been handed to the card ([`Calls::land`]).
    pub landed: bool,
}

impl CallRecord {
    /// Whether nothing more can happen to the call. An `unknown` new chat or agent has no
    /// process left to answer; an `unknown` existing session may reply until the call's return
    /// address has expired.
    pub fn is_final(&self, now_ms: u64) -> bool {
        match (self.state, &self.intent.target.target) {
            (CallState::Unknown, Target::ExistingSession { .. }) => {
                let replies = u64::try_from(REPLY_TTL.as_millis()).unwrap_or(u64::MAX);
                now_ms >= self.intent.expires_ms.saturating_add(replies)
            }
            (CallState::Unknown, _) => true,
            (state, _) => state.is_final(),
        }
    }
}

/// What became of a call, from the adapter or from a later readback.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Outcome {
    Answered(String),
    Refused(String),
    /// Nothing was handed over because the target is busy: the call stays queued.
    Busy,
    /// It may or may not have arrived. It is never sent again.
    Unknown(String),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CallReport {
    pub execution: Option<Execution>,
    pub outcome: Outcome,
}

/// Carries a call to its target. An implementation must enforce the record's [`Authority`], send
/// only the brief and context, and never substitute another target.
pub trait CallAdapter {
    fn call(&self, record: &CallRecord) -> CallReport;
}

#[derive(Debug, thiserror::Error)]
pub enum CallError {
    #[error("Chat is off on this computer")]
    ChatOff,
    #[error("no such call")]
    NotFound,
    #[error("invalid call: {0}")]
    Invalid(&'static str),
    #[error("refused: {0}")]
    Refused(&'static str),
    #[error("the call is {0:?}")]
    State(CallState),
    #[error(transparent)]
    Io(#[from] io::Error),
}

#[derive(Debug, Default, Serialize, Deserialize)]
pub struct Book {
    pub calls: BTreeMap<String, CallRecord>,
}

impl Book {
    /// Apply expiry: a call never sent is `expired`; one sent and not answered is `unknown`.
    pub fn expire(&mut self, now_ms: u64) {
        for call in self.calls.values_mut() {
            if now_ms < call.intent.expires_ms {
                continue;
            }
            match call.state {
                CallState::Proposed | CallState::Queued => call.state = CallState::Expired,
                CallState::Running => {
                    call.state = CallState::Unknown;
                    call.reason = Some("no answer before the call expired".into());
                }
                _ => {}
            }
        }
    }

    pub fn prune(&mut self) {
        let mut done: Vec<(u64, String)> = self
            .calls
            .values()
            .filter(|c| c.landed)
            .map(|c| (c.created_ms, c.intent.call_id.clone()))
            .collect();
        done.sort();
        let extra = done.len().saturating_sub(KEPT_FINISHED);
        for (_, id) in done.into_iter().take(extra) {
            self.calls.remove(&id);
        }
    }

    pub fn get_mut(&mut self, call_id: &str) -> Result<&mut CallRecord, CallError> {
        self.calls.get_mut(call_id).ok_or(CallError::NotFound)
    }

    /// Whether an earlier call holds the target of `call`, or waits for it ahead of `call`.
    pub fn target_taken(&self, call: &CallRecord, now_ms: u64) -> bool {
        let key = call.intent.target.busy_key();
        let order = (call.created_ms, &call.intent.call_id);
        self.calls.values().any(|other| {
            other.intent.call_id != call.intent.call_id
                && other.intent.target.busy_key() == key
                && match other.state {
                    CallState::Running => true,
                    CallState::Unknown => {
                        matches!(other.intent.target.target, Target::ExistingSession { .. })
                            && now_ms < other.intent.expires_ms
                    }
                    CallState::Queued => (other.created_ms, &other.intent.call_id) < order,
                    _ => false,
                }
        })
    }

    /// Whether an agent asking from `origin` is itself working on a call.
    pub fn inside_a_call(&self, origin: &Origin) -> bool {
        let here =
            |device: &str, session: &str| device == origin.device && session == origin.session_id;
        self.calls.values().any(|call| {
            let child = call
                .execution
                .as_ref()
                .is_some_and(|e| here(&e.device, &e.session_id));
            let called = matches!(call.state, CallState::Running | CallState::Unknown)
                && matches!(&call.intent.target.target, Target::ExistingSession { device, session_id, .. }
                    if here(device, session_id));
            // A session called by name answers from its own conversation, which is only "inside"
            // the call while the call is open; a child chat made for a call always is.
            called
                || (child
                    && (!matches!(call.intent.target.target, Target::ExistingSession { .. })
                        || !call.state.is_final()))
        })
    }

    pub fn admit(&self, intent: &CallIntent, now_ms: u64) -> Result<(), CallError> {
        let open = self.calls.values().filter(|c| !c.is_final(now_ms));
        for other in open {
            let same_origin = other.intent.origin.device == intent.origin.device
                && other.intent.origin.session_id == intent.origin.session_id;
            if same_origin && other.intent.parent_message == intent.parent_message {
                return Err(CallError::Refused("this message already has an open call"));
            }
            if same_origin && intent.origin.requester == Requester::Agent {
                return Err(CallError::Refused("this chat already has an open call"));
            }
        }
        if intent.origin.requester == Requester::Agent && self.inside_a_call(&intent.origin) {
            return Err(CallError::Refused(
                "a call cannot be made from inside a call",
            ));
        }
        if let Target::ExistingSession {
            device, session_id, ..
        } = &intent.target.target
            && *device == intent.origin.device
            && *session_id == intent.origin.session_id
        {
            return Err(CallError::Refused("a chat cannot call itself"));
        }
        Ok(())
    }
}

pub fn check(intent: &CallIntent, now_ms: u64) -> Result<(), CallError> {
    if intent.call_id.is_empty() || intent.parent_message.is_empty() {
        return Err(CallError::Invalid(
            "call id and parent message are required",
        ));
    }
    if intent.target.version != TARGET_VERSION {
        return Err(CallError::Invalid("unknown target version"));
    }
    if intent.brief.trim().is_empty() || intent.brief.len() > MAX_BRIEF_BYTES {
        return Err(CallError::Invalid("the brief is empty or too long"));
    }
    if intent.expires_ms <= now_ms {
        return Err(CallError::Invalid("already expired"));
    }
    Ok(())
}

/// A new call id.
pub fn new_call_id() -> String {
    super::random_hex(16)
}

/// The calls of one Chat folder. Times are milliseconds since the Unix epoch
/// ([`super::envelope::now_ms`]).
#[derive(Debug, Clone)]
pub struct Calls {
    pub chat: Store,
    pub files: Store,
}

impl Calls {
    pub fn new(chat: &Store) -> Calls {
        Calls {
            chat: chat.clone(),
            files: Store::at_chat_folder(&chat.root().join("calls")),
        }
    }

    pub fn read(&self) -> Result<Book, CallError> {
        match self.files.read_state::<Book>(FILE) {
            Some(book) => Ok(book),
            None if !self.files.root().join(FILE).try_exists()? => Ok(Book::default()),
            // Writing over it would forget which calls were already sent.
            None => {
                Err(io::Error::new(io::ErrorKind::InvalidData, "calls.json is unreadable").into())
            }
        }
    }

    pub fn change<R>(
        &self,
        now_ms: u64,
        edit: impl FnOnce(&mut Book) -> Result<R, CallError>,
    ) -> Result<R, CallError> {
        self.read()?;
        let mut result = None;
        self.files.update_state::<Book, _>(FILE, |book| {
            book.expire(now_ms);
            result = Some(edit(book));
            book.prune();
        })?;
        result.unwrap_or(Err(CallError::NotFound))
    }

    /// Every call, oldest first, with expiry applied.
    pub fn list(&self, now_ms: u64) -> Result<Vec<CallRecord>, CallError> {
        let mut book = self.read()?;
        book.expire(now_ms);
        let mut calls: Vec<CallRecord> = book.calls.into_values().collect();
        calls.sort_by(|a, b| {
            (a.created_ms, &a.intent.call_id).cmp(&(b.created_ms, &b.intent.call_id))
        });
        Ok(calls)
    }

    pub fn get(&self, call_id: &str, now_ms: u64) -> Result<CallRecord, CallError> {
        let mut book = self.read()?;
        book.expire(now_ms);
        book.calls.remove(call_id).ok_or(CallError::NotFound)
    }

    /// Record a call before anything is sent: `queued` for the owner, `proposed` for an agent.
    /// `inside_call` is the id of the call the requester is working on, if the host knows one.
    pub fn create(
        &self,
        intent: CallIntent,
        inside_call: Option<&str>,
        now_ms: u64,
    ) -> Result<CallRecord, CallError> {
        if inside_call.is_some() {
            return Err(CallError::Refused(
                "a call cannot be made from inside a call",
            ));
        }
        if !self.chat.chat_enabled() {
            return Err(CallError::ChatOff);
        }
        self.change(now_ms, |book| {
            if let Some(known) = book.calls.get(&intent.call_id) {
                return if known.intent == intent {
                    Ok(known.clone())
                } else {
                    Err(CallError::Refused("this call id has a different call"))
                };
            }
            check(&intent, now_ms)?;
            book.admit(&intent, now_ms)?;
            let state = match intent.origin.requester {
                Requester::Owner => CallState::Queued,
                Requester::Agent => CallState::Proposed,
            };
            let record = CallRecord {
                intent,
                created_ms: now_ms,
                state,
                execution: None,
                answer: None,
                reason: None,
                landed: false,
            };
            book.calls
                .insert(record.intent.call_id.clone(), record.clone());
            Ok(record)
        })
    }

    /// The owner allows a proposal. Call this only for the owner's own action in the host's UI.
    pub fn approve(&self, call_id: &str, now_ms: u64) -> Result<CallRecord, CallError> {
        self.change(now_ms, |book| {
            let call = book.get_mut(call_id)?;
            if call.state != CallState::Proposed {
                return Err(CallError::State(call.state));
            }
            call.state = CallState::Queued;
            Ok(call.clone())
        })
    }

    /// The owner declines a proposal or withdraws a call that has not been sent.
    pub fn decline(&self, call_id: &str, now_ms: u64) -> Result<CallRecord, CallError> {
        self.change(now_ms, |book| {
            let call = book.get_mut(call_id)?;
            if !matches!(call.state, CallState::Proposed | CallState::Queued) {
                return Err(CallError::State(call.state));
            }
            call.state = CallState::Refused;
            call.reason = Some("declined".into());
            Ok(call.clone())
        })
    }

    /// Send one queued call. A call whose target has another call in flight stays `queued` and is
    /// returned unchanged; any other state is an error, so nothing is sent twice.
    pub fn dispatch(
        &self,
        call_id: &str,
        adapter: &dyn CallAdapter,
        now_ms: u64,
    ) -> Result<CallRecord, CallError> {
        if !self.chat.chat_enabled() {
            return Err(CallError::ChatOff);
        }
        let (record, send) = self.change(now_ms, |book| {
            let call = book.calls.get(call_id).ok_or(CallError::NotFound)?;
            if call.state != CallState::Queued {
                return Err(CallError::State(call.state));
            }
            if book.target_taken(call, now_ms) {
                return Ok((call.clone(), false));
            }
            let call = book.get_mut(call_id)?;
            call.state = CallState::Running;
            Ok((call.clone(), true))
        })?;
        if !send {
            return Ok(record);
        }
        let report = adapter.call(&record);
        self.settle(call_id, report, now_ms)
    }

    /// Send every queued call whose target is free, oldest first.
    pub fn run_queued(
        &self,
        adapter: &dyn CallAdapter,
        now_ms: u64,
    ) -> Result<Vec<CallRecord>, CallError> {
        let mut sent = Vec::new();
        for call in self.list(now_ms)? {
            if call.state != CallState::Queued {
                continue;
            }
            match self.dispatch(&call.intent.call_id, adapter, now_ms) {
                Ok(record) => sent.push(record),
                // Another process took it or it was declined meanwhile.
                Err(CallError::State(_) | CallError::NotFound) => {}
                Err(error) => return Err(error),
            }
        }
        Ok(sent)
    }

    /// Put a result on its call, also a late one after a restart or expiry. The first final
    /// result stays; later ones, and results for calls never sent, change nothing.
    pub fn settle(
        &self,
        call_id: &str,
        report: CallReport,
        now_ms: u64,
    ) -> Result<CallRecord, CallError> {
        self.change(now_ms, |book| {
            let call = book.get_mut(call_id)?;
            if !matches!(call.state, CallState::Running | CallState::Unknown) {
                return Ok(call.clone());
            }
            let before = (call.state, call.answer.clone(), call.reason.clone());
            if report.execution.is_some() {
                call.execution = report.execution;
            }
            match report.outcome {
                Outcome::Answered(answer) => {
                    call.state = CallState::Answered;
                    call.answer = Some(answer);
                    call.reason = None;
                }
                Outcome::Refused(reason) => {
                    call.state = CallState::Refused;
                    call.reason = Some(reason);
                }
                // Nothing left this computer. Not believed once the call is unknown.
                Outcome::Busy if call.state == CallState::Running => {
                    call.state = CallState::Queued;
                }
                Outcome::Busy => {}
                Outcome::Unknown(reason) => {
                    call.state = CallState::Unknown;
                    call.reason = Some(reason);
                }
            }
            // A result that changes what was already delivered is delivered again.
            if before != (call.state, call.answer.clone(), call.reason.clone()) {
                call.landed = false;
            }
            Ok(call.clone())
        })
    }

    /// For the one process that dispatches, at its start: calls left `running` are `unknown`.
    pub fn recover(&self, now_ms: u64) -> Result<(), CallError> {
        self.change(now_ms, |book| {
            for call in book.calls.values_mut() {
                if call.state == CallState::Running {
                    call.state = CallState::Unknown;
                    call.reason = Some("restarted while the call was in flight".into());
                }
            }
            Ok(())
        })
    }

    /// Hand each finished call to `card` once. A call is marked landed when `card` returns
    /// `Ok`, so one that failed is offered again. `card` runs under the calls lock: it must not
    /// call back into [`Calls`], and should key its write by call id (a crash between its write
    /// and the mark repeats it).
    pub fn land(
        &self,
        now_ms: u64,
        mut card: impl FnMut(&CallRecord) -> io::Result<()>,
    ) -> Result<usize, CallError> {
        let waiting: Vec<String> = self
            .list(now_ms)?
            .into_iter()
            .filter(|c| c.is_final(now_ms) && !c.landed)
            .map(|c| c.intent.call_id)
            .collect();
        let mut landed = 0;
        for id in waiting {
            landed += self.change(now_ms, |book| {
                let call = book.get_mut(&id)?;
                if call.landed {
                    return Ok(0);
                }
                card(call)?;
                call.landed = true;
                Ok(1)
            })?;
        }
        Ok(landed)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::Cell;
    use std::path::PathBuf;

    struct Dir(PathBuf);

    impl Dir {
        fn new() -> Dir {
            Dir(std::env::temp_dir().join(format!("chat-calls-{}", new_call_id())))
        }

        /// A new handle each time, as after a restart.
        fn calls(&self) -> Calls {
            Calls::new(&Store::new(&self.0))
        }
    }

    impl Drop for Dir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    struct Fake {
        outcome: Outcome,
        sent: Cell<usize>,
    }

    impl CallAdapter for Fake {
        fn call(&self, _: &CallRecord) -> CallReport {
            self.sent.set(self.sent.get() + 1);
            CallReport {
                execution: Some(Execution {
                    device: "there".into(),
                    session_id: "child".into(),
                }),
                outcome: self.outcome.clone(),
            }
        }
    }

    fn fake(outcome: Outcome) -> Fake {
        Fake {
            outcome,
            sent: Cell::new(0),
        }
    }

    fn intent(id: &str, message: &str, requester: Requester) -> CallIntent {
        CallIntent {
            call_id: id.into(),
            origin: Origin {
                device: "here".into(),
                session_id: "parent".into(),
                requester,
            },
            parent_thread: "thread".into(),
            parent_message: message.into(),
            target: CallTarget::new(Target::ExistingSession {
                device: "there".into(),
                session_id: "target".into(),
                generation: "1".into(),
            }),
            brief: "question".into(),
            context: Vec::new(),
            expires_ms: 1_000,
            authority: Authority::ReadOnly,
        }
    }

    #[test]
    fn a_late_result_lands_once_after_a_restart_and_is_never_sent_again() {
        let dir = Dir::new();
        let adapter = fake(Outcome::Unknown("lost".into()));
        let calls = dir.calls();
        calls
            .create(intent("a", "m1", Requester::Owner), None, 10)
            .unwrap();
        calls.dispatch("a", &adapter, 10).unwrap();
        // The target stays taken while the outcome is unclear.
        calls
            .create(intent("b", "m2", Requester::Owner), None, 11)
            .unwrap();
        assert_eq!(
            calls.dispatch("b", &adapter, 11).unwrap().state,
            CallState::Queued
        );

        let calls = dir.calls();
        calls.recover(20).unwrap();
        assert!(calls.dispatch("a", &adapter, 20).is_err());
        assert_eq!(adapter.sent.get(), 1);

        for answer in ["late", "again"] {
            let report = CallReport {
                execution: None,
                outcome: Outcome::Answered(answer.into()),
            };
            calls.settle("a", report, 2_000).unwrap();
        }
        let mut cards = Vec::new();
        for _ in 0..2 {
            dir.calls()
                .land(2_000, |c| {
                    if c.intent.call_id == "a" {
                        cards.push((c.intent.parent_message.clone(), c.answer.clone()));
                    }
                    Ok(())
                })
                .unwrap();
        }
        assert_eq!(cards, [("m1".to_string(), Some("late".to_string()))]);
    }

    #[test]
    fn an_unanswered_new_chat_frees_its_target_at_once_and_after_a_restart() {
        let dir = Dir::new();
        let calls = dir.calls();
        let model = |id: &str, message: &str| {
            let mut call = intent(id, message, Requester::Owner);
            call.target = CallTarget::new(Target::NewModelChat {
                provider: "p".into(),
                profile: "q".into(),
                model: "m".into(),
            });
            call
        };
        let lost = fake(Outcome::Unknown("no answer in time".into()));
        calls.create(model("a", "m1"), None, 10).unwrap();
        calls.dispatch("a", &lost, 10).unwrap();
        calls.create(model("b", "m1"), None, 11).unwrap();
        calls.dispatch("b", &lost, 11).unwrap();
        assert_eq!(lost.sent.get(), 2);

        calls
            .change(12, |book| {
                book.get_mut("b")?.state = CallState::Running;
                Ok(())
            })
            .unwrap();
        calls.recover(13).unwrap();
        calls.create(model("c", "m2"), None, 14).unwrap();
        calls.dispatch("c", &lost, 14).unwrap();
        assert_eq!(lost.sent.get(), 3);
    }

    #[test]
    fn one_session_id_on_two_devices_is_two_targets_with_one_call_in_flight_each() {
        let dir = Dir::new();
        let calls = dir.calls();
        let adapter = fake(Outcome::Unknown("waiting".into()));
        let state = |id: &str, device: &str| {
            let mut call = intent(id, id, Requester::Owner);
            call.target = CallTarget::new(Target::ExistingSession {
                device: device.into(),
                session_id: "target".into(),
                generation: "1".into(),
            });
            calls.create(call, None, 10).unwrap();
            calls.dispatch(id, &adapter, 10).unwrap().state
        };
        assert_eq!(state("a", "there"), CallState::Unknown);
        assert_eq!(state("b", "elsewhere"), CallState::Unknown);
        assert_eq!(state("c", "there"), CallState::Queued);
        assert_eq!(state("d", "elsewhere"), CallState::Queued);
        assert_eq!(adapter.sent.get(), 2);
    }

    #[test]
    fn an_agent_proposal_is_not_sent_until_the_owner_approves_it() {
        let dir = Dir::new();
        let adapter = fake(Outcome::Answered("ok".into()));
        let calls = dir.calls();
        let proposed = calls
            .create(intent("a", "m1", Requester::Agent), None, 10)
            .unwrap();
        assert_eq!(proposed.state, CallState::Proposed);
        assert!(calls.run_queued(&adapter, 11).unwrap().is_empty());
        assert!(calls.dispatch("a", &adapter, 11).is_err());
        assert_eq!(adapter.sent.get(), 0);
        calls.approve("a", 12).unwrap();
        assert_eq!(
            calls.run_queued(&adapter, 13).unwrap()[0].state,
            CallState::Answered
        );
        assert_eq!(adapter.sent.get(), 1);
    }

    #[test]
    fn a_call_from_inside_a_call_and_a_second_call_on_one_message_are_refused() {
        let dir = Dir::new();
        let calls = dir.calls();
        calls
            .create(intent("a", "m1", Requester::Owner), None, 10)
            .unwrap();
        assert!(matches!(
            calls.create(intent("b", "m1", Requester::Owner), None, 10),
            Err(CallError::Refused(_))
        ));
        assert!(matches!(
            calls.create(intent("b", "m2", Requester::Owner), Some("a"), 10),
            Err(CallError::Refused(_))
        ));
        // The child chat of an answered call may not call on.
        calls
            .dispatch("a", &fake(Outcome::Answered("ok".into())), 11)
            .unwrap();
        let mut model = intent("c", "m3", Requester::Owner);
        model.target = CallTarget::new(Target::NewModelChat {
            provider: "p".into(),
            profile: "q".into(),
            model: "m".into(),
        });
        calls.create(model.clone(), None, 12).unwrap();
        calls
            .dispatch("c", &fake(Outcome::Answered("ok".into())), 12)
            .unwrap();
        let mut nested = intent("d", "m4", Requester::Agent);
        nested.origin.device = "there".into();
        nested.origin.session_id = "child".into();
        nested.target = model.target;
        assert!(matches!(
            calls.create(nested, None, 13),
            Err(CallError::Refused(_))
        ));
    }
}
