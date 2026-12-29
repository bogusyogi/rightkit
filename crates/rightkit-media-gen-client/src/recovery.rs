//! Restart recovery: drive what was journaled, import what finished, and acknowledge only what the
//! caller committed. Nothing is bought unasked: a request the engine refused is asked again only when
//! `retry_failed` says so, and a request with a job is never submitted again.

use crate::engine::{JobRecord, Runner};
use crate::error::{Error, Result};
use crate::journal::{ImportRecord, RequestEntry, RequestState};
use crate::orchestrator::{Orchestrator, Submission};

/// What the caller did with a recovered import.
#[derive(Debug)]
pub enum Commit<T> {
    /// The project holds the result: acknowledge it.
    Done(T),
    /// Another operation of the caller finishes this result; it stays held.
    Deferred(T),
}

/// What recovery did with one request.
#[derive(Debug)]
pub enum Recovery<T, E> {
    /// The request has no job: the engine could not be asked, or refused it.
    Refused(Error),
    StatusUnknown {
        job_id: String,
        error: Error,
    },
    ImportFailed {
        job_id: String,
        error: Error,
    },
    /// The import is kept and held; the next recovery commits it again.
    CommitFailed {
        job_id: String,
        failure: E,
    },
    /// The job failed or was cancelled.
    Ended(JobRecord),
    Running(JobRecord),
    Imported {
        job_id: String,
        assets: usize,
        done: T,
    },
    Deferred {
        job_id: String,
        done: T,
    },
}

impl<R: Runner> Orchestrator<R> {
    /// Recover `only` this request, or every open one: requests without a job are driven as
    /// [`Self::recover`] drives them, and every submitted request that is not imported, or whose
    /// import is still held, is polled, imported and handed to `commit`. The result is
    /// acknowledged only after `commit` returns [`Commit::Done`]; a `recover.imported` event
    /// follows. `retry_failed` first returns refused requests to pending.
    pub fn recover_results<T, E>(
        &self,
        only: Option<&str>,
        retry_failed: bool,
        mut commit: impl FnMut(&RequestEntry, &[ImportRecord]) -> std::result::Result<Commit<T>, E>,
    ) -> Result<Vec<(String, Recovery<T, E>)>> {
        self.ensure_ready()?;
        let wanted = |id: &str| only.is_none_or(|o| o == id);
        if retry_failed {
            self.journal().update(|d| {
                for e in d.requests.values_mut() {
                    if e.state == RequestState::Failed && wanted(&e.request_id) {
                        e.state = RequestState::Pending;
                        e.error = None;
                    }
                }
                Ok(())
            })?;
        }
        let mut driven: Vec<(String, Result<Submission>)> = match only {
            Some(rid) => {
                let journal = self.journal().read()?;
                let entry = journal
                    .requests
                    .get(rid)
                    .ok_or_else(|| Error::UnknownRequest {
                        request_id: rid.to_string(),
                    })?;
                let open = !journal.imported(rid) || journal.holds(rid);
                if open {
                    vec![(rid.to_string(), self.resume(entry))]
                } else {
                    Vec::new()
                }
            }
            None => self.recover()?,
        };
        let journal = self.journal().read()?;
        for e in journal.requests.values() {
            let open = !journal.imported(&e.request_id) || journal.holds(&e.request_id);
            if let (RequestState::Submitted, Some(job_id)) = (e.state, e.job_id.as_ref()) {
                if wanted(&e.request_id)
                    && open
                    && !driven.iter().any(|(rid, _)| *rid == e.request_id)
                {
                    driven.push((
                        e.request_id.clone(),
                        Ok(Submission {
                            request_id: e.request_id.clone(),
                            job_id: job_id.clone(),
                            deduplicated: true,
                        }),
                    ));
                }
            }
        }
        let mut out = Vec::with_capacity(driven.len());
        for (rid, sub) in driven {
            let done = match sub {
                Ok(sub) => self.settle_recovered(&rid, sub.job_id, &mut commit)?,
                Err(e) => Recovery::Refused(e),
            };
            out.push((rid, done));
        }
        Ok(out)
    }

    /// Continue one journaled request without buying anything it was refused.
    fn resume(&self, entry: &RequestEntry) -> Result<Submission> {
        if entry.state == RequestState::Failed {
            let e = entry.error.clone().unwrap_or_default();
            return Err(Error::RequestFailed {
                request_id: entry.request_id.clone(),
                code: e["code"].as_str().unwrap_or("unknown").into(),
                message: e["message"].as_str().unwrap_or("").into(),
            });
        }
        match &entry.job_id {
            Some(job_id) => Ok(Submission {
                request_id: entry.request_id.clone(),
                job_id: job_id.clone(),
                deduplicated: true,
            }),
            None => self.submit(&entry.spec(), Some(&entry.request_id)),
        }
    }

    fn settle_recovered<T, E>(
        &self,
        request_id: &str,
        job_id: String,
        commit: &mut impl FnMut(&RequestEntry, &[ImportRecord]) -> std::result::Result<Commit<T>, E>,
    ) -> Result<Recovery<T, E>> {
        let job = match self.client().job_status(&job_id) {
            Ok(job) => job,
            Err(error) => return Ok(Recovery::StatusUnknown { job_id, error }),
        };
        match job.status.as_str() {
            "complete" => {}
            "failed" | "cancelled" => return Ok(Recovery::Ended(job)),
            _ => return Ok(Recovery::Running(job)),
        }
        let records = match self.import_unacked(request_id) {
            Ok(records) => records,
            Err(error) => return Ok(Recovery::ImportFailed { job_id, error }),
        };
        self.record_cost(&job_id, job.est_usd, job.actual_usd)?;
        let entry = self.request(request_id)?;
        match commit(&entry, &records) {
            Ok(Commit::Done(done)) => {
                let assets = records.len();
                self.ack_imports(records)?;
                let _ = self.flush_acks();
                self.client().emit(serde_json::json!({
                    "event": "recover.imported", "request_id": request_id, "assets": assets,
                }));
                Ok(Recovery::Imported {
                    job_id,
                    assets,
                    done,
                })
            }
            Ok(Commit::Deferred(done)) => Ok(Recovery::Deferred { job_id, done }),
            Err(failure) => Ok(Recovery::CommitFailed { job_id, failure }),
        }
    }
}
