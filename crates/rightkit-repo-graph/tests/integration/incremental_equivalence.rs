//! Engine-level property test of incremental equivalence (Blueprint work order 02.10), repaired
//! under proposal 9 (orthic#36, reviewer 10 December 2026).
//!
//! Seeded edit sequences (24 seeds, five edits each) are applied to a copy of the fixture tree,
//! committed, and refreshed one edit at a time. After each sequence the refreshed store must equal
//! a full build of the same tree, row for row (see [`dump`]). The test fails when the dependents
//! rule (resolve set rule 2) is removed.
//!
//! What was wrong before: the store sat inside the repository (`.agent/blueprint`), so the "fresh"
//! copy carried the refreshed store with it and the comparison could not fail; and every step ran
//! in one process, where a refresh can start from the generation the build left in memory. Now
//! the store lives under a state root outside the tree, one per process, and each build and
//! refresh runs in its own process (this test binary re-run for one step), as Membrane runs them.

use std::fs;
use std::path::{Path, PathBuf};

use rightkit_db::rusqlite::{Connection, OpenFlags};
use rightkit_repo_graph::graph_dir::graph_db_path;
use rightkit_repo_graph::{cli, model::Operation};

/// Seeds whose edit sequences together hold every edit kind, every first edit and every ordered
/// pair of neighbouring kinds that seeds 1 to 24 produce, at half their cost.
const SEEDS: [u64; 12] = [1, 3, 4, 6, 9, 11, 13, 15, 16, 19, 20, 21];
const STEPS: usize = 5;
const STEP: &str = "RK_EQ_STEP";
const ROOT: &str = "RK_EQ_ROOT";
const STATE: &str = "RK_EQ_STATE";

fn fixture() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/incremental_proof/tree")
}

fn copy_tree(from: &Path, to: &Path) {
    fs::create_dir_all(to).expect("create destination");
    for entry in fs::read_dir(from).expect("read source") {
        let entry = entry.expect("entry");
        let target = to.join(entry.file_name());
        if entry.file_type().expect("file type").is_dir() {
            copy_tree(&entry.path(), &target);
        } else {
            fs::copy(entry.path(), target).expect("copy file");
        }
    }
}

/// Small deterministic generator, so a failing seed replays.
struct Lcg(u64);

impl Lcg {
    fn next(&mut self) -> u64 {
        self.0 = self
            .0
            .wrapping_mul(6364136223846793005)
            .wrapping_add(1442695040888963407);
        self.0 >> 33
    }
}

fn apply_edit(root: &Path, rng: &mut Lcg, step: usize) {
    let kind = rng.next() % 6;
    let shapes = root.join("src/shapes.rs");
    let dog = root.join("py/dog.py");
    let store = root.join("web/store.ts");
    match kind {
        0 => {
            let text = fs::read_to_string(&shapes).expect("read shapes");
            fs::write(
                &shapes,
                text.replace(
                    "self.side * self.side",
                    &format!("self.side * self.side + {step}.0"),
                ),
            )
            .expect("body edit");
        }
        1 => {
            let text = fs::read_to_string(&shapes).expect("read shapes");
            fs::write(
                &shapes,
                text.replace(
                    "fn area(&self) -> f64;",
                    &format!("fn area(&self) -> f64;\n    fn name{step}(&self) -> f64 {{ 0.0 }}"),
                ),
            )
            .expect("signature edit");
        }
        2 => {
            fs::write(
                root.join(format!("py/extra{step}.py")),
                "from base import helper\n\n\ndef extra():\n    return helper(1)\n",
            )
            .expect("add caller");
        }
        3 => {
            let text = fs::read_to_string(&dog).expect("read dog");
            fs::write(&dog, text.replace("helper(\"woof\")", "helper(\"bark\")"))
                .expect("python body edit");
        }
        4 => {
            let text = fs::read_to_string(&store).expect("read store");
            fs::write(
                &store,
                text.replace(
                    "get(key: string) {",
                    "get(key: string): string | undefined {",
                ),
            )
            .expect("annotate return type");
        }
        _ => {
            let extra = root.join(format!("py/extra{}.py", step.saturating_sub(1)));
            if extra.exists() {
                fs::remove_file(extra).expect("delete file");
            } else {
                fs::write(
                    root.join(format!("web/note{step}.ts")),
                    "export const note = 1;\n",
                )
                .expect("add file");
            }
        }
    }
}

fn git(root: &Path, args: &[&str]) {
    let status = std::process::Command::new("git")
        .arg("-C")
        .arg(root)
        .args(["-c", "user.name=eq", "-c", "user.email=eq@example.invalid"])
        // Byte-exact fixtures: never let a host `core.autocrlf` rewrite line endings.
        .args(["-c", "core.autocrlf=false"])
        .args(args)
        .status()
        .expect("run git");
    assert!(status.success(), "git {args:?} failed");
}

fn commit(root: &Path, message: &str) {
    git(root, &["add", "-A"]);
    git(root, &["commit", "-q", "--allow-empty", "-m", message]);
}

/// Runs one Blueprint operation on `root` in a fresh process, with the graph store under `state`.
fn step(operation: &str, root: &Path, state: &Path) {
    let output = std::process::Command::new(std::env::current_exe().expect("test binary"))
        .args([
            "--exact",
            "incremental_equivalence::equivalence_child_step",
            "--nocapture",
            "--test-threads=1",
        ])
        .env(STEP, operation)
        .env(ROOT, root)
        .env(STATE, state)
        .output()
        .expect("run child step");
    assert!(
        output.status.success(),
        "{operation} step failed: {}{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
}

/// The child side of [`step`]; does nothing when run as an ordinary test.
#[test]
fn equivalence_child_step() {
    let (Ok(operation), Ok(root), Ok(state)) = (
        std::env::var(STEP),
        std::env::var(ROOT),
        std::env::var(STATE),
    ) else {
        return;
    };
    assert!(rightkit_repo_graph::graph_dir::set_state_root(
        PathBuf::from(state)
    ));
    match operation.as_str() {
        "build" => {
            let response = cli::run_one_shot("eq-build", Operation::Build, root, Some(60_000));
            assert!(response.ok, "build failed");
        }
        "refresh" => {
            cli::manual_refresh(root, Some(30_000)).expect("incremental refresh");
        }
        other => panic!("unknown step {other}"),
    }
}

/// One graph state root for this test process: the store location is set once per process.
fn state_dir() -> PathBuf {
    static STATE_DIR: std::sync::OnceLock<PathBuf> = std::sync::OnceLock::new();
    STATE_DIR.get_or_init(|| scratch("state")).clone()
}

fn scratch(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("rk-equivalence-{}-{name}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).expect("scratch dir");
    dir
}

/// Generation ids name the store's own build and differ between any two builds by design; every
/// other field must be equal.
fn without_generation(value: serde_json::Value) -> serde_json::Value {
    match value {
        serde_json::Value::Object(map) => serde_json::Value::Object(
            map.into_iter()
                .filter(|(key, _)| key != "generationId")
                .map(|(key, value)| (key, without_generation(value)))
                .collect(),
        ),
        serde_json::Value::Array(items) => {
            serde_json::Value::Array(items.into_iter().map(without_generation).collect())
        }
        other => other,
    }
}

/// Every row of `symbols`, `edges` and `files`, each with its table's primary key first (`id`,
/// `id`, `path`), so no two rows of one table can be the same line. Symbols carry kind, name,
/// qualified name, path, labels and evidence; edges carry kind, source, target, `resolved`,
/// confidence tier and evidence; files carry the digest, language, provider and parse status.
/// Evidence is compared as content, with generation ids removed.
fn dump(root: &Path, state: &Path) -> Vec<String> {
    assert!(rightkit_repo_graph::graph_dir::set_state_root(
        state.to_path_buf()
    ));
    let connection =
        Connection::open_with_flags(graph_db_path(root), OpenFlags::SQLITE_OPEN_READ_ONLY)
            .expect("open store read-only");
    let marker = root.to_string_lossy().replace('\\', "/");
    let mut lines = Vec::new();
    for (table, key_count, sql) in [
        (
            "symbol",
            "SELECT COUNT(*), COUNT(DISTINCT id) FROM symbols",
            "SELECT id, kind || '|' || name || '|' || qualified_name || '|' || path || '|' || labels, evidence FROM symbols",
        ),
        (
            "edge",
            "SELECT COUNT(*), COUNT(DISTINCT id) FROM edges",
            "SELECT id, kind || '|' || source || '|' || COALESCE(target, '') || '|' || resolved || '|' || COALESCE(confidence_tier, ''), evidence FROM edges",
        ),
        (
            "file",
            "SELECT COUNT(*), COUNT(DISTINCT path) FROM files",
            "SELECT path, COALESCE(content_hash, '') || '|' || COALESCE(language, '') || '|' || COALESCE(provider, '') || '|' || COALESCE(parse_status, ''), '[]' FROM files",
        ),
    ] {
        let (rows, keys): (i64, i64) = connection
            .query_row(key_count, [], |row| Ok((row.get(0)?, row.get(1)?)))
            .expect("count rows");
        assert_eq!(rows, keys, "{table}: a primary key repeats, so the dump would hide a duplicate");
        let mut statement = connection.prepare(sql).expect("prepare dump");
        let found = statement
            .query_map([], |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, String>(1)?,
                    row.get::<_, String>(2)?,
                ))
            })
            .expect("query dump");
        for row in found {
            let (key, fields, evidence) = row.expect("row");
            let evidence = serde_json::from_str::<serde_json::Value>(&evidence)
                .map(without_generation)
                .map(|value| value.to_string())
                .unwrap_or(evidence);
            lines.push(format!("{table}|{key}|{fields}|{evidence}").replace(&marker, ""));
        }
    }
    lines.sort();
    lines
}

#[test]
fn refreshed_store_equals_a_fresh_build() {
    if !crate::alone(concat!(
        module_path!(),
        "::refreshed_store_equals_a_fresh_build"
    )) {
        return;
    }
    let state = state_dir();
    for seed in SEEDS {
        let live = scratch(&format!("live-{seed}"));
        copy_tree(&fixture(), &live);
        git(&live, &["init", "-q"]);
        commit(&live, "fixture");
        step("build", &live, &state);
        let mut rng = Lcg(seed);
        for edit in 0..STEPS {
            apply_edit(&live, &mut rng, edit);
            commit(&live, &format!("seed {seed} edit {edit}"));
            step("refresh", &live, &state);
        }
        let fresh = scratch(&format!("fresh-{seed}"));
        let status = std::process::Command::new("git")
            // Per-process override so the clone checks out the committed bytes unchanged.
            .args(["-c", "core.autocrlf=false", "clone", "-q"])
            .arg(&live)
            .arg(&fresh)
            .status()
            .expect("run git clone");
        assert!(status.success(), "git clone of the edited tree failed");
        step("build", &fresh, &state);
        assert_eq!(
            dump(&live, &state),
            dump(&fresh, &state),
            "seed {seed}: the refreshed store differs from a full build of the same tree"
        );
        let _ = fs::remove_dir_all(&live);
        let _ = fs::remove_dir_all(&fresh);
    }
}
