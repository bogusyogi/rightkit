//! Sends to the owner's phones through the outbox, and the settling of queued phone items and
//! mailbox messages.

use std::io::Read;
use std::path::PathBuf;

use rightkit_device_link_core::phone_outbox::{self, Settled};

use crate::mesh::{Mesh, MeshDelivery, MeshDevice, MeshHost, MeshLink, Words};
use crate::mesh_table::Transfer;
use crate::proto::random_hex;
use crate::send::{SendItem, expand};
use crate::transport::{SmallFailure, SmallStage};
use crate::{lock, now_ms};
pub(crate) fn is_phone(platform: &str) -> bool {
    platform == "ios" || platform == "android"
}

pub(crate) struct MailWait {
    pub(crate) device_id: String,
    pub(crate) seq: u64,
    pub(crate) transfer: String,
    pub(crate) since: u64,
}

impl<H: MeshHost> Mesh<H> {
    pub(crate) fn phone_ttl_ms(&'static self) -> u64 {
        self.host
            .phone_ttl_minutes()
            .filter(|m| *m >= 1)
            .map(|m| m.saturating_mul(60_000))
            .unwrap_or(phone_outbox::TTL_DEFAULT_MS)
    }

    pub(crate) fn phone_receive_on(&'static self) -> bool {
        self.host.phone_receive_on()
    }

    pub(crate) fn send_to_phone(
        &'static self,
        link: &dyn MeshLink,
        target: &MeshDevice,
        paths: Vec<String>,
        text: Option<String>,
        clipboard: bool,
    ) -> Result<String, String> {
        if !self.phone_receive_on() {
            return Err(self.say(Words::PhoneSendOff));
        }
        let pairing_id = link
            .pairing_id(&target.device_id)
            .ok_or_else(|| self.say(Words::PhoneUnpaired))?;
        let items: Vec<SendItem> = paths
            .into_iter()
            .map(|p| SendItem::Path(PathBuf::from(p)))
            .collect();
        let entries = if items.is_empty() {
            Vec::new()
        } else {
            expand(&items).map_err(|e| self.say(Words::Expand(&e)))?
        };
        let text = text.filter(|t| !t.is_empty());
        let count = entries.len() + usize::from(text.is_some());
        if count == 0 {
            return Err(self.say(Words::NothingToSend));
        }
        if count + phone_outbox::pending_for(&target.device_id) > phone_outbox::PER_DEVICE_MAX {
            return Err(self.say(Words::PhoneBacklog));
        }
        if let Some(big) = entries.iter().find(|e| e.size > phone_outbox::FILE_MAX) {
            return Err(self.say(Words::PhoneTooBig { name: &big.name }));
        }
        let total: u64 = entries.iter().map(|e| e.size).sum::<u64>()
            + text.as_ref().map_or(0, |t| t.len() as u64);
        let mut transfer = Transfer::new(
            "send",
            &target.name,
            &target.device_id,
            count,
            total,
            clipboard,
        );
        transfer.state = "waiting".into();
        transfer.current = Some(self.say(Words::WaitingForPhone));
        let transfer_id = transfer.id.clone();
        let ttl_ms = self.phone_ttl_ms();
        let new_item = |id: &str, name: &str, mime: Option<String>| phone_outbox::NewItem {
            id: Some(id.to_string()),
            device_id: target.device_id.clone(),
            pairing_id: pairing_id.clone(),
            sender: String::new(),
            name: name.to_string(),
            mime,
            ttl_ms,
        };
        let mut bodies: Vec<(String, phone_outbox::NewItem, phone_outbox::Body)> = Vec::new();
        if let Some(text) = text {
            let id = random_hex(16);
            bodies.push((
                id.clone(),
                new_item(&id, "", None),
                phone_outbox::Body::Text(text),
            ));
        }
        for entry in &entries {
            let mut bytes = Vec::new();
            entry
                .open_reader()
                .map_err(|e| {
                    self.say(Words::ReadFailed {
                        name: &entry.name,
                        error: &e,
                    })
                })?
                .take(phone_outbox::FILE_MAX + 1)
                .read_to_end(&mut bytes)
                .map_err(|e| {
                    self.say(Words::ReadFailed {
                        name: &entry.name,
                        error: &e,
                    })
                })?;
            let id = random_hex(16);
            bodies.push((
                id.clone(),
                new_item(&id, &entry.name, Some(entry.mime.clone())),
                phone_outbox::Body::Bytes(bytes),
            ));
        }
        {
            let mut waits = lock(&self.phone_waits);
            for (id, _, _) in &bodies {
                waits.push((id.clone(), transfer_id.clone()));
            }
        }
        self.table().add(transfer);
        let mut queued: Vec<String> = Vec::new();
        for (id, new, body) in bodies {
            match phone_outbox::enqueue(new, body) {
                Ok(_) => queued.push(id),
                Err(message) => {
                    lock(&self.phone_waits).retain(|(_, t)| *t != transfer_id);
                    phone_outbox::drop_ids(&queued);
                    self.table()
                        .end(&transfer_id, "failed", Some(message.clone()));
                    return Err(message);
                }
            }
        }
        Ok(transfer_id)
    }

    pub fn phone_item_settled(&'static self, item: &str, how: Settled) {
        let (transfer, rest) = {
            let mut waits = lock(&self.phone_waits);
            let Some(at) = waits.iter().position(|(i, _)| i == item) else {
                return;
            };
            let (_, transfer) = waits.remove(at);
            let rest = waits.iter().filter(|(_, t)| *t == transfer).count();
            (transfer, rest)
        };
        match how {
            Settled::Acked => {
                self.table().update(&transfer, |t| {
                    t.files_done += 1;
                    if rest == 0 {
                        t.done_bytes = t.total_bytes;
                    }
                });
                if rest == 0 {
                    self.table().end(&transfer, "done", None);
                }
            }
            Settled::Expired | Settled::Dropped => {
                lock(&self.phone_waits).retain(|(_, t)| *t != transfer);
                let message = if how == Settled::Expired {
                    Words::PhoneExpired
                } else {
                    Words::PhoneDropped
                };
                self.table()
                    .end(&transfer, "failed", Some(self.say(message)));
            }
        }
    }

    pub fn mailbox_settled(
        &'static self,
        device_id: &str,
        seq: u64,
        answer: Result<MeshDelivery, SmallFailure>,
    ) {
        let wait = {
            let mut waits = lock(&self.mail_waits);
            let Some(at) = waits
                .iter()
                .position(|w| w.device_id == device_id && w.seq == seq)
            else {
                return;
            };
            waits.remove(at)
        };
        match answer {
            Ok(_) => {
                self.table().update(&wait.transfer, |t| {
                    t.done_bytes = t.total_bytes;
                    t.files_done = t.files_total;
                });
                self.table().end(&wait.transfer, "done", None);
            }
            Err(failure) => {
                let who = self
                    .table()
                    .with_rows(|rows| {
                        rows.iter()
                            .find(|t| t.id == wait.transfer)
                            .map(|t| t.peer.clone())
                    })
                    .unwrap_or_default();
                self.table().end_coded(
                    &wait.transfer,
                    "failed",
                    Some(self.say(Words::Small {
                        who: &who,
                        failure: &failure,
                        stage: SmallStage::Text,
                        build: None,
                    })),
                    failure.code(),
                );
            }
        }
    }

    pub fn mailbox_sweep(&'static self) {
        let mut lapsed = Vec::new();
        lock(&self.mail_waits).retain(|w| {
            let kept = now_ms().saturating_sub(w.since) < self.rules.mail_kept_ms;
            if !kept {
                lapsed.push(w.transfer.clone());
            }
            kept
        });
        for transfer in lapsed {
            self.table()
                .end(&transfer, "failed", Some(self.say(Words::MailLapsed)));
        }
    }
}
