//! Which way a send goes: the order of refusals, the local network first, the device link only
//! when the receiver cannot have been asked, and retry of a send whose files are unchanged.

use std::collections::HashSet;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use serde_json::json;

use crate::lan_first::{error_code, pre_accept_code, start_refusal};
use crate::mesh::{AgentTag, Mesh, MeshDevice, MeshHost, MeshLink, Words, valid_agent_tag};
use crate::mesh_batch::{SendEnd, SendJob};
use crate::mesh_phone::is_phone;
use crate::mesh_table::{Transfer, end_fields, start_fields};
use crate::resend::{Claim, Records, content_hashes, same_files};
use crate::send::{SendItem, expand};
use crate::transport::{FileDelivery as SendDelivery, TEXT_MAX};
use crate::{TrustState, lock, now_ms};
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SendError {
    pub message: String,
    pub started: bool,
    pub link_down: bool,
    pub code: &'static str,
}

impl SendError {
    pub(crate) fn refused(code: &'static str, message: impl Into<String>) -> Self {
        SendError {
            message: message.into(),
            started: false,
            link_down: false,
            code,
        }
    }

    fn link_down(message: String) -> Self {
        SendError {
            message,
            started: false,
            link_down: true,
            code: "link_down",
        }
    }

    pub(crate) fn started(code: &'static str, message: impl Into<String>) -> Self {
        SendError {
            message: message.into(),
            started: true,
            link_down: false,
            code,
        }
    }
}

/// What the person asked to send.
#[derive(Clone)]
pub(crate) struct Content {
    paths: Vec<String>,
    text: Option<String>,
    clipboard: bool,
}

pub(crate) enum Resend {
    Fresh(Content),
    Retry { transfer_id: String },
}

pub(crate) struct LanFirst {
    device_id: String,
    resend: Resend,
    reason: &'static str,
    claim: Option<Claim>,
}

thread_local! {
    static ROUTE_LINE: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

pub(crate) type SendPlan = crate::resend::SendPlan<AgentTag>;
pub(crate) type SendRecord = crate::resend::SendRecord<AgentTag>;

/// A retry that passed every check: the way to the peer and the send as it was recorded.
pub(crate) struct RetryParts {
    link: Arc<dyn MeshLink>,
    target: MeshDevice,
    record: SendRecord,
    entries: Vec<crate::send::Entry>,
    plan: SendPlan,
}

impl<H: MeshHost> Mesh<H> {
    pub(crate) fn lan_first_sweep(&'static self) {
        for id in self.lan_first.stale() {
            match self.host.lan().lan_transfer(&id) {
                Some(t) if t.is_open() => continue,
                Some(t) => {
                    self.lan_finished(&t);
                    continue;
                }
                None => {}
            }
            if let Some(first) = self.lan_first.remove(&id) {
                self.log_route_other(
                    Some(id.as_str()),
                    &first.device_id,
                    "lan",
                    first.reason,
                    None,
                    "expired",
                );
            }
        }
    }

    pub fn lan_forget(&'static self, lan_id: &str) {
        let transfer = self.host.lan().lan_transfer(lan_id);
        if transfer.is_some_and(|t| t.is_open()) {
            return;
        }
        if let Some(first) = self.lan_first.remove(lan_id) {
            self.log_route_other(
                Some(lan_id),
                &first.device_id,
                "lan",
                first.reason,
                None,
                "dismissed",
            );
        }
    }

    pub(crate) fn log_route(
        &'static self,
        transfer: Option<&str>,
        peer: &str,
        route: &str,
        reason: &str,
        prior_code: Option<&str>,
        outcome: &str,
    ) {
        ROUTE_LINE.with(|w| w.set(true));
        self.log_route_other(transfer, peer, route, reason, prior_code, outcome);
    }

    pub fn route_job_begin(&'static self) {
        ROUTE_LINE.with(|w| w.set(false));
    }

    pub(crate) fn log_route_other(
        &'static self,
        transfer: Option<&str>,
        peer: &str,
        route: &str,
        reason: &str,
        prior_code: Option<&str>,
        outcome: &str,
    ) {
        self.host.log(
            false,
            "share.route",
            json!({
                "transfer": transfer,
                "peer": peer,
                "route": route,
                "reason": reason,
                "prior_code": prior_code,
                "outcome": outcome,
            }),
        );
    }

    pub fn route_panicked(&'static self, peer: &str) {
        if !ROUTE_LINE.with(|w| w.get()) {
            self.log_route(None, peer, "none", "worker", None, "panicked");
        }
    }

    pub fn route_queue_refused(&'static self, peer: &str) {
        self.log_route(None, peer, "none", "queue_full", None, "queue_full");
    }

    pub fn route_worker_down(&'static self, peer: &str) {
        self.log_route(None, peer, "none", "worker_down", None, "worker_down");
    }

    pub fn retry_peer(&'static self, transfer_id: &str) -> String {
        self.record_of(transfer_id)
            .map(|r| r.device_id)
            .unwrap_or_default()
    }

    pub(crate) fn refused_route(&'static self, peer: &str, error: SendError) -> SendError {
        self.log_route(None, peer, "none", error.code, None, error.code);
        error
    }

    pub(crate) fn try_lan_first(
        &'static self,
        target: &MeshDevice,
        content: &Content,
        resend: Resend,
        reason: &'static str,
        claim: &mut Option<Claim>,
    ) -> Result<String, &'static str> {
        let state = self.trust().twin(&target.device_id);
        let Some(fp) = self.trust().fresh_fp(&state).map(str::to_string) else {
            return Err(if state.bound { "twin_stale" } else { "no_twin" });
        };
        if !self.host.lan().lan_probe(&fp) {
            return Err("probe_failed");
        }
        let lan_id = self
            .host
            .lan()
            .lan_send(
                &fp,
                content.paths.clone(),
                content.text.clone(),
                content.clipboard,
            )
            .map_err(|error| start_refusal(&error))?;
        self.lan_first_sweep();
        let early = self.lan_first.wait(
            lan_id.clone(),
            LanFirst {
                device_id: target.device_id.clone(),
                resend,
                reason,
                claim: claim.take(),
            },
        );
        if let Some(done) = early {
            self.lan_finished(&done);
        }
        ROUTE_LINE.with(|w| w.set(true));
        Ok(lan_id)
    }

    pub(crate) fn lan_pre_accept_code(&'static self, t: &crate::Transfer) -> Option<&'static str> {
        pre_accept_code(t, self.host.lan().lan_failure_phase(&t.id)?)
    }

    pub fn lan_transfer_event(&'static self, t: &crate::Transfer, finished: bool) {
        if self.lan_started.note(&t.id) {
            let mut fields = start_fields(t);
            fields["route"] = json!("lan");
            self.host.log(false, "share.transfer.start", fields);
        }
        if finished && self.lan_end_logged.note(&t.id) {
            let mut fields = end_fields(t, error_code(t));
            fields["route"] = json!("lan");
            self.host
                .log(t.state != "done", "share.transfer.end", fields);
        }
    }

    pub fn lan_finished(&'static self, t: &crate::Transfer) {
        if t.direction != "send" {
            return;
        }
        let Some(mut first) = self.lan_first.finished(t) else {
            return;
        };
        let code = self.lan_pre_accept_code(t);
        self.host.log(
            false,
            "share.lan.end",
            json!({
                "transfer": t.id,
                "peer": first.device_id,
                "state": t.state,
                "pre_accept_code": code,
            }),
        );
        if t.state == "done"
            && let Resend::Retry { transfer_id } = &first.resend
        {
            self.mark_all_delivered(transfer_id, "lan");
            self.table().dismiss(transfer_id);
        }
        let Some(code) = code else {
            let outcome = if t.state == "done" {
                "done"
            } else {
                error_code(t)
            };
            self.log_route_other(
                Some(t.id.as_str()),
                &first.device_id,
                "lan",
                first.reason,
                None,
                outcome,
            );
            return;
        };
        self.host.log(
            false,
            "share.fallback.mesh",
            json!({ "transfer": t.id, "peer": first.device_id, "cause": code }),
        );
        let lan_row = t.id.clone();
        let claim = first.claim.take();
        let (peer_id, lan_reason) = (first.device_id.clone(), first.reason);
        let started = self.host.spawn(
            "mesh-after-lan",
            Box::new(move || {
                let _claim = claim;
                let (Some(link), Some(target)) = (self.link(), self.device(&first.device_id))
                else {
                    self.log_route(
                        None,
                        &first.device_id,
                        "mesh",
                        "lan_failed_pre_accept",
                        Some(code),
                        if self.link().is_none() {
                            "link_down"
                        } else {
                            "not_paired"
                        },
                    );
                    return;
                };
                self.host.lan().lan_dismiss(&lan_row);
                let result = match first.resend {
                    Resend::Fresh(content) => self.send_via_mesh(
                        link,
                        target,
                        content,
                        "lan_failed_pre_accept",
                        Some(code),
                    ),
                    Resend::Retry { transfer_id } => self
                        .retry_on_mesh(
                            &transfer_id,
                            &first.device_id,
                            "lan_failed_pre_accept",
                            Some(code),
                        )
                        .map_err(|message| SendError::started("refused", message)),
                };
                if let Ok(new_id) = &result {
                    self.host.lan().repoint_send_request(&lan_row, new_id);
                }
                self.host.log(
                    false,
                    "share.fallback.mesh.end",
                    json!({
                        "transfer": lan_row,
                        "started": result.is_ok(),
                        "code": result.as_ref().err().map(|e| e.code),
                    }),
                );
                if let Err(error) = result {
                    self.host.lan().notice(error.message);
                }
            }),
        );
        if !started {
            self.log_route_other(
                Some(t.id.as_str()),
                &peer_id,
                "mesh",
                lan_reason,
                Some(code),
                "fallback_spawn_failed",
            );
        }
    }

    fn switched_on(&self) -> Result<(), SendError> {
        if self.host.switches().on() {
            Ok(())
        } else {
            Err(SendError::refused("send_off", self.say(Words::SendOff)))
        }
    }

    fn link_up(&'static self) -> Result<Arc<dyn MeshLink>, SendError> {
        self.link()
            .ok_or_else(|| SendError::link_down(self.say(Words::LinkDown)))
    }

    /// The paired device `to`, when it is not blocked.
    fn peer(&'static self, to: &str) -> Result<MeshDevice, SendError> {
        let target = self
            .device(to)
            .ok_or_else(|| SendError::refused("not_paired", self.say(Words::NotPaired)))?;
        if self.trust_of(to) == TrustState::Deny {
            return Err(SendError::refused("blocked", self.say(Words::Blocked)));
        }
        Ok(target)
    }

    fn reach(&'static self, to: &str) -> Result<(Arc<dyn MeshLink>, MeshDevice), SendError> {
        self.switched_on()?;
        Ok((self.link_up()?, self.peer(to)?))
    }

    fn reach_for_agent(
        &'static self,
        to: &str,
        paths: &[String],
        agent: &AgentTag,
    ) -> Result<(Arc<dyn MeshLink>, MeshDevice), SendError> {
        self.switched_on()?;
        if !valid_agent_tag(agent) {
            return Err(SendError::refused(
                "agent_tag_invalid",
                self.say(Words::AgentTagInvalid),
            ));
        }
        let link = self.link_up()?;
        let target = self.peer(to)?;
        if is_phone(&target.platform) {
            return Err(SendError::refused(
                "agent_phone",
                self.say(Words::AgentPhone),
            ));
        }
        if paths.is_empty() {
            return Err(SendError::refused(
                "nothing_to_send",
                self.say(Words::NothingToSend),
            ));
        }
        Ok((link, target))
    }

    pub fn send(
        &'static self,
        to: &str,
        paths: Vec<String>,
        text: Option<String>,
        clipboard: bool,
    ) -> Result<String, SendError> {
        let (link, target) = self
            .reach(to)
            .map_err(|error| self.refused_route(to, error))?;
        if is_phone(&target.platform) {
            return match self.send_to_phone(&*link, &target, paths, text, clipboard) {
                Ok(id) => {
                    self.log_route(
                        Some(id.as_str()),
                        to,
                        "phone",
                        "phone_outbox",
                        None,
                        "started",
                    );
                    Ok(id)
                }
                Err(message) => {
                    Err(self.refused_route(to, SendError::refused("phone_refused", message)))
                }
            };
        }
        let content = Content {
            paths,
            text: text.filter(|t| !t.is_empty()),
            clipboard,
        };
        if content.paths.is_empty() && content.text.is_none() {
            return Err(self.refused_route(
                to,
                SendError::refused("nothing_to_send", self.say(Words::NothingToSend)),
            ));
        }
        let resend = Resend::Fresh(content.clone());
        match self.try_lan_first(&target, &content, resend, "twin_fresh", &mut None) {
            Ok(lan_id) => Ok(lan_id),
            Err(reason) => self.send_via_mesh(link, target, content, reason, None),
        }
    }

    pub fn send_agent(
        &'static self,
        to: &str,
        paths: Vec<String>,
        agent: AgentTag,
    ) -> Result<String, SendError> {
        let (link, target) = self
            .reach_for_agent(to, &paths, &agent)
            .map_err(|error| self.refused_route(to, error))?;
        let peer = target.device_id.clone();
        let content = Content {
            paths,
            text: None,
            clipboard: false,
        };
        let result = self.send_mesh_inner(link, target, content, false, Some(agent));
        match &result {
            Ok(id) => self.log_route(
                Some(id.as_str()),
                &peer,
                "mesh",
                "agent_files",
                None,
                "started",
            ),
            Err(error) => self.log_route(None, &peer, "mesh", "agent_files", None, error.code),
        }
        result
    }

    pub(crate) fn send_via_mesh(
        &'static self,
        link: Arc<dyn MeshLink>,
        target: MeshDevice,
        content: Content,
        reason: &'static str,
        prior: Option<&'static str>,
    ) -> Result<String, SendError> {
        let after_lan = prior.is_some()
            || matches!(
                reason,
                "probe_failed" | "lan_blocked" | "not_nearby" | "lan_refused"
            );
        let peer = target.device_id.clone();
        let result = self.send_mesh_inner(link, target, content, after_lan, None);
        match &result {
            Ok(id) => self.log_route(Some(id.as_str()), &peer, "mesh", reason, prior, "started"),
            Err(error) => self.log_route(None, &peer, "mesh", reason, prior, error.code),
        }
        result
    }

    pub(crate) fn send_mesh_inner(
        &'static self,
        link: Arc<dyn MeshLink>,
        target: MeshDevice,
        content: Content,
        after_lan: bool,
        agent: Option<AgentTag>,
    ) -> Result<String, SendError> {
        let Content {
            paths,
            text,
            clipboard,
        } = content;
        let mut items: Vec<SendItem> = paths
            .into_iter()
            .map(|p| SendItem::Path(PathBuf::from(p)))
            .collect();
        if items.is_empty() {
            let text = text.unwrap_or_default();
            if text.len() <= TEXT_MAX {
                return self.send_text(&*link, target, text, clipboard, after_lan);
            }
            items.push(SendItem::Text(text));
        } else if let Some(text) = text {
            items.push(SendItem::Text(text));
        }
        let entries = expand(&items)
            .map_err(|e| SendError::refused("unreadable", self.say(Words::Expand(&e))))?;
        if entries.is_empty() {
            return Err(SendError::refused(
                "nothing_to_send",
                self.say(Words::NothingToSend),
            ));
        }
        let record_paths = items
            .iter()
            .map(|i| match i {
                SendItem::Path(p) => Some(p.to_string_lossy().into_owned()),
                SendItem::Text(_) => None,
            })
            .collect::<Option<Vec<String>>>();
        let plan = SendPlan::new(entries.len(), agent, record_paths.is_some());
        let job = SendJob {
            entries,
            clipboard,
            plan,
        };
        self.spawn_send(link, target, job, record_paths, after_lan)
            .map_err(|message| SendError::refused("refused", message))
    }

    pub(crate) fn records_dir(&'static self) -> PathBuf {
        self.host.state_dir().join(self.rules.attempts_dir)
    }

    pub(crate) fn records(&'static self) -> Records {
        Records::new(
            self.records_dir(),
            self.rules.receipt_life,
            self.rules.record_failed,
        )
    }

    pub(crate) fn mark_all_delivered(&'static self, transfer_id: &str, how: &str) {
        self.records()
            .mark_all_delivered::<AgentTag>(transfer_id, how);
    }

    pub(crate) fn mark_delivered(
        &'static self,
        batch: &str,
        index: usize,
        delivery: SendDelivery,
        sent: Option<String>,
    ) {
        let how = match delivery {
            SendDelivery::Saved => "saved",
            SendDelivery::AlreadyCommitted => "already_committed",
            SendDelivery::SavedNoReceipt => "saved_no_receipt",
        };
        self.records()
            .mark_delivered::<AgentTag>(batch, index, how, sent.as_deref());
    }

    pub(crate) fn spawn_send(
        &'static self,
        link: Arc<dyn MeshLink>,
        target: MeshDevice,
        mut job: SendJob,
        record_paths: Option<Vec<String>>,
        after_lan: bool,
    ) -> Result<String, String> {
        if !lock(&self.running)
            .get_or_insert_with(HashSet::new)
            .insert(job.plan.batch.clone())
        {
            return Err(self.say(Words::StillRunning));
        }
        let total: u64 = job.entries.iter().map(|e| e.size).sum();
        let mut transfer = Transfer::new(
            "send",
            &target.name,
            &target.device_id,
            job.entries.len(),
            total,
            job.clipboard,
        );
        transfer.state = "waiting".into();
        if after_lan {
            transfer.current = Some(self.say(Words::SendingViaLink));
        }
        let id = transfer.id.clone();
        let cancel = Arc::new(AtomicBool::new(false));
        self.table().set_cancel_flag(&id, cancel.clone());
        self.table().add(transfer);
        if job.plan.hash_new {
            job.plan.hashes = content_hashes(&job.entries, self.rules.hash_budget);
            job.plan.hash_new = false;
        }
        if let Some(paths) = record_paths {
            self.records().write(&job.plan.record(
                &id,
                &target.device_id,
                paths,
                job.clipboard,
                &job.entries,
                now_ms(),
            ));
        }
        if cancel.load(Ordering::Relaxed) {
            self.table().drop_cancel_flag(&id);
            if let Some(running) = lock(&self.running).as_mut() {
                running.remove(&job.plan.batch);
            }
            self.table().end(&id, "cancelled", None);
            return Ok(id);
        }
        let transfer_id = id.clone();
        let batch = job.plan.batch.clone();
        let finished_batch = batch.clone();
        let spawned = self.host.spawn(
            "mesh-send",
            Box::new(move || {
                let result = self.run_send_files(&link, &target, &transfer_id, job, &cancel);
                self.table().drop_cancel_flag(&transfer_id);
                if let Some(running) = lock(&self.running).as_mut() {
                    running.remove(&finished_batch);
                }
                match result {
                    Ok(()) => self.table().end(&transfer_id, "done", None),
                    Err(SendEnd::Uncertain(message)) => {
                        self.table()
                            .end_coded(&transfer_id, "failed", Some(message), "uncertain")
                    }
                    Err(SendEnd::Cancelled(note)) => {
                        self.table().end(&transfer_id, "cancelled", note)
                    }
                    Err(SendEnd::Failed(_) | SendEnd::PreAcceptance { .. })
                        if cancel.load(Ordering::Relaxed) =>
                    {
                        self.table().end(&transfer_id, "cancelled", None)
                    }
                    Err(SendEnd::PreAcceptance { message, cause }) => {
                        let message = if after_lan && matches!(cause, "unreachable" | "no_answer") {
                            self.say(Words::UnreachableBoth { who: &target.name })
                        } else {
                            message
                        };
                        self.table()
                            .end_coded(&transfer_id, "failed", Some(message), cause);
                    }
                    Err(SendEnd::Failed(message)) => {
                        self.table()
                            .end_coded(&transfer_id, "failed", Some(message), "failed")
                    }
                }
            }),
        );
        if !spawned {
            // The job was dropped unrun, so what it would have released is released here.
            self.table().drop_cancel_flag(&id);
            if let Some(running) = lock(&self.running).as_mut() {
                running.remove(&batch);
            }
            let error = std::io::Error::other("no thread could be started");
            let message = self.say(Words::NoThread(&error));
            self.table().end(&id, "failed", Some(message.clone()));
            return Err(message);
        }
        Ok(id)
    }

    pub fn retry(&'static self, transfer_id: &str) -> Result<String, String> {
        match self.retry_inner(transfer_id) {
            Ok(id) => Ok(id),
            Err((message, logged)) => {
                if !logged {
                    let peer = self
                        .record_of(transfer_id)
                        .map(|r| r.device_id)
                        .unwrap_or_default();
                    self.log_route(None, &peer, "none", "retry_refused", None, "refused");
                }
                Err(message)
            }
        }
    }

    pub(crate) fn retry_inner(&'static self, transfer_id: &str) -> Result<String, (String, bool)> {
        let Some(claim) = self.retry_claims.take(transfer_id) else {
            return Err((self.say(Words::StillRunning), false));
        };
        let mut claim = Some(claim);
        self.lan_first_sweep();
        let lan_running = self
            .lan_first
            .any(|f| matches!(&f.resend, Resend::Retry { transfer_id: id } if id == transfer_id));
        if lan_running {
            return Err((self.say(Words::StillRunning), false));
        }
        let parts = self
            .retry_prepare(transfer_id)
            .map_err(|message| (message, false))?;
        let untouched = parts.plan.untouched(&parts.record)
            && self.table().with_rows(|rows| {
                rows.iter()
                    .any(|t| t.id == transfer_id && t.done_bytes == 0 && t.files_done == 0)
            });
        let reason = if untouched {
            let resend = Resend::Retry {
                transfer_id: transfer_id.to_string(),
            };
            let content = Content {
                paths: parts.record.paths.clone(),
                text: None,
                clipboard: parts.record.clipboard,
            };
            match self.try_lan_first(
                &parts.target,
                &content,
                resend,
                "retry_twin_fresh",
                &mut claim,
            ) {
                Ok(lan_id) => return Ok(lan_id),
                Err(reason) => reason,
            }
        } else {
            "retry_partial"
        };
        self.retry_spawn(parts, reason, None)
            .map_err(|message| (message, true))
    }

    pub(crate) fn retry_on_mesh(
        &'static self,
        transfer_id: &str,
        peer: &str,
        reason: &'static str,
        prior: Option<&'static str>,
    ) -> Result<String, String> {
        let parts = self.retry_prepare(transfer_id).inspect_err(|_| {
            self.log_route(None, peer, "mesh", reason, prior, "refused");
        })?;
        self.retry_spawn(parts, reason, prior)
    }

    pub(crate) fn retry_spawn(
        &'static self,
        parts: RetryParts,
        reason: &'static str,
        prior: Option<&'static str>,
    ) -> Result<String, String> {
        let RetryParts {
            link,
            target,
            record,
            entries,
            plan,
        } = parts;
        let peer = target.device_id.clone();
        let job = SendJob {
            entries,
            clipboard: record.clipboard,
            plan,
        };
        let result = self.spawn_send(link, target, job, Some(record.paths), prior.is_some());
        match &result {
            Ok(id) => self.log_route(Some(id.as_str()), &peer, "mesh", reason, prior, "started"),
            Err(_) => self.log_route(None, &peer, "mesh", reason, prior, "refused"),
        }
        result
    }

    pub(crate) fn retry_prepare(&'static self, transfer_id: &str) -> Result<RetryParts, String> {
        self.switched_on().map_err(|e| e.message)?;
        if self.table().is_open(transfer_id) {
            return Err(self.say(Words::StillRunning));
        }
        let link = self.link_up().map_err(|e| e.message)?;
        let record = self
            .record_of(transfer_id)
            .ok_or_else(|| self.say(Words::NothingToRetry))?;
        let target = self.peer(&record.device_id).map_err(|e| e.message)?;
        let items: Vec<SendItem> = record
            .paths
            .iter()
            .map(|p| SendItem::Path(PathBuf::from(p)))
            .collect();
        let entries = expand(&items).map_err(|e| self.say(Words::Expand(&e)))?;
        let Some(matched) = same_files(&entries, &record) else {
            return Err(self.say(Words::FilesChanged));
        };
        let plan = SendPlan::resume(&record, &matched);
        Ok(RetryParts {
            link,
            target,
            record,
            entries,
            plan,
        })
    }
}

#[cfg(test)]
mod tests {
    use std::io::{self, Read};
    use std::path::PathBuf;
    use std::sync::Arc;
    use std::sync::atomic::AtomicBool;
    use std::time::Duration;

    use serde_json::Value;

    use super::SendPlan;
    use crate::mesh::{
        AgentTag, LinkSendFailure, Mesh, MeshDelivery, MeshDevice, MeshEvents, MeshHost, MeshLink,
        MeshOffer, MeshRules, Words,
    };
    use crate::mesh_batch::SendJob;
    use crate::mesh_host::{HostBase, LanSide};
    use crate::mesh_table::{TableHost, TableRules, TransferTable};
    use crate::mesh_trust::{MeshTrust, TrustHost};
    use crate::transport::{FileDelivery, SmallFailure};

    /// A host whose process cannot start another thread.
    struct NoThreads;

    static TABLE: TransferTable<NoThreads, Option<AgentTag>> = TransferTable::new(
        NoThreads,
        TableRules {
            kept: 8,
            remembered: 8,
            start_wait: Duration::from_secs(60),
            stall_wait: Duration::from_secs(60),
        },
    );

    impl HostBase for NoThreads {
        fn lan(&self) -> &'static dyn LanSide {
            unreachable!()
        }
        fn state_dir(&self) -> PathBuf {
            std::env::temp_dir().join("rightkit-send-no-records")
        }
        fn log(&self, _: bool, _: &str, _: Value) {}
        fn removed(&self, _: &str, _: io::Result<()>) {}
        fn failed(&self, _: &str, _: String) {}
    }

    impl TableHost for NoThreads {
        fn changed(&self, _: Value) {}
        fn record(&self, _: &crate::Transfer) {}
        fn expired(&self, _: bool) -> String {
            unreachable!()
        }
    }

    impl TrustHost for NoThreads {
        fn wrote(&self, _: &str, _: io::Result<()>) {}
    }

    impl MeshHost for NoThreads {
        type Trust = NoThreads;
        type Table = NoThreads;

        fn trust(&self) -> &'static MeshTrust<NoThreads> {
            unreachable!()
        }
        fn table(&self) -> &'static TransferTable<NoThreads, Option<AgentTag>> {
            &TABLE
        }
        fn words(&self, words: Words<'_>) -> String {
            match words {
                Words::NoThread(_) => "no thread".into(),
                _ => "other".into(),
            }
        }
        fn platform_label(&self, _: &str) -> String {
            unreachable!()
        }
        fn security(&self, _: &str, _: Value) {}
        fn switches(&self) -> crate::mesh::MeshSwitches {
            crate::mesh::MeshSwitches {
                send: true,
                nearby: true,
            }
        }
        fn phone_receive_on(&self) -> bool {
            false
        }
        fn phone_ttl_minutes(&self) -> Option<u64> {
            None
        }
        fn auto_accept_files(&self) -> bool {
            false
        }
        fn save_dir(&self) -> PathBuf {
            unreachable!()
        }
        fn capacity(&self, _: &str) -> Option<(u64, u64)> {
            None
        }
        fn spawn(&self, _: &str, _: Box<dyn FnOnce() + Send>) -> bool {
            false
        }
        fn result_unread(&self) {}
        fn worker_ended(&self, _: std::thread::Result<()>) {}
    }

    struct IdleLink;

    impl MeshLink for IdleLink {
        fn devices(&self) -> Vec<MeshDevice> {
            Vec::new()
        }
        fn send_file(
            &self,
            _: &str,
            _: &MeshOffer,
            _: &mut (dyn Read + Send),
            _: &(dyn Fn(u64) + Sync),
            _: &AtomicBool,
        ) -> Result<FileDelivery, LinkSendFailure> {
            unreachable!()
        }
        fn send_small(&self, _: &str, _: &[u8], _: bool) -> Result<MeshDelivery, SmallFailure> {
            unreachable!()
        }
    }

    fn rules() -> MeshRules {
        let wait = Duration::from_secs(60);
        MeshRules {
            answer_wait: wait,
            send_start_wait: wait,
            send_stall_wait: wait,
            send_confirm_wait: |_| Duration::from_secs(60),
            send_abort_grace: wait,
            lan_first_life: wait,
            hash_budget: 0,
            mail_kept_ms: 0,
            receipt_life: wait,
            record_failed: |_| {},
            older_peer_code: "older",
            files_capability: "files",
            attempts_dir: "attempts",
            receipts_dir: "receipts",
            arrivals_dir: "arrivals",
            agent_files_max: 1,
            agent_bytes_max: 1,
            hour_sends: 1,
            hour_bytes: 1,
            agent_reserve_min: 0,
            agent_record_life: wait,
            inbox_dir: "inbox",
            split_user_config: "split",
            events: MeshEvents {
                devices: "devices",
                incoming: "incoming",
                incoming_resolved: "incoming-resolved",
                progress: "progress",
            },
        }
    }

    #[test]
    fn a_transfer_nobody_knows_is_refused() {
        let mesh: &'static Mesh<NoThreads> = Box::leak(Box::new(Mesh::new(NoThreads, rules())));
        assert_eq!(mesh.require_known("never-sent"), Err("not_found"));
    }

    #[test]
    fn a_send_without_a_thread_fails_and_leaves_nothing_running() {
        let mesh: &'static Mesh<NoThreads> = Box::leak(Box::new(Mesh::new(NoThreads, rules())));
        let plan = SendPlan::new(0, None, false);
        let attempt = || {
            let target = MeshDevice {
                device_id: "dev_a".into(),
                name: "A".into(),
                platform: "macos".into(),
            };
            let link = Arc::new(IdleLink);
            let job = SendJob {
                entries: Vec::new(),
                clipboard: false,
                plan: plan.clone(),
            };
            mesh.spawn_send(link, target, job, None, false)
        };

        assert_eq!(attempt(), Err("no thread".to_string()));
        // The same batch again: it is not still held as running.
        assert_eq!(attempt(), Err("no thread".to_string()));
        TABLE.with_rows(|rows| {
            assert_eq!(rows.len(), 2);
            assert!(rows.iter().all(|row| row.state == "failed"));
        });
        assert_eq!(TABLE.cancel_flags_held(), 0);
    }
}
