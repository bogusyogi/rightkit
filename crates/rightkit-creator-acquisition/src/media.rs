//! Reference media: import of media records, retention prune, and the refusal that keeps analysis media out of every
//! publish, brief, export and calendar path.
//!
//! Every stored media record is analysis only. [`refuse_reference_media`] is the one function publish and calendar
//! paths call: it refuses any media the acquisition store holds, by id or by content hash, and allows media it does
//! not hold. `acquisition.media_use` gives the same refusal as a command, with `not_found` for an unknown id.

use std::fs;
use std::path::{Component, Path};

use rightkit_social_publish::calendar_time as time;
use rightkit_social_publish::protocol::Scope;
use rightkit_social_publish::util::{bad, parse_input, require_channel};
use rightkit_social_publish::Fail;
use serde_json::{json, Value};

use crate::ids::analysis_root;
use crate::protocol::{AcqMediaImportInput, AcqMediaUseInput, AcqPruneInput, AcqVisualInput};
use crate::store::{AcqTxn, AcquisitionStore, MediaRef, MediaRow};
use crate::util::{blake3_ok, field, media_id_of, need, need_f64};
use crate::vocab::{ACQ_MEDIA_TARGETS, ACQ_RETENTION_DAYS};

/// The refusal code for any use of analysis media.
pub const MEDIA_NOT_LICENSED: &str = "media_not_licensed";

/// `acquisition.media_import`: stores media records of one platform. A duration more than one second away from the
/// catalogue's is `duration_mismatch`; a path outside the analysis root is `media_unsafe`.
pub fn media_import<S: AcquisitionStore>(
    store: &mut S,
    store_root: &Path,
    input: Value,
) -> Result<Value, Fail> {
    let req: AcqMediaImportInput = parse_input(input, "acquisition.media_import")?;
    store.with_txn(&mut |tx: &dyn AcqTxn| -> Result<Value, Fail> {
        require_channel(tx, &req.scope)?;
        let _now = time::now_secs(req.now.as_deref())?;
        let base = analysis_root(store_root, &req.scope)?;
        require_own_folder(store_root, &base)?;
        let (mut stored, mut duplicates) = (0_i64, 0_i64);
        let mut ids = Vec::new();
        for m in &req.media {
            let item_id = need(m, "itemId", "media")?;
            let blake3 = need(m, "blake3", "media")?;
            if !blake3_ok(blake3) {
                return Err(bad(format!(
                    "media {item_id}: blake3 must be blake3: plus 64 lower-case hex"
                )));
            }
            let media_id = media_id_of(blake3);
            if let Some(given) = field(m, "mediaId") {
                if given != media_id {
                    return Err(bad(format!(
                        "media {item_id}: mediaId {given} is not {media_id}"
                    )));
                }
            }
            let bytes = m
                .get("bytes")
                .and_then(Value::as_u64)
                .and_then(|b| i64::try_from(b).ok())
                .ok_or_else(|| bad("media bytes must be an integer >= 0"))?;
            let duration_s = need_f64(m, "durationS", "media")?;
            if field(m, "usage") != Some("analysis_only") {
                return Err(bad(format!("media {item_id}: usage must be analysis_only")));
            }
            let media_path = need(m, "mediaPath", "media")?;
            let path = Path::new(media_path);
            if !path.is_absolute()
                || path.components().any(|c| matches!(c, Component::ParentDir))
                || !rightkit_fs::is_within(&base, path)
            {
                return Err((
                    "media_unsafe",
                    format!(
                        "media {item_id}: mediaPath must be an absolute path under {}",
                        base.display()
                    ),
                ));
            }
            let downloaded_at = need(m, "downloadedAt", "media")?;
            let downloaded = time::parse_instant(downloaded_at, "media downloadedAt")?;
            let retain_until =
                time::format_instant(downloaded + ACQ_RETENTION_DAYS * 86_400)[..10].to_string();
            let Some(catalogue_duration) = tx.ok_item(&req.scope, &req.platform, item_id)? else {
                return Err((
                    "not_found",
                    format!("no catalogue item {item_id} on {}", req.platform),
                ));
            };
            if let Some(d) = catalogue_duration {
                if (d - duration_s).abs() > 1.0 {
                    return Err((
                        "duration_mismatch",
                        format!("media {item_id}: duration {duration_s}s differs from the catalogue's {d}s by over one second"),
                    ));
                }
            }
            let row = MediaRow {
                media_id: media_id.clone(),
                blake3: blake3.to_string(),
                bytes,
                duration_s,
                media_path: media_path.to_string(),
                downloaded_at: downloaded_at.to_string(),
                retain_until,
            };
            if tx.media_insert(&req.scope, &req.platform, item_id, &row)? {
                stored += 1;
            } else {
                duplicates += 1;
            }
            ids.push(media_id);
        }
        Ok(json!({ "media_ids": ids, "stored": stored, "duplicates": duplicates }))
    })
}

/// `acquisition.prune`: deletes raw media files whose retention ended before today (UTC) and writes a receipt for each.
/// The record and its hash stay. A file outside the analysis root, or a directory, stops the run with `media_unsafe`.
pub fn prune<S: AcquisitionStore>(
    store: &mut S,
    store_root: &Path,
    input: Value,
) -> Result<Value, Fail> {
    let req: AcqPruneInput = parse_input(input, "acquisition.prune")?;
    store.with_txn(&mut |tx: &dyn AcqTxn| -> Result<Value, Fail> {
        require_channel(tx, &req.scope)?;
        let now_secs = time::now_secs(req.now.as_deref())?;
        let now = time::format_instant(now_secs);
        let today = now[..10].to_string();
        let base = analysis_root(store_root, &req.scope)?;
        require_own_folder(store_root, &base)?;
        let due = tx.media_due(&req.scope, &today)?;
        let mut receipts = Vec::new();
        let mut files_removed = 0_i64;
        for item in due {
            let path = Path::new(&item.media_path);
            if !rightkit_fs::is_within(&base, path)
                || path.components().any(|c| matches!(c, Component::ParentDir))
            {
                return Err((
                    "media_unsafe",
                    format!("{} is outside the analysis root; not deleted", item.media_path),
                ));
            }
            match fs::symlink_metadata(path) {
                Ok(meta) if meta.is_dir() => {
                    return Err((
                        "media_unsafe",
                        format!("{} is a directory; not deleted", item.media_path),
                    ));
                }
                Ok(_) => {
                    fs::remove_file(path).map_err(|e| {
                        ("media_delete_failed", format!("{}: {e}", item.media_path))
                    })?;
                    files_removed += 1;
                }
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
                Err(e) => {
                    return Err(("media_delete_failed", format!("{}: {e}", item.media_path)));
                }
            }
            tx.media_mark_deleted(&item.media_id, &now)?;
            tx.media_receipt_insert(&item.media_id, &item.blake3, &now, "retention_expired")?;
            receipts.push(json!({
                "mediaId": item.media_id, "blake3": item.blake3, "deletedAt": now, "reason": "retention_expired"
            }));
        }
        Ok(json!({ "deleted": receipts.len(), "files_removed": files_removed, "receipts": receipts }))
    })
}

/// The one reference-media check for publish and calendar paths. Call it before a media item is offered to a use.
///
/// * `Err(media_not_licensed)` when the acquisition store holds the media as a reference record, by id or by hash,
///   in any scope, its file deleted or not. A hash may be given with or without `blake3:`; any other text is
///   `bad_input`.
/// * `Ok(())` when it does not: the media is not reference media, so the path may use it.
/// * `bad_input` when `target` is not one of `brief`, `genright`, `cutright`, `export` or `publish`.
pub fn refuse_reference_media<S: AcquisitionStore>(
    store: &mut S,
    scope: &Scope,
    media: MediaRef<'_>,
    target: &str,
) -> Result<(), Fail> {
    check_target(target)?;
    let hash = match media {
        MediaRef::Blake3(text) => Some(stored_hash(text)?),
        MediaRef::Id(_) => None,
    };
    let media = hash.as_deref().map_or(media, MediaRef::Blake3);
    let found = store.with_txn(
        &mut |tx: &dyn AcqTxn| -> Result<Option<(String, String)>, Fail> {
            require_channel(tx, scope)?;
            tx.media_usage_anywhere(media)
        },
    )?;
    match found {
        None => Ok(()),
        Some((media_id, usage)) => Err(reference_refusal(&media_id, &usage, target)),
    }
}

/// An account folder that is a link, or sits under one, would put other files within reach of a prune.
/// A folder that does not exist yet holds nothing and passes.
fn require_own_folder(store_root: &Path, base: &Path) -> Result<(), Fail> {
    let Ok(real) = fs::canonicalize(base) else {
        return Ok(());
    };
    let expected = fs::canonicalize(store_root)
        .ok()
        .zip(base.strip_prefix(store_root).ok())
        .map(|(root, rest)| root.join(rest));
    if expected == Some(real) {
        Ok(())
    } else {
        Err((
            "media_unsafe",
            format!("{} is a link to another folder", base.display()),
        ))
    }
}

/// A content hash in the stored form; a form that cannot be compared is refused, never passed.
fn stored_hash(text: &str) -> Result<String, Fail> {
    let hex = text
        .strip_prefix("blake3:")
        .unwrap_or(text)
        .to_ascii_lowercase();
    let full = format!("blake3:{hex}");
    if blake3_ok(&full) {
        Ok(full)
    } else {
        Err(bad(
            "media hash must be 64 hex digits, with or without blake3:",
        ))
    }
}

fn check_target(target: &str) -> Result<(), Fail> {
    if !ACQ_MEDIA_TARGETS.contains(&target) {
        return Err(bad(
            "target must be brief, genright, cutright, export or publish",
        ));
    }
    Ok(())
}

fn reference_refusal(media_id: &str, usage: &str, target: &str) -> Fail {
    (
        MEDIA_NOT_LICENSED,
        format!("media {media_id} is {usage}: reference media is never offered to {target}"),
    )
}

/// `acquisition.media_use`: always refuses a stored record with `media_not_licensed`; an unknown id is `not_found`.
pub fn media_use<S: AcquisitionStore>(store: &mut S, input: Value) -> Result<Value, Fail> {
    let req: AcqMediaUseInput = parse_input(input, "acquisition.media_use")?;
    check_target(&req.target)?;
    store.with_txn(&mut |tx: &dyn AcqTxn| -> Result<Value, Fail> {
        require_channel(tx, &req.scope)?;
        match tx.media_usage(&req.scope, MediaRef::Id(&req.media_id))? {
            None => Err(("not_found", format!("no media record {}", req.media_id))),
            Some((media_id, usage)) => Err(reference_refusal(&media_id, &usage, &req.target)),
        }
    })
}

/// `acquisition.visual_extract`: the visual capability is blocked; it reports the stills it was given and nothing else.
pub fn visual_extract<S: AcquisitionStore>(store: &mut S, input: Value) -> Result<Value, Fail> {
    let req: AcqVisualInput = parse_input(input, "acquisition.visual_extract")?;
    store.with_txn(&mut |tx: &dyn AcqTxn| -> Result<Value, Fail> {
        require_channel(tx, &req.scope)?;
        Ok(json!({
            "status": "blocked",
            "blocked_capability": "visual_input",
            "stills_received": req.stills.len(),
            "visual_references": [],
            "message": "no image or frame input exists in rightkit-llm; only transcript and caption labels may be claimed",
        }))
    })
}

#[cfg(test)]
mod tests {
    use super::stored_hash;

    #[test]
    fn a_hash_is_compared_in_the_stored_form_or_refused() {
        let hex = "a".repeat(64);
        let full = format!("blake3:{hex}");
        assert_eq!(stored_hash(&hex).unwrap(), full);
        assert_eq!(stored_hash(&full).unwrap(), full);
        assert_eq!(stored_hash(&hex.to_ascii_uppercase()).unwrap(), full);
        assert!(stored_hash("sha256:abc").is_err());
    }
}
