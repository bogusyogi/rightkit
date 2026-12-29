use rightkit_repo_graph::{
    native_blueprint_operation, BlueprintRequest, BlueprintResponse, CancellationToken,
    OneShotExecutor, Operation,
};
use serde_json::{json, Value};
use std::path::PathBuf;

pub(crate) fn dispatch_native(
    request: BlueprintRequest,
    cancellation: CancellationToken,
) -> BlueprintResponse {
    crate::paths::install_blueprint_state_root();
    OneShotExecutor::new(native_blueprint_operation()).dispatch(request, cancellation)
}

pub(crate) fn query_value(args: &[String]) -> Result<Value, String> {
    crate::paths::install_blueprint_state_root();
    if let Some(result) = run_legacy_alias(args)? {
        return fit_legacy_response(args, result);
    }
    let (method, root, input, cancel_before_dispatch, deadline_ms) =
        cli_request_with_deadline(args)?;
    let request_id = format!(
        "blueprint-cli-{}-{}",
        std::process::id(),
        crate::time::now_millis()
    );
    let mut request = BlueprintRequest::new(request_id, method, root.to_string_lossy());
    request.deadline_ms = deadline_ms;
    request.input = input;
    let cancellation = CancellationToken::new();
    if cancel_before_dispatch {
        cancellation.cancel();
    }
    let response = dispatch_native(request, cancellation);
    if response.ok {
        return Ok(response.result.unwrap_or(Value::Null));
    }
    let error = response
        .error
        .map(blueprint_failure)
        .unwrap_or_else(|| "native Blueprint request failed".into());
    Err(error)
}

struct ResponseBudget(usize);

impl std::io::Write for ResponseBudget {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        let n = bytes.len().min(self.0);
        self.0 -= n;
        Ok(n)
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

fn blueprint_failure(mut error: rightkit_repo_graph::BlueprintError) -> String {
    let budget = ResponseBudget(rightkit_repo_graph::model::MAX_RESPONSE_BYTES / 3);
    if serde_json::to_writer(budget, &error).is_err() {
        let mut summary = json!({"omissions": [{"reason": "byte_ceiling"}]});
        if let Some(details) = error.details.take() {
            for field in ["batchesDone", "batchesTotal", "progressSaved"] {
                if let Some(n) = details[field].as_u64() {
                    summary[field] = Value::from(n);
                }
            }
            if let Some(saved) = details["preservedGeneration"].as_bool() {
                summary["preservedGeneration"] = Value::Bool(saved);
            }
            if let Some(phase) = details["phase"].as_str().filter(|s| s.len() <= 128) {
                summary["phase"] = Value::from(phase);
            }
        }
        error.details = Some(Box::new(summary));
        error.remediation = None;
        if error.code.len() > 128 {
            error.code = "blueprint_error".into();
        }
        if error.message.len() > 4096 {
            error.message = "Error text omitted because it exceeds the response limit".into();
        }
    }
    let mut message = format!("{}: {}", error.code, error.message);
    if error.details.is_some() {
        message.push('\n');
        message.push_str(&json!({"error": error}).to_string());
    }
    message
}

fn fit_legacy_response(args: &[String], mut result: Value) -> Result<Value, String> {
    let snapshot = matches!(args, [verb, action, ..] if verb == "snapshot" && action == "create");
    let limit = if snapshot {
        rightkit_repo_graph::model::MAX_RESPONSE_BYTES
    } else {
        8 * 1024 * 1024
    };
    let fits = |value: &Value| serde_json::to_writer(ResponseBudget(limit), value).is_ok();
    if fits(&result) {
        return Ok(result);
    }
    if snapshot {
        if let Some(fields) = result.as_object_mut() {
            let mut omissions = Vec::new();
            for field in ["semanticGraph", "leaves", "sourceObservation"] {
                if fields.remove(field).is_some() {
                    omissions.push(json!({"field": field, "reason": "byte_ceiling"}));
                }
            }
            fields.insert("omissions".into(), Value::Array(omissions));
        }
        if fits(&result) {
            return Ok(result);
        }
    }
    Err(format!(
        "blueprint_response_too_large: exceeds {limit} bytes"
    ))
}

fn run_legacy_alias(args: &[String]) -> Result<Option<Value>, String> {
    let Some(verb) = args.first().map(String::as_str) else {
        return Ok(None);
    };
    let root = args
        .windows(2)
        .find(|pair| pair[0] == "--repo-root")
        .map(|pair| pair[1].clone())
        .unwrap_or_else(|| {
            std::env::current_dir()
                .map(|p| p.to_string_lossy().into_owned())
                .unwrap_or_else(|_| ".".into())
        });
    match verb {
        "doctor" => {
            let full = args.iter().any(|v| v == "--full");
            Ok(Some(rightkit_repo_graph::cli::doctor(root, full)))
        }
        "languages" => Ok(Some(rightkit_repo_graph::cli::languages())),
        "docs" => {
            let limit = args
                .windows(2)
                .find(|pair| pair[0] == "--limit")
                .and_then(|pair| pair[1].parse().ok());
            let deadline_ms =
                explicit_deadline_ms(args)?.unwrap_or(rightkit_repo_graph::model::MAX_DEADLINE_MS);
            rightkit_repo_graph::cli::docs(root, limit, Some(deadline_ms))
                .map(Some)
                .map_err(|e| e.to_string())
        }
        "rules" => {
            let words = positional_words(args, &["name"]);
            let subcommand = words.first().map(String::as_str);
            let name = option_text(args, "name").or_else(|| words.get(1).cloned());
            let answer = if subcommand == Some("baseline") {
                rightkit_repo_graph::cli::rules_baseline(root, name.as_deref())
            } else {
                rightkit_repo_graph::cli::rules(root, subcommand)
            };
            answer.map(Some).map_err(|e| e.to_string())
        }
        "grant_issue" => run_grant_issue(args, root).map(Some),
        "grant_check" => run_grant_check(args, root).map(Some),
        "hygiene_status" => Ok(Some(rightkit_repo_graph::cli::hygiene_status(root))),
        "hygiene_refresh" => run_hygiene_refresh(args, root).map(Some),
        "graph_manifest" => rightkit_repo_graph::cli::graph_manifest(root)
            .map(Some)
            .map_err(|e| e.to_string()),
        "graph_schema" => Ok(Some(rightkit_repo_graph::cli::graph_schema())),
        "graph_audit" | "graph_audit_projection" => {
            rightkit_repo_graph::cli::graph_audit_projection(
                root,
                option_text(args, "generation").as_deref(),
            )
            .map(Some)
            .map_err(|e| e.to_string())
        }
        "graph_mermaid" => run_graph_mermaid(args, root).map(Some),
        "candidates" => run_candidates(args, root).map(Some),
        "grep" => run_grep(args, &root).map(Some),
        "read" => run_read(args, &root).map(Some),
        "outline" => run_outline(args, &root).map(Some),
        "explore" => run_explore(args, &root).map(Some),
        "snapshot" if args.get(1).map(String::as_str) == Some("create") => {
            let name = args
                .get(2)
                .filter(|v| !v.starts_with('-'))
                .ok_or("snapshot create requires a name")?;
            rightkit_repo_graph::cli::snapshot_create(root, name.clone())
                .map(Some)
                .map_err(|e| e.to_string())
        }
        "federate" => run_federate(args, &root).map(Some),
        "generate-docs" => {
            let options = rightkit_repo_graph::lib_generated_docs::GenerateDocsOptions {
                no_readme_link: args.iter().any(|v| v == "--no-readme-link"),
                dry_run: !args.iter().any(|v| v == "--write"),
            };
            rightkit_repo_graph::lib_generated_docs::generate_docs(
                std::path::Path::new(&root),
                options,
            )
            .map(|docs| Some(generated_docs_json(&docs)))
            .map_err(|error| format!("blueprint_docs_failed: {error}"))
        }
        _ => Ok(None),
    }
}

const COMMON_VALUE_OPTIONS: [&str; 2] = ["repo-root", "deadline-ms"];

fn option_text(args: &[String], name: &str) -> Option<String> {
    let flag = format!("--{name}");
    let inline = format!("--{name}=");
    args.iter().enumerate().find_map(|(index, word)| {
        if *word == flag {
            return args.get(index + 1).cloned();
        }
        word.strip_prefix(inline.as_str()).map(str::to_owned)
    })
}

fn comma_list(args: &[String], name: &str) -> Vec<String> {
    let flag = format!("--{name}");
    let inline = format!("--{name}=");
    let mut values = Vec::new();
    for (index, word) in args.iter().enumerate() {
        let raw = if *word == flag {
            args.get(index + 1).map(String::as_str)
        } else {
            word.strip_prefix(inline.as_str())
        };
        if let Some(raw) = raw {
            values.extend(
                raw.split(',')
                    .filter(|part| !part.is_empty())
                    .map(str::to_owned),
            );
        }
    }
    values
}

fn flag_present(args: &[String], name: &str) -> bool {
    let flag = format!("--{name}");
    args.contains(&flag)
}

fn positional_words(args: &[String], value_options: &[&str]) -> Vec<String> {
    let mut words = Vec::new();
    let mut index = 1;
    while index < args.len() {
        let word = args[index].as_str();
        if let Some(option) = word.strip_prefix("--") {
            let takes_value = !option.contains('=')
                && (COMMON_VALUE_OPTIONS.contains(&option) || value_options.contains(&option));
            index += if takes_value { 2 } else { 1 };
            continue;
        }
        words.push(word.to_owned());
        index += 1;
    }
    words
}

fn required_text(args: &[String], name: &str, usage: &str) -> Result<String, String> {
    option_text(args, name)
        .filter(|value| !value.is_empty())
        .ok_or_else(|| format!("{usage} requires --{name}"))
}

fn optional_count(args: &[String], name: &str) -> Result<Option<usize>, String> {
    option_text(args, name)
        .map(|value| {
            value
                .parse::<usize>()
                .map_err(|_| format!("--{name} requires an unsigned integer"))
        })
        .transpose()
}

fn read_json_file(option: &str, path: &str) -> Result<Value, String> {
    let text = std::fs::read_to_string(path)
        .map_err(|error| format!("--{option} cannot read {path}: {error}"))?;
    serde_json::from_str(&text).map_err(|error| format!("--{option} is not JSON: {error}"))
}

fn run_grant_issue(args: &[String], root: String) -> Result<Value, String> {
    let task = required_text(args, "task", "grant issue")?;
    let mut paths = comma_list(args, "paths");
    paths.extend(positional_words(args, &["task", "paths", "ttl-minutes"]));
    if paths.is_empty() {
        return Err("grant issue requires --paths <glob...>".into());
    }
    let ttl_minutes = optional_count(args, "ttl-minutes")?.map(|minutes| minutes as u64);
    rightkit_repo_graph::cli::grant_issue(root, &task, &paths, ttl_minutes)
        .map_err(|error| error.to_string())
}

fn run_grant_check(args: &[String], root: String) -> Result<Value, String> {
    let task = required_text(args, "task", "grant check")?;
    let path = option_text(args, "path")
        .or_else(|| positional_words(args, &["task", "path"]).into_iter().next())
        .filter(|value| !value.is_empty())
        .ok_or("grant check requires --path")?;
    rightkit_repo_graph::cli::grant_check(root, &task, &path).map_err(|error| error.to_string())
}

fn run_hygiene_refresh(args: &[String], root: String) -> Result<Value, String> {
    let facts = match option_text(args, "facts-file") {
        Some(path) => Some(read_json_file("facts-file", &path)?),
        None => None,
    };
    let only = comma_list(args, "only");
    rightkit_repo_graph::cli::hygiene_refresh(
        root,
        facts,
        (!only.is_empty()).then_some(only.as_slice()),
        flag_present(args, "offline"),
    )
    .map_err(|error| error.to_string())
}

fn run_graph_mermaid(args: &[String], root: String) -> Result<Value, String> {
    let words = positional_words(
        args,
        &[
            "view",
            "node",
            "seed",
            "target",
            "direction",
            "depth",
            "from",
            "to",
            "max-depth",
            "budget",
            "max-nodes",
            "max-edges",
            "limit",
        ],
    );
    let view = option_text(args, "view")
        .or_else(|| words.first().cloned())
        .unwrap_or_else(|| "architecture".into());
    let mut options = rightkit_repo_graph::traverse_store::TraverseOptions::default();
    if let Some(node) = ["node", "seed", "target"]
        .iter()
        .find_map(|name| option_text(args, name))
        .or_else(|| words.get(1).cloned())
    {
        options.node_id = node;
    }
    if let Some(direction) = option_text(args, "direction") {
        options.direction = direction;
    }
    if let Some(from) = option_text(args, "from") {
        options.from = from;
    }
    if let Some(to) = option_text(args, "to") {
        options.to = to;
    }
    if let Some(value) = optional_count(args, "depth")? {
        options.depth = value;
    }
    if let Some(value) = optional_count(args, "max-depth")? {
        options.max_depth = value;
    }
    if let Some(value) = optional_count(args, "budget")? {
        options.budget = value;
    }
    if let Some(value) = optional_count(args, "max-nodes")? {
        options.max_nodes = value;
    }
    if let Some(value) = optional_count(args, "max-edges")? {
        options.max_edges = value;
    }
    let limit = optional_count(args, "limit")?.unwrap_or(60);
    let text = rightkit_repo_graph::cli::graph_mermaid(root, &view, &options, limit)
        .map_err(|error| error.to_string())?;
    Ok(json!({"schemaVersion": 1, "kind": "mermaid", "view": view, "text": text}))
}

fn run_grep(args: &[String], root: &str) -> Result<Value, String> {
    let mut forwarded = Vec::new();
    let mut index = 1;
    while index < args.len() {
        let word = args[index].as_str();
        if COMMON_VALUE_OPTIONS.contains(&word.trim_start_matches("--")) && word.starts_with("--") {
            index += 2;
            continue;
        }
        if word.starts_with("--repo-root=") || word.starts_with("--deadline-ms=") {
            index += 1;
            continue;
        }
        forwarded.push(word.to_owned());
        index += 1;
    }
    rightkit_repo_graph::text_verbs::grep(root, &forwarded).map_err(|error| error.to_string())
}

fn run_read(args: &[String], root: &str) -> Result<Value, String> {
    let words = positional_words(args, &[]);
    let spec = words
        .first()
        .ok_or("read requires <file>, <file>:A-B or <file>#Symbol")?;
    rightkit_repo_graph::text_verbs::read(root, spec).map_err(|error| error.to_string())
}

fn run_outline(args: &[String], root: &str) -> Result<Value, String> {
    let words = positional_words(args, &[]);
    let file = words.first().ok_or("outline requires <file>")?;
    rightkit_repo_graph::text_verbs::outline(root, file).map_err(|error| error.to_string())
}

fn run_explore(args: &[String], root: &str) -> Result<Value, String> {
    let words = positional_words(args, &["budget"]);
    let question = words.join(" ");
    if question.is_empty() {
        return Err("explore requires a question: explore \"<question>\"".into());
    }
    let budget = optional_count(args, "budget")?;
    let deadline_ms =
        explicit_deadline_ms(args)?.unwrap_or(rightkit_repo_graph::model::DEFAULT_DEADLINE_MS);
    rightkit_repo_graph::text_verbs::explore(root, &question, budget, Some(deadline_ms))
        .map_err(|error| error.to_string())
}

fn run_candidates(args: &[String], root: String) -> Result<Value, String> {
    let words = positional_words(args, &["task", "query", "anchors", "limit"]);
    let task = option_text(args, "task")
        .or_else(|| option_text(args, "query"))
        .or_else(|| (!words.is_empty()).then(|| words.join(" ")))
        .filter(|value| !value.is_empty())
        .ok_or("candidates requires a task: candidates <text> or --task <text>")?;
    let anchors = comma_list(args, "anchors");
    let limit = optional_count(args, "limit")?;
    let deadline_ms =
        explicit_deadline_ms(args)?.unwrap_or(rightkit_repo_graph::model::DEFAULT_DEADLINE_MS);
    rightkit_repo_graph::cli::candidates(root, &task, &anchors, limit, Some(deadline_ms))
        .map_err(|error| error.to_string())
}

const TRAVERSE_KINDS: [&str; 5] = ["neighbors", "impact", "path", "architecture", "mermaid"];

fn ast_pattern_field(option: &str) -> Option<&'static str> {
    match option {
        "kind" => Some("kind"),
        "label" => Some("label"),
        "name" => Some("name"),
        "exact-name" => Some("exactName"),
        "path-prefix" => Some("pathPrefix"),
        "declaring-type" => Some("declaringType"),
        "relation" => Some("relation"),
        "limit" => Some("limit"),
        _ => None,
    }
}

fn traverse_positionals(input: &mut Value, words: &[String]) {
    let mut rest = words;
    if let Some(first) = words.first() {
        if TRAVERSE_KINDS.contains(&first.as_str()) {
            input["kind"] = Value::String(first.clone());
            rest = &words[1..];
        }
    }
    let kind = input["kind"].as_str().unwrap_or("neighbors").to_owned();
    match kind.as_str() {
        "path" => {
            if let Some(from) = rest.first() {
                input["from"] = Value::String(from.clone());
            }
            if let Some(to) = rest.get(1) {
                input["to"] = Value::String(to.clone());
            }
        }
        "mermaid" => {
            if let Some(view) = rest.first() {
                input["view"] = Value::String(view.clone());
            }
        }
        "architecture" => {}
        _ => {
            if let Some(node) = rest.first() {
                input["nodeId"] = Value::String(node.clone());
            }
        }
    }
}

const FEDERATE_OPERATIONS: [&str; 4] = ["search", "recall", "impact", "architecture"];

const FEDERATE_MAX_REPOSITORIES: usize = 16;

fn run_federate(args: &[String], cwd_root: &str) -> Result<Value, String> {
    let mut explicit: Vec<(String, String)> = Vec::new();
    let mut deadline_ms = None;
    let mut words: Vec<&str> = Vec::new();
    let mut index = 1;
    while index < args.len() {
        let word = args[index].as_str();
        if word == "--repo-root" {
            index += 2;
            continue;
        }
        if word == "--json" {
            index += 1;
            continue;
        }
        if word == "--repo" {
            index += 1;
            let value = args.get(index).ok_or("--repo requires <id>=<root>")?;
            explicit.push(parse_federate_repo(value)?);
        } else if let Some(value) = word.strip_prefix("--repo=") {
            explicit.push(parse_federate_repo(value)?);
        } else if word == "--deadline-ms" {
            index += 1;
            let value = args.get(index).ok_or("--deadline-ms requires a value")?;
            deadline_ms = Some(parse_cli_u64("deadline-ms", value)?);
        } else if word.starts_with("--") {
            return Err(format!("unsupported native Blueprint option: {word}"));
        } else {
            words.push(word);
        }
        index += 1;
    }
    let (operation, query_words) = match words.first() {
        Some(first) if FEDERATE_OPERATIONS.contains(first) => (*first, &words[1..]),
        _ => ("recall", &words[..]),
    };
    if query_words.is_empty() {
        return Err("federate requires a query".into());
    }
    let text = query_words.join(" ");
    let query = match operation {
        "search" => json!({"query": text, "task": text}),
        "impact" => json!({"seed": text, "target": text}),
        _ => json!({"task": text}),
    };
    let named = !explicit.is_empty();
    let candidates: Vec<(String, String)> = if !named {
        let mut used = std::collections::BTreeSet::new();
        crate::graph_health::enrolled_roots()?
            .into_iter()
            .map(|root| (federate_repo_id(&root, &mut used), root))
            .collect()
    } else {
        explicit
    };
    let started = std::time::Instant::now();
    let budget_ms = deadline_ms.unwrap_or(rightkit_repo_graph::model::MAX_DEADLINE_MS);
    let mut targets: Vec<(String, String)> = Vec::new();
    let mut skipped = Vec::new();
    for (repo_id, root) in candidates {
        if matches!(std::fs::metadata(&root), Err(error) if error.kind() == std::io::ErrorKind::NotFound)
        {
            skipped.push(skipped_repository(&(repo_id, root), "missing"));
        } else {
            targets.push((repo_id, root));
        }
    }
    let mut omitted = Vec::new();
    if targets.len() > FEDERATE_MAX_REPOSITORIES {
        if named {
            return Err(format!(
                "federate requires {FEDERATE_MAX_REPOSITORIES} or fewer repositories and {} are named; drop some --repo <id>=<root>",
                targets.len()
            ));
        }
        omitted = targets
            .split_off(FEDERATE_MAX_REPOSITORIES)
            .into_iter()
            .map(|target| skipped_repository(&target, "over_limit"))
            .collect();
    }
    let next = std::sync::atomic::AtomicUsize::new(0);
    let checks: std::sync::Mutex<Vec<(usize, Result<(), String>)>> =
        std::sync::Mutex::new(Vec::new());
    std::thread::scope(|scope| {
        for _ in 0..FEDERATE_PARALLEL_QUERIES.min(targets.len()) {
            scope.spawn(|| loop {
                let index = next.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                let Some((repo_id, root)) = targets.get(index) else {
                    break;
                };
                let outcome =
                    federate_preflight((repo_id.as_str(), root.as_str()), (budget_ms, started));
                if let Ok(mut done) = checks.lock() {
                    done.push((index, outcome));
                }
            });
        }
    });
    let mut done = checks
        .into_inner()
        .map_err(|_| "federate worker failed".to_owned())?;
    done.sort_by_key(|(index, _)| *index);
    let mut survivors: Vec<(String, String)> = Vec::new();
    for (index, outcome) in done {
        match outcome {
            Ok(()) => survivors.push(targets[index].clone()),
            Err(reason) => skipped.push(skipped_repository(&targets[index], &reason)),
        }
    }
    let remaining_ms =
        budget_ms.saturating_sub(u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX));
    let mut result = empty_federated();
    if !survivors.is_empty() {
        if remaining_ms < FEDERATE_MIN_QUERY_MS {
            for target in &survivors {
                skipped.push(skipped_repository(
                    target,
                    "deadline_exceeded: no time left after the freshness checks",
                ));
            }
        } else {
            let repositories = Value::Array(
                survivors
                    .iter()
                    .map(|(repo_id, root)| json!({"repoId": repo_id, "repoRoot": root}))
                    .collect(),
            );
            match rightkit_repo_graph::cli::federate(
                cwd_root.to_owned(),
                repositories,
                operation,
                query,
                None,
                Some(remaining_ms.min(rightkit_repo_graph::model::MAX_DEADLINE_MS)),
            ) {
                Ok(value) => result = value,
                Err(error) => {
                    for target in &survivors {
                        skipped.push(skipped_repository(
                            target,
                            &format!("query_failed: {error}"),
                        ));
                    }
                }
            }
        }
    }
    skipped.extend(engine_skips(&result));
    if let Value::Object(fields) = &mut result {
        fields.insert("skipped".into(), Value::Array(skipped));
        fields.insert("omittedRoots".into(), Value::Array(omitted));
    }
    Ok(result)
}

fn empty_federated() -> Value {
    json!({
        "schemaVersion": 1,
        "kind": "federated",
        "groupName": Value::Null,
        "repos": [],
        "plannerAuthority": "external",
        "selection": "unranked_repository_slices",
        "slices": [],
        "results": [],
        "contractBridges": [],
        "traces": [],
        "omissions": [],
    })
}

fn engine_skips(result: &Value) -> Vec<Value> {
    let Some(slices) = result.get("slices").and_then(Value::as_array) else {
        return Vec::new();
    };
    slices
        .iter()
        .filter_map(|slice| {
            let omissions = slice.get("omissions")?.as_array()?;
            let reason = omissions.iter().find_map(|omission| {
                match omission.get("reason").and_then(Value::as_str)? {
                    "repository_skipped_deadline" => {
                        Some("deadline_exceeded: not reached before the deadline".to_owned())
                    }
                    "repository_query_failed" => Some(format!(
                        "query_failed: {}",
                        omission
                            .get("message")
                            .and_then(Value::as_str)
                            .unwrap_or("native Blueprint request failed")
                    )),
                    _ => None,
                }
            })?;
            Some(json!({
                "repoId": slice.get("repoId").cloned().unwrap_or(Value::Null),
                "root": slice.get("repoRoot").cloned().unwrap_or(Value::Null),
                "reason": reason,
            }))
        })
        .collect()
}

const FEDERATE_PARALLEL_QUERIES: usize = 4;

const FEDERATE_STATUS_DEADLINE_MS: u64 = 5_000;

const FEDERATE_MIN_QUERY_MS: u64 = 1_000;

fn skipped_repository(target: &(String, String), reason: &str) -> Value {
    json!({"repoId": target.0, "root": target.1, "reason": reason})
}

fn federate_preflight(
    (repo_id, root): (&str, &str),
    (budget_ms, started): (u64, std::time::Instant),
) -> Result<(), String> {
    let remaining = || {
        budget_ms.saturating_sub(u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX))
    };
    if remaining() < FEDERATE_MIN_QUERY_MS {
        return Err("deadline_exceeded: not reached before the deadline".into());
    }
    let status_ms = remaining().min(FEDERATE_STATUS_DEADLINE_MS);
    match repository_graph_state(repo_id, root, status_ms).as_deref() {
        Some("missing") => Err("not_built".into()),
        Some("stale") => Err("stale".into()),
        Some("corrupt") => Err("graph_unreadable".into()),
        _ => Ok(()),
    }
}

fn repository_graph_state(repo_id: &str, root: &str, deadline_ms: u64) -> Option<String> {
    if !rightkit_repo_graph::graph_dir::graph_db_path(std::path::Path::new(root)).exists() {
        return Some("missing".into());
    }
    let mut request = BlueprintRequest::new(
        format!("federate-status-{}-{repo_id}", std::process::id()),
        Operation::Status,
        root,
    );
    request.deadline_ms = deadline_ms;
    request.input = json!({"repoRoot": root});
    dispatch_native(request, CancellationToken::new())
        .result
        .as_ref()
        .and_then(|result| result.get("state"))
        .and_then(Value::as_str)
        .map(str::to_owned)
}

fn parse_federate_repo(value: &str) -> Result<(String, String), String> {
    match value.split_once('=') {
        Some((id, root)) if !id.is_empty() && !root.is_empty() => {
            Ok((id.to_owned(), root.to_owned()))
        }
        _ => Err(format!("--repo requires <id>=<root>, got {value}")),
    }
}

fn federate_repo_id(root: &str, used: &mut std::collections::BTreeSet<String>) -> String {
    let base = std::path::Path::new(root)
        .file_name()
        .and_then(|name| name.to_str())
        .filter(|name| !name.is_empty())
        .unwrap_or("repository")
        .to_owned();
    let mut id = base.clone();
    let mut suffix = 2;
    while !used.insert(id.clone()) {
        id = format!("{base}-{suffix}");
        suffix += 1;
    }
    id
}

fn generated_docs_json(
    docs: &rightkit_repo_graph::lib_generated_docs::GenerateDocsResult,
) -> Value {
    use rightkit_repo_graph::lib_generated_docs::{DocAction, ReadmePointerMode};
    let plan: Vec<Value> = docs
        .plan
        .iter()
        .map(|file| {
            let action = match file.action {
                DocAction::Created => "created",
                DocAction::Changed => "changed",
                DocAction::Unchanged => "unchanged",
                DocAction::Removed => "removed",
            };
            json!({"path": file.path, "action": action})
        })
        .collect();
    json!({
        "mode": docs.mode,
        "plan": plan,
        "conflicts": docs.conflicts,
        "wrote": docs.wrote,
        "fallback": docs.fallback,
        "readme": docs.readme.as_ref().map(|mode| json!({"mode": match mode {
            ReadmePointerMode::Absent => "absent",
            ReadmePointerMode::Created => "created",
            ReadmePointerMode::Updated => "updated",
        }})),
        "retired": docs.retired,
    })
}

fn cli_request_with_deadline(
    args: &[String],
) -> Result<(Operation, PathBuf, Value, bool, u64), String> {
    let Some(verb) = args.first() else {
        return Err("native Blueprint operation is required".into());
    };
    let method = Operation::parse(verb)
        .ok_or_else(|| format!("unsupported native Blueprint operation: {verb}"))?;
    let mut root =
        std::env::current_dir().map_err(|error| format!("resolve repository root: {error}"))?;
    let mut input = json!({"repoRoot": root.to_string_lossy()});
    let mut positional = Vec::new();
    let mut ast_pattern = serde_json::Map::new();
    let mut cancel_before_dispatch = false;
    let mut deadline_ms: Option<u64> = None;
    let mut index = 1;
    while index < args.len() {
        let key = &args[index];
        if key == "--repo-root" {
            index += 1;
            root = PathBuf::from(args.get(index).ok_or("--repo-root requires a path")?);
        } else if key == "--deadline-ms" {
            index += 1;
            let value = args.get(index).ok_or("--deadline-ms requires a value")?;
            deadline_ms = Some(parse_cli_u64("deadline-ms", value)?);
        } else if key == "--cancel-before-dispatch" {
            cancel_before_dispatch = true;
        } else if key == "--allow-stale" {
            input["allowStale"] = Value::Bool(true);
        } else if key == "--require-fresh" {
            input["allowStale"] = Value::Bool(false);
        } else if key == "--no-write" {
            input["write"] = Value::Bool(false);
        } else if key == "--complete-pending" {
            input["completePending"] = Value::Bool(true);
        } else if key == "--include-overlay" {
            input["includeOverlay"] = Value::Bool(true);
        } else if key == "--allow-degraded" {
            input["allowDegraded"] = Value::Bool(true);
        } else if key == "--no-live" {
            input["live"] = Value::Bool(false);
        } else if key == "--dry-run" {
            input["dryRun"] = Value::Bool(true);
        } else if key == "--json" {
        } else if key == "--offline" {
            input["offline"] = Value::Bool(true);
        } else if key == "--update-checks-disabled" {
            input["updateChecksDisabled"] = Value::Bool(true);
        } else if let Some(field) = key.strip_prefix("--") {
            index += 1;
            let value = args
                .get(index)
                .ok_or_else(|| format!("{key} requires a value"))?;
            match field {
                "query" => {
                    input["query"] = Value::String(value.clone());
                    input["task"] = Value::String(value.clone());
                }
                "task" => input["task"] = Value::String(value.clone()),
                "generation" | "baseline-generation" => {
                    input[if field == "generation" {
                        "generation"
                    } else {
                        "baselineGeneration"
                    }] = Value::String(value.clone());
                }
                "snapshot" => input["snapshot"] = Value::String(value.clone()),
                "since-generation" => input["sinceGeneration"] = Value::String(value.clone()),
                "treeish" => input["treeish"] = serde_json::json!({"base": value}),
                "head" => {
                    if !input.get("treeish").is_some_and(Value::is_object) {
                        input["treeish"] = serde_json::json!({});
                    }
                    input["treeish"]["head"] = Value::String(value.clone());
                }
                "name" | "fingerprint" => input[field] = Value::String(value.clone()),
                "fingerprints" => {
                    input["fingerprints"] = Value::Array(
                        value
                            .split(',')
                            .filter(|v| !v.is_empty())
                            .map(|v| Value::String(v.to_owned()))
                            .collect(),
                    )
                }
                "paths" => {
                    input["paths"] = Value::Array(
                        value
                            .split(',')
                            .filter(|v| !v.is_empty())
                            .map(|v| Value::String(v.to_owned()))
                            .collect(),
                    )
                }
                "event-kind" => input["eventKind"] = Value::String(value.clone()),
                "format" => input["format"] = Value::String(value.clone()),
                "source-clock" => input["sourceClock"] = Value::from(parse_cli_u64(field, value)?),
                "node" => input["nodeId"] = Value::String(value.clone()),
                "seed" | "target" | "from" | "to" | "direction" => {
                    input[field] = Value::String(value.clone());
                }
                "limit" => {
                    let value = parse_cli_u64(field, value)?;
                    input["maxCandidates"] = Value::from(value);
                    input["maxSeeds"] = Value::from(value);
                }
                "depth" => input["maxDepth"] = Value::from(parse_cli_u64(field, value)?),
                "budget" | "max-bytes" => {
                    input["maxBytes"] = Value::from(parse_cli_u64(field, value)?)
                }
                "max-paths" => input["maxPaths"] = Value::from(parse_cli_u64(field, value)?),
                "budget-tokens" => {
                    let tokens: f64 = value
                        .parse()
                        .map_err(|_| format!("--{field} requires a number"))?;
                    input["budgetTokens"] = Value::from(tokens);
                }
                "max-hops" | "local-radius" | "max-nodes" | "max-edges" => {
                    let name = match field {
                        "max-hops" => "maxHops",
                        "local-radius" => "localRadius",
                        "max-nodes" => "maxNodes",
                        _ => "maxEdges",
                    };
                    input[name] = Value::from(parse_cli_u64(field, value)?);
                }
                "kind" | "view" | "cursor" => input[field] = Value::String(value.clone()),
                "verdicts-file" | "understanding-file" => {
                    let name = field.trim_end_matches("-file");
                    input[name] = read_json_file(field, value)?;
                }
                "ast" => match serde_json::from_str::<Value>(value) {
                    Ok(Value::Object(fields)) => ast_pattern.extend(fields),
                    _ => return Err("--ast requires a JSON object".into()),
                },
                _ => match field.strip_prefix("ast-").and_then(ast_pattern_field) {
                    Some(name) if name == "limit" => {
                        ast_pattern.insert(name.into(), Value::from(parse_cli_u64(field, value)?));
                    }
                    Some(name) => {
                        ast_pattern.insert(name.into(), Value::String(value.clone()));
                    }
                    None => return Err(format!("unsupported native Blueprint option: {key}")),
                },
            }
        } else {
            positional.push(key.clone());
        }
        index += 1;
    }
    let root = root
        .canonicalize()
        .map_err(|error| format!("canonicalize repository root: {error}"))?;
    input["repoRoot"] = Value::String(root.to_string_lossy().into_owned());
    if !ast_pattern.is_empty() {
        input["astPattern"] = Value::Object(ast_pattern);
        if method == Operation::Search && positional.is_empty() && input.get("query").is_none() {
            input["query"] = Value::String(String::new());
            input["task"] = Value::String(String::new());
        }
    }
    if method == Operation::Traverse {
        if input.get("depth").is_none() {
            if let Some(depth) = input.get("maxDepth").cloned() {
                input["depth"] = depth;
            }
        }
        if let Some(bytes) = input.get("maxBytes").cloned() {
            input["budget"] = bytes;
        }
        if let Some(limit) = input.get("maxCandidates").cloned() {
            input["limit"] = limit;
        }
    }
    if let Some(value) = positional.first().cloned() {
        match method {
            Operation::Search => {
                input["query"] = Value::String(value.clone());
                input["task"] = Value::String(value);
            }
            Operation::Recall | Operation::Architecture => input["task"] = Value::String(value),
            Operation::Resolve => input["nodeId"] = Value::String(value),
            Operation::Neighborhood => {
                input["anchors"] =
                    Value::Array(positional.into_iter().map(Value::String).collect());
            }
            Operation::Traverse => traverse_positionals(&mut input, &positional),
            Operation::Export if input.get("format").is_none() => {
                input["format"] = Value::String(value);
            }
            Operation::Expand | Operation::Impact => {
                input["seed"] = Value::String(value.clone());
                input["target"] = Value::String(value);
            }
            // `path A B`: the two words are the ends a flag has not already named.
            Operation::Path => {
                let mut words = positional.into_iter();
                for end in ["from", "to"] {
                    if input.get(end).is_none() {
                        if let Some(word) = words.next() {
                            input[end] = Value::String(word);
                        }
                    }
                }
            }
            _ => input["args"] = Value::Array(positional.into_iter().map(Value::String).collect()),
        }
    }
    let deadline_ms = deadline_ms.unwrap_or_else(|| default_deadline_ms(method));
    Ok((method, root, input, cancel_before_dispatch, deadline_ms))
}

fn default_deadline_ms(method: Operation) -> u64 {
    match method {
        Operation::Build => rightkit_repo_graph::model::MAX_BUILD_DEADLINE_MS,
        Operation::Status
        | Operation::DbStatus
        | Operation::Search
        | Operation::Resolve
        | Operation::Recall
        | Operation::Expand
        | Operation::Impact
        | Operation::Path
        | Operation::Architecture
        | Operation::Neighborhood
        | Operation::Traverse
        | Operation::Changes
        | Operation::SnapshotGet
        | Operation::SnapshotList => rightkit_repo_graph::model::DEFAULT_DEADLINE_MS,
        _ => rightkit_repo_graph::model::MAX_DEADLINE_MS,
    }
}

fn explicit_deadline_ms(args: &[String]) -> Result<Option<u64>, String> {
    match args.windows(2).find(|pair| pair[0] == "--deadline-ms") {
        Some(pair) => parse_cli_u64("deadline-ms", &pair[1]).map(Some),
        None => Ok(None),
    }
}

fn parse_cli_u64(field: &str, value: &str) -> Result<u64, String> {
    value
        .parse()
        .map_err(|_| format!("--{field} requires an unsigned integer"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_two_words_of_path_are_its_ends() {
        let args = ["path", "alpha", "beta"].map(str::to_owned);
        let (_, _, input, _, _) = cli_request_with_deadline(&args).expect("parsed");
        assert_eq!(input["from"], "alpha");
        assert_eq!(input["to"], "beta");
    }

    #[test]
    fn a_word_after_export_is_its_format() {
        let format = |args: &[&str]| {
            let args: Vec<String> = args.iter().map(|arg| (*arg).to_owned()).collect();
            let (_, _, input, _, _) = cli_request_with_deadline(&args).expect("parsed");
            input["format"].clone()
        };
        assert_eq!(format(&["export", "mermaid"]), "mermaid");
        assert_eq!(format(&["export", "banana"]), "banana");
        assert_eq!(format(&["export"]), Value::Null);
    }
}
