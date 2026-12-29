use super::*;

pub(crate) fn read_request_stdin() -> Result<Vec<u8>, String> {
    let mut input = Vec::new();
    std::io::stdin()
        .read_to_end(&mut input)
        .map_err(|error| error.to_string())?;
    Ok(input)
}

pub(crate) fn emit_stdout(args: fmt::Arguments<'_>) {
    emit_stdout_fragment(args, true);
}

pub(super) fn emit_stdout_fragment(args: fmt::Arguments<'_>, newline: bool) {
    if newline {
        std::println!("{}", args);
    } else {
        std::print!("{}", args);
    }
}

pub(crate) fn emit_stderr(args: fmt::Arguments<'_>) {
    std::eprintln!("{}", args);
}

pub(super) fn insight_admission_requests(
    issues: &[rightkit_adapt::insights::sealed_issue::SealedInsightIssueV1],
    installation_id: &str,
) -> Vec<rightkit_adapt::gates::CortexAdmissionEnvelope> {
    issues
        .iter()
        .map(|issue| issue.cortex_admission_envelope(installation_id))
        .collect()
}

pub(super) fn skill_library_source(root_given: bool, library: Option<PathBuf>) -> Option<PathBuf> {
    if let Some(library) = library {
        return Some(library);
    }
    if root_given {
        return None;
    }
    crate::paths::skill_library_root()
        .filter(|root| root.join("library").join("manifest.json").is_file())
}

/// Resolve WORKSPACE root (where `tools/skills` lives) for `skill-read`, independent of current
/// repo: explicit `--root`, else `$WORKSPACE_ROOT`, else deployed Membrane binary location.
pub(super) fn skill_workspace_root(root: Option<String>) -> PathBuf {
    if let Some(r) = root.filter(|r| !r.trim().is_empty()) {
        return PathBuf::from(r);
    }
    if let Some(r) = crate::qa_env::workspace_root().filter(|r| !r.is_empty()) {
        return PathBuf::from(r);
    }
    if let Ok(exe) = std::env::current_exe() {
        // <workspace>/tools/bin/membrane.exe -> up 3 = <workspace>
        if let Some(ws) = exe
            .parent()
            .and_then(|p| p.parent())
            .and_then(|p| p.parent())
        {
            if ws.join("tools/skills").is_dir() {
                return ws.to_path_buf();
            }
        }
    }
    PathBuf::from(".")
}

pub(super) fn skill_event_client() -> &'static str {
    match std::env::var(crate::paths::host_env_name("CLIENT"))
        .unwrap_or_default()
        .trim()
        .to_ascii_lowercase()
        .as_str()
    {
        "claude" => "claude",
        "claudemm" => "claudemm",
        "codex" => "codex",
        "manual" => "manual",
        "smoke" => "smoke",
        _ => "unknown",
    }
}

/// Best-effort, content-free evidence that a skill body was actually returned. Catalog display and
/// metadata verification do not call this function; only successful disk/engine body reads do.
pub(super) fn emit_skill_resolved(
    ws: &Path,
    name: &str,
    body_hash: &str,
    source: &str,
    bytes: usize,
) {
    let target = crate::qa_env::skill_event_path()
        .filter(|value| !value.is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(|| ws.join("tools/.cache/metrics/membrane-skill-events.jsonl"));
    let row = serde_json::json!({
        "schema_version": 1,
        "ts": crate::time::now_iso(),
        "event": "skill_resolved",
        "skill_id": format!("skills:{name}"),
        "resource_class": "skill_md",
        "body_sha256": body_hash,
        "source": source,
        "bytes_returned": bytes,
        "client": skill_event_client(),
    });
    let Ok(line) = serde_json::to_string(&row) else {
        return;
    };
    if let Some(parent) = target
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty())
    {
        if std::fs::create_dir_all(parent).is_err() {
            return;
        }
    }
    if let Err(error) = rightkit_fs::append_record(
        &target,
        format!("{line}\n").as_bytes(),
        rightkit_fs::AppendOptions::default().durable(false),
    ) {
        crate::lifecycle_log::emit(serde_json::json!({
            "event": "skill_resolved_record_failed",
            "stage": "failed",
            "error": error.to_string(),
        }));
    }
}

pub(super) fn write_skill_body(name: &str, body: &str) -> Result<(), String> {
    let stdout = std::io::stdout();
    let mut handle = stdout.lock();
    handle
        .write_all(body.as_bytes())
        .map_err(|error| format!("skill-read {name}: write stdout: {error}"))?;
    handle
        .flush()
        .map_err(|error| format!("skill-read {name}: flush stdout: {error}"))
}

pub(super) fn run_skill_read(
    name: String,
    root: Option<String>,
    library: Option<PathBuf>,
    max_chars: usize,
    privacy_values: Option<PathBuf>,
) -> Result<(), String> {
    if name.is_empty()
        || name.len() > 128
        || !name
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_'))
        || name.contains('/')
        || name.contains('\\')
        || name.starts_with('.')
        || name.contains("..")
    {
        return Err(format!("invalid skill name: {name:?}"));
    }
    if max_chars == 0 || max_chars > 262_144 {
        return Err("skill-read max_chars must be between 1 and 262144".to_owned());
    }
    let privacy_values = match privacy_values {
        Some(path) => serde_json::from_str::<std::collections::BTreeMap<String, String>>(
            &std::fs::read_to_string(&path).map_err(|error| {
                format!("skill-read privacy values {}: {error}", path.display())
            })?,
        )
        .map_err(|error| format!("skill-read privacy values must be a string map: {error}"))?,
        None => std::collections::BTreeMap::new(),
    };
    let library_source = skill_library_source(
        root.as_deref().is_some_and(|r| !r.trim().is_empty()),
        library,
    );
    let ws = skill_workspace_root(root);
    let skills_dir = ws.join("tools/skills");
    let path = skills_dir.join(&name).join("SKILL.md");
    let from_files = match (
        std::fs::canonicalize(&path),
        std::fs::canonicalize(&skills_dir),
    ) {
        (Ok(resolved), Ok(skills_canon)) => {
            if !resolved.starts_with(&skills_canon) {
                return Err(format!("skill-read {name}: path escapes the skills root"));
            }
            let body = std::fs::read_to_string(&resolved)
                .map_err(|e| format!("skill-read {name}: {e}"))?;
            Some((body, "disk"))
        }
        _ => library_source.as_deref().and_then(|library_root| {
            crate::store::read_skill_library(library_root)
                .ok()?
                .skills
                .into_iter()
                .find(|entry| entry.id == name)?
                .verified_body(library_root)
                .map(|body| (body, "library"))
        }),
    };
    if let Some((body, source)) = from_files {
        let stored_hash = sha256_bytes(body.as_bytes());
        let (resolved, restored, unresolved) =
            crate::store::restore_skill_privacy_placeholders(&body, &privacy_values);
        let resolved_chars = resolved.chars().count();
        let bounded = resolved.chars().take(max_chars).collect::<String>();
        let truncated = resolved_chars > max_chars;
        let resolved_hash = sha256_bytes(bounded.as_bytes());
        let mut causes = Vec::new();
        if truncated {
            causes.push("content_truncated");
        }
        if unresolved > 0 {
            causes.push("privacy_value_unavailable");
        }
        let exact = causes.is_empty();
        let receipt = serde_json::json!({
            "schemaVersion": 1,
            "name": name,
            "source": source,
            "storedBodyHash": stored_hash,
            "resolvedBodyHash": resolved_hash,
            "restoredPrivacyValues": restored,
            "unresolvedPrivacyValues": unresolved,
            "completeness": {
                "schemaVersion": 1,
                "state": if exact { "exact" } else { "lower_bound" },
                "causes": causes,
                "consideredCount": if truncated { max_chars + 1 } else { resolved_chars },
                "returnedCount": bounded.chars().count(),
                "droppedCount": usize::from(truncated),
                "countsExact": exact,
            }
        });
        write_skill_body(&name, &bounded)?;
        eprintln!("{receipt}");
        emit_skill_resolved(&ws, &name, &resolved_hash, source, bounded.len());
        return Ok(());
    }
    {
        let db = resolve_db(None);
        if let Ok(memdb) = crate::MemDb::open(&db) {
            if let Ok(store) = MemoryStore::try_open(memdb) {
                if store.skill_from_db(&name).is_some() {
                    let resolved = store.skill_read_bounded(&name, max_chars, &privacy_values)?;
                    let receipt = serde_json::json!({
                        "schemaVersion": resolved.schema_version,
                        "name": &resolved.name,
                        "source": "engine",
                        "storedBodyHash": &resolved.stored_body_hash,
                        "resolvedBodyHash": &resolved.resolved_body_hash,
                        "restoredPrivacyValues": resolved.restored_privacy_values,
                        "unresolvedPrivacyValues": resolved.unresolved_privacy_values,
                        "completeness": &resolved.completeness,
                    });
                    write_skill_body(&name, &resolved.body)?;
                    eprintln!("{receipt}");
                    emit_skill_resolved(
                        &ws,
                        &name,
                        &resolved.resolved_body_hash,
                        "engine",
                        resolved.body.len(),
                    );
                    return Ok(());
                }
            }
        }
    }
    Err(format!(
        "skill-read {name}: not on disk under {skills_dir:?}, not in the installed skill library \
         and not in the engine store (run `membrane memory ingest-skills` once the library is \
         installed)"
    ))
}

/// Product state root (C1): `Orthic Labs/Membrane/state` under the per-user data directory.
/// `RIGHTKIT_CONTEXT_STATE_ROOT` overrides it for tests and isolated runs.
pub fn state_root() -> PathBuf {
    crate::paths::state_root()
}

/// The one Cortex store path: the debug-only `CORTEX_DB` override (compiled out of release
/// builds), else the store under the state root (A6: the layout does not move). Push, the hook
/// and pull existence checks, the in-process readers and the resident all resolve it here.
pub fn cortex_db_path() -> PathBuf {
    crate::qa_env::cortex_db()
        .filter(|path| !path.is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(|| state_root().join("tools/.cache/memory/cortex-engine.db"))
}

/// DB resolution: the `--db` flag, else the one Cortex store path.
pub(super) fn resolve_db(flag: Option<String>) -> String {
    flag.unwrap_or_else(|| cortex_db_path().to_string_lossy().into_owned())
}

pub(crate) fn current_deployed_runtime() -> Option<DeployedRuntime> {
    Some(DeployedRuntime {
        semantic_adjudicator_trust: state_root()
            .join("tools/lib/memory/adapt-semantic-adjudicator-trust.json"),
    })
}

/// Take the owner lock for the length of one maintenance write. A serving resident holds it for
/// its whole life, so a one-shot writer gets a plain message instead of writing underneath it.
pub(super) fn acquire_owner_lock() -> Result<crate::service::EngineOwner, String> {
    // Another one-shot writer holds the lock only for one write, so wait for it. A resident holds
    // it for its whole life: after the wait the write is refused with the plain message.
    owner_lock(state_root(), std::time::Duration::from_secs(5))
}

/// The owner lock of `state`, or [`SERVING_REFUSAL`] when it is still taken after `wait`.
pub(crate) fn owner_lock(
    state: PathBuf,
    wait: std::time::Duration,
) -> Result<crate::service::EngineOwner, String> {
    std::fs::create_dir_all(&state)
        .map_err(|error| format!("create {}: {error}", state.display()))?;
    let runtime = crate::service::Runtime {
        workspace_root: state,
        db: cortex_db_path(),
        stable_current: None,
        version_root: None,
    };
    match crate::service::EngineOwner::acquire_waiting(&runtime, wait) {
        Err(error) if error.starts_with("membrane_engine_already_owned") => {
            Err(SERVING_REFUSAL.to_owned())
        }
        other => other,
    }
}

/// Store one piece of text as a durable memory (`membrane memory push`). This is the in-process
/// path: it takes the owner lock briefly and never loads the embedding model, so the row carries
/// a hash vector until the resident re-embeds it. The resident answers the same request through
/// `store.remember` with its own embedder.
pub fn push_memory(text: &str) -> Result<Value, String> {
    push_memory_request(&serde_json::json!({"content": text}))
}

/// The scope a memory write names, in the form it is stored under: validated as the other write
/// paths validate it, then a path becomes its slug and a slug gets its drive letter normalized.
pub fn canonical_write_scope(raw: &str) -> Result<String, String> {
    let raw = raw.trim();
    crate::scope::validate_write_scope(raw)?;
    Ok(scope_slug(raw))
}

pub fn write_scope_for(private: bool, raw: &str) -> Result<String, String> {
    if private && !raw.trim().is_empty() {
        return Ok(scope_slug(raw));
    }
    canonical_write_scope(raw)
}

pub fn validate_memory_name(name: &str) -> Result<(), String> {
    if name.is_empty() || name.chars().count() > 256 || name.chars().any(char::is_control) {
        return Err("memory name must be 1 to 256 characters without control characters".into());
    }
    Ok(())
}

pub(super) fn repository_for_scope(scope: Option<&str>) -> String {
    let Some(scope) = scope else {
        return "global".to_owned();
    };
    let Ok(registry) = crate::authorization::load_installation_registry() else {
        return "global".to_owned();
    };
    registry
        .bindings()
        .iter()
        .find(|binding| {
            let root = Path::new(&binding.root);
            let root = root.canonicalize().unwrap_or_else(|_| root.to_path_buf());
            scope_slug(&binding.root) == scope || scope_slug(&root.to_string_lossy()) == scope
        })
        .map(|binding| binding.repository_id.clone())
        .unwrap_or_else(|| "global".to_owned())
}

pub(super) fn push_request_id(scope: &str, name: Option<&str>, body: &str) -> String {
    sha256_bytes(format!("{scope}\0{}\0{body}", name.unwrap_or_default()).as_bytes())
}

pub fn push_memory_into(store: &MemoryStore, args: &Value) -> Result<Value, String> {
    let content = args
        .get("content")
        .and_then(Value::as_str)
        .unwrap_or_default();
    if content.trim().is_empty() {
        return Err("refusing to push empty text".into());
    }
    if let Some(influence_class) = trust_scan_content(content) {
        return Err(format!("memory content quarantined: {influence_class}"));
    }
    let tier = match args.get("tier").and_then(Value::as_str) {
        Some(tier) => Some(
            memory_tier_from_name(&tier.to_lowercase())
                .ok_or_else(|| format!("unknown tier `{tier}`"))?,
        ),
        None => None,
    };
    let name = args.get("name").and_then(Value::as_str).map(str::trim);
    if let Some(name) = name {
        validate_memory_name(name)?;
    }
    let keywords: Vec<String> = args
        .get("keywords")
        .and_then(Value::as_array)
        .map(|items| {
            items
                .iter()
                .filter_map(Value::as_str)
                .map(str::to_owned)
                .collect()
        })
        .unwrap_or_default();
    crate::store::refuse_secret_material(content, &keywords)?;
    let caller = request_caller(args)?;
    let non_owner = caller.as_ref().filter(|caller| !caller.owner);
    let scope = match args.get("scope").and_then(Value::as_str) {
        Some(scope) => Some(write_scope_for(non_owner.is_some(), scope)?),
        None => None,
    };
    if non_owner.is_some() && args.get("ownerKey").is_some_and(|key| !key.is_null()) {
        return Err("memory push: only the owner can push with the owner key".into());
    }
    let provenance =
        crate::memory_provenance::from_request(args.get("ownerKey").and_then(Value::as_str))?;
    let named_scope = scope
        .clone()
        .unwrap_or_else(rightkit_memory_core::default_scope);
    let effective_scope = caller_scope(caller.as_ref(), &named_scope);
    let repository = repository_for_scope(scope.as_deref());
    let request_id = push_request_id(&effective_scope, name, content);
    let tier_name = tier.map(memory_tier_name).unwrap_or("semantic");
    let caller_input_json = serde_json::json!({
        "name": name,
        "tier": tier_name,
    })
    .to_string();
    let input = crate::cortex_lifecycle::AgentPushInputV1 {
        keywords: keywords.clone(),
        lifecycle: None,
        caller_input_json: Some(caller_input_json),
        row_scope: caller.as_ref().map(|caller| caller.stamp(false)),
        producer: Some(provenance.producer().to_owned()),
        name: name.map(str::to_owned),
    };
    let answer = crate::cortex_lifecycle::agent_memory_push_with_input(
        store,
        &repository,
        &effective_scope,
        &request_id,
        "cli",
        content,
        &input,
    )
    .map_err(|error| error.to_string())?;
    let id = answer
        .get("memoryId")
        .and_then(Value::as_str)
        .filter(|id| !id.is_empty())
        .ok_or("memory push: admission returned no memory id")?
        .to_owned();
    if let Some(caller) = caller.as_ref() {
        if answer.get("status").and_then(Value::as_str) == Some("stored") {
            let db = store.db().lock();
            rightkit_memory_store::memdb::stamp_memory_scope_on(&db, &id, &caller.stamp(false), "")
                .map_err(|error| format!("memory push: stamp scope on {id}: {error}"))?;
        }
    }
    let stored_tier: String = {
        use rightkit_db::rusqlite::OptionalExtension as _;
        let db = store.db().lock();
        db.query_row("SELECT tier FROM memories WHERE id=?1", [&id], |row| {
            row.get::<_, String>(0)
        })
        .optional()
        .map_err(|error| format!("memory push: read stored tier: {error}"))?
        .ok_or_else(|| format!("memory push: stored memory {id} is missing"))?
        .trim_matches('"')
        .to_lowercase()
    };
    Ok(serde_json::json!({
        "id": id,
        "scope": named_scope,
        "caller": non_owner.map(|caller| caller.subject_id.as_str()),
        "tier": stored_tier,
        "name": name,
        "keywords": keywords,
        "provenance": provenance.label(),
        "requestId": request_id,
        "sourceRecordId": format!("{effective_scope}:{request_id}"),
        "status": answer.get("status").cloned().unwrap_or(Value::Null),
    }))
}

pub fn push_memory_request(args: &Value) -> Result<Value, String> {
    let _owner = acquire_owner_lock()?;
    let db = resolve_db(None);
    if let Some(parent) = Path::new(&db).parent() {
        std::fs::create_dir_all(parent)
            .map_err(|error| format!("create {}: {error}", parent.display()))?;
    }
    let store = MemoryStore::try_open_with_embedder(
        MemDb::open(&db).map_err(|error| error.to_string())?,
        std::sync::Arc::new(rightkit_memory_core::HashEmbedder::new()),
    )?;
    push_memory_into(&store, args)
}

pub(super) fn request_caller(
    args: &Value,
) -> Result<Option<rightkit_memory_store::scope::CallerScopeV1>, String> {
    let enforce = args
        .get("memoryScope")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let name = match args.get("memoryCaller") {
        None | Some(Value::Null) => None,
        Some(name) => Some(name.as_str().ok_or("memoryCaller must be a string")?),
    };
    let root = args.get("callerRoot").and_then(Value::as_str);
    crate::authorization::session_memory_caller_for(enforce, name, root)
        .map_err(|denial| denial.to_string())
}

pub(super) fn caller_scope_prefix(
    caller: Option<&rightkit_memory_store::scope::CallerScopeV1>,
) -> String {
    caller
        .filter(|caller| !caller.owner)
        .map(|caller| format!("virtual:{}:", caller.subject_id))
        .unwrap_or_default()
}

pub(super) fn caller_scope(
    caller: Option<&rightkit_memory_store::scope::CallerScopeV1>,
    scope: &str,
) -> String {
    format!("{}{scope}", caller_scope_prefix(caller))
}

/// Resident op `pull`: `{cwd?, prompt?, budget?, client?, session?}`.
pub fn op_pull(args: &Value) -> Result<Value, String> {
    crate::hook::pull_value(args)
}

pub(super) fn subverb_args(prefix: &str, rest: &[String], allowed: &[&str]) -> Option<Vec<String>> {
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

pub(super) fn grouped_verb_args(query: &[String]) -> Option<Vec<String>> {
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

pub(super) fn legacy_alias(operation: &str, rest: &[String]) -> Vec<String> {
    let mut args = vec![operation.to_owned()];
    args.extend(rest.iter().filter(|arg| *arg != "--json").cloned());
    if !args.iter().any(|arg| arg == "--deadline-ms") {
        args.push("--deadline-ms".into());
        args.push("30000".into());
    }
    args
}

pub(super) fn findings_args(rest: &[String]) -> Vec<String> {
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

pub(super) fn snapshot_args(rest: &[String]) -> Vec<String> {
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

pub(super) fn blueprint_not_built(args: &[String], root: &Path) -> Option<Value> {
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

pub fn blueprint_verb_writes(query: &[String]) -> bool {
    let word = |index: usize| query.get(index).map(String::as_str);
    match word(0) {
        Some("build") | Some("refresh") => true,
        Some("generate-docs") => query.iter().any(|word| word == "--write"),
        Some("snapshot") => word(1) == Some("create"),
        Some("findings") => word(1) == Some("baseline") && word(2) == Some("capture"),
        Some("freshness") => word(1) == Some("barrier"),
        Some("phase2") => {
            word(1) == Some("seal")
                || (word(1) == Some("plan") && !query.iter().any(|word| word == "--no-write"))
        }
        Some("db") => word(1) == Some("open"),
        Some("grant") => word(1) == Some("issue"),
        Some("hygiene") => word(1) == Some("refresh"),
        Some("rules") => word(1) == Some("baseline"),
        _ => false,
    }
}

/// One-shot `build` or `refresh` with no resident running. Takes the owner lock for the whole
/// publish so there is one writer (INV-008); a serving resident refuses it. Read verbs never
/// come here.
pub fn blueprint_write_one_shot(query: &[String], cwd: Option<&Path>) -> Result<Value, String> {
    let _owner = acquire_owner_lock()?;
    blueprint_query_value(query, cwd)
}

/// Resident op `blueprint`: `{query: [..], cwd?}`.
pub fn op_blueprint(args: &Value) -> Result<Value, String> {
    let query = args
        .get("query")
        .and_then(Value::as_array)
        .map(|items| {
            items
                .iter()
                .filter_map(|item| item.as_str().map(str::to_owned))
                .collect::<Vec<_>>()
        })
        .unwrap_or_default();
    let cwd = args.get("cwd").and_then(Value::as_str).map(PathBuf::from);
    blueprint_query_value(&query, cwd.as_deref())
}

pub(crate) fn memory_tier_from_name(name: &str) -> Option<rightkit_memory_core::MemoryTier> {
    match name {
        "working" => Some(rightkit_memory_core::MemoryTier::Working),
        "episodic" => Some(rightkit_memory_core::MemoryTier::Episodic),
        "semantic" => Some(rightkit_memory_core::MemoryTier::Semantic),
        _ => None,
    }
}

pub(crate) fn memory_tier_name(tier: rightkit_memory_core::MemoryTier) -> &'static str {
    match tier {
        rightkit_memory_core::MemoryTier::Working => "working",
        rightkit_memory_core::MemoryTier::Episodic => "episodic",
        rightkit_memory_core::MemoryTier::Semantic => "semantic",
    }
}

/// `memory_search` args `{query, tiers?: [working|episodic|semantic], scope?, scopes?, limit?: n}`
/// answered from `store` for the caller the args name. The resident and the in-process path both run
/// this. A store with an embedding model ranks by both arms and keeps what passes the semantic
/// threshold or a lexical term; without one it is lexical. A memory that ranks below the candidate
/// pool is not returned.
pub fn op_memory_search(store: &MemoryStore, args: &Value) -> Result<Value, String> {
    let caller = request_caller(args)?;
    memory_search_as(store, args, caller.as_ref())
}

pub fn memory_search_as(
    store: &MemoryStore,
    args: &Value,
    caller: Option<&rightkit_memory_store::scope::CallerScopeV1>,
) -> Result<Value, String> {
    let query = args
        .get("query")
        .and_then(Value::as_str)
        .map(str::trim)
        .unwrap_or_default();
    if query.is_empty() {
        return Err("memory search requires a query".into());
    }
    let limit = args.get("limit").and_then(Value::as_u64).unwrap_or(6);
    if limit == 0 || limit > MEMORY_SEARCH_MAX_LIMIT as u64 {
        return Err(format!(
            "memory search limit must be 1 to {MEMORY_SEARCH_MAX_LIMIT}"
        ));
    }
    let limit = limit as usize;
    let mut tier_names: Vec<&str> = Vec::new();
    let mut tiers: Vec<rightkit_memory_core::MemoryTier> = Vec::new();
    for name in args
        .get("tiers")
        .and_then(Value::as_array)
        .map(Vec::as_slice)
        .unwrap_or_default()
    {
        let name = name.as_str().ok_or("tiers must be strings")?;
        let tier = memory_tier_from_name(name).ok_or_else(|| format!("unknown tier `{name}`"))?;
        tier_names.push(memory_tier_name(tier));
        tiers.push(tier);
    }
    let scope = args
        .get("scope")
        .and_then(Value::as_str)
        .filter(|scope| !scope.is_empty());
    let chain: Vec<String> = args
        .get("scopes")
        .and_then(Value::as_array)
        .map(|items| {
            items
                .iter()
                .filter_map(Value::as_str)
                .map(str::trim)
                .filter(|scope| !scope.is_empty())
                .map(scope_slug)
                .collect()
        })
        .unwrap_or_default();
    // `scopes` is a caller-supplied chain, searched exactly as given (no ancestors added); it
    // wins over `scope`, which expands to its own ancestors and `global`.
    let non_owner = caller.filter(|caller| !caller.owner);
    let mut scopes = if chain.is_empty() {
        scope
            .map(|scope| {
                let existing: Vec<String> = store
                    .scopes()
                    .iter()
                    .map(|scope| shown_scope(caller, scope).to_owned())
                    .collect();
                crate::scope_chain(&normalize_scope(scope), &existing)
            })
            .unwrap_or_default()
    } else {
        chain.clone()
    };
    if let Some(non_owner) = non_owner {
        scopes = if scopes.is_empty() {
            readable_scopes(store, non_owner)?
        } else {
            scopes
                .iter()
                .map(|scope| caller_scope(caller, scope))
                .collect()
        };
    }
    let pool = (limit * 8).clamp(64, 1_000);
    let semantic = !store.health().embedder_model.starts_with("hash-");
    let hits = if non_owner.is_some() && scopes.is_empty() {
        Vec::new()
    } else {
        store.recall_scored_with_arm_at(
            query,
            pool,
            &scopes,
            if semantic {
                rightkit_memory_core::retriever::RetrievalArm::Hybrid
            } else {
                rightkit_memory_core::retriever::RetrievalArm::LexicalOnly
            },
            crate::time::now_millis() as i64,
            false,
        )
    };
    let hits = visible_hits(store, caller, hits)?;
    let terms = rightkit_memory_core::MemoryRetriever::query_terms(query);
    let matched: Vec<(rightkit_memory_core::MemoryEntry, f32)> = hits
        .into_iter()
        .filter(|(entry, cosine)| {
            !semantic
                || *cosine >= crate::store::SEMANTIC_THRESHOLD
                || rightkit_memory_core::MemoryRetriever::score_entry(entry, &terms) > entry.score
        })
        .filter(|(entry, _)| tiers.is_empty() || tiers.contains(&entry.tier))
        .collect();
    let more = matched.len() > limit;
    let ids: Vec<&str> = matched
        .iter()
        .take(limit)
        .map(|(entry, _)| entry.id.as_str())
        .collect();
    let provenance = store.provenance_labels(&ids);
    let items: Vec<Value> = matched
        .iter()
        .take(limit)
        .map(|(entry, score)| {
            serde_json::json!({
                "id": entry.id,
                "tier": memory_tier_name(entry.tier),
                "scope": shown_scope(caller, &entry.scope_id),
                "score": score,
                "chars": entry.content.chars().count(),
                "provenance": provenance.get(entry.id.as_str()).copied().unwrap_or("unmarked"),
                "content": entry.content,
            })
        })
        .collect();
    Ok(serde_json::json!({
        "query": query,
        "tiers": tier_names,
        "scope": scope,
        "scopes": chain,
        "caller": non_owner.map(|caller| caller.subject_id.as_str()),
        "limit": limit,
        "pool": pool,
        "more": more,
        "items": items,
    }))
}

pub(super) fn session_caller() -> Result<Option<rightkit_memory_store::scope::CallerScopeV1>, String>
{
    crate::authorization::session_memory_caller().map_err(|denial| denial.to_string())
}

pub(super) fn shown_scope<'a>(
    caller: Option<&rightkit_memory_store::scope::CallerScopeV1>,
    scope: &'a str,
) -> &'a str {
    scope
        .strip_prefix(caller_scope_prefix(caller).as_str())
        .unwrap_or(scope)
}

pub(super) fn readable_scopes(
    store: &MemoryStore,
    caller: &rightkit_memory_store::scope::CallerScopeV1,
) -> Result<Vec<String>, String> {
    let filter = caller.visibility_filter(1);
    let conn = store.db().lock();
    let mut statement = conn
        .prepare(&format!(
            "SELECT DISTINCT scope_id FROM memories WHERE {} ORDER BY scope_id",
            filter.clause
        ))
        .map_err(|error| format!("memory scope: {error}"))?;
    let rows = statement
        .query_map(rusqlite::params_from_iter(filter.params.iter()), |row| {
            row.get(0)
        })
        .map_err(|error| format!("memory scope: {error}"))?;
    rows.collect::<rusqlite::Result<Vec<String>>>()
        .map_err(|error| format!("memory scope: {error}"))
}

pub(super) fn visible_ids(
    conn: &rusqlite::Connection,
    caller: Option<&rightkit_memory_store::scope::CallerScopeV1>,
    ids: Vec<String>,
) -> Result<Vec<String>, String> {
    match caller {
        None => Ok(ids),
        Some(caller) => rightkit_memory_store::memdb::memory_ids_visible(conn, caller, &ids)
            .map_err(|error| format!("memory scope: {error}")),
    }
}

pub(super) fn visible_hits<T>(
    store: &MemoryStore,
    caller: Option<&rightkit_memory_store::scope::CallerScopeV1>,
    hits: Vec<(rightkit_memory_core::MemoryEntry, T)>,
) -> Result<Vec<(rightkit_memory_core::MemoryEntry, T)>, String> {
    let Some(caller) = caller else {
        return Ok(hits);
    };
    let candidates: Vec<String> = hits.iter().map(|(entry, _)| entry.id.clone()).collect();
    let visible: std::collections::BTreeSet<String> = {
        let conn = store.db().lock();
        visible_ids(&conn, Some(caller), candidates)?
    }
    .into_iter()
    .collect();
    Ok(hits
        .into_iter()
        .filter(|(entry, _)| visible.contains(&entry.id))
        .collect())
}

/// A scope as the store spells it: a path becomes its slug, anything else is drive-normalized.
pub fn scope_slug(raw: &str) -> String {
    let raw = raw.trim();
    if raw.contains(':') || raw.contains('\\') || raw.contains('/') {
        crate::scope::path_to_scope(raw)
    } else {
        normalize_scope(raw)
    }
}

pub(super) fn specialist_scope(
    specialist: &str,
) -> Result<rightkit_memory_store::scope::CallerScopeV1, String> {
    rightkit_memory_store::scope::CallerScopeV1::mint(
        crate::authorization::OWNER_SUBJECT_ID,
        None,
        specialist,
        None,
        crate::authorization::SESSION_PURPOSE,
        Vec::new(),
    )
    .map_err(|error| format!("memory profile: {error}"))
}

pub(super) fn specialist_grant_id(specialist: &str) -> String {
    format!("{}:{specialist}", crate::authorization::OWNER_SUBJECT_ID)
}

pub(super) fn grant_profile_areas(
    store: &MemoryStore,
    specialist: &str,
    mut areas: Vec<String>,
) -> Result<Value, String> {
    let caller = specialist_scope(specialist)?;
    if let Some(unknown) = areas
        .iter()
        .find(|area| !PROFILE_AREAS.contains(&area.as_str()))
    {
        return Err(format!(
            "memory profile-grant: unknown area `{unknown}`; the areas are {}",
            PROFILE_AREAS.join(", ")
        ));
    }
    areas.sort();
    areas.dedup();
    let grant = rightkit_memory_store::scope::ProfileGrantV1 {
        grant_id: specialist_grant_id(specialist),
        subject_id: caller.subject_id,
        specialist_id: specialist.to_owned(),
        areas,
        granted_at: crate::time::now_iso(),
        revoked_at: None,
    };
    rightkit_memory_store::memdb::record_profile_grant_on(&store.db().lock(), &grant)
        .map_err(|error| format!("memory profile-grant: {error}"))?;
    Ok(serde_json::json!({"specialist": specialist, "areas": grant.areas}))
}

pub(super) fn revoke_profile_areas(store: &MemoryStore, specialist: &str) -> Result<Value, String> {
    let caller = specialist_scope(specialist)?;
    let revoked = rightkit_memory_store::memdb::revoke_profile_grant_on(
        &store.db().lock(),
        &caller.subject_id,
        &specialist_grant_id(specialist),
        &crate::time::now_iso(),
    )
    .map_err(|error| format!("memory profile-revoke: {error}"))?;
    Ok(serde_json::json!({"specialist": specialist, "revoked": revoked}))
}

pub(super) fn profile_access(store: &MemoryStore, specialist: &str) -> Result<Value, String> {
    let caller = specialist_scope(specialist)?;
    let grants =
        rightkit_memory_store::memdb::profile_grants_for(&store.db().lock(), &caller.subject_id)
            .map_err(|error| format!("memory profile-access: {error}"))?;
    let areas = match rightkit_memory_store::scope::resolve_profile_access(&grants, &caller) {
        rightkit_memory_store::scope::ProfileAccess::IdentityCardOnly => Vec::new(),
        rightkit_memory_store::scope::ProfileAccess::Areas(areas) => areas,
    };
    Ok(serde_json::json!({"specialist": specialist, "areas": areas}))
}

/// `memory_delete` args `{id, erase?, purge?}` or `{sourceOf, source}`, answered from `store`:
/// `{id, deleted}`. `deleted` is false when no memory had the id.
pub fn op_memory_delete(store: &MemoryStore, args: &Value) -> Result<Value, String> {
    if let Some(memory) = args.get("sourceOf").and_then(Value::as_str) {
        let source = args
            .get("source")
            .and_then(Value::as_str)
            .unwrap_or_default();
        let deleted = store.erase_source(memory, source)?;
        return Ok(serde_json::json!({"id": memory, "deleted": deleted}));
    }
    let id = args
        .get("id")
        .and_then(Value::as_str)
        .map(str::trim)
        .unwrap_or_default();
    if id.is_empty() {
        return Err("memory delete requires an id".into());
    }
    if args.get("purge").and_then(Value::as_bool).unwrap_or(false) {
        let purged = store.purge(id)?.purged_ids;
        return Ok(serde_json::json!({
            "id": id,
            "deleted": !purged.is_empty(),
            "purged": purged,
        }));
    }
    let erase = args.get("erase").and_then(Value::as_bool).unwrap_or(false);
    let deleted = if erase {
        store.hard_erase(id)?
    } else {
        store.try_delete_observed(id, &cli_event_context())?
    };
    Ok(serde_json::json!({"id": id, "deleted": deleted}))
}

/// `memory search` in process, for when no resident answers. A read never creates or migrates the
/// store, and never loads the model.
pub fn search_memory_in_process(db: &Path, args: &Value) -> Result<Value, String> {
    let store = MemoryStore::try_open_lexical(
        MemDb::open_read_only(db).map_err(|error| error.to_string())?,
    )?;
    op_memory_search(&store, args)
}

pub fn purge_memory_in_process(db: &Path, confirmation: Option<&str>) -> Result<Value, String> {
    let confirmed = match confirmation {
        None => false,
        Some(text) if text == rightkit_memory_store::PURGE_CONFIRMATION => true,
        Some(_) => {
            return Err(format!(
                "memory purge: the confirmation must be exactly \"{}\"; nothing was removed",
                rightkit_memory_store::PURGE_CONFIRMATION
            ))
        }
    };
    let _owner = if confirmed {
        Some(acquire_owner_lock()?)
    } else {
        None
    };
    let report = rightkit_memory_store::purge_store(db, confirmed)?;
    Ok(serde_json::json!({
        "dryRun": !confirmed,
        "files": report.files,
        "bytes": report.bytes,
        "removed": report.removed,
        "confirmWith": rightkit_memory_store::PURGE_CONFIRMATION,
    }))
}

/// `memory delete` in process, for when no resident answers. Takes the owner lock, so it is
/// refused while a resident holds the store.
pub fn delete_memory_in_process(db: &Path, args: &Value) -> Result<Value, String> {
    let _owner = acquire_owner_lock()?;
    let store = MemoryStore::try_open_with_embedder(
        MemDb::open(db).map_err(|error| error.to_string())?,
        std::sync::Arc::new(rightkit_memory_core::HashEmbedder::new()),
    )?;
    op_memory_delete(&store, args)
}

pub(super) fn open_memory_lexical(db: &Path) -> Result<MemoryStore, String> {
    MemoryStore::try_open_lexical(MemDb::open(db).map_err(|error| error.to_string())?)
}

/// One `memories` row as the CLI prints it: `tier` keeps the stored spelling.
pub(super) fn memory_row_json(row: &rusqlite::Row<'_>) -> rusqlite::Result<Value> {
    let tier: String = row.get(1)?;
    let keywords: Option<String> = row.get(3)?;
    Ok(serde_json::json!({
        "id": row.get::<_, String>(0)?,
        "tier": tier.trim_matches('"'),
        "content": row.get::<_, String>(2)?,
        "keywords": keywords
            .and_then(|text| serde_json::from_str::<Value>(&text).ok())
            .unwrap_or_else(|| Value::Array(Vec::new())),
        "scope": row.get::<_, String>(4)?,
        "created_at": row.get::<_, Option<String>>(5)?,
        "access": row.get::<_, Option<i64>>(6)?.unwrap_or(0),
    }))
}

/// One memory by id, with its full content (`memory get --json`). A read: unlike
/// `memory get` without `--json`, it records no use. `None` when the caller has no memory by that id.
pub fn get_memory_in_process(db: &Path, id: &str) -> Result<Option<Value>, String> {
    use rightkit_db::rusqlite::OptionalExtension as _;
    let store = open_memory_lexical(db)?;
    let caller = session_caller()?;
    let conn = store.db().lock();
    if visible_ids(&conn, caller.as_ref(), vec![id.to_owned()])?.is_empty() {
        return Ok(None);
    }
    let row = conn
        .query_row(
            &format!("{MEMORY_ROW_SQL} WHERE id = ?1"),
            rusqlite::params![id],
            memory_row_json,
        )
        .optional()
        .map_err(|error| format!("read memory {id}: {error}"))?;
    Ok(row.map(|row| show_row_scope(caller.as_ref(), row)))
}

pub(super) fn show_row_scope(
    caller: Option<&rightkit_memory_store::scope::CallerScopeV1>,
    mut row: Value,
) -> Value {
    if let Some(scope) = row["scope"].as_str() {
        row["scope"] = serde_json::json!(shown_scope(caller, scope));
    }
    row
}

/// `memory list --json` over a scope chain: the memories of `scopes` in the order given (no
/// scopes: every memory the session caller may see), each with its content, at most `limit` in all.
/// The answer is `{scopes, limit, items, completeness}`; `completeness` says whether the cut
/// dropped rows.
pub fn list_memories_in_process(
    db: &Path,
    scopes: &[String],
    limit: usize,
) -> Result<Value, String> {
    if limit == 0 {
        return Err("memory list limit must be greater than zero".into());
    }
    let store = open_memory_lexical(db)?;
    let caller = session_caller()?;
    let slugs: Vec<String> = scopes.iter().map(|scope| scope_slug(scope)).collect();
    let stored: Vec<String> = slugs
        .iter()
        .map(|scope| caller_scope(caller.as_ref(), scope))
        .collect();
    let targets: Vec<Option<&str>> = if stored.is_empty() {
        vec![None]
    } else {
        stored.iter().map(|scope| Some(scope.as_str())).collect()
    };
    let mut ids: Vec<String> = Vec::new();
    let mut truncated = false;
    for target in targets {
        let remaining = limit - ids.len();
        if remaining == 0 {
            if !store
                .try_list_bounded(target, caller.as_ref(), 1)?
                .items
                .is_empty()
            {
                truncated = true;
                break;
            }
            continue;
        }
        let page = store.try_list_bounded(target, caller.as_ref(), remaining)?;
        if !page.completeness.is_exact() {
            truncated = true;
        }
        ids.extend(page.items.into_iter().map(|(id, ..)| id));
    }
    let mut items = Vec::with_capacity(ids.len());
    {
        use rightkit_db::rusqlite::OptionalExtension as _;
        let conn = store.db().lock();
        for id in &ids {
            let row = conn
                .query_row(
                    "SELECT id, tier, content, keywords, scope_id, created_at, access_count, \
                     inject_count FROM memories WHERE id = ?1",
                    rusqlite::params![id],
                    |row| {
                        let mut value = memory_row_json(row)?;
                        let inject = row.get::<_, Option<i64>>(7)?.unwrap_or(0);
                        let chars = value["content"].as_str().map_or(0, |c| c.chars().count());
                        value["chars"] = serde_json::json!(chars);
                        value["inject"] = serde_json::json!(inject);
                        Ok(value)
                    },
                )
                .optional()
                .map_err(|error| format!("read memory {id}: {error}"))?;
            if let Some(row) = row {
                items.push(show_row_scope(caller.as_ref(), row));
            }
        }
    }
    let completeness = if truncated {
        crate::store::CortexCompletenessV1::lower_bound(
            "ceiling_truncated",
            items.len().saturating_add(1),
            items.len(),
            1,
        )
    } else {
        crate::store::CortexCompletenessV1::exact(items.len(), items.len(), 0)
    };
    Ok(serde_json::json!({
        "scopes": slugs,
        "limit": limit,
        "items": items,
        "completeness": completeness,
    }))
}

/// `memory scopes --json`: every scope that holds a memory the session caller may see, with its
/// count, in name order.
pub fn memory_scopes_in_process(db: &Path) -> Result<Value, String> {
    let store = open_memory_lexical(db)?;
    let caller = session_caller()?;
    let conn = store.db().lock();
    let (sql, bound): (String, Vec<String>) = match caller.as_ref() {
        Some(caller) => {
            let filter = caller.visibility_filter(1);
            (
                format!(
                    "SELECT scope_id, COUNT(*) FROM memories WHERE {} GROUP BY scope_id ORDER BY scope_id",
                    filter.clause
                ),
                filter.params.to_vec(),
            )
        }
        None => (
            "SELECT scope_id, COUNT(*) FROM memories GROUP BY scope_id ORDER BY scope_id"
                .to_owned(),
            Vec::new(),
        ),
    };
    let mut statement = conn
        .prepare(&sql)
        .map_err(|error| format!("list scopes: {error}"))?;
    let rows = statement
        .query_map(rusqlite::params_from_iter(bound.iter()), |row| {
            Ok(serde_json::json!({
                "scope": shown_scope(caller.as_ref(), &row.get::<_, String>(0)?),
                "count": row.get::<_, i64>(1)?,
            }))
        })
        .map_err(|error| format!("list scopes: {error}"))?
        .collect::<rusqlite::Result<Vec<_>>>()
        .map_err(|error| format!("list scopes: {error}"))?;
    Ok(serde_json::json!({"scopes": rows}))
}

/// `memory info --json`: how much the store holds and how it was used, read from disk. `activity`
/// is the last `activity_limit` recalls. `embedModels` counts the rows per embedding model that
/// wrote them. The live embedder's dimension is the resident's to report, so it is not here.
pub fn memory_info_in_process(db: &Path, activity_limit: usize) -> Result<Value, String> {
    let store = open_memory_lexical(db)?;
    let (total, tiers, models, scopes) = {
        let conn = store.db().lock();
        let count = |sql: &str| -> Result<Vec<(String, i64)>, String> {
            let mut statement = conn
                .prepare(sql)
                .map_err(|error| format!("memory info: {error}"))?;
            let rows = statement
                .query_map([], |row| {
                    Ok((
                        row.get::<_, Option<String>>(0)?.unwrap_or_default(),
                        row.get::<_, i64>(1)?,
                    ))
                })
                .map_err(|error| format!("memory info: {error}"))?
                .collect::<rusqlite::Result<Vec<_>>>()
                .map_err(|error| format!("memory info: {error}"))?;
            Ok(rows)
        };
        let tiers = count("SELECT tier, COUNT(*) FROM memories GROUP BY tier ORDER BY tier")?;
        let models =
            count("SELECT embed_model, COUNT(*) FROM memories GROUP BY embed_model ORDER BY 1")?;
        let scopes = count("SELECT scope_id, COUNT(*) FROM memories GROUP BY scope_id")?;
        let total: i64 = tiers.iter().map(|(_, rows)| rows).sum();
        (total, tiers, models, scopes)
    };
    let pairs = |rows: Vec<(String, i64)>, key: &str| -> Vec<Value> {
        rows.into_iter()
            .map(|(name, count)| {
                let mut row = serde_json::Map::new();
                row.insert(
                    key.to_owned(),
                    Value::String(name.trim_matches('"').to_owned()),
                );
                row.insert("count".to_owned(), Value::from(count));
                Value::Object(row)
            })
            .collect()
    };
    Ok(serde_json::json!({
        "total": total,
        "scopeCount": scopes.len(),
        "tiers": pairs(tiers, "tier"),
        "embedModels": pairs(models, "model"),
        "activity": store.activity_json(activity_limit),
    }))
}

/// Run one Adapt or observation body in process, when no resident answers. A write opens the
/// store under the owner lock, so it is refused while a resident holds it; a read opens it
/// lexically. The answer is the route's own `(status, body)`.
pub(super) fn answer_in_process(
    db: &Path,
    write: bool,
    route: fn(&MemoryStore, &str) -> (u16, String),
    body: &str,
) -> Result<(u16, String), String> {
    if write {
        let _owner = acquire_owner_lock()?;
        let store = MemoryStore::try_open_with_embedder(
            MemDb::open(db).map_err(|error| error.to_string())?,
            std::sync::Arc::new(rightkit_memory_core::HashEmbedder::new()),
        )?;
        return Ok(route(&store, body));
    }
    let store = MemoryStore::try_open_lexical(MemDb::open(db).map_err(|error| error.to_string())?)?;
    Ok(route(&store, body))
}

/// An Adapt command body (the operator route) answered in process.
pub fn adapt_operator_in_process(
    db: &Path,
    write: bool,
    body: &str,
) -> Result<(u16, String), String> {
    answer_in_process(db, write, crate::adapt_service::operator_response, body)
}

/// An observation body (`adapt observe`, `transcript append`) answered in process.
pub fn adapt_observation_in_process(
    db: &Path,
    write: bool,
    body: &str,
) -> Result<(u16, String), String> {
    answer_in_process(db, write, crate::serve::observation_body_response, body)
}

/// The transcript tip (`session_transcript_tip`) answered in process; a read.
pub fn transcript_tip_in_process(db: &Path, body: &str) -> Result<(u16, String), String> {
    answer_in_process(
        db,
        false,
        crate::adapt_observations::session_transcript::tip_response,
        body,
    )
}

/// What `resident.json` says about the resident, read without contacting it. A file whose `ts`
/// is more than 30 s old belongs to a resident that is gone.
pub(super) fn resident_record() -> Value {
    let path = state_root().join("resident.json");
    let Some(record) = std::fs::read(&path)
        .ok()
        .and_then(|bytes| serde_json::from_slice::<Value>(&bytes).ok())
    else {
        return serde_json::json!({"state": "absent"});
    };
    let ts = record.get("ts").and_then(Value::as_u64).unwrap_or(0);
    let ts_secs = if ts > 100_000_000_000 { ts / 1000 } else { ts };
    let age = (crate::time::now_millis() / 1000) as u64;
    let age = age.saturating_sub(ts_secs);
    serde_json::json!({
        "state": if age <= 30 { "unreachable" } else { "stale" },
        "pid": record.get("pid"),
        "endpoint": record.get("endpoint"),
        "generation": record.get("generation"),
        "started": record.get("started"),
        "ageSeconds": age,
    })
}

pub fn status_value() -> Value {
    let db = cortex_db_path();
    let mut status = build_info();
    status["schema"] = "membrane.status.v1".into();
    status["mode"] = "in_process".into();
    status["stateRoot"] = state_root().to_string_lossy().into_owned().into();
    status["db"] = serde_json::json!({"path": db, "present": db.is_file()});
    status["resident"] = resident_record();
    status["model"] = crate::resident_model::status().to_json();
    status
}

pub(super) fn open(db: &str) -> Result<MemoryStore, String> {
    if let Some(store) = crate::service::resident_store_for_db(Path::new(db)) {
        return Ok(store);
    }
    MemoryStore::try_open(MemDb::open(db).map_err(|e| e.to_string())?)
}

pub(super) fn query_ids(conn: &rusqlite::Connection, sql: &str) -> Result<Vec<String>, String> {
    let mut statement = conn.prepare(sql).map_err(|error| error.to_string())?;
    let rows = statement
        .query_map([], |row| row.get::<_, String>(0))
        .map_err(|error| error.to_string())?
        .collect::<Result<Vec<_>, _>>()
        .map_err(|error| error.to_string())?;
    Ok(rows)
}

pub(super) fn table_exists(conn: &rusqlite::Connection, table: &str) -> Result<bool, String> {
    conn.query_row(
        "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type='table' AND name=?1)",
        [table],
        |row| row.get(0),
    )
    .map_err(|error| error.to_string())
}

pub(super) fn storage_file_record(
    path: &Path,
    kind: &str,
    classification: Option<&str>,
    reason: &str,
) -> serde_json::Value {
    if let Some(error) = storage_path_safety(path) {
        return serde_json::json!({
            "kind": kind,
            "path": path,
            "exists": null,
            "status": "unavailable",
            "classification": null,
            "reason": "path safety could not be established",
            "confidence": "high",
            "error": error,
        });
    }
    match std::fs::symlink_metadata(path) {
        Ok(metadata) if metadata.is_file() => {
            let modified_ms = metadata
                .modified()
                .ok()
                .and_then(|time| time.duration_since(UNIX_EPOCH).ok())
                .map(|d| d.as_millis() as u64);
            #[cfg(unix)]
            let identity = {
                use std::os::unix::fs::MetadataExt;
                serde_json::json!({"device":metadata.dev(),"inode":metadata.ino()})
            };
            #[cfg(not(unix))]
            let identity = serde_json::Value::Null;
            serde_json::json!({"kind":kind,"path":path,"exists":true,"bytes":metadata.len(),"modified_unix_ms":modified_ms,"file_identity":identity,"classification":classification,"reason":reason,"confidence":"low"})
        }
        Ok(metadata) if metadata.file_type().is_symlink() => {
            serde_json::json!({"kind":kind,"path":path,"exists":true,"status":"unavailable","classification":null,"reason":"symlink inspection is refused","confidence":"high","error":{"code":"symlink_refused"}})
        }
        Ok(_) => {
            serde_json::json!({"kind":kind,"path":path,"exists":true,"status":"unavailable","classification":null,"reason":"path exists but is not a regular file","confidence":"high","error":{"code":"non_regular_path"}})
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            serde_json::json!({"kind":kind,"path":path,"exists":false,"classification":"stale","reason":"file is absent","confidence":"high"})
        }
        Err(error) => {
            serde_json::json!({"kind":kind,"path":path,"exists":null,"classification":null,"reason":"metadata unavailable","confidence":"low","error":{"code":"metadata_unavailable","message":error.to_string()}})
        }
    }
}

pub(super) fn storage_regular_file(path: &Path) -> bool {
    std::fs::symlink_metadata(path)
        .map(|metadata| metadata.is_file())
        .unwrap_or(false)
}

pub(super) fn storage_safe_regular_file(path: &Path) -> bool {
    storage_path_safety(path).is_none() && storage_regular_file(path)
}

pub(super) fn storage_path_safety(path: &Path) -> Option<serde_json::Value> {
    for component in path.ancestors().collect::<Vec<_>>().into_iter().rev() {
        let Ok(metadata) = std::fs::symlink_metadata(component) else {
            continue;
        };
        if metadata.file_type().is_symlink() {
            return Some(
                serde_json::json!({"status":"unavailable","code":"symlink_component_refused","path":component}),
            );
        }
        #[cfg(windows)]
        let is_reparse_point = {
            use std::os::windows::fs::MetadataExt;
            metadata.file_attributes() & 0x400 != 0
        };
        #[cfg(windows)]
        if is_reparse_point {
            return Some(
                serde_json::json!({"status":"unavailable","code":"reparse_component_refused","path":component}),
            );
        }
    }
    match std::fs::symlink_metadata(path) {
        Ok(metadata) if !metadata.is_file() => {
            Some(serde_json::json!({"status":"unavailable","code":"non_regular_path","path":path}))
        }
        _ => None,
    }
}

pub(super) fn sqlite_readonly_uri(path: &Path) -> String {
    // SQLite URI paths use percent escapes for URI delimiters. Existing files are required before
    // this is used, so no inspection path can create a database.
    let raw = path.to_string_lossy().replace('\\', "/");
    let encoded = raw
        .replace('%', "%25")
        .replace('#', "%23")
        .replace('?', "%3F")
        .replace(' ', "%20");
    let prefix = if encoded.as_bytes().get(1) == Some(&b':') {
        "file:/"
    } else {
        "file:"
    };
    format!("{prefix}{encoded}?mode=ro")
}

pub(super) fn storage_key_digest(
    conn: &rusqlite::Connection,
    table: &str,
    key_columns: &[&str],
) -> Result<serde_json::Value, String> {
    let count: i64 = conn
        .query_row(&format!("SELECT COUNT(*) FROM \"{table}\""), [], |row| {
            row.get(0)
        })
        .map_err(|e| e.to_string())?;
    let quoted = key_columns
        .iter()
        .map(|column| format!("\"{column}\""))
        .collect::<Vec<_>>()
        .join(",");
    let mut statement = conn
        .prepare(&format!(
            "SELECT {quoted} FROM \"{table}\" ORDER BY {quoted}"
        ))
        .map_err(|e| e.to_string())?;
    let mut digest = Sha256Hasher::new();
    let mut rows = statement.query([]).map_err(|e| e.to_string())?;
    while let Some(row) = rows.next().map_err(|e| e.to_string())? {
        for index in 0..key_columns.len() {
            use rightkit_db::rusqlite::types::ValueRef;
            match row.get_ref(index).map_err(|e| e.to_string())? {
                ValueRef::Null => digest.update(&[0]),
                ValueRef::Integer(value) => {
                    digest.update(&[1]);
                    digest.update(&value.to_le_bytes());
                }
                ValueRef::Real(value) => {
                    digest.update(&[2]);
                    digest.update(&value.to_bits().to_le_bytes());
                }
                ValueRef::Text(value) => {
                    digest.update(&[3]);
                    digest.update(&(value.len() as u64).to_le_bytes());
                    digest.update(value);
                }
                ValueRef::Blob(value) => {
                    digest.update(&[4]);
                    digest.update(&(value.len() as u64).to_le_bytes());
                    digest.update(value);
                }
            }
        }
        digest.update(&[255]);
    }
    Ok(
        serde_json::json!({"table":table,"row_count":count,"key_set_sha256":format!("sha256:{}", digest.finalize())}),
    )
}

pub(super) fn storage_hygiene_report(db_path: &str) -> Result<serde_json::Value, String> {
    let main = PathBuf::from(db_path);
    if !main.is_absolute() {
        return Err(
            serde_json::json!({"status":"error","code":"absolute_path_required"}).to_string(),
        );
    }
    let wal = PathBuf::from(format!("{}-wal", main.display()));
    let shm = PathBuf::from(format!("{}-shm", main.display()));
    let main_exists = storage_safe_regular_file(&main);
    let wal_exists = storage_safe_regular_file(&wal);
    let shm_exists = storage_safe_regular_file(&shm);
    let process_paths = [&main, &wal, &shm]
        .into_iter()
        .filter(|path| storage_safe_regular_file(path))
        .cloned()
        .collect::<Vec<_>>();
    let process_evidence =
        storage_process_open_handle_evidence(&process_paths, None, Duration::from_secs(2));
    let wal_is_open = storage_process_observes_path(&process_evidence, &wal);
    let shm_is_open = storage_process_observes_path(&process_evidence, &shm);
    let mut files = vec![storage_file_record(
        &main,
        "main",
        if main_exists {
            Some("active")
        } else {
            Some("stale")
        },
        if main_exists {
            "configured CLI database binding identifies this main file; process ownership is not inferred"
        } else {
            "configured main database is absent"
        },
    )];
    files.push(storage_file_record(
        &wal,
        "wal",
        if !main_exists && wal_exists {
            Some("orphan_candidate")
        } else if wal_exists && wal_is_open {
            Some("active")
        } else if wal_exists {
            Some("recoverable")
        } else {
            Some("stale")
        },
        if !main_exists && wal_exists {
            "WAL exists without matching main database"
        } else if wal_exists && wal_is_open {
            "WAL has a directly observed open handle; process ownership is not inferred"
        } else if wal_exists {
            "WAL may contain recoverable committed frames; liveness is not inferred"
        } else {
            "WAL is absent"
        },
    ));
    files.push(storage_file_record(
        &shm,
        "shm",
        if !main_exists && shm_exists {
            Some("orphan_candidate")
        } else if shm_exists && shm_is_open {
            Some("active")
        } else {
            Some("stale")
        },
        if !main_exists && shm_exists {
            "SHM exists without matching main database"
        } else if shm_exists && shm_is_open {
            "SHM has a directly observed open handle; process ownership is not inferred"
        } else if shm_exists {
            "shared-memory sidecar exists but liveness is unproven"
        } else {
            "SHM is absent"
        },
    ));
    let mut probe = serde_json::json!({"status":"unavailable","code":"main_database_absent"});
    if let Some(error) = storage_path_safety(&main) {
        probe = error;
    } else if main_exists {
        probe = match rightkit_db::open_read_only(sqlite_readonly_uri(&main)) {
            Ok(conn) => {
                let snapshot_error = conn.execute_batch("BEGIN").err();
                let user_version = rightkit_db::user_version(&conn);
                let schema_version: Result<i64, _> =
                    conn.query_row("PRAGMA schema_version", [], |row| row.get(0));
                let journal_mode = rightkit_db::journal_mode(&conn);
                let integrity: Result<String, _> =
                    conn.query_row("PRAGMA integrity_check", [], |row| row.get(0));
                let mut probe_errors = Vec::new();
                if let Some(error) = snapshot_error {
                    probe_errors.push(serde_json::json!({"field":"snapshot","code":"sqlite_snapshot_failed","message":error.to_string()}));
                }
                if let Err(error) = &user_version {
                    probe_errors.push(serde_json::json!({"field":"user_version","code":"sqlite_probe_failed","message":error.to_string()}));
                }
                if let Err(error) = &schema_version {
                    probe_errors.push(serde_json::json!({"field":"schema_version","code":"sqlite_probe_failed","message":error.to_string()}));
                }
                if let Err(error) = &journal_mode {
                    probe_errors.push(serde_json::json!({"field":"journal_mode","code":"sqlite_probe_failed","message":error.to_string()}));
                }
                if let Err(error) = &integrity {
                    probe_errors.push(serde_json::json!({"field":"integrity_check","code":"sqlite_probe_failed","message":error.to_string()}));
                }
                let mut tables = Vec::new();
                for (table, key) in [
                    ("memories", &["id"][..]),
                    ("links", &["src_id", "dst_slug"][..]),
                    ("context_feedback", &["trace_id", "candidate_id"][..]),
                    ("memory_event_log", &["event_id"][..]),
                ] {
                    match table_exists(&conn, table) {
                        Ok(true) => match storage_key_digest(&conn, table, key) { Ok(value) => tables.push(value), Err(error) => tables.push(serde_json::json!({"table":table,"status":"unavailable","error":{"code":"table_probe_failed","message":error}})) },
                        Ok(false) => tables.push(serde_json::json!({"table":table,"status":"unavailable","code":"table_absent"})),
                        Err(error) => tables.push(serde_json::json!({"table":table,"status":"unavailable","error":{"code":"table_lookup_failed","message":error}})),
                    }
                }
                if let Err(error) = conn.execute_batch("COMMIT") {
                    probe_errors.push(serde_json::json!({"field":"snapshot","code":"sqlite_snapshot_close_failed","message":error.to_string()}));
                }
                serde_json::json!({"status":if probe_errors.is_empty() { "ok" } else { "error" },"snapshot":if probe_errors.iter().any(|error| error["field"] == "snapshot") { serde_json::Value::Null } else { serde_json::json!("read_transaction") },"user_version":user_version.ok(),"schema_version":schema_version.ok(),"journal_mode":journal_mode.ok(),"integrity_check":integrity.ok(),"known_tables":tables,"errors":probe_errors})
            }
            Err(error) => {
                serde_json::json!({"status":"error","error":{"code":"sqlite_readonly_open_failed","message":error.to_string()}})
            }
        };
    }
    Ok(
        serde_json::json!({"schema":"cortex.hygiene-storage.v1","configured_path":main,"configured_binding_evidence":"explicit --db or deployed runtime binding","classification_enum":["active","recoverable","stale","orphan_candidate","quarantined"],"classification_availability":{"quarantined":{"status":"unavailable","code":"quarantine_receipt_unavailable"}},"read_only":true,"files":files,"sqlite":probe,"process_open_handle_evidence":process_evidence}),
    )
}

pub(super) fn storage_process_observes_path(evidence: &serde_json::Value, path: &Path) -> bool {
    let expected = path.to_string_lossy();
    evidence["observations"]
        .as_array()
        .into_iter()
        .flatten()
        .any(|observation| observation["path"].as_str() == Some(expected.as_ref()))
}

#[cfg(unix)]
pub(super) fn parse_lsof_observations(raw: &str) -> Vec<serde_json::Value> {
    let mut pid = None;
    let mut command = None;
    let mut fd = None;
    let mut observations = Vec::new();
    for record in raw.split('\n').filter(|record| !record.is_empty()) {
        let (tag, value) = record.split_at(1);
        match tag {
            "p" => pid = value.parse::<u32>().ok(),
            "c" => command = Some(value.to_owned()),
            "f" => fd = Some(value.to_owned()),
            "n" => {
                if let (Some(pid), Some(command), Some(fd)) = (pid, command.as_ref(), fd.as_ref()) {
                    observations.push(
                        serde_json::json!({"pid":pid,"command":command,"fd":fd,"path":value}),
                    );
                }
            }
            _ => {}
        }
    }
    observations.sort_by_key(|value| value.to_string());
    observations.dedup_by(|left, right| left == right);
    observations
}

pub(super) fn storage_process_open_handle_evidence(
    paths: &[PathBuf],
    fixture: Option<&str>,
    timeout: Duration,
) -> serde_json::Value {
    if let Some(fixture) = fixture {
        return serde_json::from_str(fixture).unwrap_or_else(|error| serde_json::json!({"status":"error","code":"process_probe_fixture_invalid","message":error.to_string(),"ownership_inferred":false}));
    }
    if paths.is_empty() {
        return serde_json::json!({"status":"unavailable","code":"no_existing_safe_paths","ownership_inferred":false});
    }
    // `lsof` is optional & its result establishes only an observed open handle, never owner
    // authority. It is intentionally not required for a storage inspection to succeed.
    #[cfg(not(unix))]
    {
        let _ = (paths, timeout);
        serde_json::json!({"status":"unavailable","code":"process_probe_unsupported_platform","ownership_inferred":false})
    }
    #[cfg(unix)]
    {
        use std::ffi::OsStr;
        let args: Vec<&OsStr> = ["-Fpcn", "--"]
            .into_iter()
            .map(OsStr::new)
            .chain(paths.iter().map(|p| p.as_os_str()))
            .collect();
        let options = rightkit_child_process::RunOptions::new(timeout)
            .stdout_cap(16 * 1024 * 1024)
            .stderr_cap(16 * 1024 * 1024);
        // A missed deadline is reported as `Ok(None)`, the same as before the move to RightKit.
        let outcome = rightkit_child_process::run("lsof", args, &options)
            .map(|output| (!output.timed_out).then_some(output));
        match outcome {
            Err(error) => {
                serde_json::json!({"status":"unavailable","code":"process_probe_unavailable","message":error.to_string(),"ownership_inferred":false})
            }
            Ok(None) => {
                serde_json::json!({"status":"unavailable","code":"process_probe_timeout","timeout_ms":timeout.as_millis(),"ownership_inferred":false})
            }
            Ok(Some(output)) if output.status.success() => {
                serde_json::json!({"status":"observed","code":"lsof","observations":parse_lsof_observations(&String::from_utf8_lossy(&output.stdout.bytes)),"ownership_inferred":false})
            }
            Ok(Some(output)) => {
                serde_json::json!({"status":"unavailable","code":"lsof_no_open_handle_or_unavailable","exit_code":output.status.code(),"ownership_inferred":false})
            }
        }
    }
}

pub(super) fn hygiene_report(db_path: &str) -> Result<serde_json::Value, String> {
    let db = MemDb::open(db_path).map_err(|error| error.to_string())?;
    let conn = db.lock();
    let duplicate_groups = query_ids(
        &conn,
        "SELECT group_concat(id, ',') FROM memories GROUP BY lower(trim(content)) HAVING COUNT(*) > 1 ORDER BY MIN(id)",
    )?;
    let invalid_scopes = query_ids(
        &conn,
        "SELECT id FROM memories WHERE trim(scope_id)='' ORDER BY id",
    )?;
    let missing_provenance = query_ids(
        &conn,
        "SELECT id FROM memories WHERE COALESCE(source_ids,'[]')='[]' AND COALESCE(producer,'manual') IN ('','manual') ORDER BY id",
    )?;
    let stale_embeddings = query_ids(
        &conn,
        "SELECT id FROM memories WHERE embedding_q IS NULL OR length(embedding_q)=0 OR COALESCE(embed_model,'')='' ORDER BY id",
    )?;
    let orphaned_links = query_ids(
        &conn,
        "SELECT src_id || '->' || dst_slug FROM links WHERE src_id NOT IN (SELECT id FROM memories) ORDER BY src_id,dst_slug",
    )?;
    let unexercised_feedback = query_ids(
        &conn,
        "SELECT trace_id || ':' || candidate_id FROM context_feedback WHERE verified=0 ORDER BY trace_id,candidate_id",
    )?;
    let global_core_chars: i64 = conn
        .query_row(
            "SELECT COALESCE(SUM(length(content)),0) FROM memories WHERE scope_id='global' AND lifecycle_state='active'",
            [],
            |row| row.get(0),
        )
        .map_err(|error| error.to_string())?;
    drop(conn);

    let mut expired_working_context = Vec::new();
    let mut unresolved_contradictions = Vec::new();
    if db.event_db_path().is_some() {
        // CTX-001: the event ledger is opened, migrated and WAL-configured by
        // `MemDb::open`; the audit reuses that one authority's handle instead
        // of opening a second ad-hoc connection that would bypass the
        // pragmas and the migration ladder.
        let events = db.lock_events();
        if table_exists(&events, "membrane_working_context")? {
            expired_working_context = query_ids(
                &events,
                "SELECT context_id FROM membrane_working_context WHERE state='active' AND expires_at<=strftime('%Y-%m-%dT%H:%M:%fZ','now') ORDER BY context_id",
            )?;
        }
        if table_exists(&events, "membrane_temporal_fact")? {
            unresolved_contradictions = query_ids(
                &events,
                "SELECT scope_id || ':' || subject || ':' || predicate FROM membrane_temporal_fact WHERE valid_until IS NULL AND veracity='supported' GROUP BY scope_id,subject,predicate HAVING COUNT(*)>1 ORDER BY scope_id,subject,predicate",
            )?;
        }
    }

    let findings = serde_json::json!([
        {"code":"duplicate_records","count":duplicate_groups.len(),"targets":duplicate_groups},
        {"code":"expired_working_context","count":expired_working_context.len(),"targets":expired_working_context},
        {"code":"unresolved_contradictions","count":unresolved_contradictions.len(),"targets":unresolved_contradictions},
        {"code":"orphaned_links","count":orphaned_links.len(),"targets":orphaned_links},
        {"code":"invalid_scopes","count":invalid_scopes.len(),"targets":invalid_scopes},
        {"code":"stale_embeddings","count":stale_embeddings.len(),"targets":stale_embeddings},
        {"code":"unexercised_feedback","count":unexercised_feedback.len(),"targets":unexercised_feedback},
        {"code":"missing_provenance","count":missing_provenance.len(),"targets":missing_provenance},
        {"code":"oversized_global_core","count":i64::from(global_core_chars > 262_144),"chars":global_core_chars,"limit_chars":262144}
    ]);
    let issue_count: usize = findings
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|finding| finding.get("count").and_then(serde_json::Value::as_u64))
        .map(|count| count as usize)
        .sum();
    Ok(serde_json::json!({
        "schema":"membrane.hygiene-audit.v1",
        "status": if issue_count == 0 { "clean" } else { "issues" },
        "issue_count": issue_count,
        "findings": findings
    }))
}

pub fn explain_memory(db_path: &str, id: &str) -> Result<serde_json::Value, String> {
    let db = MemDb::open(db_path).map_err(|error| error.to_string())?;
    let conn = db.lock();
    conn.query_row(
        "SELECT id,tier,scope_id,score,created_at,updated_at,access_count,inject_count,content_hash,embed_model,source_ids,artifact_family,producer,record_type,authority,influence_class,lifecycle_state,effective_from_ms,effective_until_ms,expires_at_ms,review_after_ms,superseded_by,priority_class,confidence,confidence_basis FROM memories WHERE id=?1",
        [id],
        |row| Ok(serde_json::json!({
            "schema":"membrane.memory-explain.v1",
            "completeness": crate::store::CortexCompletenessV1::exact(1, 1, 0),
            "id":row.get::<_,String>(0)?, "tier":row.get::<_,String>(1)?, "scope_id":row.get::<_,String>(2)?, "score":row.get::<_,f64>(3)?,
            "created_at":row.get::<_,String>(4)?, "updated_at":row.get::<_,String>(5)?, "access_count":row.get::<_,i64>(6)?, "inject_count":row.get::<_,i64>(7)?,
            "content_hash":row.get::<_,Option<String>>(8)?, "embed_model":row.get::<_,Option<String>>(9)?, "source_ids":row.get::<_,String>(10)?,
            "artifact_family":row.get::<_,String>(11)?, "producer":row.get::<_,String>(12)?, "record_type":row.get::<_,String>(13)?, "authority":row.get::<_,String>(14)?, "influence_class":row.get::<_,String>(15)?,
            "lifecycle":{"state":row.get::<_,String>(16)?,"effective_from_ms":row.get::<_,Option<i64>>(17)?,"effective_until_ms":row.get::<_,Option<i64>>(18)?,"expires_at_ms":row.get::<_,Option<i64>>(19)?,"review_after_ms":row.get::<_,Option<i64>>(20)?,"superseded_by":row.get::<_,Option<String>>(21)?,"priority_class":row.get::<_,String>(22)?},
            "confidence":row.get::<_,Option<f64>>(23)?, "confidence_basis":row.get::<_,Option<String>>(24)?
        })),
    )
    .map_err(|error| if matches!(error, rusqlite::Error::QueryReturnedNoRows) { format!("memory not found: {id}") } else { error.to_string() })
}
