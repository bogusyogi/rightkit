use super::*;

/// Fold a per-tool `parsers::ParseOutcome` into `LegacyCheckOutput`, using
/// the same finding/evidence shape as `push_finding` elsewhere in this file.
/// Malformed output is coverage-gapped rather than silently treated as a
/// clean zero-finding scan — same rule the frozen `secrets` handling already
/// applies below.
pub(super) fn apply_parse_outcome(
    input: &LegacyCheckInput,
    outcome: parsers::ParseOutcome,
    output: &mut LegacyCheckOutput,
) -> bool {
    output.details.insert(
        "findingsCount".into(),
        outcome
            .findings_count
            .map(|count| json!(count))
            .unwrap_or(Value::Null),
    );
    for (key, value) in outcome.meta {
        output.details.insert(key.into(), value);
    }
    if outcome.malformed {
        output
            .coverage_gaps
            .push(format!("legacy-tool-output-unparseable:{}", input.check));
        output.complete = false;
        return true;
    }
    if let Some(count) = outcome.findings_count {
        if count > 0 {
            let path = input
                .denominator
                .entries
                .first()
                .map(|entry| entry.path.as_str())
                .unwrap_or("provider-artifacts");
            let claim = format!("{} reported {} finding(s)", input.check, count);
            // A candidate-generator carries unadjudicated claims in
            // `details.candidates`; only deterministic checks emit findings.
            if is_candidate_provider(input.provider_id.as_str()) {
                push_candidate(output, outcome.rule, outcome.severity, path, 1, &claim);
            } else {
                push_finding(output, outcome.rule, outcome.severity, path, 1, &claim);
            }
        }
    }
    output.complete = true;
    true
}

pub(super) fn parse_external_value(
    input: &LegacyCheckInput,
    value: &Value,
    output: &mut LegacyCheckOutput,
) -> bool {
    if input.check == "py_deps_cve"
        && python_requirements::reconcile(&input.artifacts[python_requirements::KEY], value)
            .is_none()
    {
        output.complete = false;
        output.details.insert("findingsCount".into(), Value::Null);
        output
            .coverage_gaps
            .push("python-requirements-response-incomplete".into());
        return true;
    }
    if input.check == "sast" {
        return semgrep::parse(input, value, output);
    }
    if let Some(outcome) = parsers::dispatch_json(input.check.as_str(), value) {
        return apply_parse_outcome(input, outcome, output);
    }
    // gitleaks writes `[]` for a clean scan; some versions write `null`. Both
    // are a complete, empty report rather than an unparseable one.
    if input.check == "secrets" && (value.is_array() || value.is_null()) {
        let items = value.as_array().map(Vec::as_slice).unwrap_or(&[]);
        let mut redacted = Vec::with_capacity(items.len());
        for item in items {
            let rule = item.get("RuleID").and_then(Value::as_str);
            let file = item.get("File").and_then(Value::as_str);
            let line = item.get("StartLine").and_then(Value::as_u64);
            let digest = item
                .get("Fingerprint")
                .and_then(Value::as_str)
                .filter(|value| !value.is_empty())
                .map(str::to_owned)
                .unwrap_or_else(|| {
                    format!(
                        "sha256:{}",
                        hex::encode(Sha256::digest(
                            format!(
                                "{}\0{}\0{}",
                                rule.unwrap_or_default(),
                                file.unwrap_or_default(),
                                line.map(|value| value.to_string()).unwrap_or_default()
                            )
                            .as_bytes()
                        ))
                    )
                });
            redacted.push(json!({
                "digest": digest,
                "rule": rule,
                "file": file,
                "line": line,
            }));
        }
        output.candidates.extend(redacted.iter().cloned());
        output
            .details
            .insert("secretCandidates".into(), Value::Array(redacted));
        output.complete = true;
        return true;
    }
    let object = match value.as_object() {
        Some(value) => value,
        None => return false,
    };
    let Some(complete) = object.get("complete").and_then(Value::as_bool) else {
        output
            .coverage_gaps
            .push("external-output-envelope-invalid".into());
        output.complete = false;
        return true;
    };
    output.details.insert("toolOutput".into(), value.clone());
    if let Some(gaps) = object.get("coverageGaps").and_then(Value::as_array) {
        output.coverage_gaps.extend(gaps.iter().map(|gap| {
            gap.as_str()
                .map(ToOwned::to_owned)
                .unwrap_or_else(|| gap.to_string())
        }));
    }
    if let Some(findings) = object.get("findings").and_then(Value::as_array) {
        for finding in findings {
            add_external_finding(input, finding, output);
        }
    }
    if let Some(candidates) = object.get("candidates").and_then(Value::as_array) {
        output.candidates.extend(candidates.iter().cloned());
    }
    output.complete = complete;
    if object.get("status").and_then(Value::as_str) == Some("error") {
        output.complete = false;
    }
    true
}

pub(super) fn parse_text_output(
    input: &LegacyCheckInput,
    bytes: &[u8],
    output: &mut LegacyCheckOutput,
) -> bool {
    let text = String::from_utf8_lossy(bytes);
    if let Some(outcome) = parsers::dispatch_text(input.check.as_str(), text.as_ref()) {
        return apply_parse_outcome(input, outcome, output);
    }
    let mut parsed = false;
    for line in text.lines().filter(|line| !line.trim().is_empty()) {
        parsed = true;
        let (path, line_number) = parse_tool_location(line, input.denominator.entries.first());
        if input.check == "repo" {
            output
                .details
                .insert("repositoryStatus".into(), Value::String(line.into()));
        } else if is_candidate_provider(input.provider_id.as_str()) {
            push_candidate(
                output,
                "legacy.tool-output",
                "medium",
                &path,
                line_number,
                line,
            );
        } else {
            let finding = finding_ref(input, "legacy.tool-output", &path, line_number, "warning");
            output.findings.push(finding.clone());
            add_evidence(
                output,
                input,
                &finding,
                &safe_location(input, &path),
                line_number,
                line,
            );
        }
    }
    output.complete = parsed || bytes.is_empty();
    parsed || bytes.is_empty()
}

pub(super) fn add_external_finding(
    input: &LegacyCheckInput,
    value: &Value,
    output: &mut LegacyCheckOutput,
) {
    if is_candidate_provider(&input.provider_id) {
        output.candidates.push(value.clone());
        return;
    }
    let path = value
        .get("path")
        .and_then(Value::as_str)
        .unwrap_or_else(|| {
            input
                .denominator
                .entries
                .first()
                .map(|entry| entry.path.as_str())
                .unwrap_or("provider-artifacts")
        });
    let line = value.get("line").and_then(Value::as_u64).unwrap_or(1) as usize;
    let rule = value
        .get("ruleId")
        .or_else(|| value.get("id"))
        .and_then(Value::as_str)
        .unwrap_or("legacy.tool-finding");
    let severity = value
        .get("severity")
        .and_then(Value::as_str)
        .unwrap_or("warning");
    let finding = finding_ref(input, rule, path, line, severity);
    output.findings.push(finding.clone());
    add_evidence(
        output,
        input,
        &finding,
        &safe_location(input, path),
        line,
        &value.to_string(),
    );
}

pub(super) fn add_evidence(
    output: &mut LegacyCheckOutput,
    input: &LegacyCheckInput,
    finding: &FindingRef,
    path: &str,
    line: usize,
    raw: &str,
) {
    let id = finding.id.to_string();
    let evidence = output
        .details
        .entry("findingEvidence".into())
        .or_insert_with(|| Value::Object(Map::new()));
    if let Value::Object(items) = evidence {
        items.insert(
            id.clone(),
            json!({"provider":input.provider_id,"path":path,"line":line,"detail":raw}),
        );
    }
    let locations = output
        .details
        .entry("findingLocations".into())
        .or_insert_with(|| Value::Object(Map::new()));
    if let Value::Object(items) = locations {
        items.insert(id, json!([format!("{path}:{line}")]));
    }
}

pub(super) fn finding_ref(
    input: &LegacyCheckInput,
    rule: &str,
    path: &str,
    line: usize,
    severity: &str,
) -> FindingRef {
    let id = format!(
        "sha256:{}",
        hex::encode(Sha256::digest(
            format!("{}\0{}\0{}\0{}", input.provider_id, rule, path, line).as_bytes()
        ))
    );
    FindingRef {
        id: FindingId::new(id).expect("derived finding id is valid"),
        severity: severity.into(),
    }
}

pub(super) fn push_finding(
    output: &mut LegacyCheckOutput,
    rule: &str,
    severity: &str,
    path: &str,
    line: usize,
    message: &str,
) {
    let id = format!(
        "sha256:{}",
        hex::encode(Sha256::digest(format!("{rule}\0{path}\0{line}").as_bytes()))
    );
    let finding = FindingRef {
        id: FindingId::new(id).expect("derived finding id is valid"),
        severity: severity.into(),
    };
    let finding_id = finding.id.to_string();
    output.findings.push(finding);
    output
        .details
        .entry("findingEvidence".into())
        .or_insert_with(|| Value::Object(Map::new()));
    if let Some(Value::Object(items)) = output.details.get_mut("findingEvidence") {
        items.insert(
            finding_id.clone(),
            json!({"ruleId":rule,"path":path,"line":line,"message":message}),
        );
    }
    output
        .details
        .entry("findingLocations".into())
        .or_insert_with(|| Value::Object(Map::new()));
    if let Some(Value::Object(items)) = output.details.get_mut("findingLocations") {
        items.insert(finding_id, json!([format!("{path}:{line}")]));
    }
}

pub(super) fn push_candidate(
    output: &mut LegacyCheckOutput,
    rule: &str,
    severity: &str,
    path: &str,
    line: usize,
    claim: &str,
) {
    let id = format!(
        "sha256:{}",
        hex::encode(Sha256::digest(format!("{rule}\0{path}\0{line}").as_bytes()))
    );
    output.candidates.push(json!({"id":id,"ruleId":rule,"role":"candidate-generator","claim":claim,"severityHint":severity,"evidence":[{"file":path,"line":line}],"evidenceStrength":"candidate","verdict":"UNADJUDICATED","adjudicationRequired":true}));
}

pub(super) fn safe_location(input: &LegacyCheckInput, path: &str) -> String {
    input
        .denominator
        .entries
        .iter()
        .find(|entry| entry.path == path)
        .map(|entry| entry.path.clone())
        .or_else(|| {
            input
                .denominator
                .entries
                .first()
                .map(|entry| entry.path.clone())
        })
        .unwrap_or_else(|| "provider-artifacts".into())
}

pub(super) fn parse_tool_location(
    line: &str,
    fallback: Option<&InventoryEntry>,
) -> (String, usize) {
    if let Some((path, rest)) = line.split_once(':') {
        if let Some((number, _)) = rest.split_once(':') {
            if let Ok(line_number) = number.parse::<usize>() {
                return (path.to_owned(), line_number);
            }
        }
    }
    (
        fallback
            .map(|entry| entry.path.clone())
            .unwrap_or_else(|| "provider-artifacts".into()),
        1,
    )
}

pub(super) fn is_candidate_provider(provider: &str) -> bool {
    spec(provider).is_some_and(|contract| contract.role.contains("candidate"))
}

pub(super) fn contains_any(text: &str, needles: &[&str]) -> bool {
    needles.iter().any(|needle| text.contains(needle))
}

pub(super) fn occurrences(text: &str, needle: &str) -> Vec<usize> {
    let mut result = Vec::new();
    let mut offset = 0;
    while let Some(index) = text[offset..].find(needle) {
        let absolute = offset + index;
        result.push(absolute);
        offset = absolute + needle.len();
        if offset >= text.len() {
            break;
        }
    }
    result
}

pub(super) fn first_line(text: &str, needles: &[&str]) -> usize {
    needles
        .iter()
        .filter_map(|needle| text.find(needle).map(|index| line_at(text, index)))
        .min()
        .unwrap_or(1)
}

pub(super) fn first_nonempty_line(text: &str) -> usize {
    text.lines()
        .position(|line| !line.trim().is_empty())
        .map(|line| line + 1)
        .unwrap_or(1)
}

pub(super) fn line_at(text: &str, offset: usize) -> usize {
    text[..offset.min(text.len())]
        .bytes()
        .filter(|byte| *byte == b'\n')
        .count()
        + 1
}

pub(super) fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_millis() as u64)
        .unwrap_or(0)
}

pub(super) fn is_manifest(path: &str) -> bool {
    matches!(
        path.rsplit('/').next(),
        Some(
            "package.json"
                | "Cargo.toml"
                | "pyproject.toml"
                | "go.mod"
                | "pom.xml"
                | "composer.json"
        )
    )
}

pub(super) fn quoted_invocations(text: &str, marker: &str) -> Vec<String> {
    occurrences(text, marker)
        .into_iter()
        .filter_map(|offset| {
            let remainder = &text[offset + marker.len()..];
            let quote = remainder.chars().next()?;
            if quote != '\'' && quote != '"' {
                return None;
            }
            let value = remainder[1..].split(quote).next()?.trim();
            (!value.is_empty()).then(|| value.to_owned())
        })
        .collect()
}

pub(super) fn annotated_rust_functions(text: &str) -> Vec<String> {
    let mut names = Vec::new();
    for offset in occurrences(text, "#[tauri::command]") {
        if let Some(function) = text[offset..].find("fn ") {
            let rest = &text[offset + function + 3..];
            let name = rest
                .split(|character: char| !character.is_ascii_alphanumeric() && character != '_')
                .next()
                .unwrap_or_default();
            if !name.is_empty() {
                names.push(name.to_owned());
            }
        }
    }
    names
}

pub(super) fn command_name(command: CommandShape) -> &'static str {
    match command {
        CommandShape::Native { .. } => "native",
        CommandShape::Fixed { .. } => "fixed",
        CommandShape::Named { .. } => "named",
    }
}
