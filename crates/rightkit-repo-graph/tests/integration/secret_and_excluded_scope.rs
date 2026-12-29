//! A first build stores nothing from a secret file or a `.blueprintignore` excluded file, and an
//! answer's `answerLabel.scope` reports them as counts only (rightkit#2045).

use std::fs;
use std::path::{Path, PathBuf};

use rightkit_repo_graph::api::{BlueprintApi, BlueprintRequest, BlueprintResponse};
use rightkit_repo_graph::model::{Operation, MAX_BUILD_DEADLINE_MS, MAX_DEADLINE_MS};
use rightkit_repo_graph::{native_blueprint_operation, CancellationToken};
use serde_json::{json, Value};

/// Files that must be left out, each holding a marker found nowhere else.
const WITHHELD: &[(&str, &str)] = &[
    (".env.qzx9", "TOKEN_NAME=marker_env_7f3a\n"),
    ("config/secrets.json", "{\"k\": \"marker_secrets_91bd\"}\n"),
    (
        "src/schema_4411.gen.ts",
        "export function marker_generated_c2e8(): number {\n  return 1;\n}\n",
    ),
    (
        "evidence/run_5522.ts",
        "export function marker_evidence_a60f(): number {\n  return 2;\n}\n",
    ),
];

fn write(root: &Path, path: &str, text: &str) {
    let target = root.join(path);
    fs::create_dir_all(target.parent().expect("parent")).expect("create directory");
    fs::write(target, text).expect("write file");
}

fn git(root: &Path, args: &[&str]) {
    let status = std::process::Command::new("git")
        .arg("-C")
        .arg(root)
        .args(["-c", "user.name=rk", "-c", "user.email=rk@example.invalid"])
        .args(["-c", "commit.gpgsign=false"])
        .args(args)
        .status()
        .expect("run git");
    assert!(status.success(), "git {args:?} failed");
}

fn dispatch(root: &Path, method: Operation, input: Value) -> BlueprintResponse {
    let mut request = BlueprintRequest::new("scope", method, root.to_string_lossy().into_owned());
    request.deadline_ms = if method.is_build() {
        MAX_BUILD_DEADLINE_MS
    } else {
        MAX_DEADLINE_MS
    };
    for (key, value) in input.as_object().expect("input object") {
        request.input[key] = value.clone();
    }
    native_blueprint_operation().dispatch(request, CancellationToken::new())
}

/// The bytes of every file in the graph directory: the database, its WAL and the receipts.
fn stored_bytes(dir: &Path) -> Vec<u8> {
    let mut bytes = Vec::new();
    for entry in fs::read_dir(dir).expect("graph directory") {
        let path: PathBuf = entry.expect("entry").path();
        if path.is_dir() {
            bytes.extend(stored_bytes(&path));
        } else if let Ok(read) = fs::read(&path) {
            bytes.extend(read);
        }
        bytes.push(0);
    }
    bytes
}

fn holds(bytes: &[u8], needle: &str) -> bool {
    bytes
        .windows(needle.len())
        .any(|window| window == needle.as_bytes())
}

#[test]
fn secret_and_excluded_files_are_not_stored_and_scope_reports_only_counts() {
    if !crate::alone(concat!(
        module_path!(),
        "::secret_and_excluded_files_are_not_stored_and_scope_reports_only_counts"
    )) {
        return;
    }
    let root = std::env::temp_dir().join(format!("rk-scope-build-{}", std::process::id()));
    let _ = fs::remove_dir_all(&root);
    fs::create_dir_all(&root).expect("scratch dir");
    write(&root, ".blueprintignore", "evidence/\n*.gen.ts\n");
    write(
        &root,
        "src/kept.ts",
        "export function kept_symbol_d41a(): number {\n  return 0;\n}\n",
    );
    for (path, text) in WITHHELD {
        write(&root, path, text);
    }
    git(&root, &["init", "-q"]);
    git(&root, &["add", "-A", "-f"]);
    git(&root, &["commit", "-q", "-m", "seed"]);

    let built = dispatch(&root, Operation::Build, json!({}));
    assert!(built.ok, "build failed: {:?}", built.error);

    let connection = rightkit_db::rusqlite::Connection::open_with_flags(
        rightkit_repo_graph::graph_dir::graph_db_path(&root),
        rightkit_db::rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY,
    )
    .expect("open store read-only");
    let files: Vec<String> = connection
        .prepare("SELECT path FROM files")
        .expect("prepare")
        .query_map([], |row| row.get(0))
        .expect("query")
        .collect::<Result<_, _>>()
        .expect("paths");
    assert!(files.iter().any(|path| path == "src/kept.ts"), "{files:?}");
    for (path, _) in WITHHELD {
        assert!(!files.iter().any(|stored| stored == path), "{files:?}");
    }
    drop(connection);

    let bytes = stored_bytes(&rightkit_repo_graph::graph_dir::graph_dir(&root));
    assert!(
        holds(&bytes, "kept_symbol_d41a"),
        "the scan reads the store"
    );
    for marker in [
        "marker_env_7f3a",
        "marker_secrets_91bd",
        "marker_generated_c2e8",
        "marker_evidence_a60f",
    ] {
        assert!(!holds(&bytes, marker), "{marker} was stored");
    }

    let answer = dispatch(
        &root,
        Operation::Search,
        json!({"query": "kept_symbol_d41a"}),
    );
    assert!(answer.ok, "search failed: {:?}", answer.error);
    let scope = answer.result.expect("search answer")["answerLabel"]["scope"].clone();
    assert_eq!(scope["skipped"]["known"], json!(true), "{scope}");
    assert_eq!(scope["skipped"]["secretFiles"], json!(2), "{scope}");
    assert_eq!(scope["skipped"]["excludedFiles"], json!(1), "{scope}");
    assert_eq!(scope["skipped"]["excludedDirectories"], json!(1), "{scope}");
    let text = scope.to_string();
    for name in ["qzx9", "config/", "schema_4411", "run_5522"] {
        assert!(!text.contains(name), "scope names a skipped path: {text}");
    }
    let _ = fs::remove_dir_all(&root);
}
