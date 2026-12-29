//! Ranked search and its resume cursors.
use super::*;

/// Cursor for the next search page: a scan position in this generation's node order, bound to the
/// generation id and the normalized query so it cannot resume a different search (#554).
pub(super) fn search_cursor(generation_id: &str, query: &str, position: usize) -> String {
    let payload = json!({
        "view": "search",
        "generationId": generation_id,
        "query": query,
        "position": position,
    });
    crate::architecture_views::base64url_encode(
        serde_json::to_string(&payload)
            .unwrap_or_default()
            .as_bytes(),
    )
}

/// Cursor for the next ranked search page: an offset into the query's ranked match list, bound to
/// the generation id and the normalized query.
pub(super) fn rank_cursor(generation_id: &str, query: &str, offset: usize) -> String {
    let payload = json!({
        "view": "search",
        "generationId": generation_id,
        "query": query,
        "rank": offset,
    });
    crate::architecture_views::base64url_encode(
        serde_json::to_string(&payload)
            .unwrap_or_default()
            .as_bytes(),
    )
}

pub(super) fn decode_search_cursor(
    cursor: Option<&str>,
    generation_id: &str,
    query: &str,
    total: usize,
) -> Result<SearchResume, BlueprintError> {
    let Some(cursor) = cursor else {
        return Ok(SearchResume::Scan(0));
    };
    let invalid = || {
        BlueprintError::new(
            "cursor_invalid",
            "Search cursor is malformed or does not match this query and generation.",
        )
    };
    let bytes = crate::architecture_views::base64url_decode(cursor).ok_or_else(invalid)?;
    let value: Value = serde_json::from_slice(&bytes).map_err(|_| invalid())?;
    let ranked = value.get("rank").and_then(Value::as_u64);
    let position = match ranked {
        Some(rank) => rank,
        None => value
            .get("position")
            .and_then(Value::as_u64)
            .ok_or_else(invalid)?,
    } as usize;
    let valid = value.get("view").and_then(Value::as_str) == Some("search")
        && value.get("generationId").and_then(Value::as_str) == Some(generation_id)
        && value.get("query").and_then(Value::as_str) == Some(query)
        && position <= total;
    if !valid {
        return Err(invalid());
    }
    Ok(if ranked.is_some() {
        SearchResume::Rank(position)
    } else {
        SearchResume::Scan(position)
    })
}

pub(super) fn distinctive_name(name: &str) -> bool {
    if name.chars().count() < PPR_DISTINCTIVE_LENGTH {
        return false;
    }
    let letters = name.chars().any(char::is_alphabetic);
    let snake = name.contains('_') && letters;
    let kebab = name.contains('-') && letters;
    let camel = !name.contains('_')
        && name.chars().any(char::is_uppercase)
        && name.chars().any(char::is_lowercase);
    snake || kebab || camel
}

/// Order of `matches` by exact-name tier, then personalized PageRank score (damping 0.85, restart
/// at every match, dangling mass returned to the matches), then node id. `TimedOut` when `until`
/// passes first, so a page is never ranked from a half-finished walk. The order is a pure function
/// of the generation and the query: edges are read in stored order and ties end on the id.
pub(super) fn rank_matches(
    generation: &GraphGeneration,
    matches: &[(usize, &GraphNode)],
    terms: &[String],
    until: Instant,
) -> Ranked {
    let count = generation.nodes.len();
    let mut position: HashMap<&str, usize> = HashMap::with_capacity(count);
    let mut definitions: HashMap<&str, usize> = HashMap::new();
    for (index, node) in generation.nodes.iter().enumerate() {
        position.entry(node.id.as_str()).or_insert(index);
        if let Some(name) = node.name.as_deref() {
            *definitions.entry(name).or_insert(0) += 1;
        }
    }
    if Instant::now() >= until {
        return Ranked::TimedOut;
    }
    let mut seeds = vec![false; count];
    let mut seed_nodes = 0usize;
    for (_, node) in matches {
        if let Some(&index) = position.get(node.id.as_str()) {
            if !seeds[index] {
                seeds[index] = true;
                seed_nodes += 1;
            }
        }
    }
    let exact = |node: &GraphNode| {
        node.name
            .as_deref()
            .is_some_and(|name| terms.iter().any(|term| norm(name) == *term))
    };
    let multiplier = |index: usize| {
        let node = &generation.nodes[index];
        let Some(name) = node.name.as_deref() else {
            return 1.0;
        };
        let mut mul = 1.0;
        if exact(node) {
            mul *= PPR_MENTIONED;
        }
        if distinctive_name(name) {
            mul *= PPR_DISTINCTIVE;
        }
        if name.starts_with('_') {
            mul *= PPR_PRIVATE;
        }
        if definitions.get(name).copied().unwrap_or(0) > PPR_COMMON_DEFINITIONS {
            mul *= PPR_COMMON;
        }
        mul
    };

    let mut slot: HashMap<(usize, usize), usize> = HashMap::new();
    let mut pairs: Vec<(usize, usize, u32)> = Vec::new();
    let mut referenced = vec![false; count];
    for edge in &generation.edges {
        let Some(target) = edge.target.as_deref() else {
            continue;
        };
        let (Some(&from), Some(&to)) = (position.get(edge.source.as_str()), position.get(target))
        else {
            continue;
        };
        if from == to {
            continue;
        }
        referenced[to] = true;
        match slot.get(&(from, to)) {
            Some(&at) => pairs[at].2 += 1,
            None => {
                slot.insert((from, to), pairs.len());
                pairs.push((from, to, 1));
            }
        }
    }
    if pairs.is_empty() {
        return Ranked::NoEdges;
    }
    let mut weighted: Vec<(usize, usize, f64)> = Vec::with_capacity(pairs.len() + count / 4);
    for (from, to, refs) in pairs {
        let mut mul = multiplier(to);
        if seeds[from] {
            mul *= PPR_SEED_REFERENCER;
        }
        weighted.push((from, to, mul * f64::from(refs).sqrt()));
    }
    for (index, flag) in referenced.iter().enumerate() {
        if !flag {
            weighted.push((index, index, PPR_SELF_EDGE));
        }
    }
    if Instant::now() >= until {
        return Ranked::TimedOut;
    }

    let mut offsets = vec![0usize; count + 1];
    for (from, _, _) in &weighted {
        offsets[from + 1] += 1;
    }
    for index in 0..count {
        offsets[index + 1] += offsets[index];
    }
    let mut cursor = offsets.clone();
    let mut targets = vec![0usize; weighted.len()];
    let mut weights = vec![0f64; weighted.len()];
    let mut out_sum = vec![0f64; count];
    for (from, to, weight) in &weighted {
        let at = cursor[*from];
        cursor[*from] += 1;
        targets[at] = *to;
        weights[at] = *weight;
        out_sum[*from] += *weight;
    }

    let restart = 1.0 / seed_nodes.max(1) as f64;
    let personal: Vec<f64> = seeds
        .iter()
        .map(|&seed| if seed { restart } else { 0.0 })
        .collect();
    let mut rank = personal.clone();
    for _ in 0..PPR_ITERATIONS {
        if Instant::now() >= until {
            return Ranked::TimedOut;
        }
        let mut next = vec![0f64; count];
        let mut dangling = 0.0;
        for from in 0..count {
            if rank[from] == 0.0 {
                continue;
            }
            if out_sum[from] <= 0.0 {
                dangling += rank[from];
                continue;
            }
            let share = rank[from] / out_sum[from];
            for at in offsets[from]..offsets[from + 1] {
                next[targets[at]] += share * weights[at];
            }
        }
        let mut change = 0.0;
        for index in 0..count {
            let value = PPR_DAMPING * next[index]
                + (PPR_DAMPING * dangling + (1.0 - PPR_DAMPING)) * personal[index];
            change += (value - rank[index]).abs();
            next[index] = value;
        }
        rank = next;
        if change < PPR_TOLERANCE {
            break;
        }
    }

    let mut order: Vec<usize> = (0..matches.len()).collect();
    let score = |entry: usize| {
        position
            .get(matches[entry].1.id.as_str())
            .map_or(0.0, |&index| rank[index])
    };
    order.sort_by(|&a, &b| {
        exact(matches[b].1)
            .cmp(&exact(matches[a].1))
            .then_with(|| score(b).total_cmp(&score(a)))
            .then_with(|| matches[a].1.id.cmp(&matches[b].1.id))
    });
    Ranked::Order(order)
}

pub(super) fn search(
    generation: &GraphGeneration,
    request: &BlueprintRequest,
    context: &RequestContext,
    limits: Limits,
) -> Result<Value, BlueprintError> {
    let query = request
        .input
        .get("query")
        .or_else(|| request.input.get("task"))
        .and_then(Value::as_str)
        .unwrap_or("");
    // #617: a query is split on whitespace and a node must contain every term (AND, each term
    // matched within one of the node's searchable fields). The per-term counts say which word hit,
    // so a multi-word miss is never silent. Only names, paths and provider evidence fields are
    // indexed: comments, doc comments and string literals are not, and a zero-hit answer says so.
    //
    // #554: the scan runs in the generation's node order and resumes from `cursor`. It stops when
    // the page is full, the end of the graph is reached, or its share of the deadline is spent,
    // and it always returns what it has with a `nextCursor` while more nodes remain. It never
    // answers `deadline_exceeded` or an empty page that hides the rest of the graph.
    let normalized = norm(query);
    let terms: Vec<String> = normalized.split_whitespace().map(str::to_owned).collect();
    let total = generation.nodes.len();
    let resume_at = decode_search_cursor(
        request.input.get("cursor").and_then(Value::as_str),
        &generation.generation_id,
        &normalized,
        total,
    )?;
    let (start, rank_offset) = match resume_at {
        SearchResume::Scan(position) => (position, 0),
        SearchResume::Rank(offset) => (0, offset),
    };
    let rank_eligible = start == 0;
    let scan_until = Instant::now() + context.deadline.remaining().mul_f64(SEARCH_SCAN_SHARE);
    let page_size = limits.candidates.max(1);
    let mut term_counts = vec![0usize; terms.len()];
    let mut matches: Vec<(usize, &GraphNode)> = Vec::new();
    let mut position = start;
    let mut deadline_stop = false;
    while position < total {
        let scanned = position - start;
        if scanned > 0 && scanned % SEARCH_CLOCK_STRIDE == 0 && Instant::now() >= scan_until {
            deadline_stop = true;
            break;
        }
        let node = &generation.nodes[position];
        let fields: Vec<String> = text(node).iter().map(|v| norm(v)).collect();
        let mut all = !terms.is_empty();
        for (index, term) in terms.iter().enumerate() {
            if fields.iter().any(|v| v.contains(term.as_str())) {
                term_counts[index] += 1;
            } else {
                all = false;
            }
        }
        position += 1;
        if all {
            matches.push((position - 1, node));
            if !rank_eligible && matches.len() >= page_size {
                break;
            }
        }
    }
    let mut scanned_to = position;
    let scanned_nodes = position - start;
    let scan_complete = position >= total && !deadline_stop;

    // A scan that read the whole graph ranks its matches by personalized PageRank and pages by
    // rank offset; a scan the deadline cut short keeps node order and pages by scan position, since
    // a ranking of part of the matches would not be the order a later page resumes.
    let mut omissions: Vec<Value> = Vec::new();
    let mut ranking = "scan_order";
    let mut rank_mode = false;
    let mut ranked_items: Option<Vec<(usize, &GraphNode)>> = None;
    let mut ranked_after = 0usize;
    let mut end = total;
    if rank_eligible && (rank_offset > 0 || matches.len() > 1) {
        let outcome = if scan_complete {
            let share = if rank_offset > 0 {
                1.0
            } else {
                SEARCH_RANK_SHARE
            };
            let until = Instant::now() + context.deadline.remaining().mul_f64(share);
            rank_matches(generation, &matches, &terms, until)
        } else {
            Ranked::TimedOut
        };
        match outcome {
            Ranked::Order(order) => {
                let from = rank_offset.min(order.len());
                let items: Vec<(usize, &GraphNode)> = order[from..]
                    .iter()
                    .take(page_size)
                    .enumerate()
                    .map(|(at, &entry)| (from + at, matches[entry].1))
                    .collect();
                ranked_after = from + items.len();
                end = order.len();
                ranking = "personalized_pagerank";
                rank_mode = true;
                ranked_items = Some(items);
            }
            outcome => {
                if rank_offset > 0 {
                    return Err(BlueprintError::new(
                        "cursor_invalid",
                        "Search cursor resumes a ranked order that could not be recomputed in time; restart the search without a cursor.",
                    ));
                }
                if matches!(outcome, Ranked::TimedOut) {
                    omissions.push(json!({
                        "reason": "ranking_unavailable",
                        "detail": "the scan or the ranking did not finish inside its share of the deadline, so matches are in graph order"
                    }));
                } else {
                    ranking = "scan_order_no_edges";
                }
            }
        }
    }
    let after;
    let matches: Vec<(usize, &GraphNode)> = match ranked_items {
        Some(items) => {
            after = ranked_after;
            items
        }
        None => {
            if matches.len() > page_size {
                matches.truncate(page_size);
                scanned_to = matches[page_size - 1].0 + 1;
            }
            after = scanned_to;
            matches
        }
    };

    // Fit the page to the byte bound one whole candidate at a time, so the page keeps as many
    // matches as fit and the cursor resumes at the first one left out. A single match larger than
    // the whole bound is skipped and named in an omission, so the scan still moves past it.
    let overhead = serde_json::to_vec(&envelope(
        request,
        &generation.generation_id,
        "complete",
        Map::from_iter([
            ("query".into(), json!(query)),
            ("candidates".into(), json!([])),
            ("omissions".into(), json!([])),
        ]),
    ))
    .map_or(0, |b| b.len());
    let budget = limits.bytes.saturating_sub(overhead);
    let mut used = 0usize;
    let mut kept: Vec<Value> = Vec::new();
    let mut kept_at: Vec<usize> = Vec::new();
    let mut resume = after;
    for (match_position, node) in &matches {
        let value = node_value(node);
        let size = serde_json::to_vec(&value).map_or(usize::MAX, |b| b.len() + 1);
        if size > budget {
            omissions.push(json!({
                "reason": "candidate_byte_ceiling",
                "id": node.id,
                "bytes": size,
            }));
            continue;
        }
        if used + size > budget {
            resume = *match_position;
            break;
        }
        used += size;
        kept.push(value);
        kept_at.push(*match_position);
    }
    let has_more = resume < end;
    if deadline_stop {
        omissions.push(json!({
            "reason": "deadline_partial",
            "scannedNodes": scanned_nodes,
            "nodeCount": total,
        }));
    }
    if kept.is_empty() && !has_more && omissions.is_empty() {
        omissions.push(json!({
            "reason": "no_symbol_match",
            "scope": "symbols_and_files",
            "searchedFields": ["name", "path", "qualifiedName", "symbol", "displayName", "text"],
            "textSearch": "evidence_text_only",
            "matchMode": "all_terms",
            "termCandidateCounts": term_counts_value(&terms, &term_counts),
            "detail": "no node name, path or provider evidence field contains every term; comments, doc comments and string literals are searched only where a provider stores them as evidence text"
        }));
    }
    let partial = has_more || !omissions.is_empty();
    let next_cursor = has_more.then(|| {
        if rank_mode {
            rank_cursor(&generation.generation_id, &normalized, resume)
        } else {
            search_cursor(&generation.generation_id, &normalized, resume)
        }
    });
    let candidate_count = kept.len();
    let mut result = envelope(
        request,
        &generation.generation_id,
        if partial { "partial" } else { "complete" },
        Map::from_iter([
            ("query".into(), json!(query)),
            ("requestedQuery".into(), json!(query)),
            ("matchMode".into(), json!("all_terms")),
            ("ranking".into(), json!(ranking)),
            (
                "termCandidateCounts".into(),
                term_counts_value(&terms, &term_counts),
            ),
            (
                "scanRange".into(),
                json!({"from": start, "to": scanned_to, "nodeCount": total}),
            ),
            ("candidates".into(), Value::Array(kept)),
            ("candidateCount".into(), json!(candidate_count)),
            (
                "nextCursor".into(),
                next_cursor.map_or(Value::Null, Value::String),
            ),
            ("omissions".into(), json!(omissions)),
        ]),
    );
    let ceiling = limits.bytes.saturating_sub(envelope_wrapper_bytes(request));
    if let Some(pattern) = request
        .input
        .get("astPattern")
        .filter(|pattern| pattern.is_object())
    {
        let mut structural = crate::ast_structural_search::search_ast_structure(
            generation,
            pattern,
            request
                .input
                .get("limit")
                .or_else(|| request.input.get("maxCandidates"))
                .and_then(Value::as_u64),
        );
        // The structural answer is not paged: it is cut to half the bound first, so it can never
        // leave no room for the matches the cursor pages through.
        let share = ceiling / 2;
        if serde_json::to_vec(&structural).map_or(true, |bytes| bytes.len() > share) {
            fit_to_byte_ceiling(&mut structural, share, request);
        }
        if let Some(object) = result.as_object_mut() {
            let extra = structural
                .get("omissions")
                .and_then(Value::as_array)
                .cloned()
                .unwrap_or_default();
            if !extra.is_empty() {
                if let Some(list) = object.get_mut("omissions").and_then(Value::as_array_mut) {
                    list.extend(extra);
                }
                if object.get("state").and_then(Value::as_str) == Some("complete") {
                    object.insert("state".into(), json!("partial"));
                }
            }
            object.insert("structural".into(), structural);
        }
    }
    loop {
        let size = serde_json::to_vec(&result).map_or(0, |bytes| bytes.len());
        let Some(excess) = size.checked_sub(ceiling).filter(|excess| *excess > 0) else {
            break;
        };
        let Some(list) = result["candidates"].as_array_mut() else {
            break;
        };
        let mut freed = 0usize;
        let mut first_dropped = Value::Null;
        while freed < excess {
            let Some(dropped) = list.pop() else { break };
            freed += serde_json::to_vec(&dropped).map_or(0, |bytes| bytes.len() + 1);
            resume = kept_at.pop().unwrap_or(resume);
            first_dropped = dropped;
        }
        if freed == 0 {
            break;
        }
        let left = list.len();
        result["candidateCount"] = json!(left);
        if result["state"] == "complete" {
            result["state"] = json!("partial");
        }
        // A cursor back to the only candidate that did not fit would give the same empty page
        // again. It is named and passed instead; when the answer does not fit even without it, no
        // cursor is given, because every further page would be empty too.
        if left == 0 {
            let id = first_dropped["id"].clone();
            let bytes = serde_json::to_vec(&first_dropped).map_or(0, |bytes| bytes.len());
            if let Some(list) = result["omissions"].as_array_mut() {
                list.push(json!({
                    "reason": "candidate_byte_ceiling",
                    "id": id,
                    "bytes": bytes,
                }));
            }
            resume += 1;
        }
        result["nextCursor"] = if resume >= end {
            Value::Null
        } else if rank_mode {
            json!(rank_cursor(&generation.generation_id, &normalized, resume))
        } else {
            json!(search_cursor(
                &generation.generation_id,
                &normalized,
                resume
            ))
        };
        if left == 0 && serde_json::to_vec(&result).map_or(true, |bytes| bytes.len() > ceiling) {
            result["nextCursor"] = Value::Null;
            if let Some(list) = result["omissions"].as_array_mut() {
                list.push(json!({
                    "reason": "byte_bound_too_small",
                    "detail": "the byte bound cannot hold the response envelope and one candidate; ask again with a larger maxBytes",
                    "bytes": limits.bytes,
                }));
            }
        }
    }
    fit_envelope_bytes(&mut result, limits.bytes, request);
    Ok(result)
}

pub(super) fn term_counts_value(terms: &[String], counts: &[usize]) -> Value {
    Value::Array(
        terms
            .iter()
            .zip(counts)
            .map(|(term, count)| json!({"term": term, "candidateCount": count}))
            .collect(),
    )
}

/// Append `incomplete_generation` to an envelope's top-level and candidate-set
/// omission lists, without disturbing anything else the operation produced.
pub(super) fn note_incomplete_generation(result: &mut Value) {
    let Some(object) = result.as_object_mut() else {
        return;
    };
    let entry = omission("incomplete_generation", None);
    let already = |list: &Value| {
        list.as_array().is_some_and(|values| {
            values.iter().any(|value| {
                value.get("reason").and_then(Value::as_str) == Some("incomplete_generation")
            })
        })
    };
    match object.get_mut("omissions") {
        Some(list) if already(list) => {}
        Some(Value::Array(list)) => list.push(entry.clone()),
        _ => {
            object.insert("omissions".into(), json!([entry.clone()]));
        }
    }
    // An incomplete generation is never "complete" coverage. `candidate_set`
    // computed state/coverage before this omission existed, so downgrade them
    // here or the envelope would carry `incomplete_generation` alongside a
    // contradictory `state`/`coverage` of "complete".
    if object.get("state").and_then(Value::as_str) == Some("complete") {
        object.insert("state".into(), json!("partial"));
    }
    if let Some(set) = object
        .get_mut("candidateSet")
        .and_then(Value::as_object_mut)
    {
        match set.get_mut("omissions") {
            Some(list) if already(list) => {}
            Some(Value::Array(list)) => list.push(entry),
            _ => {
                set.insert("omissions".into(), json!([entry]));
            }
        }
        if set.get("state").and_then(Value::as_str) == Some("complete") {
            set.insert("state".into(), json!("partial"));
        }
        if set.get("coverage").and_then(Value::as_str) == Some("complete") {
            set.insert("coverage".into(), json!("partial"));
        }
        set.insert("truncated".into(), json!(true));
    }
}
