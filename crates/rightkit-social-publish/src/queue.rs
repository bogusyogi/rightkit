//! The publish queue: `publish.enqueue`, `publish.get`, `publish.list` and `publish.cancel`.
//!
//! `enqueue` is the only way a job comes to exist. Before it writes one it asks the host's [`PublishGate`] for the
//! text gate and the claim check over every text the post would carry. There is no default gate and no way to
//! skip it: anything but [`GateVerdict::Pass`] from both, or an error from either, refuses and writes nothing.
//! The store receives a [`NewPublishJob`], which only this module can build.
//!
//! The same two checks run again in [`crate::machine`] immediately before every write to a platform, so a job
//! queued earlier does not post once a check no longer passes.
//!
//! `enqueue` and `cancel` call [`PublishJobStore::require_role`] first, so a host that may not publish writes
//! nothing. `get` and `list` are reads.

use serde_json::Value;

use crate::calendar_time as time;
use crate::check::check_post;
use crate::jobs::PublishJobStore;
use crate::platform;
use crate::platforms::{linkedin, youtube};
use crate::protocol::{
    PublishCancelInput, PublishEnqueueInput, PublishEnqueueOutput, PublishGetInput, PublishJob,
    PublishListInput, PublishListOutput, PublishMedia, PublishPayload, Scope, PUBLISH_PLATFORMS,
    PUBLISH_STATES,
};
use crate::util::{
    bad, in_txn, invalid_transition, non_empty, not_found, parse_input, path_safe, require_channel,
    to_value,
};
use crate::{fnv1a, Fail};

/// One media item of a calendar entry. The URL the platform fetches comes from the enqueue input.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CalendarMedia {
    pub hash: String,
    pub kind: String,
    pub duration_ms: Option<u64>,
}

/// A calendar entry as `enqueue` reads it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CalendarEntry {
    pub platform: String,
    pub format: String,
    pub caption: String,
    pub media: Vec<CalendarMedia>,
    pub revision: i64,
    pub approval_state: String,
    pub approved_entry_revision: Option<i64>,
    /// The approved follow-up comment. Blank is none. Any other one refuses the enqueue (`comment_unsupported`):
    /// no store can yet hold the state a lost comment answer leaves a published job in.
    pub first_comment: Option<String>,
}

/// The host's calendar, read only.
pub trait CalendarReader {
    /// The entry `entry_id` of exactly `scope`, if stored. Called inside the store's write transaction, so it
    /// reads over that connection or one that sees the committed state, and it writes nothing.
    fn calendar_entry(&self, scope: &Scope, entry_id: &str) -> Result<Option<CalendarEntry>, Fail>;
}

/// One text the post would carry.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PublicText {
    /// `caption`, `first_comment`, or the setting it came from (`settings.title`).
    pub field: String,
    pub text: String,
}

/// What the gate judges: the post exactly as it would be frozen into the job.
#[derive(Debug)]
pub struct PostToGate<'a> {
    pub scope: &'a Scope,
    pub entry_id: &'a str,
    pub entry_revision: i64,
    pub platform: &'a str,
    pub remote_account: &'a str,
    pub payload: &'a PublishPayload,
    /// Every non-blank text of the payload: the caption, the follow-up comment, each string in the settings
    /// that is not a request option, and the document title LinkedIn cuts from the caption (`media_title`).
    /// Both checks must cover all of them.
    pub texts: &'a [PublicText],
}

/// A check's answer. Only `Pass` lets a job be written.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum GateVerdict {
    Pass,
    /// The check ran and refused; why.
    Refused(String),
    /// The check could not decide (no policy, missing data, an answer it does not understand); why.
    Unknown(String),
}

/// The host's text gate and claim check. Both are required; neither has a default. Asked by [`enqueue`] and again
/// before every write to a platform, each time inside the store's write transaction, under the same rule as
/// [`CalendarReader::calendar_entry`].
pub trait PublishGate {
    fn text_gate(&self, post: &PostToGate<'_>) -> Result<GateVerdict, Fail>;
    fn claim_check(&self, post: &PostToGate<'_>) -> Result<GateVerdict, Fail>;
}

/// The host's id prefixes. Stored job ids depend on `job_id`, so a host keeps the one it has used.
#[derive(Debug, Clone, Copy)]
pub struct JobNames<'a> {
    /// Before the 16 hex digits of a job id.
    pub job_id: &'a str,
    /// Before the job id in the idempotency key sent to a platform.
    pub idempotency_key: &'a str,
}

/// A job that passed every check, for the store to insert in state `queued`. Only [`enqueue`] builds one.
#[derive(Debug)]
pub struct NewPublishJob {
    pub job_id: String,
    pub scope: Scope,
    pub remote_account: String,
    pub platform: String,
    pub entry_id: String,
    pub entry_revision: i64,
    pub payload: PublishPayload,
    pub idempotency_key: String,
    /// The first phase of the platform.
    pub phase: &'static str,
    /// The instant of the command; the job's `created_at` and, with the same value, its `updated_at`.
    pub created_at: String,
    _gated: Gated,
}

/// Proof that a job passed the gate. Private to this module, so no other code can build a [`NewPublishJob`].
#[derive(Debug)]
struct Gated;

/// What the queue commands need on top of the job store.
pub trait PublishQueueStore: PublishJobStore {
    /// Inserts `job` on the caller's transaction. False when the store already held a job for the same scope,
    /// entry and revision and wrote nothing. The stored job's `created_at` and `updated_at` are both
    /// [`NewPublishJob::created_at`].
    fn insert_job(&self, job: &NewPublishJob) -> Result<bool, Fail>;
    /// The jobs of exactly `scope`, oldest first (`created_at`, then job id). `state` is one of
    /// [`PUBLISH_STATES`].
    fn list_jobs(
        &self,
        scope: &Scope,
        state: Option<&str>,
        entry_id: Option<&str>,
    ) -> Result<Vec<PublishJob>, Fail>;
}

/// Settings keys whose strings choose how the request is made and are not post text. Every other string in the
/// settings is gated, a key nobody has listed included.
const REQUEST_OPTIONS: [&str; 11] = [
    "author_organization",
    "board_id",
    "handle",
    "language",
    "langs",
    "plc_directory",
    "privacy_level",
    "privacy_status",
    "source",
    "verify_account",
    "visibility",
];

fn push_text(out: &mut Vec<PublicText>, field: String, text: &str) {
    if !text.trim().is_empty() {
        out.push(PublicText {
            field,
            text: text.to_string(),
        });
    }
}

fn strings_of(out: &mut Vec<PublicText>, field: String, value: &Value) {
    match value {
        Value::String(text) => push_text(out, field, text),
        Value::Array(items) => {
            for (i, item) in items.iter().enumerate() {
                strings_of(out, format!("{field}[{i}]"), item);
            }
        }
        Value::Object(map) => {
            for (key, item) in map {
                strings_of(out, format!("{field}.{key}"), item);
            }
        }
        Value::Null | Value::Bool(_) | Value::Number(_) => {}
    }
}

fn public_texts(platform: &str, payload: &PublishPayload) -> Result<Vec<PublicText>, Fail> {
    let mut out = Vec::new();
    push_text(&mut out, "caption".to_string(), &payload.caption);
    if let Some(comment) = payload.first_comment.as_deref() {
        push_text(&mut out, "first_comment".to_string(), comment);
    }
    match &payload.settings {
        Value::Object(map) => {
            for (key, value) in map {
                if !REQUEST_OPTIONS.contains(&key.as_str()) {
                    strings_of(&mut out, format!("settings.{key}"), value);
                }
            }
        }
        other => strings_of(&mut out, "settings".to_string(), other),
    }
    // A title cut from the caption can read differently from the caption (a number cut short, a line on its
    // own), so it is gated as sent. A given `settings.media_title` or `settings.title` is already listed.
    if platform == youtube::PLATFORM && payload.settings.get("title").is_none_or(Value::is_null) {
        push_text(
            &mut out,
            "title".to_string(),
            youtube::caption_title(&payload.caption),
        );
    }
    if platform == linkedin::PLATFORM
        && payload
            .settings
            .get("media_title")
            .is_none_or(Value::is_null)
    {
        if let Some(title) = linkedin::media_title(payload)? {
            push_text(&mut out, "media_title".to_string(), &title);
        }
    }
    Ok(out)
}

/// Refuses unless `verdict` is a pass. A port's own error is returned as it is.
fn require_pass(
    verdict: Result<GateVerdict, Fail>,
    refused: &'static str,
    unknown: &'static str,
) -> Result<(), Fail> {
    match verdict? {
        GateVerdict::Pass => Ok(()),
        GateVerdict::Refused(why) => Err((refused, why)),
        GateVerdict::Unknown(why) => Err((unknown, why)),
    }
}

/// Asks the text gate, then the claim check, about the post exactly as given. Refused unless both pass.
pub(crate) fn require_gate(
    gate: &dyn PublishGate,
    scope: &Scope,
    entry_id: &str,
    entry_revision: i64,
    platform: &str,
    remote_account: &str,
    payload: &PublishPayload,
) -> Result<(), Fail> {
    let texts = public_texts(platform, payload)?;
    let post = PostToGate {
        scope,
        entry_id,
        entry_revision,
        platform,
        remote_account,
        payload,
        texts: &texts,
    };
    require_pass(
        gate.text_gate(&post),
        "text_gate_refused",
        "text_gate_unknown",
    )?;
    require_pass(
        gate.claim_check(&post),
        "claim_check_refused",
        "claim_check_unknown",
    )
}

fn job_id_for(prefix: &str, scope: &Scope, entry_id: &str, entry_revision: i64) -> String {
    let key = format!(
        "{}\u{1f}{}\u{1f}{}\u{1f}{}\u{1f}{}",
        scope.venture, scope.channel, scope.account, entry_id, entry_revision
    );
    format!("{prefix}{:016x}", fnv1a(&key))
}

/// `publish.enqueue`: one job for one calendar entry at one approved revision. The entry must be `approved` at
/// exactly its current revision, and the post must pass the platform check, the text gate and the claim check.
/// A second enqueue of the same revision returns the job that already exists (`created: false`) and writes
/// nothing.
///
/// Errors added by the gate: `text_gate_refused`, `text_gate_unknown`, `claim_check_refused`,
/// `claim_check_unknown`, and whatever error a port returns. An entry with a non-blank `first_comment` is
/// refused `comment_unsupported` on every platform.
pub fn enqueue(
    store: &dyn PublishQueueStore,
    calendar: &dyn CalendarReader,
    gate: &dyn PublishGate,
    names: &JobNames<'_>,
    input: Value,
) -> Result<Value, Fail> {
    store.require_role()?;
    let req: PublishEnqueueInput = parse_input(input, "publish.enqueue")?;
    non_empty(&req.entry_id, "entry_id")?;
    path_safe(&req.remote_account, "remote_account")?;
    let stamp = time::format_instant(time::now_secs(req.now.as_deref())?);

    let output = in_txn(store, || {
        require_channel(store, &req.scope)?;
        let entry = calendar
            .calendar_entry(&req.scope, &req.entry_id)?
            .ok_or_else(|| {
                (
                    "not_found",
                    format!("no calendar entry {} for this scope", req.entry_id),
                )
            })?;
        let revision = entry.revision;
        if entry.approval_state != "approved" || entry.approved_entry_revision != Some(revision) {
            return Err((
                "approval_required",
                format!(
                    "entry {} is at revision {revision} with approval {}{}: only an entry approved at exactly its current revision can be enqueued",
                    req.entry_id,
                    entry.approval_state,
                    entry
                        .approved_entry_revision
                        .map(|r| format!(" at revision {r}"))
                        .unwrap_or_default()
                ),
            ));
        }
        let platform = entry.platform;
        if !PUBLISH_PLATFORMS.contains(&platform.as_str()) {
            return Err((
                "platform_unsupported",
                format!(
                    "the publish core drives {}; entry platform is {platform}",
                    PUBLISH_PLATFORMS.join(", ")
                ),
            ));
        }
        if entry.caption.trim().is_empty() {
            return Err((
                "caption_empty",
                "the entry has no caption to publish".to_string(),
            ));
        }

        let job_id = job_id_for(names.job_id, &req.scope, &req.entry_id, revision);
        if let Some(existing) = store.load_job(&req.scope, &job_id)? {
            return Ok(PublishEnqueueOutput {
                job: existing,
                created: false,
            });
        }

        // A lost comment answer moves a `published` job to `outcome_unknown`, which a store that treats
        // `published` as finished refuses to save, so no job may reach the comment phase yet.
        if entry
            .first_comment
            .as_deref()
            .is_some_and(|text| !text.trim().is_empty())
        {
            return Err((
                "comment_unsupported",
                "the publish engine cannot post a first comment yet; remove it from the entry and approve it again"
                    .to_string(),
            ));
        }

        let payload = PublishPayload {
            caption: entry.caption,
            format: entry.format,
            media: entry
                .media
                .into_iter()
                .map(|m| PublishMedia {
                    url: req.media_urls.get(&m.hash).cloned(),
                    hash: m.hash,
                    kind: m.kind,
                    duration_ms: m.duration_ms,
                })
                .collect(),
            settings: if req.settings.is_null() {
                Value::Object(serde_json::Map::new())
            } else {
                req.settings.clone()
            },
            first_comment: None,
        };
        check_post(&platform, &payload, &req.remote_account)?;
        let spec = platform::spec(&platform).ok_or_else(|| {
            (
                "platform_unsupported",
                format!("no platform spec for {platform}"),
            )
        })?;

        require_gate(
            gate,
            &req.scope,
            &req.entry_id,
            revision,
            &platform,
            &req.remote_account,
            &payload,
        )?;

        let created = store.insert_job(&NewPublishJob {
            idempotency_key: format!("{}{job_id}", names.idempotency_key),
            job_id: job_id.clone(),
            scope: req.scope.clone(),
            remote_account: req.remote_account.clone(),
            platform,
            entry_id: req.entry_id.clone(),
            entry_revision: revision,
            payload,
            phase: platform::first_phase(spec),
            created_at: stamp.clone(),
            _gated: Gated,
        })?;
        let job = store
            .load_job(&req.scope, &job_id)?
            .ok_or_else(|| not_found(&job_id))?;
        Ok(PublishEnqueueOutput { job, created })
    })?;
    to_value(&output)
}

/// `publish.get`: one job in scope.
pub fn get(store: &dyn PublishQueueStore, input: Value) -> Result<Value, Fail> {
    let req: PublishGetInput = parse_input(input, "publish.get")?;
    require_channel(store, &req.scope)?;
    let job = store
        .load_job(&req.scope, &req.job_id)?
        .ok_or_else(|| not_found(&req.job_id))?;
    to_value(&job)
}

/// `publish.list`: the jobs in one scope, oldest first, filtered by state and entry when given.
pub fn list(store: &dyn PublishQueueStore, input: Value) -> Result<Value, Fail> {
    let req: PublishListInput = parse_input(input, "publish.list")?;
    if let Some(state) = req.state.as_deref() {
        if !PUBLISH_STATES.contains(&state) {
            return Err(bad(format!(
                "state must be one of {}, got {state}",
                PUBLISH_STATES.join(", ")
            )));
        }
    }
    require_channel(store, &req.scope)?;
    let jobs = store.list_jobs(&req.scope, req.state.as_deref(), req.entry_id.as_deref())?;
    to_value(&PublishListOutput {
        scope: req.scope,
        jobs,
    })
}

/// `publish.cancel`: stops a job that has not put anything public. Refused for a terminal job, for
/// `outcome_unknown` (a post may exist: reconcile first), while a write request is in flight, and once
/// the platform has returned a post id.
pub fn cancel(store: &dyn PublishQueueStore, input: Value) -> Result<Value, Fail> {
    store.require_role()?;
    let req: PublishCancelInput = parse_input(input, "publish.cancel")?;
    let stamp = time::format_instant(time::now_secs(req.now.as_deref())?);
    let reason = req
        .reason
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or("cancelled by the operator")
        .to_string();
    let job = in_txn(store, || {
        require_channel(store, &req.scope)?;
        let mut job = store
            .load_job(&req.scope, &req.job_id)?
            .ok_or_else(|| not_found(&req.job_id))?;
        if matches!(job.state.as_str(), "published" | "failed" | "cancelled") {
            return Err(invalid_transition(format!(
                "job {} is {}: it is already finished",
                job.job_id, job.state
            )));
        }
        if job.state == "outcome_unknown" || job.inflight.is_some() || job.remote.post_id.is_some()
        {
            return Err(invalid_transition(format!(
                "job {} may already have a post on the platform: run publish.reconcile, not publish.cancel",
                job.job_id
            )));
        }
        job.state = "cancelled".to_string();
        job.next_attempt_at = None;
        job.last_error_code = Some("cancelled_by_operator".to_string());
        job.last_error_message = Some(reason.clone());
        store.save_job(&mut job, &stamp)?;
        Ok(job)
    })?;
    to_value(&job)
}
