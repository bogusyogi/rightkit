//! The host app chat: the cross-machine part of AI chats messaging each other.
//! Chats on one computer already talk natively (Claude to Claude over their
//! sockets, Claude to Codex with `codex queue`). the host app links computers over
//! ssh and delivers natively on the receiving side.
//!
//! Pieces
//! * `calls`: durable calls to a chat, a new model chat or a registered agent, answered on the
//!   card they were asked from.
//! * `envelope`: the JSON message (`from`, `to`, `body`).
//! * `links`: linked computers (`links.json`) and the two remote commands run
//!   over ssh: list chats, post one envelope.
//! * `mesh`: chat over the device link (paired computers as links beside ssh): its four methods,
//!   who may use them, and the stamp that names the sender from the mesh.
//! * `store`: inboxes, links, registered chats, the hub's heartbeat.
//! * `receipts`: updates sent back to the sender after a send (seen, picked up, released,
//!   refused, expired), stored per sending chat, posted over the same link as replies.
//! * `roster`: which chats exist (`LocalSession`, `Peer`).
//! * `control`: how the CLI asks the running hub to deliver (files in the state folder).
//! * `hub`: what the hub runs: registration as a Claude peer, heartbeat,
//!   replies routed back over links, control requests, status.
//! * `deliver_claude`, `deliver_codex`: native delivery into a chat here.
//! * `deliver_hook`, `muse`: Muse (and any later hook harness) chats, found in Muse's own index and
//!   reached through the host app plugin's hook.
//! * `install`: puts Chat skill where Claude and Codex load it.
//! * `said`: what a chat's user typed in that chat, read from its transcript (`<cli> chat said`).
//!
//! The agent-facing surface is the CLI (`<cli> chat peers|send|link|status`),
//! built on `all_peers`, `identify` and `send_text`. `Receipt` carries a
//! `ReceiptState`: `Delivered` (the chat has it), `Queued` (the chat's own
//! queue has it), `Sent` (posted, not confirmed), `Held` (stored in the chat's
//! chat inbox, `<cli> chat inbox`; returned only after that write was
//! verified), `Refused`, `Unsupported` (this chat can't be pushed to) and
//! `Unknown` (the outcome could not be established).
//!
//! Chat switch: when Chat is off on a computer (`Store::chat_enabled`),
//! `send_text`, `receive`, `deliver_here` and the hub's control and reply paths
//! return `Refused` (`"Chat is off on <device>"`) and keep no inbox copy.

pub use rightkit_chat_bridge_adapters::chat::*;
use serde_json::json;
use std::time::Duration;

#[allow(clippy::too_many_arguments)]
pub fn send_text_checked_from_roster_traced(
    store: &Store,
    me: &Identity,
    from: &Caller,
    to: &str,
    text: &str,
    even_if_stale: bool,
    sessions: &[LocalSession],
    id: &str,
) -> Result<SendOutcome, ChatError> {
    send_text_routed(rightkit_chat_bridge_adapters::chat::RoutedSend {
        store,
        me,
        from,
        to,
        text,
        notify: false,
        stale: Some(even_if_stale),
        sessions: Some(sessions),
        id,
        answering: None,
    })
}

pub mod call_adapters;
/// A message from a cloud session into a chat of this computer.
pub mod cloud;

pub mod cli;

pub mod cross_user;

pub mod deliver_claude;

pub mod host;

pub mod hub;

pub mod mesh;

pub mod return_address;

pub mod serve;

pub mod trace_view;

#[cfg(feature = "harness-vectors")]
#[doc(hidden)]
pub mod vectors;

mod routing;

pub use routing::*;

mod replies;

pub use replies::*;

#[cfg(test)]
mod notify_tests;

#[cfg(test)]
mod forged_tests;

#[cfg(all(test, target_os = "linux"))]
mod offline_reply_tests;

#[cfg(test)]
mod retry_push_tests;

#[cfg(all(test, unix))]
mod late_receipt_tests;

#[allow(clippy::too_many_arguments)]
pub fn send_with_files_traced(
    store: &Store,
    me: &Identity,
    from: &Caller,
    target: FileTarget<'_>,
    text: &str,
    files: &[std::path::PathBuf],
    transfer: &dyn Fn(&FileSendAsk<'_>) -> Result<(), FileSendFailure>,
    id: &str,
) -> Result<SendOutcome, ChatError> {
    trace::begin(store, id);
    let sending = trace::start(store, id, "sender.send");
    let result = (|| -> Result<SendOutcome, ChatError> {
        let label = match &target {
            FileTarget::Named(to) => to.to_string(),
            FileTarget::Reply { device, session } => format!("{device}:{session}"),
        };
        if let Some(off) = chat_off(store, "", "") {
            return Ok(SendOutcome {
                msg_id: id.to_string(),
                to: placeholder(&label, &me.alias),
                status: off.state.as_str().to_string(),
                detail: off.detail,
            });
        }
        let peer = trace_result(store, id, "recipient.lookup", || {
            Ok::<_, ChatError>(match target {
                FileTarget::Named(to) => resolve_target(store, me, to)?.0,
                FileTarget::Reply { device, session } => {
                    if device.eq_ignore_ascii_case(&me.alias) {
                        resolve_target(store, me, session)?.0
                    } else {
                        let link = links::find(store, device).ok_or_else(|| {
                            ChatError::NotFound(format!("no link named {device}"))
                        })?;
                        reply_peer(&link, session)
                    }
                }
            })
        })?;
        if peer.local {
            return Err(ChatError::Invalid(
                "--file goes to a chat on another computer; that chat is on this computer, so put \
                the file's path in the message"
                    .to_string(),
            ));
        }
        let link = links::find(store, &peer.device)
            .ok_or_else(|| ChatError::NotFound(format!("no link named {}", peer.device)))?;
        let Some(device_id) = mesh::mesh_id(&link).map(str::to_string) else {
            return Err(ChatError::Invalid(brand::branded(&format!(
                "--file needs the device link to {}; that computer is linked over ssh only (pair it \
                in @product@'s device settings)",
                peer.device
            ))));
        };
        let (paths, bytes) =
            trace_result(store, id, "files.selection", || attachment_paths(files))?;
        let reference = rightkit_logs::identity::random_uuid()
            .replace('-', "")
            .to_ascii_lowercase();
        let attachment = Attachment {
            reference,
            count: u32::try_from(paths.len()).unwrap_or(u32::MAX),
            bytes,
        };
        if !attachment.valid() {
            return Err(ChatError::Invalid(
                "could not make a reference for the files".to_string(),
            ));
        }
        let ask = FileSendAsk {
            device_id: &device_id,
            chat: &peer.session,
            reference: &attachment.reference,
            paths: &paths,
        };
        if let Err(failure) = trace_result(store, id, "files.transfer", || transfer(&ask)) {
            // One line, codes and counts only: never a name or a path.
            sendlog::event(
                rightkit_logs::Level::Warn,
                "chat.attach.failed",
                json!({ "files": paths.len(), "bytes": bytes, "uncertain": failure.uncertain }),
            );
            let (status, detail) = if failure.uncertain {
                (
                    ReceiptState::Unknown,
                    format!(
                        "the files may not have arrived ({}), so the message was not sent; check with \
                        the chat there before sending again",
                        failure.message
                    ),
                )
            } else {
                (
                    ReceiptState::Refused,
                    format!(
                        "the files did not arrive ({}), so the message was not sent",
                        failure.message
                    ),
                )
            };
            return Ok(SendOutcome {
                msg_id: id.to_string(),
                to: peer,
                status: status.as_str().to_string(),
                detail,
            });
        }
        sendlog::event(
            rightkit_logs::Level::Info,
            "chat.attach.sent",
            json!({ "files": paths.len(), "bytes": bytes }),
        );
        let (file_count, file_bytes) = (attachment.count, attachment.bytes);
        let outcome = send_to_peer(
            store,
            me,
            from,
            peer,
            None,
            Outgoing {
                text,
                notify: false,
                attachment: Some(attachment),
                id,
            },
            Within::standard(),
        )?;
        Ok(with_file_receipt(outcome, file_count, file_bytes))
    })();
    sending.finish(match &result {
        Ok(outcome) => ReceiptState::parse(&outcome.status)
            .unwrap_or(ReceiptState::Unknown)
            .as_str(),
        Err(error) => trace_error_code(error),
    });
    result
}
