//! Byte ceilings, page cursors and response fitting.
use super::*;

pub(super) fn page_key(result: &Value) -> String {
    format!(
        "{}|{}",
        result
            .get("requestedSeed")
            .and_then(Value::as_str)
            .unwrap_or(""),
        result.get("root").and_then(Value::as_str).unwrap_or("")
    )
}

pub(super) fn page_cursor(
    generation_id: &str,
    method: &str,
    key: &str,
    offsets: &BTreeMap<String, usize>,
) -> String {
    let payload = json!({
        "view": "page",
        "method": method,
        "generationId": generation_id,
        "key": key,
        "offsets": offsets,
    });
    crate::architecture_views::base64url_encode(
        serde_json::to_string(&payload)
            .unwrap_or_default()
            .as_bytes(),
    )
}

pub(super) fn decode_page_cursor(
    cursor: &str,
    generation_id: &str,
    method: &str,
    key: &str,
) -> Result<BTreeMap<String, usize>, BlueprintError> {
    let invalid = || {
        BlueprintError::new(
            "cursor_invalid",
            "Cursor is malformed or does not match this query and generation.",
        )
    };
    let bytes = crate::architecture_views::base64url_decode(cursor).ok_or_else(invalid)?;
    let value: Value = serde_json::from_slice(&bytes).map_err(|_| invalid())?;
    let valid = value.get("view").and_then(Value::as_str) == Some("page")
        && value.get("method").and_then(Value::as_str) == Some(method)
        && value.get("generationId").and_then(Value::as_str) == Some(generation_id)
        && value.get("key").and_then(Value::as_str) == Some(key);
    if !valid {
        return Err(invalid());
    }
    let offsets = value
        .get("offsets")
        .and_then(Value::as_object)
        .ok_or_else(invalid)?;
    let mut parsed = BTreeMap::new();
    for field in PAGED_FIELDS {
        let offset = offsets.get(field).and_then(Value::as_u64).unwrap_or(0);
        parsed.insert(field.to_owned(), offset as usize);
    }
    Ok(parsed)
}

/// Page a frontier answer (#601) and attach what the caller adds to every page. This is the only
/// place a paged list is cut: the page is fitted, `attach` adds the engine's receipts, and while
/// those do not fit the bound a shorter page is cut from the same full lists, so `nextCursor`
/// always resumes after the last item actually sent. The last resort (`fit_any_result`) then sees
/// either a page within the bound or a one-item-per-list page, whose lists it cannot shorten.
///
/// `paging_request` is `request` with its byte bound lowered by the receipt reserve.
pub fn deliver_page(
    result: &mut Value,
    paging_request: &BlueprintRequest,
    request: &BlueprintRequest,
    context: &RequestContext,
    generation_id: &str,
    mut attach: impl FnMut(&mut Value) -> Result<(), BlueprintError>,
) -> Result<(), BlueprintError> {
    let full = std::mem::take(result);
    let ceiling = Limits::from(paging_request, context)
        .bytes
        .saturating_sub(envelope_wrapper_bytes(paging_request));
    let mut carried = 0usize;
    for attempt in 1..=PAGE_ATTEMPTS {
        let mut page = full.clone();
        page_envelope(&mut page, paging_request, context, generation_id, carried)?;
        let cut = serialized_len(&page);
        attach(&mut page)?;
        let excess = cut_receipts(&mut page, request, context);
        *result = page;
        if excess == 0 {
            break;
        }
        // The next page must be `excess` shorter than this one was, not than the room it was given:
        // a page rarely fills its room. The last attempt asks for the shortest page there is.
        carried = if attempt + 1 == PAGE_ATTEMPTS {
            usize::MAX
        } else {
            ceiling.saturating_sub(cut.saturating_sub(excess))
        };
    }
    fit_shortest_page(result, request, context);
    Ok(())
}

/// `deliver_page` for an answer whose producer cuts its own list and sets its own cursor (search,
/// traverse, architecture flows): while the answer and its receipts do not fit, `produce` is asked
/// for a page of fewer items. An answer with no such list is attached and fitted as before.
pub fn deliver_cursor_page(
    result: &mut Value,
    request: &BlueprintRequest,
    context: &RequestContext,
    mut attach: impl FnMut(&mut Value) -> Result<(), BlueprintError>,
    mut produce: impl FnMut(&BlueprintRequest) -> Result<Value, BlueprintError>,
) -> Result<(), BlueprintError> {
    let mut page_request = request.clone();
    loop {
        attach(result)?;
        if cursor_lists(request).is_empty() {
            break;
        }
        let excess = cut_receipts(result, request, context);
        if excess == 0 {
            break;
        }
        let Some(shorter) = shorter_page(&page_request, result, excess) else {
            break;
        };
        page_request = shorter;
        *result = produce(&page_request)?;
    }
    fit_shortest_page(result, request, context);
    Ok(())
}

/// The lists of an answer that a cursor or offset resumes. Only the code that sets that cursor may
/// shorten them; every other byte fit leaves them alone.
pub(super) fn cursor_lists(request: &BlueprintRequest) -> &'static [&'static str] {
    match request.method {
        Operation::Impact | Operation::Expand => &["nodes", "edges", "impact", "depths"],
        Operation::Search => &["candidates"],
        Operation::Traverse => &["nodes", "edges", "impacted", "path", "examples"],
        Operation::Architecture
            if request.input.get("view").and_then(Value::as_str) == Some("flows") =>
        {
            &["flows"]
        }
        _ => &[],
    }
}

/// Cut what is not paged until the answer fits with room for timing. Returns the bytes still over.
pub(super) fn cut_receipts(
    result: &mut Value,
    request: &BlueprintRequest,
    context: &RequestContext,
) -> usize {
    let budget = Limits::from(request, context).bytes;
    let ceiling = budget.saturating_sub(envelope_wrapper_bytes(request));
    let over = |result: &Value| {
        serialized_len(result)
            .saturating_add(TIMING_RECEIPT_BYTES)
            .saturating_sub(ceiling)
    };
    if over(&*result) > 0 {
        fit_to_byte_ceiling(result, budget.saturating_sub(TIMING_RECEIPT_BYTES), request);
    }
    over(&*result)
}

/// The last resort for a page that cannot get shorter: what is not paged loses its last entries too.
pub(super) fn fit_shortest_page(
    result: &mut Value,
    request: &BlueprintRequest,
    context: &RequestContext,
) {
    fit_any_result(result, request, context);
    if !cursor_lists(request).is_empty() && cut_receipts(result, request, context) > 0 {
        let budget = Limits::from(request, context).bytes;
        cut_collections(
            result,
            budget.saturating_sub(TIMING_RECEIPT_BYTES),
            request,
            1,
        );
    }
}

/// The request for a page about `excess` bytes shorter than `result`; `None` once it holds one item.
pub(super) fn shorter_page(
    request: &BlueprintRequest,
    result: &Value,
    excess: usize,
) -> Option<BlueprintRequest> {
    let knob = match request.method {
        Operation::Search => "maxCandidates",
        Operation::Traverse => "pageRows",
        Operation::Architecture => "maxFlows",
        _ => return None,
    };
    let sizes: Vec<usize> = cursor_lists(request)
        .iter()
        .filter_map(|field| result.get(field).and_then(Value::as_array))
        .flatten()
        .map(serialized_len)
        .collect();
    if sizes.len() <= 1 {
        return None;
    }
    let average = (sizes.iter().sum::<usize>() / sizes.len()).max(1);
    let keep = sizes
        .len()
        .saturating_sub(excess.div_ceil(average))
        .clamp(1, sizes.len() - 1);
    let mut shorter = request.clone();
    shorter.input[knob] = json!(keep);
    Some(shorter)
}

pub(super) fn serialized_len(value: &Value) -> usize {
    serde_json::to_vec(value)
        .map(|bytes| bytes.len())
        .unwrap_or(usize::MAX)
}

/// One page of a frontier answer. The lists the cursor has already delivered are dropped and the
/// page takes the longest prefix of the rest that fits the request's byte bound less `carried`
/// bytes, always at least one item. An answer with more to give comes
/// back `truncated: true` with a `nextCursor`; the last page has no cursor. The cursor is bound to
/// the generation, the operation and the seed, so it can never resume a different answer; an answer
/// that is not oversized is returned whole and untouched.
pub(super) fn page_envelope(
    result: &mut Value,
    request: &BlueprintRequest,
    context: &RequestContext,
    generation_id: &str,
    carried: usize,
) -> Result<(), BlueprintError> {
    if !result.is_object() {
        return Ok(());
    }
    if request.input.get("projection").and_then(Value::as_str) == Some("candidates") {
        fit_to_request_bounds(result, request, context);
        return Ok(());
    }
    let method = request.method.as_str();
    let key = page_key(result);
    let mut start = match request.input.get("cursor").and_then(Value::as_str) {
        Some(cursor) => decode_page_cursor(cursor, generation_id, method, &key)?,
        None => PAGED_FIELDS
            .iter()
            .map(|field| ((*field).to_owned(), 0usize))
            .collect(),
    };
    let mut totals = Map::new();
    let mut rest = Vec::new();
    for field in PAGED_FIELDS {
        if let Some(list) = result.get_mut(field).and_then(Value::as_array_mut) {
            totals.insert(field.into(), json!(list.len()));
            let offset = start.get(field).copied().unwrap_or(0).min(list.len());
            list.drain(..offset);
            start.insert(field.to_owned(), offset);
            rest.push((field, std::mem::take(list)));
        }
    }
    let frame = PageFrame {
        method,
        key,
        generation_id,
        paged: request.input.get("cursor").is_some(),
        start,
        totals,
        rest,
        depths: result.get_mut("depths").map(Value::take),
    };
    let budget = Limits::from(request, context).bytes;
    let ceiling = budget.saturating_sub(envelope_wrapper_bytes(request));
    let room = ceiling.saturating_sub(carried);
    // Each item is measured once; `+ 1` is its separating comma.
    let sizes: Vec<Vec<usize>> = frame
        .rest
        .iter()
        .map(|(_, items)| {
            items
                .iter()
                .map(|item| serialized_len(item).saturating_add(1))
                .collect()
        })
        .collect();
    let all: Vec<usize> = sizes.iter().map(Vec::len).collect();
    if sizes.iter().flatten().sum::<usize>() <= room {
        let whole = frame.assemble(result, &all);
        if serialized_len(&whole) <= room {
            *result = whole;
            return Ok(());
        }
    }
    // What is repeated on every page is cut only if the shortest page does not fit, and while
    // there is more to page it leaves half of the page to the paged items.
    let mut floor: Vec<usize> = all.iter().map(|&len| len.min(1)).collect();
    let mut base = result.clone();
    let shortest = serialized_len(&frame.assemble(&base, &floor));
    let repeated = shortest.saturating_sub(serialized_len(&base));
    let half = ceiling / 2;
    let goal = if floor != all && repeated < half {
        half
    } else {
        room.max(half)
    };
    if shortest > goal {
        let fixed = goal.saturating_sub(repeated) + envelope_wrapper_bytes(request);
        fit_envelope_bytes(&mut base, fixed, request);
    }
    let mut page = frame.assemble(&base, &floor);
    // Rather than refuse a page, drop the last entries of what every page repeats.
    let most = room.max(half);
    if serialized_len(&page) > most {
        let fixed = most.saturating_sub(repeated) + envelope_wrapper_bytes(request);
        cut_collections(&mut base, fixed, request, 1);
        page = frame.assemble(&base, &floor);
    }
    // One item in all still moves the cursor on.
    if serialized_len(&page) > most {
        if let Some(first) = floor.iter().position(|&count| count > 0) {
            floor[first + 1..].fill(0);
            page = frame.assemble(&base, &floor);
        }
    }
    if serialized_len(&page) > ceiling {
        // One item of each list is already too much: cut inside the items, or refuse.
        fit_envelope_bytes(&mut page, budget, request);
        let size = serialized_len(&page);
        if size > ceiling {
            return Err(BlueprintError::oversized_by("frontier page", size, ceiling));
        }
        *result = page;
        return Ok(());
    }
    // The order items join the page: always from the list that has used the fewest bytes, so the
    // lists share the page. Then the longest run of that order that fits.
    let mut counts = floor.clone();
    let mut used: Vec<usize> = sizes
        .iter()
        .zip(&floor)
        .map(|(list, &count)| list.iter().take(count).sum())
        .collect();
    let mut total: usize = used.iter().sum();
    let mut order = Vec::new();
    while total <= room {
        let Some(next) = (0..all.len())
            .filter(|&list| counts[list] < all[list])
            .min_by_key(|&list| used[list])
        else {
            break;
        };
        let size = sizes[next][counts[next]];
        used[next] += size;
        total += size;
        counts[next] += 1;
        order.push(next);
    }
    let (mut low, mut high) = (0, order.len());
    while low < high {
        let middle = low + (high - low).div_ceil(2);
        let mut take = floor.clone();
        for &list in &order[..middle] {
            take[list] += 1;
        }
        let trial = frame.assemble(&base, &take);
        if serialized_len(&trial) <= room {
            low = middle;
            page = trial;
        } else {
            high = middle - 1;
        }
    }
    *result = page;
    Ok(())
}

pub(super) fn envelope_wrapper_bytes(request: &BlueprintRequest) -> usize {
    serde_json::to_vec(&crate::api::BlueprintResponse::success(
        request.request_id.clone(),
        request.generation.clone(),
        Value::Null,
    ))
    .map(|bytes| bytes.len().saturating_sub(4))
    .unwrap_or(0)
}

/// Fit the result of any operation to the request's byte bound (#554). Operations that fit their
/// own result are untouched (already within the bound). A larger object result is cut the same way
/// a query is, and the cut is recorded: an `omissions` receipt array is created when the result
/// has none, so nothing is dropped silently.
pub fn fit_any_result(result: &mut Value, request: &BlueprintRequest, context: &RequestContext) {
    let budget = Limits::from(request, context).bytes;
    if !result.is_object() {
        return;
    }
    let size = serde_json::to_vec(&*result)
        .map(|bytes| bytes.len())
        .unwrap_or(usize::MAX);
    if size <= budget.saturating_sub(1024) {
        return;
    }
    if !result.get("omissions").is_some_and(Value::is_array) {
        result["omissions"] = Value::Array(Vec::new());
    }
    fit_envelope_bytes(result, budget, request);
}

/// Fit a response body to `budget` bytes (the whole wire envelope, as `Response::validate`
/// bounds it) the same way `fit_any_result` does, for a caller that works to a fixed ceiling
/// rather than the request's: the largest collections are halved and every cut is recorded as a
/// `byte_ceiling` omission, creating the `omissions` receipt when the body has none.
pub fn fit_to_byte_ceiling(result: &mut Value, budget: usize, request: &BlueprintRequest) {
    if !result.is_object() {
        return;
    }
    if !result.get("omissions").is_some_and(Value::is_array) {
        result["omissions"] = Value::Array(Vec::new());
    }
    fit_envelope_bytes(result, budget, request);
}

pub(super) fn fit_envelope_bytes(result: &mut Value, budget: usize, request: &BlueprintRequest) {
    cut_collections(result, budget, request, 2);
}

/// Reduce every evidence entry outside the paged lists to the file and hash it cites, so the
/// answer-time check still re-hashes that file. Returns how many entries got shorter.
pub(super) fn shorten_evidence(result: &mut Value, protected: &[&str]) -> usize {
    let Value::Object(top) = result else {
        return 0;
    };
    let mut stack: Vec<&mut Value> = top
        .iter_mut()
        .filter(|(key, _)| *key != "omissions" && !protected.contains(&key.as_str()))
        .map(|(_, value)| value)
        .collect();
    let mut shortened = 0;
    while let Some(node) = stack.pop() {
        match node {
            Value::Object(map) => {
                for (key, child) in map.iter_mut() {
                    match child {
                        Value::Array(entries) if key == "evidence" => {
                            for entry in entries.iter_mut().filter_map(Value::as_object_mut) {
                                let before = entry.len();
                                entry.retain(|name, _| name == "path" || name == "contentHash");
                                shortened += usize::from(entry.len() < before);
                            }
                        }
                        child => stack.push(child),
                    }
                }
            }
            Value::Array(list) => stack.extend(list.iter_mut()),
            _ => {}
        }
    }
    shortened
}

/// `fit_envelope_bytes` over the lists of at least `shortest` entries: 2 leaves every list one
/// entry, 1 also empties lists. Evidence is never emptied, only shortened.
pub(super) fn cut_collections(
    result: &mut Value,
    budget: usize,
    request: &BlueprintRequest,
    shortest: usize,
) {
    if request.input.get("projection").and_then(Value::as_str) == Some("candidates") {
        if let Value::Object(object) = result {
            for section in PRESENTATIONAL_SECTIONS {
                object.remove(section);
            }
            object.insert("projection".into(), Value::String("candidates".into()));
        }
    }
    // `Response::validate` bounds the whole wire envelope, not just `result`.
    // Reserve the wrapper's serialized size so a fitted body cannot push the
    // response over the cap; `null` occupies 4 bytes in the success slot.
    let wrapper = envelope_wrapper_bytes(request);
    let budget = budget.saturating_sub(wrapper);
    fn envelope_size(value: &Value) -> usize {
        serde_json::to_vec(value)
            .map(|bytes| bytes.len())
            .unwrap_or(usize::MAX)
    }
    /// Locate the largest collection (array or object) in the envelope by
    /// serialized size. The candidate list is excluded while any other
    /// collection remains shrinkable so presentational projections drain
    /// before delivered evidence.
    /// Paths are tracked as key segments: object keys routinely contain `.`
    /// (file paths, node ids), so a dotted string cannot be navigated back.
    fn largest_collection(
        value: &Value,
        include_candidates: bool,
        protected: &[&str],
        shortest: usize,
    ) -> Option<(Vec<String>, usize)> {
        let mut best: Option<(Vec<String>, usize)> = None;
        let mut stack: Vec<(Vec<String>, &Value)> = vec![(Vec::new(), value)];
        while let Some((segments, node)) = stack.pop() {
            let path = segments.join(".");
            match node {
                Value::Array(list) => {
                    if path == "omissions" || path.ends_with(".omissions") {
                        continue;
                    }
                    let is_candidates = path == "candidateSet.candidates" || path == "candidates";
                    // Delivered evidence shrinks last and only by dropping
                    // whole candidates — inner evidence arrays are never
                    // gutted, so the candidate list is measured but not
                    // descended into.
                    // Emptying lists stays out of the paged items.
                    let paged = shortest < 2 && protected.contains(&path.as_str());
                    if !is_candidates && !paged {
                        for (index, child) in list.iter().enumerate() {
                            let mut child_path = segments.clone();
                            child_path.push(index.to_string());
                            stack.push((child_path, child));
                        }
                    }
                    if is_candidates && !include_candidates {
                        continue;
                    }
                    // A lone candidate larger than the whole budget is dropped
                    // (recorded as a byte_ceiling omission) rather than
                    // failing the entire response as oversized.
                    let evidence =
                        shortest < 2 && segments.last().is_some_and(|name| name == "evidence");
                    if !protected.contains(&path.as_str())
                        && !(evidence && list.len() == 1)
                        && (list.len() >= shortest || (is_candidates && list.len() == 1))
                    {
                        let size = serde_json::to_vec(node).map(|b| b.len()).unwrap_or(0);
                        if size > best.as_ref().map_or(0, |(_, current)| *current) {
                            best = Some((segments.clone(), size));
                        }
                    }
                }
                Value::Object(map) => {
                    // Only flat presentational maps are shrink candidates;
                    // semantic objects (candidateSet, receipts, orientation)
                    // must never lose arbitrary keys.
                    if path == "depths" && map.len() > 1 && !protected.contains(&"depths") {
                        let size = serde_json::to_vec(node).map(|b| b.len()).unwrap_or(0);
                        if size > best.as_ref().map_or(0, |(_, current)| *current) {
                            best = Some((segments.clone(), size));
                        }
                    }
                    for (key, child) in map {
                        let mut child_path = segments.clone();
                        child_path.push(key.clone());
                        stack.push((child_path, child));
                    }
                }
                _ => {}
            }
        }
        best
    }
    fn collection_at<'a>(value: &'a mut Value, segments: &[String]) -> Option<&'a mut Value> {
        let mut node = value;
        for segment in segments {
            node = match node {
                Value::Array(list) => list.get_mut(segment.parse::<usize>().ok()?)?,
                other => other.get_mut(segment.as_str())?,
            };
        }
        Some(node)
    }
    loop {
        if envelope_size(result) <= budget {
            return;
        }
        let protected = cursor_lists(request);
        let Some((segments, _)) = largest_collection(result, false, protected, shortest)
            .or_else(|| largest_collection(result, true, protected, shortest))
        else {
            let shortened = if shortest < 2 {
                shorten_evidence(result, protected)
            } else {
                0
            };
            if shortened == 0 {
                return;
            }
            if let Some(omissions) = result["omissions"].as_array_mut() {
                omissions.push(
                    json!({"reason": "byte_ceiling", "field": "evidence", "count": shortened}),
                );
            }
            continue;
        };
        let path = segments.join(".");
        if path == "freshnessReceipt.staleSources.paths" {
            // The answer's label counts the changed files after this cut.
            let stale = &mut result["freshnessReceipt"]["staleSources"];
            if stale.get("pathsCount").is_none() {
                stale["pathsCount"] = json!(stale["paths"].as_array().map_or(0, Vec::len));
            }
        }
        let Some(node) = collection_at(result, &segments) else {
            return;
        };
        let omitted = match node {
            Value::Array(list) => {
                let keep = list.len() / 2;
                let omitted = list.len() - keep;
                list.truncate(keep);
                omitted
            }
            Value::Object(map) => {
                let keep = map.len() / 2;
                let keys: Vec<String> = map.keys().skip(keep).cloned().collect();
                let omitted = keys.len();
                for key in keys {
                    map.remove(&key);
                }
                omitted
            }
            _ => return,
        };
        if omitted == 0 {
            return;
        }
        if let Some(omissions) = result["omissions"].as_array_mut() {
            // Repeated halving must not grow the receipt faster than the
            // payload shrinks. Preserve total cuts per field in one entry.
            if let Some(existing) = omissions
                .iter_mut()
                .find(|entry| entry["reason"] == "byte_ceiling" && entry["field"] == path)
            {
                existing["count"] = json!(existing["count"].as_u64().unwrap_or(0) + omitted as u64);
            } else {
                omissions.push(json!({"reason": "byte_ceiling", "field": path, "count": omitted}));
            }
        }
        if path == "candidateSet.candidates" {
            let kept = result["candidateSet"]["candidates"]
                .as_array()
                .map_or(0, Vec::len);
            result["candidateSet"]["candidateCount"] = json!(kept);
            result["candidateSet"]["truncated"] = json!(true);
            if result["candidateSet"]["state"] == "complete" {
                result["candidateSet"]["state"] = json!("partial");
            }
            if result["candidateSet"]["coverage"] == "complete" {
                result["candidateSet"]["coverage"] = json!("partial");
            }
        }
        if (path == "candidateSet.candidates" || path == "candidates")
            && result["state"] == "complete"
        {
            result["state"] = json!("partial");
        }
    }
}
