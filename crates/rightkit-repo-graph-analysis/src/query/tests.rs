use super::*;
use crate::api::{Bounds, CancellationToken, Deadline};

const GENERATION: &str = "generation";
const FIELDS: [&str; 3] = ["nodes", "edges", "impact"];

fn request(max_bytes: usize, cursor: Option<&str>) -> BlueprintRequest {
    let mut request = BlueprintRequest::new("page", Operation::Impact, "repo");
    request.input["maxBytes"] = json!(max_bytes);
    if let Some(cursor) = cursor {
        request.input["cursor"] = json!(cursor);
    }
    request
}

fn context(request: &BlueprintRequest) -> RequestContext {
    RequestContext {
        scope: request.scope().expect("scope"),
        deadline: Deadline::from_millis(20_000, request.method).expect("deadline"),
        cancellation: CancellationToken::new(),
        bounds: Bounds::default(),
    }
}

/// Three lists much longer than a page, of items of uneven size.
fn answer(count: usize) -> Value {
    let item = |kind: &str, index: usize| json!({"id": format!("{kind}-{index:05}"), "text": "x".repeat((index * 37) % 211)});
    let list = |kind: &str| (0..count).map(|i| item(kind, i)).collect::<Vec<_>>();
    let depths: Map<String, Value> = (0..count)
        .map(|i| (format!("nodes-{i:05}"), json!(1)))
        .collect();
    json!({
        "state": "complete", "requestedSeed": "seed", "root": "root", "omissions": [],
        "nodes": list("nodes"), "edges": list("edges"), "impact": list("impact"),
        "depths": depths,
    })
}

/// Follow the cursor to the end; `attached` bytes of receipts are added to every page after it
/// is cut, as the engine adds its own, under a paging bound lowered by `reserve`.
fn walk(full: &Value, max_bytes: usize, reserve: usize, attached: usize) -> Vec<Value> {
    let mut pages = Vec::new();
    let mut cursor: Option<String> = None;
    loop {
        let outer = request(max_bytes, cursor.as_deref());
        let paging = request(max_bytes - reserve, cursor.as_deref());
        let mut page = full.clone();
        deliver_page(
            &mut page,
            &paging,
            &outer,
            &context(&outer),
            GENERATION,
            |page| {
                page["receipt"] = json!("r".repeat(attached));
                Ok(())
            },
        )
        .expect("page");
        let size = serialized_len(&page) + envelope_wrapper_bytes(&outer);
        assert!(size <= max_bytes, "page of {size} bytes over {max_bytes}");
        cursor = page["nextCursor"].as_str().map(str::to_owned);
        assert_eq!(page["truncated"] == json!(true), cursor.is_some());
        pages.push(page);
        assert!(pages.len() <= 3_000, "paging does not end");
        if cursor.is_none() {
            return pages;
        }
    }
}

fn assert_whole(full: &Value, pages: &[Value]) {
    for field in FIELDS {
        let collected: Vec<&Value> = pages
            .iter()
            .flat_map(|page| page[field].as_array().expect("list"))
            .collect();
        let expected: Vec<&Value> = full[field].as_array().expect("list").iter().collect();
        assert_eq!(collected, expected, "{field}: every item once, in order");
    }
    let depths: usize = pages
        .iter()
        .map(|page| page["depths"].as_object().map_or(0, Map::len))
        .sum();
    assert_eq!(depths, full["depths"].as_object().map_or(0, Map::len));
}

#[test]
fn every_item_arrives_once_at_every_byte_bound() {
    let full = answer(400);
    for max_bytes in [2_048, 3_001, 8_192, 32_768] {
        let pages = walk(&full, max_bytes, 0, 0);
        assert!(pages.len() > 1);
        assert_whole(&full, &pages);
    }
}

#[test]
fn receipts_larger_than_their_reserve_skip_nothing() {
    let full = answer(400);
    for (reserve, attached) in [(1_024, 3_000), (0, 600), (1_024, 6_000)] {
        assert_whole(&full, &walk(&full, 8_192, reserve, attached));
    }
}

#[test]
fn pages_are_full_and_few() {
    let full = answer(400);
    let item_bytes: usize = FIELDS
        .iter()
        .flat_map(|field| full[*field].as_array().expect("list"))
        .map(|item| serialized_len(item) + 1)
        .sum::<usize>()
        + serialized_len(&full["depths"]);
    // The largest item with its depth entry, and the envelope, cursor and offsets.
    let (largest, frame) = (270, 950);
    for max_bytes in [2_048, 8_192, 32_768] {
        let pages = walk(&full, max_bytes, 0, 0);
        let bound = item_bytes.div_ceil(max_bytes - frame - largest) + 1;
        assert!(
            pages.len() <= bound,
            "{} pages of {max_bytes} bytes, bound {bound}",
            pages.len()
        );
        for page in &pages[..pages.len() - 1] {
            let size = serialized_len(page);
            assert!(
                size + TIMING_RECEIPT_BYTES + largest + 200 > max_bytes,
                "short page of {size} bytes under {max_bytes}"
            );
        }
    }
}

#[test]
fn a_small_answer_is_returned_whole_without_a_cursor() {
    let full = answer(3);
    let pages = walk(&full, 16_384, 0, 0);
    assert_eq!(pages.len(), 1);
    assert!(pages[0].get("nextCursor").is_none());
    assert_whole(&full, &pages);
}

#[test]
fn an_item_larger_than_a_page_is_refused_not_skipped() {
    let mut full = answer(20);
    full["nodes"][7]["text"] = json!("x".repeat(5_000));
    let mut cursor: Option<String> = None;
    let mut collected = 0;
    let error = loop {
        let request = request(2_048, cursor.as_deref());
        let mut page = full.clone();
        match page_envelope(&mut page, &request, &context(&request), GENERATION, 0) {
            Ok(()) => {
                collected += page["nodes"].as_array().expect("list").len();
                cursor = page["nextCursor"].as_str().map(str::to_owned);
                assert!(cursor.is_some(), "the large item was passed over");
            }
            Err(error) => break error,
        }
    };
    assert_eq!(error.code, "blueprint_oversized");
    assert_eq!(collected, 7, "every item before the large one arrived");
}

fn node(id: &str) -> GraphNode {
    GraphNode {
        id: id.into(),
        kind: "symbol".into(),
        path: Some("src/a.rs".into()),
        name: Some(id.into()),
        generation_id: GENERATION.into(),
        evidence: vec![json!({"path": "src/a.rs", "contentHash": "h"})],
    }
}

fn call(source: &str, target: &str) -> GraphEdge {
    GraphEdge {
        id: format!("{source}->{target}"),
        kind: "CALLS".into(),
        source: source.into(),
        target: Some(target.into()),
        generation_id: GENERATION.into(),
        evidence: Vec::new(),
    }
}

fn graph(ids: &[&str], edges: &[(&str, &str)]) -> GraphGeneration {
    GraphGeneration {
        schema_version: crate::graph::GRAPH_SCHEMA_VERSION,
        provider: "native-rust".into(),
        provider_version: crate::graph::PROVIDER_VERSION.into(),
        generation_id: GENERATION.into(),
        source_hash: String::new(),
        repo_root: String::new(),
        complete: true,
        nodes: ids.iter().map(|id| node(id)).collect(),
        edges: edges.iter().map(|(a, b)| call(a, b)).collect(),
        files: Vec::new(),
        truncation_reasons: Vec::new(),
        scope_skips: Default::default(),
    }
}

fn ask(generation: &GraphGeneration, method: Operation, input: Value) -> Value {
    let mut request = BlueprintRequest::new("q", method, "repo");
    for (key, value) in input.as_object().expect("input") {
        request.input[key] = value.clone();
    }
    execute_query(generation, &request, &context(&request)).expect("answer")
}

#[test]
fn a_second_slice_of_one_generation_is_searched_by_its_own_nodes() {
    let first = graph(&["alpha_ledger"], &[]);
    let second = graph(&["beta_invoice"], &[]);
    assert!(ranked_task_seeds(&first, "alpha ledger", 8).is_some());
    let hits = ranked_task_seeds(&second, "beta invoice", 8).expect("hits");
    assert_eq!(hits[0].id, "beta_invoice");
}

#[test]
fn recall_emits_its_seed_first_however_its_id_sorts() {
    let generation = graph(&["zeta", "a1", "a2"], &[("zeta", "a1"), ("zeta", "a2")]);
    let answer = ask(
        &generation,
        Operation::Recall,
        json!({"seedIds": ["zeta"], "maxCandidates": 1, "maxBytes": 16_384}),
    );
    let candidates = answer["candidateSet"]["candidates"]
        .as_array()
        .expect("candidates");
    assert_eq!(candidates.len(), 1);
    assert!(candidates[0].to_string().contains("zeta"), "{candidates:?}");
}

#[test]
fn expand_in_both_directions_lists_each_edge_once() {
    let generation = graph(&["a", "b"], &[("a", "b")]);
    let answer = ask(&generation, Operation::Expand, json!({"seed": "a"}));
    assert_eq!(answer["edges"].as_array().expect("edges").len(), 1);
}

#[test]
fn a_short_path_is_found_before_a_long_branch_spends_the_budget() {
    let generation = graph(
        &["a", "b", "c", "d", "e", "f"],
        &[("a", "b"), ("a", "c"), ("b", "d"), ("c", "e"), ("e", "f")],
    );
    let answer = ask(
        &generation,
        Operation::Path,
        json!({"from": "a", "to": "d", "maxEdges": 3}),
    );
    assert_eq!(answer["found"], json!(true));
    let ceilings = answer["omissions"]
        .as_array()
        .expect("omissions")
        .iter()
        .filter(|item| item["reason"] == "edge_ceiling")
        .count();
    assert_eq!(ceilings, 1);
}

#[test]
fn a_short_path_is_found_when_the_budget_ends_before_its_middle_node() {
    let generation = graph(
        &["a", "b", "c", "d", "e"],
        &[("a", "b"), ("a", "c"), ("b", "e"), ("c", "d")],
    );
    let answer = ask(
        &generation,
        Operation::Path,
        json!({"from": "a", "to": "d", "maxEdges": 3}),
    );
    assert_eq!(answer["found"], json!(true));
    assert_eq!(answer["edges"].as_array().expect("edges").len(), 2);
}

#[test]
fn a_path_without_both_ends_is_refused() {
    let generation = graph(&["a"], &[]);
    let request = BlueprintRequest::new("q", Operation::Path, "repo");
    let error = execute_query(&generation, &request, &context(&request)).expect_err("refused");
    assert_eq!(error.code, "invalid_request");
}

#[test]
fn an_unchanged_symbol_is_re_anchored_by_its_portable_id() {
    let mut generation = graph(&["renamed"], &[]);
    generation.nodes[0].evidence = vec![json!({"portableId": "bp:symbol:1"})];
    let answer = ask(
        &generation,
        Operation::Resolve,
        json!({"target": "gone", "previousEvidence": {"portableId": "bp:symbol:1"}}),
    );
    assert_eq!(answer["state"], json!("resolved"), "{answer}");
}
