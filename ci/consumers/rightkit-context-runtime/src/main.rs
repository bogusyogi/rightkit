//! Registry consumer for rightkit-context-runtime 0.1.10: builds against the published API only.
//! It does not start the resident; its stores live in a temp folder it removes.
use rightkit_context_runtime::authorization::{
    default_registry_path, refuse_orphaning_registry_write,
};
use rightkit_context_runtime::catalog::ContextCatalog;
use rightkit_context_runtime::ledger::limits::WorkBudget;
use rightkit_context_runtime::ledger::transcripts::{
    self, Citation, Manifest, Source, TxHit, TxQuery, MANIFEST_SCHEMA,
};
use rightkit_context_runtime::ledger::LedgerDb;
use rightkit_context_runtime::{digest, release_identity, PRODUCT_DIR_NAME};
use std::path::{Path, PathBuf};
use std::time::Duration;

fn check(ok: bool, what: &str) {
    if !ok {
        eprintln!("FAIL: {what}");
        std::process::exit(1);
    }
    println!("ok: {what}");
}

#[cfg(windows)]
const PROFILE_BASE_VAR: &str = "APPDATA";
#[cfg(not(windows))]
const PROFILE_BASE_VAR: &str = "HOME";

fn registry_with_root(root: &str) -> serde_json::Value {
    let mut bindings = serde_json::Map::new();
    bindings.insert(
        root.to_string(),
        serde_json::json!({"repository_id": "repo-r", "scope_id": "scope-r"}),
    );
    serde_json::json!({"schema_version": 1, "bindings": bindings})
}

#[cfg(windows)]
fn profile_fixture(unique: &str) -> (PathBuf, PathBuf) {
    let top = std::env::temp_dir().join(unique);
    let appdata = top
        .join("ClaudeProfiles")
        .join("qa")
        .join("AppData")
        .join("Roaming");
    std::fs::create_dir_all(&appdata).expect("create the profile folder");
    std::env::set_var("APPDATA", &appdata);
    (top.clone(), top)
}

#[cfg(not(windows))]
fn profile_fixture(unique: &str) -> (PathBuf, PathBuf) {
    std::env::set_var("HOME", "/");
    let account_registry = default_registry_path().expect("an account registry path");
    let account_home = account_registry
        .parent()
        .and_then(std::path::Path::parent)
        .expect("an account home")
        .to_path_buf();
    let profiles = account_home.join("ClaudeProfiles");
    let profile_home = profiles.join(unique);
    std::fs::create_dir_all(&profile_home).expect("create the profile folder");
    std::env::set_var("HOME", &profile_home);
    (profile_home, profiles)
}

fn orphaning_write_without_qa_override() {
    std::env::remove_var("RIGHTKIT_CONTEXT_PROJECT_REGISTRY");
    #[cfg(unix)]
    std::env::remove_var("APPDATA");
    let unique = format!(
        "rk-ctx-orphan-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|elapsed| elapsed.as_nanos())
            .unwrap_or(0)
    );
    let (remove_all, remove_if_empty) = profile_fixture(&unique);

    let account_registry = default_registry_path().expect("an account registry path");
    let profile_base = std::env::var_os(PROFILE_BASE_VAR).expect("the profile base variable");
    let profile_registry = PathBuf::from(profile_base)
        .join("Cortex")
        .join("project-registry.json");
    check(
        account_registry != profile_registry,
        "the account and profile registries are two different files",
    );

    let profile_dir = profile_registry
        .parent()
        .expect("a profile registry folder");
    std::fs::create_dir_all(profile_dir).expect("create the profile registry folder");
    std::fs::write(
        &profile_registry,
        registry_with_root("/qa/root-a").to_string(),
    )
    .expect("write the profile registry");

    check(
        refuse_orphaning_registry_write(&account_registry, &registry_with_root("/qa/root-a"))
            .is_ok(),
        "an account registry that keeps the profile binding is accepted",
    );
    let denial =
        refuse_orphaning_registry_write(&account_registry, &registry_with_root("/qa/root-b"))
            .expect_err("a rebind that orphans the profile binding is refused");
    check(
        denial.detail().contains("profile_registry_orphaned"),
        "the orphaning rebind is refused as profile_registry_orphaned",
    );

    std::fs::remove_file(&profile_registry).expect("remove the profile registry");
    check(
        refuse_orphaning_registry_write(&account_registry, &registry_with_root("/qa/root-b"))
            .is_ok(),
        "no profile registry file leaves the write accepted",
    );

    let _ = std::fs::remove_dir_all(&remove_all);
    let _ = std::fs::remove_dir(&remove_if_empty);
}

const CLAUDE_SCOPE: &str = "claude-qa";
const CLAUDE_SOURCE: &str = "claude-qa-source";

fn claude_fixture_lines() -> Vec<String> {
    let stamp = "2026-01-02T03:04:05.000Z";
    [
        serde_json::json!({
            "type": "user", "sessionId": "sess-qa-1", "uuid": "u1", "parentUuid": null,
            "timestamp": stamp, "cwd": "/qa/proj", "gitBranch": "main",
            "message": {"role": "user", "content": "please summarise the quokkareport"}
        }),
        serde_json::json!({
            "type": "user", "sessionId": "sess-qa-1", "uuid": "u2", "parentUuid": "u1",
            "timestamp": stamp, "isMeta": true,
            "message": {"role": "user", "content": "metaonlymarker"}
        }),
        serde_json::json!({
            "type": "assistant", "sessionId": "sess-qa-1", "uuid": "a1", "parentUuid": "u1",
            "timestamp": stamp,
            "message": {"role": "assistant", "content": [
                {"type": "text", "text": "the zephyrquartz finding is stable"},
                {"type": "tool_use", "id": "tu1", "name": "Read",
                 "input": {"command": "toolcallmarker"}}
            ]}
        }),
        serde_json::json!({
            "type": "user", "sessionId": "sess-qa-1", "uuid": "u3", "parentUuid": "a1",
            "timestamp": stamp,
            "message": {"role": "user", "content": [
                {"type": "tool_result", "tool_use_id": "tu1", "content": "toolresultmarker output"}
            ]}
        }),
        serde_json::json!({
            "type": "assistant", "sessionId": "sess-qa-1", "uuid": "a2", "parentUuid": "u1",
            "timestamp": stamp, "isSidechain": true,
            "message": {"role": "assistant", "content": [
                {"type": "text", "text": "sidechainmarker branch"}
            ]}
        }),
    ]
    .iter()
    .map(serde_json::Value::to_string)
    .collect()
}

fn claude_search(db: &LedgerDb, manifest: &Path, word: &str) -> Vec<TxHit> {
    let query = TxQuery {
        scopes: vec![CLAUDE_SCOPE.to_string()],
        text: word.to_string(),
        limit: 10,
        ..Default::default()
    };
    transcripts::search(
        db,
        manifest,
        &query,
        &WorkBudget::bounded(Duration::from_secs(60)),
    )
    .expect("a Claude transcript search")
    .hits
}

fn claude_transcript_citations() {
    let unique = format!(
        "rk-ctx-claude-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|elapsed| elapsed.as_nanos())
            .unwrap_or(0)
    );
    let top = std::env::temp_dir().join(unique);
    let source_dir = top.join("projects").join("proj");
    std::fs::create_dir_all(&source_dir).expect("create the Claude source folder");
    let session = source_dir.join("session-1.jsonl");
    let mut body = claude_fixture_lines().join("\n");
    body.push('\n');
    std::fs::write(&session, &body).expect("write the Claude session");

    let source_root = top.join("projects");
    let manifest_file = top.join("ledger-transcript-sources.json");
    std::fs::write(
        &manifest_file,
        serde_json::json!({
            "schema": MANIFEST_SCHEMA,
            "enabled": true,
            "sources": [{
                "id": CLAUDE_SOURCE, "device": "qa", "provider": "claude",
                "root": source_root.to_string_lossy(), "scope": CLAUDE_SCOPE
            }]
        })
        .to_string(),
    )
    .expect("write the transcript manifest");
    let manifest = transcripts::load_manifest(&manifest_file)
        .expect("a usable manifest")
        .expect("a manifest that is present");

    let db = LedgerDb::open(top.join("state").join("ledger-index.sqlite3"))
        .expect("open the ledger index");
    let catalog =
        ContextCatalog::open(top.join("state").join("catalog.sqlite3")).expect("open the catalog");
    let report = transcripts::maintain(
        &db,
        &catalog,
        &manifest_file,
        &WorkBudget::bounded(Duration::from_secs(60)),
    )
    .expect("a transcript sync");
    check(
        report.enabled && report.files_ingested == 1 && report.files_failed == 0,
        "the Claude session file is ingested",
    );
    check(
        report.skipped_hidden + report.skipped_instructions >= 1,
        "the isMeta line is counted as skipped",
    );

    check(
        claude_search(&db, &manifest_file, "metaonlymarker").is_empty(),
        "the isMeta line is not searchable",
    );
    check(
        claude_search(&db, &manifest_file, "toolcallmarker")
            .iter()
            .any(|hit| hit.role == "assistant"),
        "the tool_use block is searchable",
    );
    check(
        claude_search(&db, &manifest_file, "toolresultmarker")
            .iter()
            .any(|hit| hit.role == "tool"),
        "the tool_result block is searchable",
    );
    check(
        claude_search(&db, &manifest_file, "sidechainmarker")
            .iter()
            .any(|hit| !hit.on_current_path),
        "the sidechain line is stored off the current path",
    );
    check(
        claude_search(&db, &manifest_file, "quokkareport")
            .iter()
            .any(|hit| hit.role == "user" && hit.provider == "claude"),
        "the user text message is searchable",
    );

    let hits = claude_search(&db, &manifest_file, "zephyrquartz");
    check(
        hits.len() == 1 && hits[0].role == "assistant" && hits[0].provider == "claude",
        "the distinctive assistant message is found once",
    );
    let citation = hits[0]
        .citations
        .first()
        .expect("the hit carries a citation");
    check(
        citation.source_id == CLAUDE_SOURCE && !citation.source_gone,
        "the citation names the Claude source",
    );
    check(
        transcripts::verify_citation(&manifest, &citation.source_id, citation) == Ok(true),
        "the citation verifies against the untouched session file",
    );

    let tampered = body.replace("zephyrquartz", "zephyrquartx");
    check(
        tampered.len() == body.len() && tampered != body,
        "the tampered session keeps its byte length",
    );
    std::fs::write(&session, &tampered).expect("tamper with the Claude session");
    check(
        transcripts::verify_citation(&manifest, &citation.source_id, citation) == Ok(false),
        "the citation no longer verifies after the line is edited",
    );

    let unknown = Manifest {
        schema: MANIFEST_SCHEMA.to_string(),
        enabled: true,
        sources: vec![Source {
            id: "unknown-provider".to_string(),
            device: "qa".to_string(),
            provider: "unknown".to_string(),
            root: source_root.to_string_lossy().into_owned(),
            scope: CLAUDE_SCOPE.to_string(),
        }],
        revoked: Vec::new(),
    };
    let probe = Citation {
        device: "qa".to_string(),
        source_id: "unknown-provider".to_string(),
        rel_path: citation.rel_path.clone(),
        byte_start: citation.byte_start,
        byte_end: citation.byte_end,
        locator: citation.locator.clone(),
        raw_sha256: citation.raw_sha256.clone(),
        source_gone: false,
    };
    check(
        transcripts::verify_citation(&unknown, "unknown-provider", &probe)
            == Err("ledger_transcript_provider_unsupported".to_string()),
        "an unknown provider is refused as ledger_transcript_provider_unsupported",
    );

    drop(catalog);
    drop(db);
    let _ = std::fs::remove_dir_all(&top);
}

fn main() {
    check(
        release_identity::release_generation().starts_with("sha256:"),
        "a release generation is reported",
    );
    println!(
        "ok: release identity source is {}",
        release_identity::source_kind()
    );
    check(
        !PRODUCT_DIR_NAME.is_empty(),
        "the on-disk product folder name is published",
    );
    check(
        digest::digest_str("x") == digest::digest_bytes(b"x"),
        "string and byte digests agree",
    );
    orphaning_write_without_qa_override();
    claude_transcript_citations();
    println!("rightkit-context-runtime consumer: all checks passed");
}
