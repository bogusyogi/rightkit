use super::*;

pub fn insight_admission_requests(
    issues: &[rightkit_adapt::insights::sealed_issue::SealedInsightIssueV1],
    installation_id: &str,
) -> Vec<rightkit_adapt::gates::CortexAdmissionEnvelope> {
    issues
        .iter()
        .map(|issue| issue.cortex_admission_envelope(installation_id))
        .collect()
}

pub fn current_deployed_runtime() -> Option<DeployedRuntime> {
    Some(DeployedRuntime {
        semantic_adjudicator_trust: state_root()
            .join("tools/lib/memory/adapt-semantic-adjudicator-trust.json"),
    })
}

pub fn subverb_args(prefix: &str, rest: &[String], allowed: &[&str]) -> Option<Vec<String>> {
    let sub = rest.first().map(String::as_str)?;
    if !allowed.contains(&sub) {
        return None;
    }
    let joined = format!("{prefix}_{}", sub.replace('-', "_"));
    Some(
        std::iter::once(joined)
            .chain(rest.iter().skip(1).cloned())
            .collect(),
    )
}

pub fn grouped_verb_args(query: &[String]) -> Option<Vec<String>> {
    let rest = &query[1..];
    match query.first().map(String::as_str)? {
        "freshness" => subverb_args("freshness", rest, FRESHNESS_SUBVERBS),
        "phase2" => subverb_args("phase2", rest, PHASE2_SUBVERBS),
        "db" => subverb_args("db", rest, DB_SUBVERBS),
        "grant" => subverb_args("grant", rest, GRANT_SUBVERBS),
        "hygiene" => subverb_args("hygiene", rest, HYGIENE_SUBVERBS),
        _ => None,
    }
}

pub fn blueprint_args(query: &[String]) -> Vec<String> {
    match query.first().map(String::as_str) {
        Some("findings") => findings_args(&query[1..]),
        Some("snapshot") => snapshot_args(&query[1..]),
        Some("reconcile") => legacy_alias("documentTruth", &query[1..]),
        Some("freshness" | "phase2" | "db" | "grant" | "hygiene") => {
            grouped_verb_args(query).unwrap_or_else(|| vec!["search".into(), query.join(" ")])
        }
        Some("graph") => match query.get(1).map(String::as_str) {
            Some(sub) if GRAPH_SUBVERBS.contains(&sub) => {
                subverb_args("graph", &query[1..], GRAPH_SUBVERBS).unwrap_or_default()
            }
            Some(verb) if BLUEPRINT_VERBS.contains(&verb) => blueprint_args(&query[1..]),
            _ => query.to_vec(),
        },
        Some(first) if BLUEPRINT_VERBS.contains(&first) => query.to_vec(),
        _ => vec!["search".into(), query.join(" ")],
    }
}

pub fn legacy_alias(operation: &str, rest: &[String]) -> Vec<String> {
    let mut args = vec![operation.to_owned()];
    args.extend(rest.iter().filter(|arg| *arg != "--json").cloned());
    if !args.iter().any(|arg| arg == "--deadline-ms") {
        args.push("--deadline-ms".into());
        args.push("30000".into());
    }
    args
}

pub fn findings_args(rest: &[String]) -> Vec<String> {
    let (operation, skip, positional_option) = match rest.first().map(String::as_str) {
        Some("get") => ("findings.get", 1, None),
        Some("explain") => ("findings.explain", 1, Some("--fingerprint")),
        Some("sarif") => ("findings.sarif", 1, None),
        Some("evidence-pack") => ("findings.evidence_pack", 1, None),
        Some("baseline") => match rest.get(1).map(String::as_str) {
            Some("capture") => ("findings.baseline.capture", 2, Some("--name")),
            Some("list") => ("findings.baseline.list", 2, None),
            _ => ("findings.get", 0, None),
        },
        _ => ("findings.get", 0, None),
    };
    let mut args = vec![operation.to_owned()];
    let mut tail = rest.iter().skip(skip);
    if let (Some(option), Some(first)) = (positional_option, rest.get(skip)) {
        if !first.starts_with("--") {
            args.push(option.into());
            args.push(first.clone());
            tail.next();
        }
    }
    args.extend(tail.cloned());
    args
}

pub fn snapshot_args(rest: &[String]) -> Vec<String> {
    match rest.first().map(String::as_str) {
        Some("list") => std::iter::once("snapshot_list".to_owned())
            .chain(rest.iter().skip(1).cloned())
            .collect(),
        Some("get") => {
            let mut args = vec!["snapshot_get".to_owned()];
            match rest.get(1) {
                Some(name) if !name.starts_with("--") => {
                    args.push("--snapshot".into());
                    args.push(name.clone());
                    args.extend(rest.iter().skip(2).cloned());
                }
                _ => args.extend(rest.iter().skip(1).cloned()),
            }
            args
        }
        _ => std::iter::once("snapshot".to_owned())
            .chain(rest.iter().cloned())
            .collect(),
    }
}

pub fn blueprint_not_built(args: &[String], root: &Path) -> Option<Value> {
    let verb = args.first()?.as_str();
    let rules_baseline = verb == "rules" && args.get(1).map(String::as_str) == Some("baseline");
    if !GRAPH_READING_VERBS.contains(&verb) && !rules_baseline {
        return None;
    }
    crate::paths::install_blueprint_state_root();
    if rightkit_repo_graph::graph_dir::graph_db_path(root).exists() {
        return None;
    }
    let enrolled = crate::graph_health::is_enrolled(root);
    let run = crate::paths::HOST_COMMAND;
    let next = if enrolled {
        format!(
            "the resident builds enrolled repositories itself; `{run}blueprint build` builds now"
        )
    } else {
        format!(
            "`{run}blueprint enroll <path>` lets the resident build it, or `{run}blueprint build`"
        )
    };
    Some(serde_json::json!({
        "schema": "membrane.blueprint.not_built.v1",
        "state": "not_built",
        "verb": verb,
        "repoRoot": root,
        "enrolled": enrolled,
        "queryBuilds": false,
        "next": next,
    }))
}

/// Run a Blueprint query against `cwd` and return its JSON result. A read verb answers from the
/// last published generation; `build` and `refresh` publish a new one.
pub fn blueprint_query_value(query: &[String], cwd: Option<&Path>) -> Result<Value, String> {
    if query.is_empty() {
        return Err("blueprint requires a query".into());
    }
    // `--repo-root`, `--repo <id>=<root>`, `--path` and the positional paths, before any verb runs.
    if !crate::outside_path::accepted_words(query) {
        return Err(crate::outside_path::REFUSED.to_owned());
    }
    if let Some(answer) = crate::blueprint_wire::query_verb(query, cwd) {
        return answer;
    }
    let mut args = blueprint_args(query);
    let answered_from = cwd
        .map(Path::to_path_buf)
        .or_else(|| std::env::current_dir().ok());
    if let Some(root) = answered_from {
        if let Some(answer) = blueprint_not_built(&args, &root) {
            return Ok(answer);
        }
    }
    if let Some(cwd) = cwd {
        args.push("--repo-root".into());
        args.push(cwd.to_string_lossy().into_owned());
    }
    crate::blueprint_one_shot::query_value(&args)
}
