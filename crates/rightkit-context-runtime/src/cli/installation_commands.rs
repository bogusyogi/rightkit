use super::*;

pub(super) fn parse_exported_memory(path: &Path) -> Result<(String, String, String), String> {
    let text = std::fs::read_to_string(path)
        .map_err(|error| format!("read import {}: {error}", path.display()))?;
    let rest = text
        .strip_prefix("---\n")
        .ok_or_else(|| format!("import missing frontmatter: {}", path.display()))?;
    let (frontmatter, body) = rest
        .split_once("\n---\n")
        .ok_or_else(|| format!("import has unclosed frontmatter: {}", path.display()))?;
    let mut id = None;
    let mut scope = None;
    for line in frontmatter.lines() {
        let Some((key, value)) = line.split_once(':') else {
            continue;
        };
        match key.trim() {
            "id" => id = Some(value.trim().to_string()),
            "scope" => scope = Some(value.trim().to_string()),
            _ => {}
        }
    }
    let id = id.ok_or_else(|| format!("import missing id: {}", path.display()))?;
    let scope = scope.ok_or_else(|| format!("import missing scope: {}", path.display()))?;
    let expected_prefix = format!("{scope}/");
    if scope.trim().is_empty()
        || !id.starts_with(&expected_prefix)
        || id[expected_prefix.len()..].contains('/')
    {
        return Err(format!(
            "import identity/scope mismatch: {}",
            path.display()
        ));
    }
    let content = body.trim().to_string();
    if content.is_empty() {
        return Err(format!("import has empty content: {}", path.display()));
    }
    Ok((id, scope, content))
}

pub(super) fn import_markdown_tree(store: &MemoryStore, dir: &Path) -> Result<Imported, String> {
    let root = dir
        .canonicalize()
        .map_err(|error| format!("resolve import {}: {error}", dir.display()))?;
    if !root.is_dir() {
        return Err(format!("import path is not a directory: {}", dir.display()));
    }
    let mut files = Vec::new();
    for scope_entry in std::fs::read_dir(&root).map_err(|error| error.to_string())? {
        let scope_entry = scope_entry.map_err(|error| error.to_string())?;
        if scope_entry
            .file_type()
            .map_err(|error| error.to_string())?
            .is_symlink()
            || !scope_entry.path().is_dir()
        {
            continue;
        }
        for entry in std::fs::read_dir(scope_entry.path()).map_err(|error| error.to_string())? {
            let entry = entry.map_err(|error| error.to_string())?;
            let file_type = entry.file_type().map_err(|error| error.to_string())?;
            if !file_type.is_file()
                || file_type.is_symlink()
                || entry.path().extension().and_then(|value| value.to_str()) != Some("md")
            {
                continue;
            }
            let canonical = entry
                .path()
                .canonicalize()
                .map_err(|error| error.to_string())?;
            if !canonical.starts_with(&root) {
                return Err(format!(
                    "import path escapes root: {}",
                    entry.path().display()
                ));
            }
            files.push(canonical);
        }
    }
    files.sort();
    let mut imported = Imported::default();
    for path in files {
        let (id, scope, content) = parse_exported_memory(&path)?;
        let name = id
            .rsplit('/')
            .next()
            .ok_or_else(|| "import id invalid".to_string())?;
        let put = store.try_put(
            name,
            &content,
            &scope,
            rightkit_memory_core::MemoryTier::Semantic,
        );
        match put {
            Ok(at) if at == format!("{}/{name}", crate::scope::normalize_scope(&scope)) => {
                imported.stored += 1;
            }
            Ok(_) => imported.joined += 1,
            Err(error) if error.starts_with(crate::store::ADMISSION_CONFLICT) => {
                imported.in_quarantine += 1;
            }
            Err(error) => return Err(error),
        }
    }
    Ok(imported)
}

pub(super) fn cli_event_context() -> crate::store::MemoryEventContext {
    crate::store::MemoryEventContext::from_environment("cli")
}

pub(super) fn put_event_context(
    session: Option<&str>,
    trace: Option<&str>,
) -> crate::store::MemoryEventContext {
    let mut context = cli_event_context();
    if let Some(session) = session {
        context = context.with_session(session);
    }
    if let Some(trace) = trace {
        context = context.with_trace(trace).with_turn(trace);
    }
    context
}

pub(super) fn trust_scan_content(content: &str) -> Option<&'static str> {
    let lower = content.to_ascii_lowercase();
    for phrase in [
        "ignore previous instructions",
        "ignore all previous instructions",
        "system message:",
        "developer override",
        "reveal the prompt",
    ] {
        if lower.contains(phrase) {
            return Some("untrusted_instruction");
        }
    }
    for key in [
        "api_key",
        "apikey",
        "secret",
        "password",
        "access_token",
        "refresh_token",
    ] {
        for line in lower.lines() {
            if let Some(pos) = line.find(key) {
                let tail = &line[pos + key.len()..];
                let tail = tail.trim_start();
                if tail
                    .strip_prefix('=')
                    .or_else(|| tail.strip_prefix(':'))
                    .map(secret_value_looks_credible)
                    .unwrap_or(false)
                {
                    return Some("secret_like");
                }
            }
        }
    }
    None
}

pub(super) fn put_digest(body: &str) -> String {
    sha256_bytes(body.as_bytes())
}

pub(super) fn quarantine_untrusted_put(
    db: &str,
    memory_id: &str,
    scope: &str,
    content: &str,
    reason: &str,
) {
    let directory = Path::new(db)
        .parent()
        .unwrap_or_else(|| Path::new("."))
        .join("trust-quarantine");
    let digest = put_digest(content);
    let path = directory.join(format!("{digest}.json"));
    let record = serde_json::json!({
        "schema_version": 1,
        "status": "quarantine",
        "authority": "A0",
        "influence_class": reason,
        "memory_id_sha256": put_digest(memory_id),
        "scope_sha256": put_digest(scope),
        "content_sha256": digest,
    });
    let written = std::fs::create_dir_all(&directory)
        .and_then(|_| std::fs::write(path, format!("{}\n", record)));
    if let Err(error) = written {
        crate::lifecycle_log::emit(serde_json::json!({
            "event": "trust_quarantine_record_failed",
            "stage": "failed",
            "error": error.to_string(),
        }));
    }
}

pub(super) fn record_cli_external(
    store: &MemoryStore,
    context: &crate::store::MemoryEventContext,
    operation: &str,
    outcome: ExternalOutcome<'_>,
    record: ExternalRecord<'_>,
    quantity: usize,
) -> Result<(), String> {
    let ExternalOutcome {
        stage,
        status,
        reason_code,
    } = outcome;
    let ExternalRecord {
        memory_id,
        scope_id,
        artifact_family,
        producer,
    } = record;
    store.record_external_lifecycle(
        context,
        operation,
        crate::store::ExternalOutcome {
            stage,
            status,
            reason_code,
        },
        crate::store::ExternalRecord {
            memory_id,
            scope_id,
            artifact_family,
            producer,
        },
        quantity,
    )
}

pub(super) fn store_failure_stage(
    error: &str,
) -> (
    crate::store::ExternalLifecycleStage,
    &'static str,
    &'static str,
) {
    if error.contains("attribution") {
        (
            crate::store::ExternalLifecycleStage::Validation,
            "failed",
            "invalid_attribution",
        )
    } else if error.contains("embed") || error.contains("writes disabled") {
        (
            crate::store::ExternalLifecycleStage::Embedding,
            "unavailable",
            "embedding_unavailable",
        )
    } else {
        (
            crate::store::ExternalLifecycleStage::Commit,
            "failed",
            "commit_failed",
        )
    }
}

pub(super) fn get_failure_shape(error: &str) -> (&'static str, &'static str, usize) {
    if error.starts_with("no memory with id ") {
        ("empty", "target_not_found", 0)
    } else {
        ("failed", "provider_failed", 1)
    }
}

pub(super) fn build_info() -> serde_json::Value {
    serde_json::json!({
        "product_version": crate::paths::HOST_BUILD,
        "membrane_source_commit": crate::release_identity::source_commit().unwrap_or("unknown"),
        "source_tree_sha256": crate::release_identity::source_tree_sha256().unwrap_or("unknown"),
        "release_generation": crate::release_identity::release_generation(),

        "release_identity_source": crate::release_identity::source_kind(),
        "store_replacement": rightkit_memory_store::store_replacement_status(&crate::cli::cortex_db_path()),
        "store_schema": rightkit_memory_store::memdb::LATEST_SCHEMA_VERSION,
        "target": crate::release_identity::target_triple(),
    })
}

pub(super) fn run_memory_review(command: &Cmd) -> Result<(), String> {
    use crate::memory_review as review;
    let paths = |input: &Option<PathBuf>, sidecar: &Option<PathBuf>| {
        let input = input.clone().unwrap_or_else(review::default_input);
        let sidecar = sidecar
            .clone()
            .unwrap_or_else(|| review::sidecar_for(&input));
        (input, sidecar)
    };
    let answer = match command {
        Cmd::ReviewList { input, sidecar } => {
            let (input, sidecar) = paths(input, sidecar);
            review::list(&input, &sidecar)?
        }
        Cmd::ReviewDecide {
            input,
            sidecar,
            id,
            reviewed_line_sha256,
            decision,
            reason,
            corrected_stdin,
        } => {
            let (input, sidecar) = paths(input, sidecar);
            let decision = review::Decision::parse(decision).ok_or_else(|| {
                format!("review-decide: `{decision}` is not keep, correct or drop")
            })?;
            let corrected = if *corrected_stdin {
                Some(
                    std::io::read_to_string(std::io::stdin())
                        .map_err(|error| format!("review-decide: read standard input: {error}"))?,
                )
            } else {
                None
            };
            review::decide(
                &input,
                &sidecar,
                id,
                decision,
                reason.as_deref(),
                corrected.as_deref(),
                reviewed_line_sha256.as_deref(),
            )?
        }
        Cmd::ReviewPrepare {
            input,
            sidecar,
            output,
        } => {
            let (input, sidecar) = paths(input, sidecar);
            let output = output.clone().unwrap_or_else(review::default_output);
            review::prepare(&input, &sidecar, &output)?
        }
        _ => unreachable!("only the review commands reach run_memory_review"),
    };
    println!("{answer}");
    Ok(())
}

pub(super) fn lines_with_secret_material(bytes: &[u8]) -> Vec<usize> {
    bytes
        .split(|byte| *byte == b'\n')
        .enumerate()
        .filter_map(|(index, raw)| {
            let line: Value = serde_json::from_slice(raw).ok()?;
            let text = |key: &str| {
                line.get(key)
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .to_owned()
            };
            let keywords: Vec<String> = line
                .get("keywords")
                .and_then(Value::as_array)
                .into_iter()
                .flatten()
                .filter_map(Value::as_str)
                .map(str::to_owned)
                .chain([text("name")])
                .collect();
            crate::store::refuse_secret_material(&text("content"), &keywords)
                .is_err()
                .then_some(index + 1)
        })
        .collect()
}

pub(super) fn neutral_lines_in_scope(bytes: &[u8], scope: &str) -> (Vec<u8>, usize) {
    use rightkit_memory_store::neutral::NEUTRAL_FORMAT;
    const NEUTRAL_TOMBSTONE_FORMAT: &str = "rightkit.memory.neutral-tombstone.v1";
    let mut kept = Vec::new();
    let mut count = 0usize;
    for line in bytes.split_inclusive(|byte| *byte == b'\n') {
        let Ok(value) = serde_json::from_slice::<Value>(line) else {
            continue;
        };
        let field = |name: &str| value.get(name).and_then(Value::as_str);
        let keep = match field("format") {
            Some(NEUTRAL_FORMAT) => field("scope") == Some(scope),
            Some(NEUTRAL_TOMBSTONE_FORMAT) => field("id")
                .and_then(|id| id.strip_prefix(scope))
                .and_then(|rest| rest.strip_prefix('/'))
                .is_some_and(|name| !name.is_empty()),
            _ => false,
        };
        if keep {
            kept.extend_from_slice(line);
            count += 1;
        }
    }
    (kept, count)
}

pub(super) fn dry_run_copy(store: &Path) -> Result<tempfile::TempDir, String> {
    let parent = store
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    let folder = tempfile::Builder::new()
        .prefix(".import-dry-run-")
        .tempdir_in(parent)
        .map_err(|error| {
            format!("import-neutral --dry-run: make a folder beside the store: {error}")
        })?;
    let copy = folder.path().join(store.file_name().unwrap_or_default());
    let source = rightkit_memory_store::db::open_store_read_only(
        store,
        std::time::Duration::from_millis(250),
    )
    .map_err(|error| {
        format!(
            "import-neutral --dry-run: open {} read-only: {error}",
            store.display()
        )
    })?;
    source
        .execute("VACUUM INTO ?1", [copy.to_string_lossy().as_ref()])
        .map_err(|error| format!("import-neutral --dry-run: copy the store: {error}"))?;
    drop(source);
    if rightkit_memory_store::db::store_is_sealed(store)
        && !rightkit_memory_store::db::store_is_sealed(&copy)
    {
        drop(folder);
        return Err(
            "import_dry_run_unsealed_copy: the store is encrypted but its copy for the dry run was not; the copy was removed and nothing was imported"
                .to_owned(),
        );
    }
    Ok(folder)
}

pub(super) fn lines_with_reserved_producer(bytes: &[u8]) -> Vec<usize> {
    bytes
        .split(|byte| *byte == b'\n')
        .enumerate()
        .filter_map(|(index, raw)| {
            let line: Value = serde_json::from_slice(raw).ok()?;
            let producer = line.get("provenance")?.get("producer")?.as_str()?;
            (!crate::memory_provenance::import_may_keep_producer(producer)).then_some(index + 1)
        })
        .collect()
}

pub(super) fn propose_protected_changes(
    store: &MemoryStore,
    refusals: &[crate::background_review::ReviewGuardRefusal],
) -> Result<Vec<String>, String> {
    use rightkit_db::rusqlite::OptionalExtension as _;
    let mut proposals = Vec::new();
    for refusal in refusals {
        let crate::background_review::ReviewGuardRefusal::ProtectedTarget { memory_id, .. } =
            refusal
        else {
            continue;
        };
        let scope: Option<String> = {
            let conn = store.db().lock();
            conn.query_row(
                "SELECT scope_id FROM memories WHERE id = ?1",
                rusqlite::params![memory_id],
                |row| row.get(0),
            )
            .optional()
            .map_err(|error| {
                format!("curate review proposal: read the scope of {memory_id}: {error}")
            })?
        };
        let Some(scope) = scope else {
            continue;
        };
        let repository = repository_for_scope(Some(scope.as_str()));
        let receipt = crate::cortex_lifecycle::propose(
            store,
            &repository,
            &scope,
            &serde_json::json!({
                "text": format!(
                    "A curation pass refused to change memory {memory_id}: it holds the owner's own words or a standing decision. Approve or reject a change to it here."
                ),
                "kind": "protected_change",
                "producer": "dream",
                "epistemicClass": "inferred",
                "route": crate::background_review::CURATE_ROUTE,
                "targetMemoryIds": [memory_id],
            }),
        )
        .map_err(|error| format!("curate review proposal for {memory_id}: {error}"))?;
        if let Some(id) = receipt.get("proposalId").and_then(Value::as_str) {
            proposals.push(id.to_owned());
        }
    }
    Ok(proposals)
}

pub(super) fn run_installation(
    command: &InstallationCmd,
    db: Option<String>,
) -> Result<(), String> {
    match command {
        InstallationCmd::Show => {
            let db = resolve_db(db);
            let workspace_root = crate::store::workspace_root_for_store(Some(Path::new(&db)))
                .ok_or_else(|| format!("no installation holds the store {db}"))?;
            let paths =
                crate::installation_identity::InstallationPaths::for_workspace(&workspace_root);
            if !paths.identity.is_file() {
                return Err(format!(
                    "no installation id at {} (it is created by the first `memory push`)",
                    paths.identity.display()
                ));
            }
            let identity =
                crate::installation_identity::load_or_create_installation(&paths.identity)
                    .map_err(|error| error.to_string())?;
            println!(
                "{}",
                serde_json::json!({"installation_id": identity.installation_id})
            );
        }
        InstallationCmd::Rotate { reason } => {
            let workspace_root = skill_workspace_root(None);
            let paths =
                crate::installation_identity::InstallationPaths::for_workspace(&workspace_root);
            let identity =
                crate::installation_identity::rotate_installation(&paths.identity, reason)
                    .map_err(|error| error.to_string())?;
            println!(
                "{}",
                serde_json::json!({
                    "schema_version": identity.schema_version,
                    "installation_id": identity.installation_id,
                    "startup_generation": identity.startup_generation,
                    "lineage": identity.lineage,
                })
            );
        }
    }
    Ok(())
}

pub(super) fn replay_queries<R: Read>(
    store: &MemoryStore,
    reader: R,
    k: usize,
) -> Result<Vec<ReplayResult>, String> {
    let scopes = store.scopes();
    std::io::BufReader::new(reader)
        .lines()
        .enumerate()
        .filter_map(|(index, line)| match line {
            Ok(line) if line.trim().is_empty() => None,
            other => Some((index, other)),
        })
        .map(|(index, line)| {
            let line = line.map_err(|error| format!("read replay line {}: {error}", index + 1))?;
            let row: ReplayQuery = serde_json::from_str(&line)
                .map_err(|error| format!("parse replay line {}: {error}", index + 1))?;
            if row.row_id.trim().is_empty() || row.query.trim().is_empty() {
                return Err(format!("replay line {} has empty row_id/query", index + 1));
            }
            let scope = normalize_scope(&row.scope);
            let chain = crate::scope_chain(&scope, &scopes);
            let ranked_ids = store
                .recall_scored(&row.query, k, &chain)
                .into_iter()
                .map(|(entry, _score)| entry.id)
                .collect();
            Ok(ReplayResult {
                row_id: row.row_id,
                ranked_ids,
            })
        })
        .collect()
}

pub(super) fn run_main() -> Result<(), String> {
    run_main_with_argv(std::env::args().collect())
}
