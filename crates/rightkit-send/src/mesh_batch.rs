//! Text and file batches over the device link: what each outcome means for the send.

use std::io::Read;
use std::sync::Arc;
use std::sync::atomic::AtomicBool;

use serde_json::json;

use crate::batch::{self, Batch, BatchEnd, BatchFile, BatchHost, BatchNote, BatchWaits};
use crate::mesh::{
    AgentTag, LinkSendFailure, Mesh, MeshDelivery, MeshDevice, MeshHost, MeshKind, MeshLink,
    MeshOffer, Words,
};
use crate::mesh_phone::MailWait;
use crate::mesh_route::{SendError, SendPlan};
use crate::mesh_table::Transfer;
use crate::peer_gate::PeerHello;
use crate::proto::random_hex;
use crate::transport::{
    FileDelivery as SendDelivery, FileFailure, SmallFailure, SmallOf, SmallStage,
};
use crate::{lock, now_ms};
pub(crate) enum SendEnd {
    Uncertain(String),
    Cancelled(Option<String>),
    Failed(String),
    PreAcceptance {
        message: String,
        cause: &'static str,
    },
}

/// The files of one send: what goes, how it is marked and the batch it belongs to.
pub(crate) struct SendJob {
    pub(crate) entries: Vec<crate::send::Entry>,
    pub(crate) clipboard: bool,
    pub(crate) plan: SendPlan,
}

type Small = SmallOf<AgentTag>;

struct Outgoing<H: MeshHost> {
    mesh: &'static Mesh<H>,
    link: Arc<dyn MeshLink>,
    target: MeshDevice,
    transfer_id: String,
    batch: String,
}

impl<H: MeshHost> BatchHost for Outgoing<H> {
    fn hello(&self) -> PeerHello {
        self.link.peer_hello(&self.target.device_id)
    }

    fn hello_again(&self) -> PeerHello {
        self.link.peer_hello_now(&self.target.device_id)
    }

    fn send_live(&self, stage: SmallStage, item: &[u8]) -> Result<(), SmallFailure> {
        self.mesh
            .send_small_logged(self.link.as_ref(), &self.target, stage, item, true)
            .map(|_| ())
    }

    fn send_file(
        &self,
        file: &BatchFile,
        data: &mut (dyn Read + Send),
        progress: &(dyn Fn(u64) + Sync),
        cancel: &AtomicBool,
    ) -> Result<SendDelivery, FileFailure> {
        let offer = MeshOffer {
            id: file.id.clone(),
            kind: if file.clipboard_image {
                MeshKind::ClipboardImage
            } else {
                MeshKind::File
            },
            name: file.name.clone(),
            size: file.size,
            mime: Some(file.mime.clone()),
        };
        self.link
            .send_file(&self.target.device_id, &offer, data, progress, cancel)
            .map_err(|failure| match failure {
                LinkSendFailure::Failed(detail) => FileFailure::Refused { detail },
                LinkSendFailure::Lost => FileFailure::Lost,
                LinkSendFailure::Cancelled => FileFailure::Cancelled,
            })
    }

    fn route(&self) -> Option<&'static str> {
        self.link.path_of(&self.target.device_id)
    }

    fn note(&self, note: BatchNote<'_>) {
        match note {
            BatchNote::Skipped { files, bytes } => self.mesh.table().update(&self.transfer_id, |t| {
                t.files_done += files;
                t.done_bytes += bytes;
            }),
            BatchNote::Active => self.mesh.table().update(&self.transfer_id, |t| t.state = "active".into()),
            BatchNote::FileBegin { size } => self.mesh.host.log(false,
                "share.bulk.begin",
                json!({ "transfer": self.transfer_id, "peer": self.target.device_id, "bytes": size }),
            ),
            BatchNote::Progress { done, name } => self.mesh.table().update(&self.transfer_id, |t| {
                t.done_bytes = done;
                t.current = Some(name.to_string());
            }),
            BatchNote::FileDone {
                index,
                delivery,
                sent,
                done,
            } => {
                self.mesh.mark_delivered(&self.batch, index, delivery, sent);
                self.mesh.table().update(&self.transfer_id, |t| {
                    t.done_bytes = done;
                    t.files_done += 1;
                });
            }
            BatchNote::NoReceipt => self.mesh.host.log(true,
                "share.receiver_no_receipt",
                json!({"batch": self.batch, "peer": self.target.device_id}),
            ),
        }
    }

    fn result_unread(&self) {
        self.mesh.host.result_unread();
    }

    fn worker_ended(&self, joined: std::thread::Result<()>) {
        self.mesh.host.worker_ended(joined);
    }
}

impl<H: MeshHost> Mesh<H> {
    pub(crate) fn small_end(
        &'static self,
        failure: &SmallFailure,
        who: &str,
        stage: SmallStage,
        build: Option<&str>,
    ) -> SendEnd {
        let message = self.say(Words::Small {
            who,
            failure,
            stage,
            build,
        });
        match failure.pre_acceptance_cause(stage) {
            Some(cause) => SendEnd::PreAcceptance { message, cause },
            None => SendEnd::Failed(message),
        }
    }

    pub(crate) fn known_build(
        &'static self,
        link: &dyn MeshLink,
        device_id: &str,
    ) -> Option<String> {
        link.peer_hello(device_id).build().map(str::to_string)
    }

    pub(crate) fn send_text(
        &'static self,
        link: &dyn MeshLink,
        target: MeshDevice,
        text: String,
        clipboard: bool,
        after_lan: bool,
    ) -> Result<String, SendError> {
        let mut transfer = Transfer::new(
            "send",
            &target.name,
            &target.device_id,
            1,
            text.len() as u64,
            clipboard,
        );
        if after_lan {
            transfer.current = Some(self.say(Words::SendingViaLink));
        }
        let id = transfer.id.clone();
        self.table().add(transfer);
        let body = match serde_json::to_vec(&Small::Text {
            id: random_hex(16),
            text,
            clipboard,
        }) {
            Ok(body) => body,
            Err(e) => {
                let message = self.say(Words::PrepareFailed(&e));
                self.host.log(
                    true,
                    "share.small.sent",
                    json!({
                        "peer": target.device_id,
                        "stage": SmallStage::Text.as_str(),
                        "outcome": "encode_failed",
                    }),
                );
                self.table()
                    .end_coded(&id, "failed", Some(message.clone()), "encode_failed");
                return Err(SendError::started("encode_failed", message));
            }
        };
        match self.send_small_logged(link, &target, SmallStage::Text, &body, false) {
            Ok(MeshDelivery::Live) => {
                self.table().update(&id, |t| {
                    t.done_bytes = t.total_bytes;
                    t.files_done = 1;
                });
                self.table().end(&id, "done", None);
                Ok(id)
            }
            Ok(MeshDelivery::Queued { seq }) => {
                lock(&self.mail_waits).push(MailWait {
                    device_id: target.device_id.clone(),
                    seq,
                    transfer: id.clone(),
                    since: now_ms(),
                });
                self.table().update(&id, |t| {
                    t.state = "queued".into();
                    t.current = None;
                });
                Ok(id)
            }
            Err(failure) => {
                let build = self.known_build(link, &target.device_id);
                let message = self.say(Words::Small {
                    who: &target.name,
                    failure: &failure,
                    stage: SmallStage::Text,
                    build: build.as_deref(),
                });
                let message = if after_lan && matches!(failure, SmallFailure::Unreachable { .. }) {
                    self.say(Words::UnreachableBoth { who: &target.name })
                } else {
                    message
                };
                self.table()
                    .end_coded(&id, "failed", Some(message.clone()), failure.code());
                Err(SendError::started(failure.code(), message))
            }
        }
    }

    pub(crate) fn run_send_files(
        &'static self,
        link: &Arc<dyn MeshLink>,
        target: &MeshDevice,
        transfer_id: &str,
        job: SendJob,
        cancel: &AtomicBool,
    ) -> Result<(), SendEnd> {
        let SendJob {
            entries,
            clipboard,
            plan,
        } = job;
        let host = Arc::new(Outgoing {
            mesh: self,
            link: link.clone(),
            target: target.clone(),
            transfer_id: transfer_id.to_string(),
            batch: plan.batch.clone(),
        });
        let batch = Batch {
            plan: &plan,
            entries,
            clipboard,
            extra: plan.agent.as_ref().map(|_| self.rules.files_capability),
            waits: BatchWaits {
                start: self.rules.send_start_wait,
                stall: self.rules.send_stall_wait,
                confirm: self.rules.send_confirm_wait,
                abort_grace: self.rules.send_abort_grace,
            },
            thread: "mesh-send-file",
        };
        batch::run(&host, batch, cancel).map_err(|end| self.send_end(link.as_ref(), target, end))
    }

    pub(crate) fn send_end(
        &'static self,
        link: &dyn MeshLink,
        target: &MeshDevice,
        end: BatchEnd,
    ) -> SendEnd {
        let who = &target.name;
        match end {
            BatchEnd::Cancelled => SendEnd::Cancelled(None),
            BatchEnd::CancelledUnconfirmed { name } => SendEnd::Cancelled(Some(
                self.say(Words::CancelledUnconfirmed { who, name: &name }),
            )),
            BatchEnd::Older { build } => {
                self.host.log(
                    true,
                    "share.legacy_peer",
                    json!({
                        "peer": target.device_id,
                        "hello": if build.is_some() { "known" } else { "legacy" },
                        "build": build,
                    }),
                );
                SendEnd::PreAcceptance {
                    message: self.say(Words::Older {
                        who,
                        build: build.as_deref(),
                    }),
                    cause: self.rules.older_peer_code,
                }
            }
            BatchEnd::ExtraUnsupported => self.agent_unsupported(
                target,
                self.say(Words::FilesUnsupported { who }),
                "agent_files_unsupported",
            ),
            BatchEnd::ExtraUnknown => self.agent_unsupported(
                target,
                self.say(Words::FilesUnknown { who }),
                "agent_files_caps_unknown",
            ),
            BatchEnd::Item { failure, stage } => {
                let build = self.known_build(link, &target.device_id);
                self.small_end(&failure, who, stage, build.as_deref())
            }
            BatchEnd::Encode(message) | BatchEnd::Refused(message) => SendEnd::Failed(message),
            BatchEnd::Unreadable(e) => SendEnd::Failed(self.say(Words::ReadFile(&e))),
            BatchEnd::NoThread(e) => SendEnd::Failed(self.say(Words::NoThread(&e))),
            BatchEnd::Uncertain { name } => {
                SendEnd::Uncertain(self.say(Words::Uncertain { who, name: &name }))
            }
            BatchEnd::Stalled {
                stall,
                limit,
                route,
            } => SendEnd::Failed(self.say(Words::Stalled {
                who,
                stall,
                limit,
                route,
            })),
            BatchEnd::Lost => SendEnd::Failed(self.say(Words::Lost { who })),
        }
    }

    pub(crate) fn agent_unsupported(
        &'static self,
        target: &MeshDevice,
        message: String,
        cause: &'static str,
    ) -> SendEnd {
        self.host.log(
            true,
            "share.agent.unsupported_peer",
            json!({ "peer": target.device_id, "code": cause }),
        );
        SendEnd::PreAcceptance { message, cause }
    }
}
