//! The publish job table (`publish_jobs`, a `rightkit-job-queue` `JobTable`), its rows as jobs, and the queue.
use rightkit_db::rusqlite::{self, params, Connection, OptionalExtension};
use rightkit_job_queue::{
    Expect, Ext, ExtColumn, JobError, JobRecord, JobTable, NewJob, Resolution, StatusModel,
    StoreConfig, SubmitOptions, Transition, CANCELLED, COMPLETE, FAILED, QUEUED,
};
use rightkit_social_publish::jobs::PublishJobStore;
use rightkit_social_publish::protocol::{PublishJob, Scope};
use rightkit_social_publish::queue::{
    CalendarEntry, CalendarMedia, CalendarReader, NewPublishJob, PublishQueueStore,
};
use rightkit_social_publish::util::{db_err, internal, invalid_transition, not_found};
use serde_json::{json, Value};

use super::PublishStore;
use crate::Fail;

/// Schema v5, the publish job table: pass it to [`crate::ChannelStore`] as `publish_jobs`. See `store_config`
/// for its layout.
pub fn create_job_table(conn: &Connection) -> rusqlite::Result<()> {
    job_table()
        .init_schema(conn)
        .map(|_| ())
        .map_err(|e| rusqlite::Error::ToSqlConversionFailure(Box::new(e)))
}

/// The publish job table: a rightkit-job-queue `JobTable` over `publish_jobs`, used on the caller's transaction with
/// the row revision (`revision`) as the compare-and-swap. Core columns hold the id, the store status, timestamps and
/// the held-submission error; every job field is an extension column of the same name, except the retry
/// counter, which is `retries` (the core `attempts` is the store's own submission counter and cannot be reset).
/// Statuses: `queued`, `running`, `waiting`, held `outcome_unknown`, and the fixed terminals `complete` (the job state
/// `published`), `failed`, `cancelled`.
fn store_config() -> StoreConfig {
    let live = [QUEUED, "running", "waiting"];
    let mut model = StatusModel::new(QUEUED, [QUEUED, "running", "waiting", UNKNOWN]).hold(UNKNOWN);
    for from in live {
        for to in live {
            if from != to {
                model = model.allow(from, to);
            }
        }
    }
    StoreConfig::new()
        .jobs_table("publish_jobs")
        .column(ExtColumn::text("venture").not_null())
        .column(ExtColumn::text("channel").not_null())
        .column(ExtColumn::text("account").not_null())
        .column(ExtColumn::text("remote_account").not_null())
        .column(ExtColumn::text("platform").not_null())
        .column(ExtColumn::text("entry_id").not_null())
        .column(ExtColumn::integer("entry_revision").not_null())
        .column(ExtColumn::text("payload_json").not_null())
        .column(ExtColumn::text("idempotency_key").not_null())
        .column(ExtColumn::text("phase").not_null())
        .column(ExtColumn::text("remote_json").not_null().default("{}"))
        .column(ExtColumn::integer("retries").not_null().default(0))
        .column(ExtColumn::integer("polls").not_null().default(0))
        .column(ExtColumn::integer("reconciles").not_null().default(0))
        .column(ExtColumn::text("inflight"))
        .column(ExtColumn::text("next_attempt_at"))
        .column(ExtColumn::text("last_error_code"))
        .column(ExtColumn::text("last_error_message"))
        .column(ExtColumn::text("resolution_json"))
        // The store's external-id column (hold/resolve need one). The platform ids are kept in `remote_json`.
        .column(ExtColumn::text("provider_id"))
        .external_id("provider_id")
        .row_revision("revision")
        .unique(["venture", "channel", "account", "entry_id", "entry_revision"])
        .statuses(model)
        .app_schema(
            "CREATE INDEX IF NOT EXISTS publish_jobs_by_status ON publish_jobs (venture, channel, account, status, created_at);",
        )
}

/// The shared job table. Built once; the configuration is fixed, so it cannot fail validation at run time.
pub(crate) fn job_table() -> &'static JobTable {
    static TABLE: std::sync::OnceLock<JobTable> = std::sync::OnceLock::new();
    TABLE.get_or_init(|| {
        JobTable::new(&store_config()).expect("the publish job table configuration is valid")
    })
}

/// The held status a job sits in while a request may have been accepted and nobody knows.
const UNKNOWN: &str = "outcome_unknown";

/// The store status behind a job state name.
pub(crate) fn status_of(state: &str) -> &str {
    if state == "published" {
        COMPLETE
    } else {
        state
    }
}

/// The job state name of a store status.
pub(crate) fn state_of(status: &str) -> &str {
    if status == COMPLETE {
        "published"
    } else {
        status
    }
}

/// A store failure as a command failure. A stale revision is `revision_conflict`: another command changed the job
/// while this one was in flight.
fn store_fail(e: JobError, job_id: &str) -> Fail {
    if e.is_revision_conflict() {
        return conflict(job_id);
    }
    match e.code.as_str() {
        "illegal_transition" => invalid_transition(e.message),
        _ => db_err(e),
    }
}

fn conflict(job_id: &str) -> Fail {
    (
        "revision_conflict",
        format!(
            "publish job {job_id} changed while this command ran; read it with publish.get and run publish.reconcile if its state is outcome_unknown"
        ),
    )
}

fn ext_text(rec: &JobRecord, column: &str) -> String {
    rec.ext_str(column).unwrap_or_default().to_string()
}

fn ext_opt(rec: &JobRecord, column: &str) -> Option<String> {
    rec.ext_str(column).map(str::to_string)
}

fn ext_int(rec: &JobRecord, column: &str) -> i64 {
    rec.ext.get(column).and_then(Value::as_i64).unwrap_or(0)
}

/// A stored row as the protocol's job, with the store status mapped to the job state. `revision` is the
/// store's row revision plus one, so the first revision of a job is still 1.
fn job_from_record(rec: &JobRecord) -> Result<PublishJob, Fail> {
    let payload = serde_json::from_str(&ext_text(rec, "payload_json")).map_err(db_err)?;
    let remote = serde_json::from_str(&ext_text(rec, "remote_json")).map_err(db_err)?;
    let resolution = ext_opt(rec, "resolution_json")
        .map(|text| serde_json::from_str(&text).map_err(db_err))
        .transpose()?;
    Ok(PublishJob {
        job_id: rec.job.job_id.clone(),
        scope: Scope {
            venture: ext_text(rec, "venture"),
            channel: ext_text(rec, "channel"),
            account: ext_text(rec, "account"),
        },
        remote_account: ext_text(rec, "remote_account"),
        platform: ext_text(rec, "platform"),
        entry_id: ext_text(rec, "entry_id"),
        entry_revision: ext_int(rec, "entry_revision"),
        payload,
        idempotency_key: ext_text(rec, "idempotency_key"),
        phase: ext_text(rec, "phase"),
        remote,
        attempts: ext_int(rec, "retries"),
        polls: ext_int(rec, "polls"),
        reconciles: ext_int(rec, "reconciles"),
        inflight: ext_opt(rec, "inflight"),
        next_attempt_at: ext_opt(rec, "next_attempt_at"),
        state: state_of(&rec.job.status).to_string(),
        last_error_code: ext_opt(rec, "last_error_code"),
        last_error_message: ext_opt(rec, "last_error_message"),
        created_at: rec.job.created_at.clone(),
        updated_at: rec.job.updated_at.clone(),
        revision: job_table().revision_of(rec).unwrap_or(0) + 1,
        resolution,
    })
}

/// One job by id, checked against the scope. None when the id is unknown or belongs to another scope.
pub(crate) fn load(
    conn: &Connection,
    scope: &Scope,
    job_id: &str,
) -> Result<Option<PublishJob>, Fail> {
    let rec = match job_table().record(conn, job_id) {
        Ok(rec) => rec,
        Err(e) if e.code == "job_not_found" => return Ok(None),
        Err(e) => return Err(db_err(e)),
    };
    if rec.ext_str("venture") != Some(scope.venture.as_str())
        || rec.ext_str("channel") != Some(scope.channel.as_str())
        || rec.ext_str("account") != Some(scope.account.as_str())
    {
        return Ok(None);
    }
    job_from_record(&rec).map(Some)
}

/// Cancels a job that is not finished, on the caller's transaction, as `publish.cancel` does, and bumps its
/// revision. The caller has checked that no request is in flight and no post exists (`account.disconnect` does).
pub(super) fn cancel_job(
    conn: &Connection,
    job_id: &str,
    code: &str,
    message: &str,
    stamp: &str,
) -> Result<(), Fail> {
    let rec = job_table()
        .record(conn, job_id)
        .map_err(|e| store_fail(e, job_id))?;
    let mut job = job_from_record(&rec)?;
    job.state = "cancelled".to_string();
    job.next_attempt_at = None;
    job.last_error_code = Some(code.to_string());
    job.last_error_message = Some(message.to_string());
    save(conn, &mut job, stamp)
}

/// The mutable fields of a job as extension-column values (the resolution only once there is one).
fn job_ext(job: &PublishJob) -> Result<Ext, Fail> {
    let mut ext = Ext::new();
    ext.insert("phase".into(), job.phase.clone().into());
    ext.insert(
        "remote_json".into(),
        serde_json::to_string(&job.remote).map_err(internal)?.into(),
    );
    ext.insert("retries".into(), job.attempts.into());
    ext.insert("polls".into(), job.polls.into());
    ext.insert("reconciles".into(), job.reconciles.into());
    ext.insert("inflight".into(), job.inflight.clone().into());
    ext.insert("next_attempt_at".into(), job.next_attempt_at.clone().into());
    ext.insert("last_error_code".into(), job.last_error_code.clone().into());
    ext.insert(
        "last_error_message".into(),
        job.last_error_message.clone().into(),
    );
    if let Some(resolution) = job.resolution.as_ref() {
        ext.insert(
            "resolution_json".into(),
            serde_json::to_string(resolution).map_err(internal)?.into(),
        );
    }
    Ok(ext)
}

/// The job's last error as the store's own error value (what a held, abandoned or failed job records).
fn job_error(job: &PublishJob, fallback: &str) -> JobError {
    JobError::new(
        job.last_error_code
            .clone()
            .unwrap_or_else(|| fallback.to_string()),
        job.last_error_message.clone().unwrap_or_default(),
    )
}

/// What a published job records as the store's result.
fn job_result(job: &PublishJob) -> Value {
    json!({ "post_id": job.remote.post_id, "permalink": job.remote.permalink })
}

/// Write the job's mutable fields through the job table, on the caller's transaction, bumping the revision. A
/// stale revision is `revision_conflict`: another command changed the job while this one was in flight.
///
/// The job state maps onto the store's moves: a live job moves with one `transition`; a job that becomes
/// `outcome_unknown` is held (`hold_submission`); a held job leaves only through `resolve` (back to `queued`, to
/// `published` as an adoption, to `failed` as an abandonment) or stays held with new fields; a finished job takes
/// only field writes. The fields are written first (`set_ext`) when the move is a hold or a resolve, so both
/// steps are one atomic change of the caller's transaction.
fn save(conn: &Connection, job: &mut PublishJob, stamp: &str) -> Result<(), Fail> {
    let table = job_table();
    let id = job.job_id.clone();
    let expect = Expect::new().revision(job.revision - 1);
    let fail = |e: JobError| store_fail(e, &id);
    let before = table.record(conn, &id).map_err(|e| {
        if e.code == "job_not_found" {
            conflict(&id)
        } else {
            fail(e)
        }
    })?;
    let held = table.config().status_model().is_held(&before.job.status);
    // A held job leaves only by `resolve`. An adopted post continues at its next phase, which the machine
    // writes as `running`; the store has no held -> running move, so the job is requeued at that phase and
    // the next step picks it up.
    if held && job.state == "running" {
        job.state = "queued".to_string();
    }
    let want = status_of(&job.state);
    let ext = job_ext(job)?;
    let after = if before.job.is_terminal() {
        if want != before.job.status {
            return Err(invalid_transition(format!(
                "job {id} is {}: a finished job cannot become {}",
                state_of(&before.job.status),
                job.state
            )));
        }
        table.set_ext(conn, &id, expect, &ext).map_err(fail)?
    } else if held {
        let fields = table.set_ext(conn, &id, expect, &ext).map_err(fail)?;
        if want == UNKNOWN {
            fields
        } else {
            let next = Expect::new().revision(table.revision_of(&fields).unwrap_or(0));
            let (resolution, to) = match want {
                QUEUED => (Resolution::Resubmit, Some(QUEUED)),
                COMPLETE => (Resolution::Adopt(job_result(job)), None),
                FAILED => (Resolution::Abandon(job_error(job, "failed")), None),
                _ => {
                    return Err(invalid_transition(format!(
                    "job {id} is outcome_unknown: it can be requeued, published or failed, not {}",
                    job.state
                )))
                }
            };
            table
                .resolve(conn, &id, next, &resolution, to)
                .map_err(fail)?
        }
    } else if want == UNKNOWN {
        let fields = table.set_ext(conn, &id, expect, &ext).map_err(fail)?;
        let next = Expect::new().revision(table.revision_of(&fields).unwrap_or(0));
        table
            .hold_submission(conn, &id, next, &job_error(job, UNKNOWN), UNKNOWN)
            .map_err(fail)?
            .ok_or_else(|| conflict(&id))?
    } else {
        let mut t = Transition {
            to: Some(want.to_string()),
            ext,
            ..Transition::default()
        };
        match want {
            COMPLETE => t = t.result(job_result(job)).error(None),
            FAILED | CANCELLED => t = t.error(Some(job_error(job, want).to_json())),
            _ => {}
        }
        table
            .transition(conn, &id, expect, &t)
            .map_err(fail)?
            .ok_or_else(|| conflict(&id))?
    };
    // RIGHTKIT-GAP (rightkit-job-queue, bogusyogi/rightkit#1079): caller-supplied timestamps. A job row's
    // `updated_at` is the instant of the command that wrote it (`stamp`), because resolve, analytics, optimise
    // and hook-test read it as the publish instant and compare it with injected clocks. Every `JobTable` move
    // and field write stamps the store's clock, so it is set here. The write leaves the row revision alone, so
    // the compare-and-swap is unaffected.
    conn.execute(
        &format!(
            "UPDATE {} SET updated_at = ?2 WHERE job_id = ?1",
            table.name()
        ),
        params![id, stamp],
    )
    .map_err(db_err)?;
    if job.state == "published" {
        // The calendar entry this job published moves to `published` when it is still the revision the job was
        // approved under. Its revision is not bumped: the approved revision keeps meaning what was posted.
        conn.execute(
            "UPDATE calendar_entries SET state = 'published', paused_from = NULL, updated_at = ?5
             WHERE venture = ?1 AND channel = ?2 AND account = ?3 AND entry_id = ?4
               AND revision = ?6 AND state <> 'published'",
            params![
                job.scope.venture,
                job.scope.channel,
                job.scope.account,
                job.entry_id,
                stamp,
                job.entry_revision
            ],
        )
        .map_err(db_err)?;
    }
    job.revision = table.revision_of(&after).unwrap_or(0) + 1;
    job.updated_at = stamp.to_string();
    Ok(())
}
impl PublishJobStore for PublishStore {
    fn load_job(&self, scope: &Scope, job_id: &str) -> Result<Option<PublishJob>, Fail> {
        load(&self.conn, scope, job_id)
    }

    fn save_job(&self, job: &mut PublishJob, stamp: &str) -> Result<(), Fail> {
        save(&self.conn, job, stamp)
    }

    fn other_remote_json(
        &self,
        scope: &Scope,
        platform: &str,
        except_job: &str,
    ) -> Result<Vec<String>, Fail> {
        let mut stmt = self
            .conn
            .prepare(
                "SELECT remote_json FROM publish_jobs
                 WHERE venture = ?1 AND channel = ?2 AND account = ?3 AND platform = ?4 AND job_id <> ?5",
            )
            .map_err(db_err)?;
        let rows = stmt
            .query_map(
                params![
                    scope.venture,
                    scope.channel,
                    scope.account,
                    platform,
                    except_job
                ],
                |r| r.get::<_, String>(0),
            )
            .map_err(db_err)?;
        rows.collect::<Result<Vec<String>, _>>().map_err(db_err)
    }

    fn require_role(&self) -> Result<(), Fail> {
        (self.host.require_role)()
    }
}

impl PublishQueueStore for PublishStore {
    fn insert_job(&self, job: &NewPublishJob) -> Result<bool, Fail> {
        let job_id = job.job_id.as_str();
        let payload_json = serde_json::to_string(&job.payload).map_err(internal)?;
        let mut ext = Ext::new();
        ext.insert("venture".into(), job.scope.venture.clone().into());
        ext.insert("channel".into(), job.scope.channel.clone().into());
        ext.insert("account".into(), job.scope.account.clone().into());
        ext.insert("remote_account".into(), job.remote_account.clone().into());
        ext.insert("platform".into(), job.platform.clone().into());
        ext.insert("entry_id".into(), job.entry_id.clone().into());
        ext.insert("entry_revision".into(), job.entry_revision.into());
        ext.insert("payload_json".into(), payload_json.into());
        ext.insert("idempotency_key".into(), job.idempotency_key.clone().into());
        ext.insert("phase".into(), job.phase.into());
        let new_job = NewJob {
            request_id: Some(job_id.to_string()),
            kind: "publish".to_string(),
            request: json!({ "entry_id": job.entry_id, "entry_revision": job.entry_revision }),
        };
        // The table's clock is the command's instant, and the insert writes it to `created_at` and
        // `updated_at` both.
        let stamp = job.created_at.clone();
        let table = JobTable::new(&store_config().clock(move || stamp.clone()))
            .map_err(|e| store_fail(e, job_id))?;
        let options = SubmitOptions::default().job_id(job_id.to_string());
        let submitted = table
            .enqueue(&self.conn, &new_job, &ext, &options)
            .map_err(|e| store_fail(e, job_id))?;
        Ok(!submitted.deduplicated)
    }

    fn list_jobs(
        &self,
        scope: &Scope,
        state: Option<&str>,
        entry_id: Option<&str>,
    ) -> Result<Vec<PublishJob>, Fail> {
        let status = state.map(status_of);
        let ids: Vec<String> = {
            let mut stmt = self
                .conn
                .prepare(&format!(
                    "SELECT job_id FROM {}
                 WHERE venture = ?1 AND channel = ?2 AND account = ?3
                   AND (?4 IS NULL OR status = ?4) AND (?5 IS NULL OR entry_id = ?5)
                 ORDER BY created_at, job_id",
                    job_table().name()
                ))
                .map_err(db_err)?;
            let rows = stmt
                .query_map(
                    params![
                        scope.venture,
                        scope.channel,
                        scope.account,
                        status,
                        entry_id
                    ],
                    |r| r.get::<_, String>(0),
                )
                .map_err(db_err)?;
            let ids = rows.collect::<Result<Vec<String>, _>>().map_err(db_err)?;
            ids
        };
        let mut jobs = Vec::new();
        for id in ids {
            jobs.push(load(&self.conn, scope, &id)?.ok_or_else(|| not_found(&id))?);
        }
        Ok(jobs)
    }
}

/// One stored media item (`calendar_entries.media_json`).
#[derive(serde::Deserialize)]
struct StoredMedia {
    hash: String,
    kind: String,
    #[serde(default)]
    duration_ms: Option<u64>,
}

impl CalendarReader for PublishStore {
    fn calendar_entry(&self, scope: &Scope, entry_id: &str) -> Result<Option<CalendarEntry>, Fail> {
        let row = self
            .conn
            .query_row(
                "SELECT platform, format, caption, media_json, revision, approval_state, approved_entry_revision, first_comment
                 FROM calendar_entries WHERE venture = ?1 AND channel = ?2 AND account = ?3 AND entry_id = ?4",
                params![scope.venture, scope.channel, scope.account, entry_id],
                |r| {
                    Ok((
                        CalendarEntry {
                            platform: r.get(0)?,
                            format: r.get(1)?,
                            caption: r.get(2)?,
                            media: Vec::new(),
                            revision: r.get(4)?,
                            approval_state: r.get(5)?,
                            approved_entry_revision: r.get(6)?,
                            first_comment: r.get(7)?,
                        },
                        r.get::<_, String>(3)?,
                    ))
                },
            )
            .optional()
            .map_err(db_err)?;
        let Some((mut entry, media_json)) = row else {
            return Ok(None);
        };
        let media: Vec<StoredMedia> = serde_json::from_str(&media_json).map_err(db_err)?;
        entry.media = media
            .into_iter()
            .map(|m| CalendarMedia {
                hash: m.hash,
                kind: m.kind,
                duration_ms: m.duration_ms,
            })
            .collect();
        Ok(Some(entry))
    }
}
