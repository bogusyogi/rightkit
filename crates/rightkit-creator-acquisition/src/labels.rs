//! `acquisition.label_put`: the eight labels of one item. Each label's quote must be an exact substring of the stored
//! transcript and of the words inside its span, so a caption or on-screen text cannot become a label. Labels are
//! written once; the same labels again are `replayed`, different ones are `request_mismatch`.

use rightkit_social_publish::calendar_time as time;
use rightkit_social_publish::protocol::Scope;
use rightkit_social_publish::util::{bad, parse_input, require_channel};
use rightkit_social_publish::Fail;
use serde_json::{json, Value};

use crate::ids::hash16;
use crate::protocol::AcqLabelPutInput;
use crate::store::{AcqTxn, AcquisitionStore, LabelsRow};
use crate::util::{db_err, field, internal, EPS};
use crate::vocab::ACQ_LABEL_KEYS;

/// The labels stored for an item, parsed. `None` when no labels are stored.
pub fn labels_of(
    tx: &dyn AcqTxn,
    scope: &Scope,
    platform: &str,
    item_id: &str,
) -> Result<Option<Value>, Fail> {
    tx.labels_get(scope, platform, item_id)?
        .map(|s| serde_json::from_str::<Value>(&s).map_err(internal))
        .transpose()
}

/// `acquisition.label_put`.
pub fn label_put<S: AcquisitionStore>(store: &mut S, input: Value) -> Result<Value, Fail> {
    let req: AcqLabelPutInput = parse_input(input, "acquisition.label_put")?;
    store.with_txn(&mut |tx: &dyn AcqTxn| -> Result<Value, Fail> {
        require_channel(tx, &req.scope)?;
        let now = time::format_instant(time::now_secs(req.now.as_deref())?);
        let labels = req
            .labels
            .as_object()
            .ok_or_else(|| bad("labels must be an object"))?;
        if labels.len() != ACQ_LABEL_KEYS.len()
            || !ACQ_LABEL_KEYS.iter().all(|k| labels.contains_key(*k))
        {
            return Err(bad(format!(
                "labels must hold exactly the eight keys {ACQ_LABEL_KEYS:?}"
            )));
        }
        if field(&req.labeler, "model").is_none()
            || field(&req.labeler, "promptVersion").is_none()
            || req.labeler.get("forcedTool") != Some(&Value::Bool(true))
        {
            return Err(bad(
                "labeler needs model, promptVersion and forcedTool: true",
            ));
        }
        let Some(transcript) = tx.transcript_get(&req.scope, &req.platform, &req.item_id)? else {
            return Err((
                "not_found",
                format!("no transcript for item {}", req.item_id),
            ));
        };
        let duration = tx
            .item_duration(&req.scope, &req.platform, &req.item_id)?
            .ok_or_else(|| {
                db_err(format!(
                    "no catalogue duration is stored for item {}",
                    req.item_id
                ))
            })?;
        let words: Vec<Value> = serde_json::from_str(&transcript.words_json).map_err(internal)?;
        for key in ACQ_LABEL_KEYS {
            let label = &labels[key];
            let ungrounded =
                |why: &str| -> Fail { ("label_ungrounded", format!("label {key}: {why}")) };
            let value = field(label, "value").unwrap_or("");
            let quote = field(label, "quote").unwrap_or("");
            if value.is_empty() || value.chars().count() > 80 {
                return Err(bad(format!(
                    "label {key}: value must be 1 to 80 characters"
                )));
            }
            if quote.is_empty() || quote.chars().count() > 200 {
                return Err(ungrounded("quote must be 1 to 200 characters"));
            }
            let span = label
                .get("span")
                .ok_or_else(|| bad(format!("label {key}: span is required")))?;
            let (Some(start), Some(end)) = (
                span.get("startS").and_then(Value::as_f64),
                span.get("endS").and_then(Value::as_f64),
            ) else {
                return Err(bad(format!("label {key}: span needs startS and endS")));
            };
            if start < 0.0 || end < start || end > duration + EPS {
                return Err(bad(format!("label {key}: span is outside the duration")));
            }
            let in_span: Vec<&str> = words
                .iter()
                .filter(|w| {
                    w.get("start")
                        .and_then(Value::as_f64)
                        .is_some_and(|s| s + EPS >= start)
                        && w.get("end")
                            .and_then(Value::as_f64)
                            .is_some_and(|e| e <= end + EPS)
                })
                .filter_map(|w| field(w, "text"))
                .collect();
            if !transcript.text.contains(quote) || !in_span.join(" ").contains(quote) {
                return Err(ungrounded(
                    "quote is not an exact substring of the transcript within the span",
                ));
            }
        }
        if let Some(prior) = tx.labels_get(&req.scope, &req.platform, &req.item_id)? {
            let same = serde_json::from_str::<Value>(&prior)
                .is_ok_and(|p| hash16(&p) == hash16(&req.labels));
            return if same {
                Ok(json!({ "item_id": req.item_id, "replayed": true }))
            } else {
                Err((
                    "request_mismatch",
                    "labels for this item are already stored and immutable".to_string(),
                ))
            };
        }
        tx.labels_insert(
            &req.scope,
            &req.platform,
            &req.item_id,
            &LabelsRow {
                labels_json: req.labels.to_string(),
                labeler_json: req.labeler.to_string(),
                labelled_at: now,
                transcript_id: transcript.transcript_id.clone(),
            },
        )?;
        Ok(json!({
            "item_id": req.item_id,
            "transcript_id": transcript.transcript_id,
            "replayed": false,
        }))
    })
}
