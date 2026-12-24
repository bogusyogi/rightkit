//! `acquisition.transcript_import`: stores one transcript for an item whose media record the caller names by hash.
//! Word timing is in seconds and may overlap; the check is `rightkit_transcript::check_seconds_timing`.

use rightkit_social_publish::util::{bad, parse_input, require_channel};
use rightkit_social_publish::Fail;
use rightkit_transcript::{check_seconds_timing, SecondsWord};
use serde_json::{json, Value};

use crate::protocol::AcqTranscriptImportInput;
use crate::store::{AcqTxn, AcquisitionStore, TranscriptRow};
use crate::util::{field, need};

/// `acquisition.transcript_import`. A failed transcription is returned as `status: failed` and stores nothing.
pub fn transcript_import<S: AcquisitionStore>(store: &mut S, input: Value) -> Result<Value, Fail> {
    let req: AcqTranscriptImportInput = parse_input(input, "acquisition.transcript_import")?;
    store.with_txn(&mut |tx: &dyn AcqTxn| -> Result<Value, Fail> {
        require_channel(tx, &req.scope)?;
        let result = &req.result;
        let status = need(result, "status", "transcript result")?;
        if status == "failed" {
            let code = field(result, "code").unwrap_or("transcription_failed");
            return Ok(json!({ "status": "failed", "code": code, "stored": false }));
        }
        if status != "ok" {
            return Err(bad("transcript result.status must be ok or failed"));
        }
        let Some((media_id, duration)) =
            tx.media_for_transcript(&req.scope, &req.platform, &req.item_id, &req.media_blake3)?
        else {
            return Err((
                "not_found",
                format!("no media record for item {} with that hash", req.item_id),
            ));
        };
        let engine = result
            .get("engine")
            .ok_or_else(|| bad("transcript result.engine is required"))?;
        let name = need(engine, "name", "engine")?;
        let version = need(engine, "version", "engine")?;
        let text = need(result, "text", "transcript result")?;
        let words = result
            .get("words")
            .and_then(Value::as_array)
            .ok_or_else(|| bad("transcript result.words must be an array"))?;
        let timing: Vec<SecondsWord> = words
            .iter()
            .map(|w| SecondsWord {
                start_s: w.get("start").and_then(Value::as_f64),
                end_s: w.get("end").and_then(Value::as_f64),
                has_text: field(w, "text").is_some(),
            })
            .collect();
        check_seconds_timing(&timing, duration).map_err(|e| {
            (
                "timing_export_malformed",
                format!("item {}: {}", req.item_id, e.reason()),
            )
        })?;
        let transcript_id = format!("tr.{media_id}.{name}.{version}");
        let row = TranscriptRow {
            transcript_id: transcript_id.clone(),
            media_blake3: req.media_blake3.clone(),
            engine_json: engine.to_string(),
            language: field(result, "language").map(str::to_string),
            text: text.to_string(),
            words_json: Value::Array(words.clone()).to_string(),
            srt: field(result, "srt").map(str::to_string),
            started_at: field(result, "startedAt").map(str::to_string),
            finished_at: field(result, "finishedAt").map(str::to_string),
        };
        let stored = tx.transcript_insert(&req.scope, &req.platform, &req.item_id, &row)?;
        Ok(json!({
            "status": "ok",
            "transcript_id": transcript_id,
            "stored": stored,
            "replayed": !stored,
        }))
    })
}
