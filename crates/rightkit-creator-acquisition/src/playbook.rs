//! `acquisition.playbook` and `acquisition.playbook_get`: the per-niche playbook of one catalogue request. Medians need
//! at least `ACQ_MIN_SAMPLE` permitted items (a caller may raise the minimum, never lower it). Below that the playbook
//! says `insufficient_evidence` and holds no median.

use std::collections::BTreeMap;

use rightkit_social_publish::calendar_time as time;
use rightkit_social_publish::protocol::Scope;
use rightkit_social_publish::util::{bad, parse_input, require_channel};
use rightkit_social_publish::Fail;
use serde_json::{json, Map, Value};

use crate::ids::{hash16, scope_json};
use crate::labels::labels_of;
use crate::protocol::{AcqPlaybookGetInput, AcqPlaybookInput};
use crate::store::{AcqTxn, AcquisitionStore, Permitted, PlaybookRow};
use crate::util::field;
use crate::vocab::{ACQ_LABEL_KEYS, ACQ_METHOD_EXPORT, ACQ_METHOD_PUBLIC, ACQ_MIN_SAMPLE};

/// A whole number when the value is one, else a float.
pub fn number(x: f64) -> Value {
    if x.fract() == 0.0 && x.abs() < 9.0e15 {
        json!(x as i64)
    } else {
        json!(x)
    }
}

/// The median writer: refuses fewer than the minimum values (`insufficient_sample`). Even counts average the two
/// middle values.
pub fn write_median(values: &[i64], minimum: i64) -> Result<Value, Fail> {
    let floor = minimum.max(ACQ_MIN_SAMPLE);
    if (values.len() as i64) < floor {
        return Err((
            "insufficient_sample",
            format!(
                "{} items with permitted counters; a median needs at least {}",
                values.len(),
                floor
            ),
        ));
    }
    let mut sorted = values.to_vec();
    sorted.sort_unstable();
    let n = sorted.len();
    let mid = if n % 2 == 1 {
        sorted[n / 2] as f64
    } else {
        (sorted[n / 2 - 1] as f64 + sorted[n / 2] as f64) / 2.0
    };
    Ok(number(mid))
}

/// Builds and stores one playbook inside an open transaction. `now` is the stored instant text.
#[allow(clippy::too_many_arguments)]
pub fn playbook_in(
    tx: &dyn AcqTxn,
    scope: &Scope,
    request_id: &str,
    niche: &str,
    minimum_sample: Option<i64>,
    require_medians: bool,
    now: &str,
) -> Result<Value, Fail> {
    if niche.trim().is_empty() {
        return Err(bad("niche is required"));
    }
    let minimum = minimum_sample.unwrap_or(ACQ_MIN_SAMPLE);
    if minimum < ACQ_MIN_SAMPLE {
        return Err(bad(format!(
            "minimum_sample may not be below {ACQ_MIN_SAMPLE}"
        )));
    }
    let request = tx.request_get(scope, request_id)?;
    let catalogue = tx.catalogue_get(request_id)?;
    let (Some(request), Some(catalogue)) = (request, catalogue) else {
        return Err((
            "not_found",
            format!("no imported catalogue for request {request_id}"),
        ));
    };
    let items = tx.request_items(scope, request_id)?;

    let mut sample: Vec<Value> = Vec::new();
    let mut plays_all: Vec<i64> = Vec::new();
    let mut excluded: Vec<Value> = Vec::new();
    let mut methods: Vec<String> = Vec::new();
    let mut last_observed = String::new();
    for item in &items {
        let (platform, item_id) = (item.platform.as_str(), item.item_id.as_str());
        if item.status != "ok" {
            excluded.push(json!({
                "itemId": item_id,
                "reason": item.error_code.as_deref().unwrap_or("item_failed"),
            }));
            continue;
        }
        let Some(labels) = labels_of(tx, scope, platform, item_id)? else {
            excluded.push(json!({ "itemId": item_id, "reason": "no_labels" }));
            continue;
        };
        let Some(plays) = tx.plays_of(scope, platform, item_id, Permitted::Median)? else {
            let reason = if tx.any_plays(scope, platform, item_id)? {
                "source_forbidden"
            } else {
                "no_counter"
            };
            excluded.push(json!({ "itemId": item_id, "reason": reason }));
            continue;
        };
        let mut flat = Map::new();
        if let Some(map) = labels.as_object() {
            for key in ACQ_LABEL_KEYS {
                flat.insert(key.to_string(), map[key]["value"].clone());
            }
        }
        if plays.observed_at > last_observed {
            last_observed = plays.observed_at.clone();
        }
        if !methods.contains(&plays.method) {
            methods.push(plays.method.clone());
        }
        plays_all.push(plays.plays);
        sample.push(json!({
            "itemId": item_id, "platform": platform, "plays": plays.plays,
            "method": plays.method, "source": plays.source, "observedAt": plays.observed_at,
            "labels": Value::Object(flat),
        }));
    }
    let sample_size = sample.len() as i64;
    let mut caveats = vec![format!(
        "sample of {sample_size} items from one creator ({}), window {} to {}",
        request.handle, request.window_from, request.window_to
    )];
    if catalogue.status == "partial" {
        let codes: Vec<String> = serde_json::from_str::<Vec<Value>>(&catalogue.errors_json)
            .unwrap_or_default()
            .iter()
            .filter_map(|e| field(e, "code").map(str::to_string))
            .collect();
        caveats.push(format!(
            "catalogue is partial ({}): {} of up to {} items were fetched",
            codes.join(", "),
            items.len(),
            request.max_items
        ));
    }
    if methods.iter().any(|m| m == ACQ_METHOD_PUBLIC) {
        caveats.push("plays include public page counters read logged-out: research medians only, never correlated".to_string());
    }

    let medians = match write_median(&plays_all, minimum) {
        Ok(overall) => {
            let mut by_label = Map::new();
            for key in ACQ_LABEL_KEYS {
                let mut groups: BTreeMap<String, Vec<i64>> = BTreeMap::new();
                for s in &sample {
                    if let (Some(v), Some(p)) = (field(&s["labels"], key), s["plays"].as_i64()) {
                        groups.entry(v.to_string()).or_default().push(p);
                    }
                }
                let mut out = Map::new();
                for (value, plays) in groups {
                    let entry = match write_median(&plays, minimum) {
                        Ok(m) => json!({ "count": plays.len(), "median_plays": m }),
                        Err(_) => json!({
                            "count": plays.len(),
                            "median_plays": null,
                            "note": "below the minimum sample",
                        }),
                    };
                    out.insert(value, entry);
                }
                by_label.insert(key.to_string(), Value::Object(out));
            }
            Some(json!({ "overall_plays": overall, "by_label": Value::Object(by_label) }))
        }
        Err(e) => {
            if require_medians {
                return Err(e);
            }
            caveats.push(format!(
                "insufficient evidence: {sample_size} items, a median needs at least {minimum}"
            ));
            None
        }
    };
    let status = if medians.is_some() {
        "ok"
    } else {
        "insufficient_evidence"
    };
    let kind = if methods.iter().any(|m| m == ACQ_METHOD_PUBLIC) {
        "public_page_text"
    } else if methods.iter().all(|m| m == ACQ_METHOD_EXPORT) && !methods.is_empty() {
        "user_export"
    } else {
        "official_api"
    };
    let plays_source = json!({ "kind": kind, "ref": request_id, "retrievedAt": last_observed });
    let inputs = json!({
        "catalogue": catalogue.catalogue_id,
        "request": request_id,
        "items": sample.iter().filter_map(|s| s["itemId"].as_str()).collect::<Vec<_>>(),
    });
    let playbook_id = format!(
        "pb.{}",
        hash16(&json!({
            "scope": scope_json(scope), "request": request_id, "niche": niche,
            "minimum": minimum, "sample": sample,
        }))
    );
    let inserted = tx.playbook_insert(
        scope,
        &PlaybookRow {
            playbook_id: playbook_id.clone(),
            niche: niche.to_string(),
            request_id: request_id.to_string(),
            status: status.to_string(),
            sample_size,
            minimum_sample: minimum,
            medians_json: medians.as_ref().map(Value::to_string),
            caveats_json: Value::from(caveats.clone()).to_string(),
            excluded_json: Value::Array(excluded.clone()).to_string(),
            inputs_json: inputs.to_string(),
            plays_source_json: plays_source.to_string(),
            sample_json: Value::Array(sample.clone()).to_string(),
            written_at: now.to_string(),
        },
    )?;
    let mut out = json!({
        "playbook_id": playbook_id,
        "status": status,
        "scope": scope_json(scope),
        "niche": niche,
        "sampleSize": sample_size,
        "minimumSample": minimum,
        "caveats": caveats,
        "excluded": excluded,
        "inputs": inputs,
        "playsSource": plays_source,
        "sample": sample,
        "replayed": !inserted,
    });
    if let (Some(m), Some(map)) = (medians, out.as_object_mut()) {
        map.insert("medians".to_string(), m);
    } else if let Some(map) = out.as_object_mut() {
        map.insert("summary".to_string(), json!("insufficient evidence"));
    }
    Ok(out)
}

/// `acquisition.playbook`.
pub fn playbook<S: AcquisitionStore>(store: &mut S, input: Value) -> Result<Value, Fail> {
    let req: AcqPlaybookInput = parse_input(input, "acquisition.playbook")?;
    store.with_txn(&mut |tx: &dyn AcqTxn| -> Result<Value, Fail> {
        require_channel(tx, &req.scope)?;
        let now = time::format_instant(time::now_secs(req.now.as_deref())?);
        playbook_in(
            tx,
            &req.scope,
            &req.request_id,
            &req.niche,
            req.minimum_sample,
            req.require_medians,
            &now,
        )
    })
}

/// `acquisition.playbook_get`: a stored playbook, with its JSON fields parsed back.
pub fn playbook_get<S: AcquisitionStore>(store: &mut S, input: Value) -> Result<Value, Fail> {
    let req: AcqPlaybookGetInput = parse_input(input, "acquisition.playbook_get")?;
    store.with_txn(&mut |tx: &dyn AcqTxn| -> Result<Value, Fail> {
        require_channel(tx, &req.scope)?;
        let Some(row) = tx.playbook_get(&req.scope, &req.playbook_id)? else {
            return Err(("not_found", format!("no playbook {}", req.playbook_id)));
        };
        let j = |s: &str| serde_json::from_str::<Value>(s).unwrap_or(Value::Null);
        let mut out = json!({
            "playbook_id": req.playbook_id,
            "status": row.status,
            "niche": row.niche,
            "sampleSize": row.sample_size,
            "minimumSample": row.minimum_sample,
            "caveats": j(&row.caveats_json),
            "excluded": j(&row.excluded_json),
            "inputs": j(&row.inputs_json),
            "playsSource": j(&row.plays_source_json),
            "sample": j(&row.sample_json),
        });
        if let (Some(m), Some(map)) = (row.medians_json.as_deref(), out.as_object_mut()) {
            map.insert("medians".to_string(), j(m));
        }
        Ok(out)
    })
}
