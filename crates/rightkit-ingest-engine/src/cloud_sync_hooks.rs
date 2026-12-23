//! `cloud_sync_hooks` — the phone-to-Mac queue ("QUEUED ON MAC") as
//! `rightkit-sync` [`PassHooks`]. The engine owns `Transcript` records; the
//! `QueueRequest` and `Device` record types ride the same zone and are this
//! module's, with the same behaviour the in-house coordinator had:
//!
//!   * every pass (`outbound`): announce this Mac's `Device` record, submit
//!     claimed requests to the desktop queue, and write job progress back
//!     onto each claimed `QueueRequest` (`running` detail, `done`, `failed`,
//!     `cancelled`);
//!   * delta (`on_foreign_records`): claim `queued` requests (write
//!     `running` + `executingDevice`), cancel on the phone's request, adopt a
//!     job after a relaunch.
//!
//! Request bookkeeping lives in the engine ledger's `extras`
//! (`CloudNames::requests_extras_key`). The engine persists `extras` only after the records a hook
//! returned were written, and replays the delta when that write fails, so every
//! step here is idempotent: the job id is deterministic (`qr-<request id>`)
//! and `submit` is skipped when the engine already has the job.
//!
//! Ordering ("Transcript before the request is marked done with `itemID`").
//! The engine writes hook records *before* its own uploads in a pass, so
//! queuing the transcript upload "first" cannot order the two writes within
//! one pass (rightkit-sync 0.1.1's `depends_on` hint is the intended
//! replacement). Instead `done` is gated on a read-back: it is written only
//! when the transcript record `mac-<job id>` exists in the zone. On the pass
//! that finishes the job the engine publishes the row (it is a new local
//! item) and the hook asks the worker for a prompt follow-up pass
//! ([`RequestHooks::take_followup`]); that pass sees the record and writes
//! `done`.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

use rightkit_ingest_protocol::Stage;
use rightkit_sync::{Backend, Extras, PassHooks, RawRecord};
use serde::{Deserialize, Serialize};

use crate::cloud_sync_bridge::{self as bridge, EngineBridge};
use crate::cloud_sync_schema::{
    record_type, DevicePayload, DevicePlatform, QueueRequestPayload, QueueRequestStatus,
};

pub fn now_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as i64
}

/// Durable request bookkeeping (what `MacSyncLedger` kept for requests).
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
struct RequestLedger {
    /// Claimed QueueRequest id -> engine job id.
    request_jobs: BTreeMap<String, String>,
    /// Last status seen/written per request, so a relaunch resumes correctly.
    request_status: BTreeMap<String, QueueRequestStatus>,
    /// Last-seen full payload per request. Status writes are full-document
    /// CloudKit writes — without this a relaunch would have no record to
    /// write back and a synthetic stub would clobber fields like `url`.
    request_payloads: BTreeMap<String, QueueRequestPayload>,
    /// Claimed requests whose job has not been handed to the desktop queue
    /// yet (submitted on the pass after the claim write landed).
    to_submit: BTreeSet<String>,
}

pub struct RequestHooks {
    engine: Arc<dyn EngineBridge>,
    backend: Arc<dyn Backend>,
    device_id: String,
    device_name: String,
    followup: Arc<AtomicBool>,
}

impl RequestHooks {
    pub fn new(
        engine: Arc<dyn EngineBridge>,
        backend: Arc<dyn Backend>,
        device_id: String,
        device_name: String,
        followup: Arc<AtomicBool>,
    ) -> Self {
        Self {
            engine,
            backend,
            device_id,
            device_name,
            followup,
        }
    }

    fn load(extras: &Extras) -> RequestLedger {
        extras
            .get(
                rightkit_ingest_protocol::host::host()
                    .cloud
                    .requests_extras_key,
            )
            .and_then(|value| serde_json::from_value::<RequestLedger>(value.clone()).ok())
            .unwrap_or_default()
    }

    fn store(extras: &mut Extras, ledger: &RequestLedger) {
        if let Ok(value) = serde_json::to_value(ledger) {
            extras.insert(
                rightkit_ingest_protocol::host::host()
                    .cloud
                    .requests_extras_key
                    .to_string(),
                value,
            );
        }
    }

    fn device_record(&self) -> RawRecord {
        let device = DevicePayload {
            id: self.device_id.clone(),
            name: self.device_name.clone(),
            platform: DevicePlatform::Mac,
            last_seen_at_ms: now_ms(),
        };
        let mut record = RawRecord::new(record_type::DEVICE, &device.record_name());
        device.apply_to(&mut record);
        record
    }

    /// Queue a full-document write of `request` (a later write for the same
    /// record in one pass replaces the earlier one) and remember it.
    fn write_request(
        &self,
        ledger: &mut RequestLedger,
        out: &mut Vec<RawRecord>,
        request: QueueRequestPayload,
        base: Option<RawRecord>,
    ) {
        let name = request.record_name();
        let mut record = base.unwrap_or_else(|| RawRecord::new(record_type::QUEUE_REQUEST, &name));
        request.apply_to(&mut record);
        out.retain(|r| r.record_name != name);
        out.push(record);
        ledger
            .request_status
            .insert(request.id.clone(), request.status);
        ledger.request_payloads.insert(request.id.clone(), request);
    }

    /// Terminal status write.
    fn set_terminal(
        &self,
        ledger: &mut RequestLedger,
        out: &mut Vec<RawRecord>,
        request_id: &str,
        status: QueueRequestStatus,
        detail: Option<String>,
        item_id: Option<String>,
    ) {
        let Some(mut request) = ledger.request_payloads.get(request_id).cloned() else {
            // Never saw the record and have no persisted payload: a synthetic
            // stub would clobber the real `url`/`requestingDevice` fields.
            // The next fetch that surfaces the record unblocks the write.
            tracing::warn!(
                target: "rightkit_ingest_engine::cloud_sync",
                request = %request_id,
                "terminal status deferred — request record not yet seen"
            );
            return;
        };
        // A terminal state must not resurrect a request the phone already
        // cancelled — cancelled stays cancelled.
        if request.status == QueueRequestStatus::Cancelled {
            ledger
                .request_status
                .insert(request_id.to_string(), QueueRequestStatus::Cancelled);
            return;
        }
        request.status = status;
        request.status_detail = detail;
        if item_id.is_some() {
            request.item_id = item_id;
        }
        request.executing_device = Some(self.device_id.clone());
        request.updated_at_ms = now_ms();
        self.write_request(ledger, out, request, None);
    }

    fn fail_request(
        &self,
        ledger: &mut RequestLedger,
        out: &mut Vec<RawRecord>,
        request_id: &str,
        detail: &str,
    ) {
        self.set_terminal(
            ledger,
            out,
            request_id,
            QueueRequestStatus::Failed,
            Some(detail.to_string()),
            None,
        );
    }

    /// Write `statusDetail` only when it changed — the phone renders every
    /// write as a queue-row update, so pointless writes spam the UI.
    fn touch_running(
        &self,
        ledger: &mut RequestLedger,
        out: &mut Vec<RawRecord>,
        request_id: &str,
        detail: &str,
    ) {
        let Some(mut request) = ledger.request_payloads.get(request_id).cloned() else {
            return;
        };
        if request.status_detail.as_deref() == Some(detail)
            && request.status == QueueRequestStatus::Running
        {
            return;
        }
        request.status = QueueRequestStatus::Running;
        request.status_detail = Some(detail.to_string());
        request.updated_at_ms = now_ms();
        self.write_request(ledger, out, request, None);
    }

    // MARK: - Delta: claim / cancel / adopt

    fn handle_request(
        &self,
        ledger: &mut RequestLedger,
        out: &mut Vec<RawRecord>,
        request: &QueueRequestPayload,
        delivered: &RawRecord,
    ) {
        let ours = request.executing_device.as_deref() == Some(self.device_id.as_str());
        match request.status {
            QueueRequestStatus::Queued if request.executing_device.is_none() => {
                self.claim(ledger, out, request, delivered);
            }
            QueueRequestStatus::Cancelled if ours => {
                if let Some(job) = ledger.request_jobs.get(&request.id).cloned() {
                    let _ = self.engine.cancel(&job);
                }
                ledger.to_submit.remove(&request.id);
                ledger
                    .request_status
                    .insert(request.id.clone(), QueueRequestStatus::Cancelled);
            }
            QueueRequestStatus::Running if ours => {
                // Relaunched mid-claim: adopt the engine job if it is still
                // there; otherwise the request failed with the crash.
                if !ledger.request_jobs.contains_key(&request.id) {
                    let job_id = bridge::engine_job_id(&request.id);
                    match self.engine.job(&job_id) {
                        Ok(Some(_)) => {
                            ledger.request_jobs.insert(request.id.clone(), job_id);
                        }
                        _ => {
                            self.fail_request(
                                ledger,
                                out,
                                &request.id,
                                crate::text().sync.phone_job_interrupted,
                            );
                            return;
                        }
                    }
                }
                ledger
                    .request_status
                    .insert(request.id.clone(), QueueRequestStatus::Running);
            }
            status => {
                ledger.request_status.insert(request.id.clone(), status);
            }
        }
    }

    /// Write `status=running` + `executingDevice` so no other device picks the
    /// request up. The job is handed to the desktop queue by `outbound` on the
    /// next pass, after this write is durable.
    fn claim(
        &self,
        ledger: &mut RequestLedger,
        out: &mut Vec<RawRecord>,
        request: &QueueRequestPayload,
        delivered: &RawRecord,
    ) {
        let mut claimed = request.clone();
        claimed.status = QueueRequestStatus::Running;
        claimed.executing_device = Some(self.device_id.clone());
        claimed.status_detail = Some(bridge::status_detail(Stage::Queued, 0));
        claimed.updated_at_ms = now_ms();
        match bridge::job_for_request(&claimed) {
            Ok(job) => {
                ledger.request_jobs.insert(claimed.id.clone(), job.id);
                ledger.to_submit.insert(claimed.id.clone());
                self.write_request(ledger, out, claimed, Some(delivered.clone()));
            }
            Err(e) => {
                // An unsupported mode/quality is an honest failure on the
                // phone's row, not a silent transcribe.
                claimed.status = QueueRequestStatus::Failed;
                claimed.status_detail = Some(e);
                self.write_request(ledger, out, claimed, Some(delivered.clone()));
            }
        }
    }

    // MARK: - Every pass: submit + reconcile

    fn submit_pending(&self, ledger: &mut RequestLedger, out: &mut Vec<RawRecord>) {
        for request_id in ledger.to_submit.clone() {
            let Some(payload) = ledger.request_payloads.get(&request_id).cloned() else {
                ledger.to_submit.remove(&request_id);
                continue;
            };
            let job_id = bridge::engine_job_id(&request_id);
            match self.engine.job(&job_id) {
                // Already handed over (a replayed pass): nothing to submit.
                Ok(Some(_)) => {
                    ledger.to_submit.remove(&request_id);
                }
                Ok(None) => match bridge::job_for_request(&payload) {
                    Ok(job) => match self.engine.submit(&job) {
                        Ok(()) => {
                            ledger.to_submit.remove(&request_id);
                        }
                        Err(e) => {
                            ledger.to_submit.remove(&request_id);
                            self.fail_request(ledger, out, &request_id, &e);
                        }
                    },
                    Err(e) => {
                        ledger.to_submit.remove(&request_id);
                        self.fail_request(ledger, out, &request_id, &e);
                    }
                },
                Err(e) => {
                    tracing::warn!(
                        target: "rightkit_ingest_engine::cloud_sync",
                        request = %request_id, error = %e,
                        "job lookup failed before submit; retried next pass"
                    );
                }
            }
        }
    }

    /// Poll every claimed request against the engine snapshot and write the
    /// truth back onto its record.
    fn reconcile(&self, ledger: &mut RequestLedger, out: &mut Vec<RawRecord>) {
        let claimed: Vec<(String, String)> = ledger
            .request_jobs
            .iter()
            .filter(|(request, _)| !ledger.to_submit.contains(*request))
            .filter(|(request, _)| {
                ledger
                    .request_status
                    .get(*request)
                    .is_some_and(|status| !status.is_terminal())
            })
            .map(|(request, job)| (request.clone(), job.clone()))
            .collect();

        for (request_id, job_id) in claimed {
            let job = match self.engine.job(&job_id) {
                Ok(Some(job)) => job,
                Ok(None) => {
                    self.set_terminal(
                        ledger,
                        out,
                        &request_id,
                        QueueRequestStatus::Failed,
                        Some(crate::text().sync.phone_job_vanished.to_string()),
                        None,
                    );
                    continue;
                }
                Err(e) => {
                    tracing::warn!(target: "rightkit_ingest_engine::cloud_sync", error = %e, "job snapshot failed");
                    continue;
                }
            };
            match job.stage {
                Stage::Done => self.complete(ledger, out, &request_id, &job_id),
                Stage::Error => self.set_terminal(
                    ledger,
                    out,
                    &request_id,
                    QueueRequestStatus::Failed,
                    job.error
                        .clone()
                        .or_else(|| Some(crate::text().sync.phone_job_failed.to_string())),
                    None,
                ),
                Stage::Cancelled => self.set_terminal(
                    ledger,
                    out,
                    &request_id,
                    QueueRequestStatus::Cancelled,
                    None,
                    None,
                ),
                stage => {
                    let detail = bridge::status_detail(stage, job.pct);
                    self.touch_running(ledger, out, &request_id, &detail);
                }
            }
        }
    }

    /// Job finished: the engine publishes the transcript as `mac-<job id>`
    /// (it is a new local item); `done` + `itemID` is written only once that
    /// record exists in the zone, so the phone never sees a done-request whose
    /// transcript is missing. See the module docs on ordering.
    fn complete(
        &self,
        ledger: &mut RequestLedger,
        out: &mut Vec<RawRecord>,
        request_id: &str,
        job_id: &str,
    ) {
        if let Err(e) = self.engine.transcript(job_id) {
            self.set_terminal(
                ledger,
                out,
                request_id,
                QueueRequestStatus::Failed,
                Some(
                    crate::text()
                        .sync
                        .phone_transcript_unreadable
                        .replace("{error}", &e.to_string()),
                ),
                None,
            );
            return;
        }
        let item_id = bridge::transcript_item_id(job_id);
        match self.backend.fetch_record(&item_id) {
            Ok(Some(record)) if record.record_type == record_type::TRANSCRIPT => {
                self.set_terminal(
                    ledger,
                    out,
                    request_id,
                    QueueRequestStatus::Done,
                    None,
                    Some(item_id),
                );
            }
            Ok(_) => {
                // Not in the zone yet: this pass's upload step publishes it.
                self.followup.store(true, Ordering::SeqCst);
            }
            Err(e) => {
                tracing::warn!(
                    target: "rightkit_ingest_engine::cloud_sync",
                    request = %request_id, error = %e,
                    "transcript read-back failed; request stays running"
                );
                self.followup.store(true, Ordering::SeqCst);
            }
        }
    }

    /// True once if a finished job is waiting for its transcript to land in the
    /// zone; the worker then runs a prompt follow-up pass (bounded).
    pub fn take_followup(&self) -> bool {
        self.followup.swap(false, Ordering::SeqCst)
    }
}

impl PassHooks for RequestHooks {
    /// The engine resets its own ledger for the new account, which empties the
    /// `extras` that hold all request bookkeeping (`rightkit-sync`
    /// `engine.rs` `bind_account`), so claimed requests of the old account are
    /// never written to the new zone. What this app owns beyond `extras`:
    /// the pending follow-up flag (dropped here) and the imported-row scope
    /// map in `mapper.rs`, which is deliberately kept — it is what stops the
    /// old account's imported rows from being offered to the new one, and it
    /// makes them "published" again on return. Local history is never touched.
    fn on_account_switch(&self, _from: &str, _to: &str) {
        self.followup.store(false, Ordering::SeqCst);
        tracing::info!(target: "rightkit_ingest_engine::cloud_sync", "iCloud account changed; request state reset");
    }

    fn outbound(&self, extras: &mut Extras) -> Vec<RawRecord> {
        let mut ledger = Self::load(extras);
        let mut out = vec![self.device_record()];
        self.submit_pending(&mut ledger, &mut out);
        self.reconcile(&mut ledger, &mut out);
        Self::store(extras, &ledger);
        out
    }

    fn on_foreign_records(&self, records: &[RawRecord], extras: &mut Extras) -> Vec<RawRecord> {
        let mut ledger = Self::load(extras);
        let mut out = Vec::new();
        let mut claimed_any = false;
        for record in records {
            if record.record_type != record_type::QUEUE_REQUEST {
                continue; // Device records (any platform) need no action here.
            }
            match QueueRequestPayload::from_record(record) {
                Some(request) => {
                    ledger
                        .request_payloads
                        .insert(request.id.clone(), request.clone());
                    let before = out.len();
                    self.handle_request(&mut ledger, &mut out, &request, record);
                    claimed_any |= out.len() > before || ledger.to_submit.contains(&request.id);
                }
                None => {
                    tracing::warn!(
                        target: "rightkit_ingest_engine::cloud_sync",
                        record = %record.record_name,
                        "quarantined undecodable cloud record"
                    );
                }
            }
        }
        if claimed_any {
            // Hand the claimed job to the desktop queue promptly.
            self.followup.store(true, Ordering::SeqCst);
        }
        Self::store(extras, &ledger);
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cloud_sync_schema::QueueRequestMode;
    use crate::test_bridge::FakeBridge;
    use crate::test_host::install_test_host;
    use crate::test_zone::TestZone;
    use rightkit_ingest_protocol::{JobInfo, Kind};
    use rightkit_sync::FieldValue;

    struct Rig {
        bridge: Arc<FakeBridge>,
        zone: TestZone,
        hooks: RequestHooks,
        extras: Extras,
    }

    fn new_rig() -> Rig {
        install_test_host();
        let bridge = Arc::new(FakeBridge::default());
        let zone = TestZone::default();
        let hooks = RequestHooks::new(
            bridge.clone(),
            Arc::new(zone.clone()),
            "mac1".to_string(),
            "Studio".to_string(),
            Arc::new(AtomicBool::new(false)),
        );
        Rig {
            bridge,
            zone,
            hooks,
            extras: Extras::new(),
        }
    }

    fn request(
        id: &str,
        status: QueueRequestStatus,
        executing: Option<&str>,
    ) -> QueueRequestPayload {
        QueueRequestPayload {
            id: id.to_string(),
            url: "https://example.com/video".into(),
            mode: QueueRequestMode::Transcribe,
            quality: None,
            created_at_ms: 1,
            requesting_device: "phone".into(),
            status,
            status_detail: None,
            item_id: None,
            executing_device: executing.map(str::to_string),
            updated_at_ms: 1,
        }
    }

    fn record_of(request: &QueueRequestPayload) -> RawRecord {
        let mut record = RawRecord::new(record_type::QUEUE_REQUEST, &request.record_name());
        request.apply_to(&mut record);
        record
    }

    fn requests_in(records: &[RawRecord]) -> Vec<QueueRequestPayload> {
        records
            .iter()
            .filter(|r| r.record_type == record_type::QUEUE_REQUEST)
            .filter_map(QueueRequestPayload::from_record)
            .collect()
    }

    fn job(id: &str, stage: Stage, pct: u8) -> JobInfo {
        JobInfo {
            id: id.to_string(),
            input: "https://example.com/video".into(),
            kind: Kind::Article,
            stage,
            pct,
            title: None,
            error: None,
            error_kind: None,
            needs_auth: None,
            media: None,
            attach_to: None,
            prepared: None,
        }
    }

    /// Deliver a queued request and return the claim the Mac wrote back.
    fn claimed(rig: &mut Rig, id: &str) -> QueueRequestPayload {
        let queued = request(id, QueueRequestStatus::Queued, None);
        let out = rig
            .hooks
            .on_foreign_records(&[record_of(&queued)], &mut rig.extras);
        let written = requests_in(&out);
        assert_eq!(written.len(), 1, "the claim is one write");
        written.into_iter().next().unwrap()
    }

    #[test]
    fn a_queued_request_is_claimed_with_a_running_write_and_a_prompt_followup() {
        let mut rig = new_rig();
        let claim = claimed(&mut rig, "r1");
        assert_eq!(claim.status, QueueRequestStatus::Running);
        assert_eq!(claim.executing_device.as_deref(), Some("mac1"));
        assert_eq!(claim.status_detail.as_deref(), Some("stage_queued"));
        assert_eq!(
            claim.url, "https://example.com/video",
            "the claim keeps the request's own fields"
        );
        assert!(rig.hooks.take_followup());
        assert!(!rig.hooks.take_followup(), "the flag is taken once");
        assert_eq!(
            RequestHooks::load(&rig.extras).request_jobs.get("r1"),
            Some(&"qr-r1".to_string()),
            "the claimed job is remembered across passes"
        );
        assert!(
            rig.bridge.submitted().is_empty(),
            "the job is handed over on the next pass"
        );
    }

    #[test]
    fn the_next_pass_announces_the_device_and_submits_the_claimed_job_once() {
        let mut rig = new_rig();
        claimed(&mut rig, "r1");
        let out = rig.hooks.outbound(&mut rig.extras);
        let device = out
            .iter()
            .find(|r| r.record_type == record_type::DEVICE)
            .expect("device record");
        assert_eq!(device.record_name, "device-mac1");
        assert!(rig.bridge.job("qr-r1").unwrap().is_some());
        assert_eq!(rig.bridge.submitted().len(), 1);
        assert_eq!(rig.bridge.submitted()[0].input, "https://example.com/video");

        rig.hooks.outbound(&mut rig.extras);
        assert_eq!(
            rig.bridge.submitted().len(),
            1,
            "a replayed pass never submits twice"
        );
    }

    #[test]
    fn an_unsupported_quality_fails_the_request_instead_of_silently_transcribing() {
        let mut rig = new_rig();
        let mut queued = request("r1", QueueRequestStatus::Queued, None);
        queued.mode = QueueRequestMode::DownloadAudio;
        queued.quality = Some("loud".into());
        let out = rig
            .hooks
            .on_foreign_records(&[record_of(&queued)], &mut rig.extras);
        let written = requests_in(&out);
        assert_eq!(written[0].status, QueueRequestStatus::Failed);
        assert!(written[0]
            .status_detail
            .as_deref()
            .unwrap()
            .contains("loud"));
        assert!(rig.bridge.submitted().is_empty());
    }

    #[test]
    fn a_request_owned_by_another_device_is_left_alone() {
        let mut rig = new_rig();
        let other = request("r1", QueueRequestStatus::Running, Some("other-mac"));
        let out = rig
            .hooks
            .on_foreign_records(&[record_of(&other)], &mut rig.extras);
        assert!(out.is_empty());
        assert!(rig.bridge.submitted().is_empty());
        assert!(!rig.hooks.take_followup());
    }

    #[test]
    fn records_that_are_not_queue_requests_or_do_not_decode_are_skipped() {
        let mut rig = new_rig();
        let device = RawRecord::new(record_type::DEVICE, "device-phone");
        let broken = RawRecord::new(record_type::QUEUE_REQUEST, "qr-broken");
        let out = rig
            .hooks
            .on_foreign_records(&[device, broken], &mut rig.extras);
        assert!(out.is_empty());
    }

    #[test]
    fn a_phone_cancel_cancels_the_engine_job_and_stays_cancelled() {
        let mut rig = new_rig();
        claimed(&mut rig, "r1");
        rig.hooks.outbound(&mut rig.extras);
        let cancelled = request("r1", QueueRequestStatus::Cancelled, Some("mac1"));
        rig.hooks
            .on_foreign_records(&[record_of(&cancelled)], &mut rig.extras);
        assert_eq!(rig.bridge.cancelled(), vec!["qr-r1".to_string()]);

        // The engine finishing the job afterwards must not resurrect it.
        rig.bridge.set_job(job("qr-r1", Stage::Done, 100));
        rig.bridge.add_row("qr-r1", "text");
        let out = rig.hooks.outbound(&mut rig.extras);
        assert!(
            requests_in(&out).is_empty(),
            "a cancelled request is never written again"
        );
    }

    #[test]
    fn progress_is_written_only_when_the_text_changes() {
        let mut rig = new_rig();
        claimed(&mut rig, "r1");
        rig.hooks.outbound(&mut rig.extras);
        rig.bridge.set_job(job("qr-r1", Stage::Transcribing, 40));
        let first = requests_in(&rig.hooks.outbound(&mut rig.extras));
        assert_eq!(
            first[0].status_detail.as_deref(),
            Some("stage_transcribing — 40%")
        );
        assert!(
            requests_in(&rig.hooks.outbound(&mut rig.extras)).is_empty(),
            "unchanged progress is not rewritten"
        );
        rig.bridge.set_job(job("qr-r1", Stage::Transcribing, 50));
        let next = requests_in(&rig.hooks.outbound(&mut rig.extras));
        assert_eq!(
            next[0].status_detail.as_deref(),
            Some("stage_transcribing — 50%")
        );
    }

    #[test]
    fn a_finished_job_is_marked_done_only_once_its_transcript_is_in_the_zone() {
        let mut rig = new_rig();
        claimed(&mut rig, "r1");
        rig.hooks.outbound(&mut rig.extras);
        rig.bridge.set_job(job("qr-r1", Stage::Done, 100));
        rig.bridge.add_row("qr-r1", "the text");
        rig.hooks.take_followup();

        let waiting = rig.hooks.outbound(&mut rig.extras);
        assert!(
            requests_in(&waiting).is_empty(),
            "not done before the transcript exists"
        );
        assert!(
            rig.hooks.take_followup(),
            "a prompt follow-up pass is requested"
        );

        let mut transcript = RawRecord::new(record_type::TRANSCRIPT, "mac-qr-r1");
        transcript.set("id", FieldValue::Text("mac-qr-r1".into()));
        rig.zone.seed(transcript);
        let done = requests_in(&rig.hooks.outbound(&mut rig.extras));
        assert_eq!(done.len(), 1);
        assert_eq!(done[0].status, QueueRequestStatus::Done);
        assert_eq!(done[0].item_id.as_deref(), Some("mac-qr-r1"));
        assert_eq!(done[0].executing_device.as_deref(), Some("mac1"));
    }

    #[test]
    fn a_finished_job_whose_transcript_cannot_be_read_fails_the_request() {
        let mut rig = new_rig();
        claimed(&mut rig, "r1");
        rig.hooks.outbound(&mut rig.extras);
        rig.bridge.set_job(job("qr-r1", Stage::Done, 100));
        let out = requests_in(&rig.hooks.outbound(&mut rig.extras));
        assert_eq!(out[0].status, QueueRequestStatus::Failed);
        assert!(out[0]
            .status_detail
            .as_deref()
            .unwrap()
            .contains("phone_transcript_unreadable"));
    }

    #[test]
    fn an_engine_failure_is_reported_with_its_reason() {
        let mut rig = new_rig();
        claimed(&mut rig, "r1");
        rig.hooks.outbound(&mut rig.extras);
        let mut failed = job("qr-r1", Stage::Error, 0);
        failed.error = Some("video unavailable".into());
        rig.bridge.set_job(failed);
        let out = requests_in(&rig.hooks.outbound(&mut rig.extras));
        assert_eq!(out[0].status, QueueRequestStatus::Failed);
        assert_eq!(out[0].status_detail.as_deref(), Some("video unavailable"));
    }

    #[test]
    fn a_job_that_left_the_queue_fails_the_request() {
        let mut rig = new_rig();
        claimed(&mut rig, "r1");
        rig.hooks.outbound(&mut rig.extras);
        // The engine's job table forgets it: a fresh engine that knows no job.
        let fresh = Arc::new(FakeBridge::default());
        let hooks = RequestHooks::new(
            fresh,
            Arc::new(rig.zone.clone()),
            "mac1".to_string(),
            "Studio".to_string(),
            Arc::new(AtomicBool::new(false)),
        );
        let out = requests_in(&hooks.outbound(&mut rig.extras));
        assert_eq!(out.len(), 1);
        assert_eq!(out[0].status, QueueRequestStatus::Failed);
        assert!(out[0]
            .status_detail
            .as_deref()
            .unwrap()
            .contains("phone_job_vanished"));
    }

    #[test]
    fn a_rejected_submit_fails_the_request_with_the_queues_reason() {
        let mut rig = new_rig();
        claimed(&mut rig, "r1");
        rig.bridge.fail_submit_with("already queued");
        let out = requests_in(&rig.hooks.outbound(&mut rig.extras));
        assert_eq!(out[0].status, QueueRequestStatus::Failed);
        assert_eq!(out[0].status_detail.as_deref(), Some("already queued"));
        assert!(
            requests_in(&rig.hooks.outbound(&mut rig.extras)).is_empty(),
            "a rejected job is not retried every pass"
        );
    }

    #[test]
    fn after_a_relaunch_a_running_request_adopts_its_job_or_fails() {
        // The engine ledger's extras were lost (fresh), the phone's record says
        // this Mac was running it.
        let mut rig = new_rig();
        let running = request("r1", QueueRequestStatus::Running, Some("mac1"));
        rig.bridge.set_job(job("qr-r1", Stage::Transcribing, 10));
        let adopted = rig
            .hooks
            .on_foreign_records(&[record_of(&running)], &mut rig.extras);
        assert!(
            adopted.is_empty(),
            "the live job is adopted without a write"
        );

        let mut lost = new_rig();
        let out = lost
            .hooks
            .on_foreign_records(&[record_of(&running)], &mut lost.extras);
        let written = requests_in(&out);
        assert_eq!(written[0].status, QueueRequestStatus::Failed);
        assert!(written[0]
            .status_detail
            .as_deref()
            .unwrap()
            .contains("phone_job_interrupted"));
    }

    #[test]
    fn an_account_switch_drops_the_pending_followup() {
        let mut rig = new_rig();
        claimed(&mut rig, "r1");
        rig.hooks.on_account_switch("A", "B");
        assert!(!rig.hooks.take_followup());
    }

    #[test]
    fn terminal_status_is_deferred_when_the_request_record_was_never_seen() {
        let mut rig = new_rig();
        // A ledger that knows a job for r1 but holds no payload for it.
        let mut ledger = RequestLedger::default();
        ledger.request_jobs.insert("r1".into(), "qr-r1".into());
        ledger
            .request_status
            .insert("r1".into(), QueueRequestStatus::Running);
        RequestHooks::store(&mut rig.extras, &ledger);
        rig.bridge.set_job(job("qr-r1", Stage::Error, 0));
        let out = rig.hooks.outbound(&mut rig.extras);
        assert!(
            requests_in(&out).is_empty(),
            "never write a stub that would clobber the real url"
        );
    }
}
