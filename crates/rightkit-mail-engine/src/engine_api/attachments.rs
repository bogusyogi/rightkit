//! Group 16, attachments and message source (engine-split Move 8): `mail.list_attachments`,
//! `mail.inline_images`, `mail.download_attachment`, `mail.preview_attachment`,
//! `mail.save_attachment_to_drive`, `mail.get_raw_message`, `mail.download_eml`,
//! `mail.save_text_download` and `mail.clear_attachment_cache`. The first seven moved
//! from `commands/mail/compose_assets.rs`, whose commands now only forward, with the same guard
//! class, size caps and error text. The Gmail calls and the attachment cache run in the core;
//! client credentials come from the core's database and the refresh token from `ctx.remote()`.
//!
//! Two things differ from the in-shell commands, both forced by the process boundary:
//! * `mail.inline_images` returns the raw images and the shell caches them for the
//!   image-scheme protocol. The image cache (`webimg`, `rightkit-cache`) keeps its index in
//!   memory and is not coherent across processes, so the process that serves the protocol must be
//!   the one that writes the cache.
//! * Answers travel as chunked calls (rightkit#294), so they are bounded by
//!   `core_ipc::MAX_PAYLOAD_BYTES` (64 MiB), not by one 16 MiB frame: a preview keeps its old
//!   24 MiB cap, a raw source over 32 MiB is refused in plain words (download the file
//!   instead), and inline images past the 32 MiB budget are left out.
//!
//! Offline: a listing is read from the local `attachments` table, and attachment bytes and inline
//! images come from the encrypted attachment cache when they are there.
//!
//! UI-free.

use std::collections::HashMap;

use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::settings::{block_on, guard_and_creds, workspace_creds};
use super::{finish, parse, EngineCtx, EngineError, Handler};
use crate::core_ipc::MAX_PAYLOAD_BYTES;
use crate::db;
use crate::safety::MutationClass::SafeMutation;

pub(crate) const LIST_ATTACHMENTS: &str = "mail.list_attachments";
pub(crate) const INLINE_IMAGES: &str = "mail.inline_images";
pub(crate) const DOWNLOAD_ATTACHMENT: &str = "mail.download_attachment";
pub(crate) const PREVIEW_ATTACHMENT: &str = "mail.preview_attachment";
pub(crate) const SAVE_TO_DRIVE: &str = "mail.save_attachment_to_drive";
pub(crate) const GET_RAW_MESSAGE: &str = "mail.get_raw_message";
pub(crate) const DOWNLOAD_EML: &str = "mail.download_eml";
pub(crate) const SAVE_TEXT_DOWNLOAD: &str = "mail.save_text_download";
pub(crate) const CLEAR_ATTACHMENT_CACHE: &str = "mail.clear_attachment_cache";

/// Cache slot of a message's inline images; no Gmail attachment id looks like this.
const INLINE_SLOT: &str = "inline-images-v1";

/// The preview carries the file as base64 (4/3 of its size, 32 MiB at the cap): the cap the
/// in-shell command always had.
const PREVIEW_MAX_BYTES: usize = 24 * 1024 * 1024;
/// The most raw source (and inline-image text) one answer carries: half the message bound.
const RAW_MAX_BYTES: usize = MAX_PAYLOAD_BYTES / 2;
/// Room left in the message bound for the answer's envelope around the raw source.
const ENVELOPE_BYTES: usize = 64 * 1024;

/// Register every method of this group. One line in `method_table` calls it.
pub(super) fn register(table: &mut HashMap<&'static str, Handler>) {
    let methods: [(&'static str, Handler); 9] = [
        (LIST_ATTACHMENTS, list_attachments as Handler),
        (INLINE_IMAGES, inline_images as Handler),
        (DOWNLOAD_ATTACHMENT, download_attachment as Handler),
        (PREVIEW_ATTACHMENT, preview_attachment as Handler),
        (SAVE_TO_DRIVE, save_attachment_to_drive as Handler),
        (GET_RAW_MESSAGE, get_raw_message as Handler),
        (DOWNLOAD_EML, download_eml as Handler),
        (SAVE_TEXT_DOWNLOAD, save_text_download as Handler),
        (CLEAR_ATTACHMENT_CACHE, clear_attachment_cache as Handler),
    ];
    super::register_methods(table, methods);
}

#[derive(Deserialize)]
struct MessageRef {
    account_id: String,
    message_id: String,
}

#[derive(Deserialize)]
struct AttachmentRef {
    account_id: String,
    message_id: String,
    attachment_id: String,
    filename: String,
    #[serde(default)]
    mime_type: String,
    #[serde(default)]
    parent_id: Option<String>,
}

#[derive(Deserialize)]
struct EmlRef {
    account_id: String,
    message_id: String,
    filename: String,
}

#[derive(Serialize)]
pub struct AttachmentPreview {
    pub filename: String,
    pub mime_type: String,
    pub data_b64: String,
}

/// The attachment's bytes through the app's cache: a hit needs no network.
fn attachment_bytes(
    ctx: &EngineCtx,
    cid: &str,
    secret: &str,
    refresh: &str,
    p: &AttachmentRef,
) -> Result<Vec<u8>, String> {
    // What the stored id stands for, read before the network call.
    let known = local_attachments(ctx, &p.account_id, &p.message_id)
        .into_iter()
        .find(|a| a.attachment_id == p.attachment_id);
    block_on(crate::attach_cache::get_or_fetch(
        &p.account_id,
        &p.message_id,
        &p.attachment_id,
        || async move {
            let first = crate::attachments::download_attachment(
                cid,
                secret,
                refresh,
                &p.message_id,
                &p.attachment_id,
            )
            .await;
            let (Err(error), Some(known)) = (&first, known) else {
                return first;
            };
            // The stored id may have expired: take the one file of that name and size.
            let fresh =
                crate::attachments::list_attachments(cid, secret, refresh, &p.message_id).await?;
            let mut same = fresh
                .into_iter()
                .filter(|a| a.filename == known.filename && a.size == known.size);
            match (same.next(), same.next()) {
                (Some(a), None) => {
                    crate::attachments::download_attachment(
                        cid,
                        secret,
                        refresh,
                        &p.message_id,
                        &a.attachment_id,
                    )
                    .await
                }
                _ => Err(error.clone()),
            }
        },
    ))
}

/// The stored listing; empty when there is none or it cannot be read.
fn local_attachments(
    ctx: &EngineCtx,
    account_id: &str,
    message_id: &str,
) -> Vec<crate::attachments::AttachmentMeta> {
    ctx.read("list_attachments", |c| {
        db::list_message_attachments(c, account_id, message_id)
    })
    .unwrap_or_default()
}

/// Write downloaded bytes into the Downloads folder, Defender-scanned; returns the saved path.
/// Shared by the attachment, eml and Drive download commands.
pub(crate) fn save_download(
    filename: &str,
    fallback: &'static str,
    bytes: &[u8],
    context: &str,
) -> Result<String, String> {
    save_into(
        &crate::downloads::downloads_dir()?,
        filename,
        fallback,
        bytes,
        context,
    )
}

fn save_into(
    dir: &std::path::Path,
    filename: &str,
    fallback: &'static str,
    bytes: &[u8],
    context: &str,
) -> Result<String, String> {
    use rightkit_fs::{AtomicOptions, AtomicWriteOptions, AtomicWriter, FsError, ReplaceMode};
    let safe = rightkit_fs::sanitize_file_name_with(
        filename,
        &rightkit_fs::NameOptions {
            fallback,
            ..rightkit_fs::NameOptions::default()
        },
    );
    let mut options: AtomicWriteOptions = AtomicOptions::default().into();
    // No-replace publish: an existing name, or one another process takes first, is skipped.
    options.replace = ReplaceMode::NoReplace;
    let names = rightkit_fs::names::MAX_UNIQUE_TRIES;
    for candidate in rightkit_fs::numbered_candidates(&safe, names) {
        let path = dir.join(&candidate);
        if path.symlink_metadata().is_ok() {
            continue; // taken: only a shortcut, the publish below is what decides
        }
        let mut writer =
            AtomicWriter::create_with(&path, options).map_err(|e| format!("{context}: {e}"))?;
        writer
            .write_all(bytes)
            .map_err(|e| format!("{context}: {e}"))?;
        // The Defender scan reads the synced temp file before anything is published, so a
        // threat never reaches the final name and nothing has to be cleaned up there.
        let blocked = std::cell::Cell::new(false);
        match writer.commit_checked(|temp| {
            // Marked before the file is visible under its name. A volume that cannot hold the
            // mark still gets the download.
            let agent = crate::host::host().identity.product_name;
            if let Err(e) = rightkit_fs::quarantine::mark_downloaded(temp, agent) {
                crate::write_perf_diag(&format!("{context} quarantine_failed reason={e}"));
            }
            if rightkit_fs::malware_scan::scan_file_with_timeout(temp, None)
                == rightkit_fs::malware_scan::ScanVerdict::Threat
            {
                blocked.set(true);
                return Err(std::io::Error::other("blocked by Windows Defender"));
            }
            Ok(())
        }) {
            Ok(()) => return Ok(path.to_string_lossy().to_string()),
            Err(FsError::AlreadyExists(_)) => continue,
            Err(_) if blocked.get() => {
                return Err(format!("{context}: blocked by Windows Defender"))
            }
            Err(e) => return Err(format!("{context}: {e}")),
        }
    }
    Err(format!("{context}: no free file name for {safe}"))
}

/// Attachments present in a message (filename + id + size) for the reader strip.
fn list_attachments(ctx: &EngineCtx, params: Value) -> Result<Value, EngineError> {
    let p: MessageRef = parse(LIST_ATTACHMENTS, params)?;
    let local = local_attachments(ctx, &p.account_id, &p.message_id);
    // Rows stored without a Content-ID are fetched once more: a reopened draft needs it to tell an
    // embedded image from an attached file.
    let complete = !local.is_empty()
        && ctx
            .read("list_attachments", |c| {
                db::attachment_content_ids_unknown(c, &p.account_id, &p.message_id)
            })
            .is_ok_and(|unknown| !unknown);
    if complete {
        return finish(Ok::<_, String>(local));
    }
    let fetched = workspace_creds(ctx, &p.account_id).and_then(|(cid, secret, refresh)| {
        block_on(crate::attachments::list_attachments(
            &cid,
            &secret,
            &refresh,
            &p.message_id,
        ))
    });
    finish(match fetched {
        Ok(fetched) => {
            // Best effort: the caller has the listing either way.
            match ctx
                .write(|c| db::save_message_attachments(c, &p.account_id, &p.message_id, &fetched))
            {
                // Stored rows keep their first ids, which the cache is keyed by.
                Ok(()) if !local.is_empty() => {
                    Ok(local_attachments(ctx, &p.account_id, &p.message_id))
                }
                Ok(()) => Ok(fetched),
                Err(e) => {
                    crate::write_perf_diag(&format!("list_attachments store_failed reason={e}"));
                    Ok(fetched)
                }
            }
        }
        // Gmail cannot be asked (offline, signed out): the stored listing still opens.
        Err(_) if !local.is_empty() => Ok(local),
        Err(e) => Err(e),
    })
}

/// The inline (cid:) images of a message, raw. The shell caches them for the image-scheme
/// protocol (see the module note). Images past the message budget are left out, not truncated.
fn inline_images(ctx: &EngineCtx, params: Value) -> Result<Value, EngineError> {
    let p: MessageRef = parse(INLINE_IMAGES, params)?;
    // The credential read comes first, cached or not: it is what refuses while the app is locked.
    finish(
        workspace_creds(ctx, &p.account_id).and_then(|(cid, secret, refresh)| {
            let cached = crate::attach_cache::lookup(&p.account_id, &p.message_id, INLINE_SLOT)
                .and_then(|bytes| {
                    serde_json::from_slice::<Vec<crate::attachments::InlineImage>>(&bytes).ok()
                });
            if let Some(images) = cached {
                return Ok(images);
            }
            let (images, complete) = block_on(crate::attachments::inline_images_reporting(
                &cid,
                &secret,
                &refresh,
                &p.message_id,
            ))?;
            let images = within_budget(images);
            // A partial answer is not kept, so the missing images are tried again.
            if complete {
                if let Ok(bytes) = serde_json::to_vec(&images) {
                    crate::attach_cache::store(&p.account_id, &p.message_id, INLINE_SLOT, &bytes);
                }
            }
            Ok(images)
        }),
    )
}

/// Delete every cached attachment and inline image. Local only.
fn clear_attachment_cache(_ctx: &EngineCtx, _params: Value) -> Result<Value, EngineError> {
    finish(crate::attach_cache::clear_all())
}

/// Keep images, in order, while their base64 text fits the message budget.
fn within_budget(
    images: Vec<crate::attachments::InlineImage>,
) -> Vec<crate::attachments::InlineImage> {
    let mut used = 0usize;
    images
        .into_iter()
        .filter(|im| {
            let cost = im.data_b64.len() + im.cid.len() + im.mime_type.len() + 64;
            if used + cost > RAW_MAX_BYTES {
                return false;
            }
            used += cost;
            true
        })
        .collect()
}

/// Download an attachment to the user's Downloads folder; returns the saved path.
fn download_attachment(ctx: &EngineCtx, params: Value) -> Result<Value, EngineError> {
    let p: AttachmentRef = parse(DOWNLOAD_ATTACHMENT, params)?;
    finish(
        workspace_creds(ctx, &p.account_id).and_then(|(cid, secret, refresh)| {
            let bytes = attachment_bytes(ctx, &cid, &secret, &refresh, &p)?;
            save_download(&p.filename, "attachment", &bytes, "save attachment")
        }),
    )
}

/// Fetch an attachment for in-app preview without saving it to disk. ReadOnly.
fn preview_attachment(ctx: &EngineCtx, params: Value) -> Result<Value, EngineError> {
    let p: AttachmentRef = parse(PREVIEW_ATTACHMENT, params)?;
    finish(
        workspace_creds(ctx, &p.account_id).and_then(|(cid, secret, refresh)| {
            let bytes = attachment_bytes(ctx, &cid, &secret, &refresh, &p)?;
            if bytes.len() > PREVIEW_MAX_BYTES {
                return Err("attachment is too large to preview; download it instead".into());
            }
            let mime = if p.mime_type.trim().is_empty() {
                "application/octet-stream"
            } else {
                p.mime_type.trim()
            };
            Ok(AttachmentPreview {
                filename: p.filename.clone(),
                mime_type: mime.to_string(),
                data_b64: rightkit_crypto::base64_encode(&bytes),
            })
        }),
    )
}

/// Save a Gmail attachment directly into Google Drive root (or a chosen folder). SafeMutation:
/// the created Drive file can be trashed.
fn save_attachment_to_drive(ctx: &EngineCtx, params: Value) -> Result<Value, EngineError> {
    let p: AttachmentRef = parse(SAVE_TO_DRIVE, params)?;
    finish(save_to_drive(ctx, &p))
}

fn save_to_drive(ctx: &EngineCtx, p: &AttachmentRef) -> Result<crate::drive::DriveFile, String> {
    if p.filename.trim().is_empty() {
        return Err("attachment needs a filename".into());
    }
    let (cid, secret, refresh) =
        guard_and_creds(ctx, SafeMutation, "save_attachment_to_drive", &p.account_id)?;
    let bytes = attachment_bytes(ctx, &cid, &secret, &refresh, p)?;
    let mime = if p.mime_type.trim().is_empty() {
        "application/octet-stream"
    } else {
        p.mime_type.trim()
    };
    block_on(crate::drive::upload_file(
        &cid,
        &secret,
        &refresh,
        p.filename.trim(),
        mime,
        bytes,
        p.parent_id.as_deref(),
    ))
}

/// The full RFC 822 source of a message ("Show original"), decoded to text. ReadOnly. A source
/// over `RAW_MAX_BYTES`, or whose JSON form would pass the message bound, is refused; the .eml
/// download has no such limit.
fn get_raw_message(ctx: &EngineCtx, params: Value) -> Result<Value, EngineError> {
    let p: MessageRef = parse(GET_RAW_MESSAGE, params)?;
    finish(
        workspace_creds(ctx, &p.account_id).and_then(|(cid, secret, refresh)| {
            let bytes = block_on(crate::gmail::fetch_raw_message(
                &cid,
                &secret,
                &refresh,
                &p.message_id,
            ))?;
            raw_source_text(&bytes)
        }),
    )
}

/// Bytes `text` takes as a JSON string.
fn json_string_len(text: &str) -> usize {
    2 + text
        .bytes()
        .map(|b| match b {
            b'"' | b'\\' | 0x08 | 0x09 | 0x0A | 0x0C | 0x0D => 2,
            0x00..=0x1F => 6,
            _ => 1,
        })
        .sum::<usize>()
}

/// Decode the source, refusing one the answer cannot carry: invalid UTF-8 and control bytes
/// grow on the way out.
fn raw_source_text(bytes: &[u8]) -> Result<String, String> {
    const TOO_LARGE: &str =
        "this message is too large to show here; download it as an .eml file instead";
    if bytes.len() > RAW_MAX_BYTES {
        return Err(TOO_LARGE.into());
    }
    let text = String::from_utf8_lossy(bytes).into_owned();
    if json_string_len(&text) > MAX_PAYLOAD_BYTES - ENVELOPE_BYTES {
        return Err(TOO_LARGE.into());
    }
    Ok(text)
}

#[derive(Deserialize)]
struct TextDownload {
    filename: String,
    text: String,
}

/// The most text one export may carry (a contacts file is far below this).
const TEXT_DOWNLOAD_MAX_BYTES: usize = 32 * 1024 * 1024;

/// Save text the UI built (a contacts export) to the Downloads folder through the same exclusive
/// atomic publish as every other download; returns the saved path.
fn save_text_download(_ctx: &EngineCtx, params: Value) -> Result<Value, EngineError> {
    let p: TextDownload = parse(SAVE_TEXT_DOWNLOAD, params)?;
    finish(if p.text.len() > TEXT_DOWNLOAD_MAX_BYTES {
        Err("this export is too large to save".to_string())
    } else {
        save_download(&p.filename, "export.txt", p.text.as_bytes(), "save export")
    })
}

/// Download a message as a `.eml` file to the user's Downloads folder; returns the saved path.
/// ReadOnly remote (a plain fetch + local file write).
fn download_eml(ctx: &EngineCtx, params: Value) -> Result<Value, EngineError> {
    let p: EmlRef = parse(DOWNLOAD_EML, params)?;
    finish(
        workspace_creds(ctx, &p.account_id).and_then(|(cid, secret, refresh)| {
            let bytes = block_on(crate::gmail::fetch_raw_message(
                &cid,
                &secret,
                &refresh,
                &p.message_id,
            ))?;
            let safe = rightkit_fs::sanitize_file_name_with(
                &p.filename,
                &rightkit_fs::NameOptions {
                    fallback: "message",
                    ..rightkit_fs::NameOptions::default()
                },
            );
            let name = eml_name(safe);
            save_download(&name, "message.eml", &bytes, "save eml")
        }),
    )
}

fn eml_name(safe: String) -> String {
    if safe.to_ascii_lowercase().ends_with(".eml") {
        safe
    } else {
        format!("{safe}.eml")
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::attachments::InlineImage;

    fn image(cid: &str, len: usize) -> InlineImage {
        InlineImage {
            cid: cid.into(),
            mime_type: "image/png".into(),
            data_b64: "A".repeat(len),
        }
    }

    #[test]
    fn eml_downloads_end_in_eml_once() {
        assert_eq!(eml_name("report".into()), "report.eml");
        assert_eq!(eml_name("report.EML".into()), "report.EML");
    }

    #[test]
    fn images_past_the_message_budget_are_left_out_in_order() {
        let keep = RAW_MAX_BYTES / 2;
        let kept = within_budget(vec![image("a", keep), image("b", keep), image("c", 10)]);
        let cids: Vec<&str> = kept.iter().map(|i| i.cid.as_str()).collect();
        // `a` fits; `b` would cross the budget and is left out; the small `c` still fits.
        assert_eq!(cids, ["a", "c"]);
    }

    #[test]
    #[cfg_attr(windows, ignore = "starts the system's Defender scan")]
    fn a_download_keeps_the_file_already_there_and_stays_in_its_folder() {
        crate::test_support::install_host();
        let dir = tempfile::tempdir().unwrap();
        let folder = dir.path().join("Downloads");
        std::fs::create_dir(&folder).unwrap();
        let save = |name: &str, bytes: &[u8]| {
            save_into(&folder, name, "attachment", bytes, "download").unwrap()
        };
        let first = save("report.pdf", b"one");
        let second = save("report.pdf", b"two");
        assert_eq!(std::fs::read(folder.join("report.pdf")).unwrap(), b"one");
        assert_ne!(first, second);
        assert_eq!(std::fs::read(&second).unwrap(), b"two");
        // A name from a mail cannot climb out of the folder.
        for name in ["../../escape.txt", "/etc/escape.txt", "..", ""] {
            let saved = std::path::PathBuf::from(save(name, b"x"));
            assert_eq!(saved.parent(), Some(folder.as_path()), "{name:?}");
        }
        assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 1);
        // Two reports and four odd names, and no temp file left behind.
        assert_eq!(std::fs::read_dir(&folder).unwrap().count(), 6);
    }
}
