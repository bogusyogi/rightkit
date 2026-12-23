//! The noticing poll: what a pass remembers between runs ([`PollState`]), one pass over new mail ([`poll_pass`]), the unfinished
//! signals an earlier pass left (`backlog` runs inside it), one signal from the start ([`process`]) and the model-call gate
//! (the user's daily limit, [`PollHost::model_calls_per_day`], default [`DEFAULT_MODEL_CALLS_PER_DAY`], and the "model cannot be
//! asked now" wait).
//!
//! Neutral logic only. The host supplies the mail source, the model call, the Inbox and the log through [`PollHost`], the records
//! directory through [`Pass`], and the clock through `now`. Nothing here reads a clock, reaches a network or names a product.

use std::collections::{BTreeMap, HashSet};
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::calendar::InboundEvent;
use crate::file_store::{self, POLL_FILE};
use crate::instruction::mail_claim_id;
use crate::pipeline::{self, Applied, Prepared, RunReport};
use crate::signal::{dedupe_key, NewSignal, SignalState, Source, Trust};
use crate::sort::{Category, InboundMail};
use crate::state::AssistStore;
use crate::triage::TriageRequest;

/// The account label signals carry. One account is signed in per computer.
pub const ACCOUNT: &str = "primary";
/// How many of the newest messages a reconcile lists.
pub const RECONCILE_MAX: usize = 25;
/// A recovery lists more: what it leaves out is older than the new cursor and is not read again.
const RECOVER_MAX: usize = 500;
/// Mail received this long before the switch was first on still counts as new.
pub const SLACK_MS: i64 = 5 * 60 * 1000;
/// A message that failed to fetch this many times stops holding the cursor back.
pub const FETCH_FAIL_MAX: u8 = 5;
/// Most unfinished signals one pass takes up again.
pub const BACKLOG_MAX: usize = 10;
/// The default of the user's daily limit on model calls (one UTC day), used when the host does not supply the user's
/// setting through [`PollHost::model_calls_per_day`].
pub const DEFAULT_MODEL_CALLS_PER_DAY: u32 = 200;
/// The default daily limit, kept under its old name for source compatibility. Since 0.1.3 the limit is the user's setting
/// ([`PollHost::model_calls_per_day`]); this is only its default.
pub const MODEL_CALLS_PER_DAY: u32 = DEFAULT_MODEL_CALLS_PER_DAY;
/// The wait code a pass ends on when today's model calls reached the user's daily limit.
pub const DAILY_LIMIT_CODE: &str = "daily_cap";

/// The sentence a host shows for [`DAILY_LIMIT_CODE`]: the limit is the user's own and `where_to_change` (the host's words
/// for its setting, such as "Settings, Assistant") says where to change it. No product is named here.
pub fn daily_limit_text(limit: u32, where_to_change: &str) -> String {
    let calls = if limit == 1 { "call" } else { "calls" };
    format!(
        "You have used today's {limit} model {calls}, the daily limit you set. The limit resets at midnight UTC; \
         you can change it in {where_to_change}."
    )
}
/// How long a sign-in the mail source refused pauses the poll.
pub const PAUSE_SIGN_IN_SECS: i64 = 30 * 60;
/// The stable code a mail source returns from [`PollHost::discover`] when it no longer honours the cursor it was
/// given (the history it names has expired). The pass then reconciles from the last good pass ([`PollHost::reconcile`])
/// instead of failing for ever; the old cursor is kept until a pass can replace it.
pub const CURSOR_STALE: &str = "cursor_stale";
/// The code [`PollHost::reconcile`] returns by default: the host has no way to list mail since a time.
pub const RECONCILE_UNSUPPORTED: &str = "reconcile_unsupported";

/// What a discovery found, in the loop's terms.
pub struct Found {
    pub cursor: String,
    pub ids: Vec<String>,
    /// The first pass: nothing is read, the cursor is the baseline.
    pub baseline: bool,
    /// False when a message failed inside the source's own delta, so the cursor stayed where it was.
    pub advanced: bool,
}

/// What the loop needs from its host. Errors are stable codes (`google_sign_in_again`, `google_not_found`, ...).
pub trait PollHost {
    /// Mail changed since `cursor` (a baseline when `None`).
    fn discover(
        &self,
        cursor: Option<&str>,
        not_before_ms: i64,
        reconcile_max: usize,
    ) -> Result<Found, String>;
    /// One message as the loop's input.
    fn fetch(&self, id: &str) -> Result<InboundMail, String>;
    /// The owner's calendar events between `from` and `to` (seconds), `owner` being his addresses.
    fn events(&self, from: i64, to: i64, owner: &[String]) -> Result<Vec<InboundEvent>, String>;
    /// Whether a request that reaches the model may be made at all.
    fn model_switch_on(&self) -> bool;
    /// The user's daily limit on model calls (one UTC day), read from the host's setting. 0 means the model is never asked.
    /// The default, for a host that has no such setting yet, is [`DEFAULT_MODEL_CALLS_PER_DAY`].
    fn model_calls_per_day(&self) -> u32 {
        DEFAULT_MODEL_CALLS_PER_DAY
    }
    /// The one model call (no tools). `Err` is a stable code; `agent_not_installed` and `agent_not_signed_in` mean the model
    /// cannot be asked now, any other error counts as a bad answer.
    fn answer(&self, system: &str, input: &str) -> Result<String, String>;
    /// Raises a finished run's findings and says what settled. Returns how many new Inbox items.
    fn deliver(&self, report: RunReport) -> usize;
    /// A log line that names no signal and no text.
    fn warn(&self, event: &str, message: &str);
    /// The newest messages received since `not_before_ms`, at most `reconcile_max`, with the cursor to continue from:
    /// what a pass reads after [`CURSOR_STALE`]. Messages already admitted are skipped by the pass, so a message seen
    /// before the cursor went stale is never run twice. The result is not a baseline. Default: unsupported, and the
    /// pass starts over from a baseline (mail between the last good pass and now is then not read).
    fn reconcile(&self, _not_before_ms: i64, _reconcile_max: usize) -> Result<Found, String> {
        Err(RECONCILE_UNSUPPORTED.to_string())
    }
    /// Whether this computer holds the confirmed claim on `claim_id` (the mail,
    /// [`crate::instruction::mail_claim_id`]). False when another computer holds it or the claim is not confirmed
    /// yet: the message is left alone and the cursor is held back, so it is read on a later pass if the other
    /// holder did not. Default: true, the one computer's own claim.
    fn holds_claim(&self, _claim_id: &str) -> bool {
        true
    }
}

/// What the poll remembers between passes. Ids, times and codes only.
#[derive(Debug, Default, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PollState {
    /// The mail source's history cursor.
    #[serde(default)]
    pub cursor: Option<String>,
    /// Receive time (ms) before which mail is not read.
    #[serde(default)]
    pub not_before_ms: i64,
    #[serde(default)]
    pub last_poll_at: i64,
    /// The last complete mail pass ([`Counts::incomplete`]).
    #[serde(default)]
    pub last_ok_at: i64,
    /// The code the last pass ended on, when it did not end well.
    #[serde(default)]
    pub last_error: Option<String>,
    #[serde(default)]
    pub pause_until: i64,
    /// Failed fetches by message id.
    #[serde(default)]
    pub fetch_failures: BTreeMap<String, u8>,
    /// The last fingerprint of each calendar event the loop has read, by its signal's message id (`<calendar>/<event>`): an event
    /// whose fingerprint changed is run again (`calendar_poll::calendar_pass`); one no longer listed is forgotten here (its facts stay).
    #[serde(default)]
    pub event_prints: BTreeMap<String, String>,
    /// UTC day number of `model_calls`.
    #[serde(default)]
    pub model_day: i64,
    #[serde(default)]
    pub model_calls: u32,
    /// How many times the cursor went stale and the pass recovered from the last good pass ([`CURSOR_STALE`]).
    #[serde(default)]
    pub recoveries: u32,
    /// When the last recovery happened, in Unix seconds; 0 when there has been none.
    #[serde(default)]
    pub last_recovery_at: i64,
}

impl PollState {
    /// Model calls made on the UTC day of `now`.
    pub fn calls_on(&self, now: i64) -> u32 {
        if self.model_day == now.div_euclid(86_400) {
            self.model_calls
        } else {
            0
        }
    }
}

/// The poll record in `<dir>/poll.json`. A file that cannot be read is an error.
pub fn poll_read(dir: &Path) -> Result<PollState, String> {
    let _guard = file_store::lock();
    Ok(file_store::read_json(&dir.join(POLL_FILE))?.unwrap_or_default())
}

/// Writes the poll record.
pub fn poll_save(dir: &Path, poll: &PollState) -> Result<(), String> {
    let _guard = file_store::lock();
    file_store::write_json(dir, &dir.join(POLL_FILE), poll)
}

/// What a pass holds while it runs: the records directory, the poll record and whether the model is out of reach this pass.
pub struct Pass {
    pub dir: PathBuf,
    pub poll: PollState,
    /// Set when the model cannot be asked now (not installed, not signed in, switch off, cap): a message that needs it
    /// waits, and no other message tries.
    pub model_blocked: Option<String>,
}

impl Pass {
    pub fn new(dir: impl Into<PathBuf>, poll: PollState) -> Pass {
        Pass {
            dir: dir.into(),
            poll,
            model_blocked: None,
        }
    }

    /// Saves the poll record; a failure is logged, never raised.
    pub fn save<H: PollHost>(&self, host: &H) {
        if let Err(error) = poll_save(&self.dir, &self.poll) {
            host.warn("assist.poll_state_failed", &error);
        }
    }
}

enum Reply {
    Text(String),
    /// The call failed in a way that counts as a bad answer (timeout, crash, output too large).
    Missing,
    /// The model cannot be asked now; the signal waits.
    Wait(String),
}

fn ask_model<H: PollHost>(host: &H, pass: &mut Pass, request: &TriageRequest, now: i64) -> Reply {
    if let Some(code) = &pass.model_blocked {
        return Reply::Wait(code.clone());
    }
    // The crate builds every request with no tools; this is the assertion it offers.
    if !request.tools.is_empty() {
        return wait(pass, "tools_not_empty");
    }
    if !host.model_switch_on() {
        return wait(pass, "agent_off");
    }
    let day = now.div_euclid(86_400);
    if pass.poll.model_day != day {
        pass.poll.model_day = day;
        pass.poll.model_calls = 0;
    }
    if pass.poll.model_calls >= host.model_calls_per_day() {
        return wait(pass, DAILY_LIMIT_CODE);
    }
    pass.poll.model_calls += 1;
    pass.save(host);
    let system = format!(
        "{}\n\nAnswer with one JSON object that validates against this JSON Schema:\n{}",
        request.system, request.output_schema
    );
    match host.answer(&system, &request.input) {
        Ok(text) => Reply::Text(text),
        Err(code) if matches!(code.as_str(), "agent_not_installed" | "agent_not_signed_in") => {
            wait(pass, &code)
        }
        Err(_) => Reply::Missing,
    }
}

fn wait(pass: &mut Pass, code: &str) -> Reply {
    pass.model_blocked = Some(code.to_string());
    Reply::Wait(code.to_string())
}

pub enum Outcome {
    Finished(Box<RunReport>),
    /// Left as it is; the code says why the model could not be asked.
    Waiting(String),
}

/// Runs one signal from the start for `mail`. A signal an earlier pass left half way is reset first and its facts dropped, so
/// the result is what the current rules make of the current message. The store is locked only for each step, never across
/// the model call.
pub fn process<H: PollHost, S: AssistStore>(
    host: &H,
    store: &S,
    pass: &mut Pass,
    signal_id: &str,
    mail: &InboundMail,
    now: i64,
) -> Result<Outcome, String> {
    store.update(|state| {
        if let Some(signal) = state.signals.get_mut(signal_id) {
            if signal.state != SignalState::New {
                signal.reset();
            }
        }
        state.remove_facts_of(signal_id);
    })?;
    let prepared = store.update(|state| pipeline::prepare(state, signal_id, mail, now))??;
    let mut request = match prepared {
        Prepared::Finished(report) => return Ok(Outcome::Finished(Box::new(report))),
        Prepared::NeedsModel(request) => request,
    };
    loop {
        let reply = match ask_model(host, pass, &request, now) {
            Reply::Text(text) => Some(text),
            Reply::Missing => None,
            Reply::Wait(code) => return Ok(Outcome::Waiting(code)),
        };
        let applied = store.update(|state| {
            pipeline::apply_answer(
                state,
                signal_id,
                &request,
                reply.as_deref(),
                &mail.from,
                now,
            )
        })??;
        match applied {
            Applied::Finished(report) => return Ok(Outcome::Finished(Box::new(report))),
            Applied::Retry(next) => request = next,
        }
    }
}

/// Gives up on a signal whose message cannot be read: `triage_failed`, with a fixed reason.
fn abandon<H: PollHost, S: AssistStore>(host: &H, store: &S, signal_id: &str, reason: &str) {
    let result = store.update(|state| {
        if let Some(signal) = state.signals.get_mut(signal_id) {
            signal.reset();
            let _ = signal.advance(SignalState::Sorted);
            signal.last_error = Some(reason.to_string());
            let _ = signal.advance(SignalState::TriageFailed);
        }
    });
    if let Err(error) = result {
        host.warn("assist.store_failed", &error);
    }
}

#[derive(Default)]
pub struct Counts {
    pub admitted: usize,
    pub settled: usize,
    pub waiting: usize,
    pub skipped: usize,
    pub new_items: usize,
    /// Mail may be left unread: held back, a delta that did not advance, a recovery from a baseline or a full listing.
    pub incomplete: bool,
}

fn finish<H: PollHost>(host: &H, counts: &mut Counts, outcome: Outcome, pass: &mut Pass) {
    match outcome {
        Outcome::Finished(report) => {
            counts.settled += 1;
            counts.new_items += host.deliver(*report);
        }
        Outcome::Waiting(code) => {
            counts.waiting += 1;
            pass.poll.last_error = Some(code);
        }
    }
}

/// Counts one failed fetch of `id`. True when it should stop holding the cursor back: the source no longer has the message, or
/// it failed [`FETCH_FAIL_MAX`] times.
fn give_up(pass: &mut Pass, id: &str, code: &str) -> bool {
    let failures = pass.poll.fetch_failures.entry(id.to_string()).or_insert(0);
    *failures = failures.saturating_add(1);
    let give_up = code == "google_not_found" || *failures >= FETCH_FAIL_MAX;
    if give_up {
        pass.poll.fetch_failures.remove(id);
    }
    give_up
}

/// One pass over mail: discover what changed, admit and run each new message, move the cursor once everything found is admitted
/// (or given up on), then take up the backlog. `Err` is a stable code from the host.
pub fn poll_pass<H: PollHost, S: AssistStore>(
    host: &H,
    store: &S,
    pass: &mut Pass,
    now: i64,
) -> Result<Counts, String> {
    let now_ms = now.saturating_mul(1000);
    let mut counts = Counts::default();
    let found = match host.discover(
        pass.poll.cursor.as_deref(),
        pass.poll.not_before_ms,
        RECONCILE_MAX,
    ) {
        Ok(found) => found,
        Err(code) if code == CURSOR_STALE => {
            let found = recover(host, pass, now)?;
            counts.incomplete = found.baseline || found.ids.len() >= RECOVER_MAX;
            found
        }
        Err(code) => return Err(code),
    };
    if found.baseline {
        pass.poll.cursor = Some(found.cursor.clone());
        pass.poll.not_before_ms = now_ms.saturating_sub(SLACK_MS);
    }
    let snapshot = store.snapshot()?;
    let known: HashSet<String> = snapshot
        .signals
        .values()
        .map(|s| s.dedupe_key.clone())
        .collect();
    let lists = snapshot.sender_lists;
    let mut held_back = false;
    let mut attempted: HashSet<String> = HashSet::new();
    for id in &found.ids {
        if known.contains(&dedupe_key(Source::Mail, ACCOUNT, id)) {
            continue;
        }
        if !host.holds_claim(&mail_claim_id(id)) {
            held_back = true;
            continue;
        }
        let mail = match host.fetch(id) {
            Ok(mail) => mail,
            Err(code) if code == "google_sign_in_again" => return Err(code),
            Err(code) => {
                if !give_up(pass, id, &code) {
                    held_back = true;
                    continue;
                }
                // The message may still exist: keep a record that `replay` can read again.
                if code != "google_not_found" {
                    let admission = store.update(|state| {
                        state.admit(&NewSignal {
                            source: Source::Mail,
                            account: ACCOUNT.to_string(),
                            message_id: id.clone(),
                            seen_at: now,
                            trust: Trust::Outside,
                        })
                    })?;
                    abandon(host, store, &admission.signal_id, "message_unavailable");
                }
                counts.skipped += 1;
                continue;
            }
        };
        pass.poll.fetch_failures.remove(id);
        let admission = store.update(|state| {
            state.admit(&NewSignal {
                source: Source::Mail,
                account: ACCOUNT.to_string(),
                message_id: id.clone(),
                seen_at: now,
                trust: lists.trust_of(&mail),
            })
        })?;
        if !admission.created {
            continue;
        }
        counts.admitted += 1;
        attempted.insert(admission.signal_id.clone());
        match process(host, store, pass, &admission.signal_id, &mail, now) {
            Ok(outcome) => finish(host, &mut counts, outcome, pass),
            Err(error) => host.warn("assist.process_failed", &error),
        }
        pass.save(host);
    }
    counts.incomplete |= held_back || !found.advanced;
    // Everything found is now admitted (or given up on), so the cursor may move.
    if !held_back && found.advanced && !found.baseline {
        pass.poll.cursor = Some(found.cursor);
    }
    backlog(host, store, pass, &mut counts, &attempted, now)?;
    Ok(counts)
}

/// The cursor went stale. Reads from the last pass that succeeded (less [`SLACK_MS`]), never from before
/// the time the switch was first on. The reconcile lists at most 500 messages. A host that cannot
/// reconcile starts over from a baseline, which is logged.
fn recover<H: PollHost>(host: &H, pass: &mut Pass, now: i64) -> Result<Found, String> {
    let last_good = if pass.poll.last_ok_at > 0 {
        pass.poll
            .last_ok_at
            .saturating_mul(1000)
            .saturating_sub(SLACK_MS)
    } else {
        pass.poll.not_before_ms
    };
    let from = last_good.max(pass.poll.not_before_ms);
    let found = match host.reconcile(from, RECOVER_MAX) {
        Err(code) if code == RECONCILE_UNSUPPORTED => {
            host.warn(
                "assist.cursor_recovery_baseline",
                "the cursor went stale and the source cannot reconcile; starting from a baseline",
            );
            host.discover(None, pass.poll.not_before_ms, RECONCILE_MAX)
        }
        other => other,
    }?;
    pass.poll.recoveries = pass.poll.recoveries.saturating_add(1);
    pass.poll.last_recovery_at = now;
    Ok(found)
}

/// Takes up unfinished signals an earlier pass left (a restart, a model that was not reachable).
fn backlog<H: PollHost, S: AssistStore>(
    host: &H,
    store: &S,
    pass: &mut Pass,
    counts: &mut Counts,
    attempted: &HashSet<String>,
    now: i64,
) -> Result<(), String> {
    let waiting: Vec<(String, String, SignalState)> = store
        .snapshot()?
        .signals
        .values()
        .filter(|s| s.source == Source::Mail && !s.state.is_final() && !attempted.contains(&s.id))
        .take(BACKLOG_MAX)
        .map(|s| (s.id.clone(), s.message_id.clone(), s.state))
        .collect();
    for (signal_id, message_id, state) in waiting {
        // A signal that already reached the model step waits for it; nothing else about it is worth a fetch.
        if pass.model_blocked.is_some() && state != SignalState::New {
            continue;
        }
        let mail = match host.fetch(&message_id) {
            Ok(mail) => mail,
            Err(code) if code == "google_sign_in_again" => return Err(code),
            Err(code) => {
                if give_up(pass, &message_id, &code) {
                    abandon(host, store, &signal_id, "message_unavailable");
                    counts.skipped += 1;
                }
                continue;
            }
        };
        pass.poll.fetch_failures.remove(&message_id);
        match process(host, store, pass, &signal_id, &mail, now) {
            Ok(outcome) => finish(host, counts, outcome, pass),
            Err(error) => host.warn("assist.process_failed", &error),
        }
        pass.save(host);
    }
    Ok(())
}

/// Pauses the poll for [`PAUSE_SIGN_IN_SECS`] from `now` (a sign-in the mail source refused).
pub fn pause_for_sign_in(pass: &mut Pass, now: i64) {
    pass.poll.pause_until = now.saturating_add(PAUSE_SIGN_IN_SECS);
}

/// The poll's cursor as the poll last kept it. `None` before the first pass.
pub fn mail_cursor(dir: &Path) -> Option<String> {
    poll_read(dir).ok().and_then(|poll| poll.cursor)
}

/// The poll's resume point as one sync row: the cursor and the receive time before which mail is not read, versioned by when the
/// last pass succeeded (milliseconds). `None` before the first successful pass. Ids and times only.
pub fn cursor_row(dir: &Path) -> Result<Option<(i64, Vec<u8>)>, String> {
    let poll = poll_read(dir)?;
    if poll.last_ok_at == 0 {
        return Ok(None);
    }
    let body = serde_json::json!({
        "cursor": poll.cursor,
        "notBeforeMs": poll.not_before_ms,
        "lastOkAt": poll.last_ok_at,
    });
    Ok(Some((
        poll.last_ok_at.saturating_mul(1000),
        body.to_string().into_bytes(),
    )))
}

/// Takes the resume point another of the owner's computers synced, only when it is newer than this one's. A computer that takes
/// duty over then reads on from where the last one stopped instead of starting a full reconcile. A failed write is passed to
/// `warn` (event name, message), not raised.
pub fn cursor_apply(dir: &Path, body: &[u8], warn: impl FnOnce(&str, &str)) -> Result<(), String> {
    let value: Value =
        serde_json::from_slice(body).map_err(|_| "a cursor row could not be read".to_string())?;
    let last_ok_at = value["lastOkAt"].as_i64().unwrap_or(0);
    let mut poll = poll_read(dir)?;
    if last_ok_at <= poll.last_ok_at {
        return Ok(());
    }
    poll.cursor = value["cursor"].as_str().map(str::to_owned);
    poll.not_before_ms = value["notBeforeMs"].as_i64().unwrap_or(poll.not_before_ms);
    poll.last_ok_at = last_ok_at;
    if let Err(error) = poll_save(dir, &poll) {
        warn("assist.poll_state_failed", &error);
    }
    Ok(())
}

// ---- words ---------------------------------------------------------------------------------------

pub fn state_word(state: SignalState) -> &'static str {
    match state {
        SignalState::New => "new",
        SignalState::Sorted => "sorted",
        SignalState::Triaged => "triaged",
        SignalState::NoWork => "no_work",
        SignalState::TriageFailed => "triage_failed",
    }
}

pub fn category_word(category: Category) -> &'static str {
    match category {
        Category::Travel => "travel",
        Category::Customer => "customer",
        Category::Bill => "bill",
        Category::Bulk => "bulk",
    }
}

pub fn category_of(word: &str) -> Option<Category> {
    match word {
        "travel" => Some(Category::Travel),
        "customer" => Some(Category::Customer),
        "bill" => Some(Category::Bill),
        "bulk" => Some(Category::Bulk),
        _ => None,
    }
}

// ---- argument helpers for a command line ---------------------------------------------------------

/// Why [`duration_secs`] refused a text.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DurationError {
    /// The unit is not `s`, `m`, `h` or `d`.
    Unit,
    /// The number is not a whole number, or too large.
    Number,
}

/// `30`, `30s`, `45m`, `2h`, `1d`: seconds.
pub fn duration_secs(text: &str) -> Result<i64, DurationError> {
    let (digits, unit) = match text.char_indices().last() {
        Some((at, c)) if c.is_ascii_alphabetic() => (&text[..at], c),
        _ => (text, 's'),
    };
    let unit = match unit {
        's' => 1,
        'm' => 60,
        'h' => 3600,
        'd' => 86_400,
        _ => return Err(DurationError::Unit),
    };
    digits
        .parse::<i64>()
        .ok()
        .and_then(|n| n.checked_mul(unit))
        .ok_or(DurationError::Number)
}

/// The one positional argument, when there is exactly one and it is not a flag.
pub fn one_pattern(arguments: &[String]) -> Option<&String> {
    match arguments {
        [pattern] if !pattern.starts_with("--") => Some(pattern),
        _ => None,
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::state::MemoryAssistStore;

    /// A mail source with `listed` messages, none of which can be fetched.
    pub(crate) struct FakeMail {
        pub stale: bool,
        pub listed: usize,
        pub reconcile_error: Option<&'static str>,
        pub fetch_error: &'static str,
    }

    impl FakeMail {
        fn found(&self, max: usize, baseline: bool) -> Found {
            Found {
                cursor: "new".to_string(),
                ids: (0..self.listed.min(max)).map(|n| format!("m{n}")).collect(),
                baseline,
                advanced: true,
            }
        }
    }

    impl PollHost for FakeMail {
        fn discover(&self, cursor: Option<&str>, _: i64, max: usize) -> Result<Found, String> {
            match cursor {
                Some(_) if self.stale => Err(CURSOR_STALE.to_string()),
                _ => Ok(self.found(max, cursor.is_none())),
            }
        }
        fn reconcile(&self, _: i64, max: usize) -> Result<Found, String> {
            match self.reconcile_error {
                Some(code) => Err(code.to_string()),
                None => Ok(self.found(max, false)),
            }
        }
        fn fetch(&self, _: &str) -> Result<InboundMail, String> {
            Err(self.fetch_error.to_string())
        }
        fn events(&self, _: i64, _: i64, _: &[String]) -> Result<Vec<InboundEvent>, String> {
            Ok(Vec::new())
        }
        fn model_switch_on(&self) -> bool {
            false
        }
        fn answer(&self, _: &str, _: &str) -> Result<String, String> {
            Err("agent_off".to_string())
        }
        fn deliver(&self, _: RunReport) -> usize {
            0
        }
        fn warn(&self, _: &str, _: &str) {}
    }

    pub(crate) fn state() -> PollState {
        PollState {
            cursor: Some("old".to_string()),
            last_ok_at: 1000,
            ..PollState::default()
        }
    }

    pub(crate) fn dir(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("poll-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        dir
    }

    #[test]
    fn a_failed_reconcile_keeps_the_cursor() {
        let host = FakeMail {
            stale: true,
            listed: 0,
            reconcile_error: Some("google_unavailable"),
            fetch_error: "google_unavailable",
        };
        let mut pass = Pass::new(dir("reconcile"), state());
        assert!(poll_pass(&host, &MemoryAssistStore::default(), &mut pass, 2000).is_err());
        assert_eq!(pass.poll.cursor.as_deref(), Some("old"));
    }

    #[test]
    fn a_message_given_up_on_leaves_a_record() {
        let host = FakeMail {
            stale: false,
            listed: 1,
            reconcile_error: None,
            fetch_error: "google_unavailable",
        };
        let store = MemoryAssistStore::default();
        let mut pass = Pass::new(dir("unread"), state());
        pass.poll
            .fetch_failures
            .insert("m0".to_string(), FETCH_FAIL_MAX - 1);
        assert!(poll_pass(&host, &store, &mut pass, 2000).is_ok());
        let signals = store.snapshot().map(|s| s.signals).unwrap_or_default();
        assert!(signals.values().any(|s| s.message_id == "m0"
            && s.state == SignalState::TriageFailed
            && s.last_error.as_deref() == Some("message_unavailable")));
    }

    #[test]
    fn a_recovery_reads_past_the_newest_25() {
        let host = FakeMail {
            stale: true,
            listed: 30,
            reconcile_error: None,
            fetch_error: "google_not_found",
        };
        let mut pass = Pass::new(dir("recover-many"), state());
        let counts = poll_pass(&host, &MemoryAssistStore::default(), &mut pass, 2000);
        assert!(matches!(counts, Ok(c) if c.skipped == 30));
    }
}
