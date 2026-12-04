//! The one data model: a request, its binding, its origin, its state, the grant a decision gives.

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::digest::bind_of;
use crate::error::{Error, Refusal};

/// Domain tag of [`Binding::digest`].
const BINDING_DOMAIN: &[u8] = b"rightkit.approval.binding.v1";

/// Who asked and by which way in. A grant never crosses doors, filers or clients.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Origin {
    /// The way the request came in (for example `local`, `gateway`, `window`). Part of the
    /// display digest.
    #[serde(default)]
    pub door: String,
    /// The process or label that filed it; empty for code running beside the store.
    #[serde(default)]
    pub filer: String,
    /// Whom the approval is for: a chat, an agent, a client key. Session grants are keyed by it.
    #[serde(default)]
    pub client: String,
}

/// What an approval is bound to. An approval holds only for these exact arguments, this
/// destination, until this expiry, at this revision.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Binding {
    /// Hex SHA-256 of the exact arguments, from [`bind_of`] or a canonical-JSON hash. Empty only
    /// for a session request, which approves a family rather than one act.
    #[serde(default)]
    pub args: String,
    /// What the act reaches: a target id, a path, a recipient, a remote. Empty when `args`
    /// already covers it.
    #[serde(default)]
    pub destination: String,
    /// Unix milliseconds after which the approval is void; 0 leaves only the grant's own limit.
    #[serde(default)]
    pub expires_ms: u64,
    /// Revision of the thing approved; a different revision is a different thing.
    #[serde(default)]
    pub revision: u64,
}

impl Binding {
    /// A binding to `args` at `destination`, with no expiry of its own and revision 0.
    pub fn new(args: impl Into<String>, destination: impl Into<String>) -> Binding {
        Binding {
            args: args.into(),
            destination: destination.into(),
            expires_ms: 0,
            revision: 0,
        }
    }

    /// One hex SHA-256 over every field (length-prefixed, domain-tagged): the value to sign or
    /// store when the whole binding must travel as one string.
    pub fn digest(&self) -> String {
        bind_of(&[
            BINDING_DOMAIN,
            self.args.as_bytes(),
            self.destination.as_bytes(),
            &self.expires_ms.to_be_bytes(),
            &self.revision.to_be_bytes(),
        ])
    }

    /// The rule at the moment of use: `presented` (what is about to happen) must have the same
    /// destination ([`Error::Different`]), the same arguments and revision ([`Error::Changed`]),
    /// and `now_ms` must not be past this binding's expiry ([`Error::Expired`]).
    pub fn check(&self, presented: &Binding, now_ms: u64) -> Result<(), Error> {
        if self.destination != presented.destination {
            return Err(Error::Different);
        }
        if self.args != presented.args || self.revision != presented.revision {
            return Err(Error::Changed);
        }
        if self.expires_ms != 0 && now_ms > self.expires_ms {
            return Err(Error::Expired);
        }
        Ok(())
    }
}

/// A request for approval, as the store keeps it.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Request {
    /// Opaque, unique in its store ([`crate::new_id`]). Not a secret: only a decision approves.
    pub id: String,
    /// What is asked: an app word (`act`, `session`, `send`, a draft kind).
    pub kind: String,
    /// Where it applies: a tool, a family, an account. Empty when the kind says it all.
    #[serde(default)]
    pub scope: String,
    #[serde(default)]
    pub origin: Origin,
    #[serde(default)]
    pub binding: Binding,
    /// What the decider is shown. Part of the display digest.
    #[serde(default)]
    pub summary: String,
    /// Display-only structured facts beside the summary; never part of a digest.
    #[serde(default)]
    pub detail: Value,
    pub created_ms: u64,
    /// The request waits for a decision until this time (inclusive).
    pub expires_ms: u64,
}

impl Request {
    /// The digest a decision is bound to: SHA-256 over `domain`, kind, scope, door, the
    /// binding's arguments and the summary, exactly as the decider is shown them. The deciding
    /// surface computes it from what it displayed; [`crate::rules::decide`] refuses a decision
    /// whose digest differs ([`Error::Shown`]). `domain` is the app's wire tag.
    pub fn display_digest(&self, domain: &str) -> String {
        bind_of(&[
            domain.as_bytes(),
            self.kind.as_bytes(),
            self.scope.as_bytes(),
            self.origin.door.as_bytes(),
            self.binding.args.as_bytes(),
            self.summary.as_bytes(),
        ])
    }

    /// True when `other` asks for the same thing: kind, scope, the whole origin, the binding's
    /// arguments and destination. A repeat of a waiting request is answered with the same id.
    pub fn same_ask(&self, other: &Request) -> bool {
        self.kind == other.kind
            && self.scope == other.scope
            && self.origin == other.origin
            && self.binding.args == other.binding.args
            && self.binding.destination == other.binding.destination
    }
}

/// Where a request stands.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum State {
    /// Waiting for a decision.
    #[default]
    Pending,
    /// Approved and not yet used (a session grant stays here while it lives).
    Approved,
    /// Taken by one act whose outcome is not settled yet ([`crate::rules::claim`]). Never taken
    /// again; settled to done or failed ([`crate::rules::settle`]), or, after a crash, by
    /// [`crate::rules::recover`], which never guesses that the act did not happen.
    Claimed,
    /// Refused by the decider, or revoked or cancelled before it was used
    /// ([`crate::rules::revoke`]; the reason says which).
    Denied,
    /// Used: the act ran. Final.
    Done,
    /// Claimed, but the act failed or its outcome is unknown (reason `failed` or
    /// `unknown_outcome`). Final; never retried.
    Failed,
    /// Its time ran out before a decision. Final.
    Expired,
}

impl State {
    pub fn as_str(self) -> &'static str {
        match self {
            State::Pending => "pending",
            State::Approved => "approved",
            State::Claimed => "claimed",
            State::Denied => "denied",
            State::Done => "done",
            State::Failed => "failed",
            State::Expired => "expired",
        }
    }
}

/// How long an approval lives once given.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", tag = "type")]
pub enum Grant {
    /// One act, within `valid_ms` of the decision.
    Once { valid_ms: u64 },
    /// A session: every act until it has been idle for `idle_ms`.
    Idle { idle_ms: u64 },
    /// A session until `at_ms` (Unix milliseconds, exclusive).
    Until { at_ms: u64 },
    /// A session until it is revoked.
    Open,
}

/// A request and what became of it.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Record {
    pub request: Request,
    #[serde(default)]
    pub state: State,
    /// Time of the last move (decision, use, failure); 0 while pending.
    #[serde(default)]
    pub decided_ms: u64,
    /// Last use of a session grant.
    #[serde(default)]
    pub last_used_ms: u64,
    /// Set by an approving decision.
    #[serde(default)]
    pub grant: Option<Grant>,
    /// A reason code for the last move (`user`, `timeout`, `revoked`, `failed`,
    /// `unknown_outcome`).
    #[serde(default)]
    pub reason: Option<String>,
    /// What the act produced, when it names something (a message id, a stored name).
    #[serde(default)]
    pub result: Option<String>,
}

impl Record {
    /// A new pending record.
    pub fn pending(request: Request) -> Record {
        Record {
            request,
            ..Record::default()
        }
    }

    /// Whether the record can still be decided (pending) or used (approved) at `now_ms`.
    pub fn live(&self, now_ms: u64) -> bool {
        match self.state {
            State::Pending => now_ms <= self.request.expires_ms,
            State::Approved => {
                if self.request.binding.expires_ms != 0 && now_ms > self.request.binding.expires_ms
                {
                    return false;
                }
                match self.grant {
                    None | Some(Grant::Open) => true,
                    Some(Grant::Once { valid_ms }) => {
                        now_ms.saturating_sub(self.decided_ms) <= valid_ms
                    }
                    Some(Grant::Idle { idle_ms }) => {
                        now_ms.saturating_sub(self.last_used_ms.max(self.decided_ms)) <= idle_ms
                    }
                    Some(Grant::Until { at_ms }) => now_ms < at_ms,
                }
            }
            _ => false,
        }
    }
}

/// One move of a record, made by [`crate::Store::transition`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Change {
    pub to: State,
    pub at_ms: u64,
    /// Replaces the grant when `Some`.
    pub grant: Option<Grant>,
    pub reason: Option<String>,
    pub result: Option<String>,
}

impl Change {
    /// A move to `to` at `at_ms` with no grant, reason or result.
    pub fn to(to: State, at_ms: u64) -> Change {
        Change {
            to,
            at_ms,
            grant: None,
            reason: None,
            result: None,
        }
    }

    pub fn reason(mut self, reason: &str) -> Change {
        self.reason = Some(reason.to_string());
        self
    }

    pub fn result(mut self, result: &str) -> Change {
        self.result = Some(result.to_string());
        self
    }

    pub fn grant(mut self, grant: Grant) -> Change {
        self.grant = Some(grant);
        self
    }

    /// Applies the move to `record` (for stores that keep records in memory or in a file).
    pub fn apply(&self, record: &mut Record) {
        record.state = self.to;
        record.decided_ms = self.at_ms;
        record.last_used_ms = self.at_ms;
        if let Some(grant) = self.grant {
            record.grant = Some(grant);
        }
        record.reason = self.reason.clone();
        record.result = self.result.clone();
    }
}

impl Binding {
    /// A binding to the arguments `args` (hashed by [`crate::args_digest`], so key order and
    /// spacing do not matter), the `destination`, an absolute `expires_ms` (Unix milliseconds,
    /// nonzero: [`crate::authority::recheck`] accepts no approval without one) and the
    /// `revision` of the thing approved (a draft's revision counter).
    pub fn of_effect(
        args: &Value,
        destination: impl Into<String>,
        expires_ms: u64,
        revision: u64,
    ) -> Binding {
        Binding {
            args: crate::digest::args_digest(args),
            destination: destination.into(),
            expires_ms,
            revision,
        }
    }
}

/// An act class a scope-wide answer may never cover: each act of the class is approved on its
/// own, bound to its own digest.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Class {
    /// Sends something to someone (mail, message, form).
    Send,
    /// Makes something public.
    Publish,
    /// Deletes something.
    Delete,
}

impl Class {
    /// Every class a scope-wide answer is refused for.
    pub const PROTECTED: [Class; 3] = [Class::Send, Class::Publish, Class::Delete];

    pub fn as_str(self) -> &'static str {
        match self {
            Class::Send => "send",
            Class::Publish => "publish",
            Class::Delete => "delete",
        }
    }

    /// The class an app word names (`send`, `publish`, `delete`, any letter case), or `None`.
    pub fn of_kind(kind: &str) -> Option<Class> {
        Class::PROTECTED
            .into_iter()
            .find(|class| kind.trim().eq_ignore_ascii_case(class.as_str()))
    }
}

/// How long the two timed answers last, set by the app.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct AnswerTerms {
    /// How long a one-act approval stays usable after the decision ([`Grant::Once`]).
    pub once_valid_ms: u64,
    /// How long a conversation may sit idle before its approval lapses ([`Grant::Idle`]).
    pub idle_ms: u64,
}

/// The four answers to an approval request, as the card and the phone sheet offer them.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Answer {
    /// This one act.
    Once,
    /// This conversation: every act of the scope until the conversation idles out
    /// ([`Grant::Idle`]).
    Conversation,
    /// Always here: every act of the scope until revoked ([`Grant::Open`]).
    Always,
    /// No.
    Deny,
}

impl Answer {
    /// Whether the answer approves.
    pub fn approves(self) -> bool {
        !matches!(self, Answer::Deny)
    }

    /// Whether the answer covers more than the one act (a scope-wide answer).
    pub fn is_scope_wide(self) -> bool {
        matches!(self, Answer::Conversation | Answer::Always)
    }

    /// The [`Grant`] the answer gives: `Once` is [`Grant::Once`], `Conversation` is
    /// [`Grant::Idle`], `Always` is [`Grant::Open`], `Deny` gives none (`Ok(None)`). A
    /// scope-wide answer for a [`Class::PROTECTED`] class is refused (`approval_scope_class`).
    pub fn grant(
        self,
        class: Option<Class>,
        terms: &AnswerTerms,
    ) -> Result<Option<Grant>, Refusal> {
        if let (true, Some(class)) = (self.is_scope_wide(), class) {
            return Err(Refusal::new(
                "approval_scope_class",
                format!(
                    "a {} is approved one act at a time; a conversation-wide or standing answer cannot cover it",
                    class.as_str()
                ),
            ));
        }
        Ok(match self {
            Answer::Once => Some(Grant::Once {
                valid_ms: terms.once_valid_ms,
            }),
            Answer::Conversation => Some(Grant::Idle {
                idle_ms: terms.idle_ms,
            }),
            Answer::Always => Some(Grant::Open),
            Answer::Deny => None,
        })
    }
}

impl Grant {
    /// Whether the grant covers more than one act.
    pub fn is_scope_wide(&self) -> bool {
        !matches!(self, Grant::Once { .. })
    }

    /// The answer this grant came from; an `Idle` or `Until` grant reads as `Conversation`.
    pub fn answer(&self) -> Answer {
        match self {
            Grant::Once { .. } => Answer::Once,
            Grant::Idle { .. } | Grant::Until { .. } => Answer::Conversation,
            Grant::Open => Answer::Always,
        }
    }
}

/// One example shown beside a compiled rule.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Example {
    /// The case in plain words.
    pub text: String,
    /// The amount in minor units when the case is about money.
    #[serde(default)]
    pub amount_minor: Option<u64>,
}

/// A compiled rule shown for confirmation: the plain words, the compiled text and examples at
/// the boundary values that the rule allows, asks about and denies. The owner confirms this
/// exact revision on their device; any change to it is a new revision and voids the confirmation.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct RulePreview {
    /// The owner's own words.
    pub words: String,
    /// The rule as compiled, as shown.
    pub compiled: String,
    pub revision: u64,
    #[serde(default)]
    pub allow: Vec<Example>,
    #[serde(default)]
    pub ask: Vec<Example>,
    #[serde(default)]
    pub deny: Vec<Example>,
}

/// Domain tag of [`RulePreview::digest`].
const PREVIEW_DOMAIN: &[u8] = b"rightkit.approval.rule-preview.v1";

impl RulePreview {
    /// Refuses a preview that cannot be confirmed: blank words or compiled text, or no example
    /// in one of the three lists (`rule_preview_incomplete`).
    pub fn check(&self) -> Result<(), Refusal> {
        if self.words.trim().is_empty() || self.compiled.trim().is_empty() {
            return Err(Refusal::new(
                "rule_preview_incomplete",
                "a rule preview needs the words and the compiled rule",
            ));
        }
        if self.allow.is_empty() || self.ask.is_empty() || self.deny.is_empty() {
            return Err(Refusal::new(
                "rule_preview_incomplete",
                "a rule preview needs at least one allow, one ask and one deny example",
            ));
        }
        Ok(())
    }

    /// One hex SHA-256 over everything shown, revision included: the value the owner's
    /// confirmation is bound to (put it in [`Binding::args`]).
    pub fn digest(&self) -> String {
        let mut parts: Vec<Vec<u8>> = vec![
            self.words.as_bytes().to_vec(),
            self.compiled.as_bytes().to_vec(),
            self.revision.to_be_bytes().to_vec(),
        ];
        for (tag, list) in [
            ("allow", &self.allow),
            ("ask", &self.ask),
            ("deny", &self.deny),
        ] {
            parts.push(tag.as_bytes().to_vec());
            parts.push((list.len() as u64).to_be_bytes().to_vec());
            for example in list {
                parts.push(example.text.as_bytes().to_vec());
                parts.push(match example.amount_minor {
                    Some(amount) => [&[1u8][..], &amount.to_be_bytes()[..]].concat(),
                    None => vec![0u8],
                });
            }
        }
        let mut refs: Vec<&[u8]> = vec![PREVIEW_DOMAIN];
        refs.extend(parts.iter().map(Vec::as_slice));
        bind_of(&refs)
    }

    /// A binding to this exact preview at its revision.
    pub fn binding(&self, destination: impl Into<String>, expires_ms: u64) -> Binding {
        Binding {
            args: self.digest(),
            destination: destination.into(),
            expires_ms,
            revision: self.revision,
        }
    }
}
