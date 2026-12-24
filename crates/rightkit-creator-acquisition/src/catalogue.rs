//! `acquisition.import`: stores a catalogue result for a recorded request. Counter provenance is stored per counter;
//! the permitted flags come from the method, never from the result. A replay of the same result is `replayed: true`.

use rightkit_social_publish::calendar_time as time;
use rightkit_social_publish::util::{bad, parse_input, require_channel};
use rightkit_social_publish::Fail;
use serde_json::{json, Value};

use crate::ids::hash16;
use crate::protocol::AcqImportInput;
use crate::store::{AcqTxn, AcquisitionStore, CatalogueItem, CatalogueWrite, CounterRow};
use crate::util::{field, is_permitted_correlation, is_permitted_median, need, need_f64};
use crate::vocab::{ACQ_COUNTER_NAMES, ACQ_METHOD_PUBLIC};

/// One parsed catalogue item with its counters.
struct ParsedItem {
    item: CatalogueItem,
    counters: Vec<CounterRow>,
}

fn read_counter(c: &Value, counters_mode: &str) -> Result<CounterRow, Fail> {
    let name = need(c, "name", "counter")?;
    if !ACQ_COUNTER_NAMES.contains(&name) {
        return Err(bad(format!(
            "counter name {name} is not one of {ACQ_COUNTER_NAMES:?}"
        )));
    }
    let value = c
        .get("value")
        .and_then(Value::as_u64)
        .and_then(|v| i64::try_from(v).ok())
        .ok_or_else(|| bad("counter value must be an integer >= 0"))?;
    let prov = c
        .get("provenance")
        .ok_or_else(|| bad("counter provenance is required"))?;
    let method = need(prov, "method", "counter provenance")?.to_string();
    let source = need(prov, "source", "counter provenance")?.to_string();
    let tool = need(prov, "tool", "counter provenance")?.to_string();
    let observed_at = need(c, "observedAt", "counter")?.to_string();
    time::parse_instant(&observed_at, "counter observedAt")?;
    let raw_text = field(c, "rawText").map(str::to_string);
    if method == ACQ_METHOD_PUBLIC {
        if counters_mode != ACQ_METHOD_PUBLIC {
            return Err((
                "counters_not_requested",
                "the request asked for no counters, but the result carries public page counters"
                    .to_string(),
            ));
        }
        if raw_text.as_deref().map_or(true, str::is_empty) {
            return Err(bad("a public_page_text counter keeps its rawText"));
        }
    }
    Ok(CounterRow {
        name: name.to_string(),
        value,
        raw_text,
        observed_at,
        permitted_correlation: is_permitted_correlation(&method),
        permitted_median: is_permitted_median(&method),
        method,
        source,
        tool,
        tool_version: field(prov, "toolVersion").map(str::to_string),
    })
}

fn read_item(v: &Value, counters_mode: &str) -> Result<ParsedItem, Fail> {
    let item_id = need(v, "itemId", "item")?.to_string();
    let url = need(v, "url", "item")?.to_string();
    if !url.starts_with("https://") {
        return Err(bad(format!("item {item_id}: url must be https")));
    }
    let posted_at = need(v, "postedAt", "item")?.to_string();
    let duration_s = need_f64(v, "durationS", "item")?;
    let mut counters = Vec::new();
    if let Some(list) = v.get("counters") {
        let list = list
            .as_array()
            .ok_or_else(|| bad("item counters must be an array"))?;
        for c in list {
            counters.push(read_counter(c, counters_mode)?);
        }
    }
    Ok(ParsedItem {
        item: CatalogueItem {
            item_id,
            url,
            posted_at,
            duration_s,
        },
        counters,
    })
}

/// `acquisition.import`: validates the result against the stored request and writes it in one transaction.
pub fn import<S: AcquisitionStore>(store: &mut S, input: Value) -> Result<Value, Fail> {
    let req: AcqImportInput = parse_input(input, "acquisition.import")?;
    store.with_txn(&mut |tx: &dyn AcqTxn| -> Result<Value, Fail> {
        require_channel(tx, &req.scope)?;
        let now = time::format_instant(time::now_secs(req.now.as_deref())?);
        let Some(request) = tx.request_get(&req.scope, &req.request_id)? else {
            return Err((
                "not_found",
                format!(
                    "no acquisition request {} in this scope; record it with an approval first",
                    req.request_id
                ),
            ));
        };
        let platform = request.platform.clone();
        let counters_mode = request.counters.clone();
        let max_items = request.max_items;
        let result = &req.result;
        if field(result, "requestId") != Some(req.request_id.as_str()) {
            return Err(bad("result.requestId does not match request_id"));
        }
        let status = need(result, "status", "result")?.to_string();
        if !["ok", "partial", "failed"].contains(&status.as_str()) {
            return Err(bad("result.status must be ok, partial or failed"));
        }
        let catalogue_id = need(result, "catalogueId", "result")?.to_string();
        let captured_at = need(result, "capturedAt", "result")?.to_string();
        let tool = result
            .get("toolProvenance")
            .cloned()
            .ok_or_else(|| bad("result.toolProvenance is required"))?;
        let errors: Vec<Value> = result
            .get("errors")
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default();
        if status == "partial" && errors.is_empty() {
            return Err(bad("a partial result must list at least one error"));
        }
        let raw_items = result
            .get("items")
            .and_then(Value::as_array)
            .ok_or_else(|| bad("result.items must be an array"))?;
        if raw_items.len() as i64 > max_items {
            return Err(bad(format!(
                "result has {} items, the request allowed {max_items}",
                raw_items.len()
            )));
        }
        let mut items = Vec::with_capacity(raw_items.len());
        for v in raw_items {
            items.push(read_item(v, &counters_mode)?);
        }
        let mut failed: Vec<(String, String)> = Vec::new();
        for e in &errors {
            let code = need(e, "code", "error")?.to_string();
            if let Some(id) = field(e, "itemId") {
                failed.push((id.to_string(), code));
            }
        }
        let result_hash = hash16(result);

        let prior = tx.catalogue_get(&req.request_id)?;
        if let Some(prior) = prior {
            if prior.result_hash == result_hash {
                return Ok(json!({
                    "request_id": req.request_id, "catalogue_id": catalogue_id, "status": status, "replayed": true
                }));
            }
            if prior.status != "partial" {
                return Err((
                    "request_mismatch",
                    "a different result for a request whose catalogue is already complete".to_string(),
                ));
            }
        }
        tx.catalogue_put(&CatalogueWrite {
            request_id: req.request_id.clone(),
            catalogue_id: catalogue_id.clone(),
            status: status.clone(),
            partial: status == "partial",
            captured_at,
            tool_json: tool.to_string(),
            errors_json: Value::Array(errors.clone()).to_string(),
            result_hash,
            imported_at: now,
        })?;
        let (mut new_items, mut new_counters) = (0_i64, 0_i64);
        for parsed in &items {
            if tx.item_insert_ok(&req.scope, &platform, &req.request_id, &parsed.item)? {
                new_items += 1;
            }
            for c in &parsed.counters {
                if tx.counter_insert(&req.scope, &platform, &parsed.item.item_id, c)? {
                    new_counters += 1;
                }
            }
        }
        for (item_id, code) in &failed {
            tx.item_insert_failed(&req.scope, &platform, &req.request_id, item_id, code)?;
        }
        Ok(json!({
            "request_id": req.request_id,
            "catalogue_id": catalogue_id,
            "status": status,
            "partial": status == "partial",
            "items": items.len(),
            "new_items": new_items,
            "new_counters": new_counters,
            "failed_items": failed.len(),
            "errors": errors,
            "replayed": false,
        }))
    })
}
