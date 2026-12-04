//! Engine-level property test of incremental equivalence (Blueprint work order 02.10).
//!
//! Seeded edit sequences are applied to a copy of the fixture tree and refreshed one edit at a
//! time. After each sequence the refreshed store's canonical dump must equal a fresh build of the
//! same tree. The test fails when the dependents rule (resolve set rule 2) is removed. It is
//! written to the 4 December pack and has not been run.

use std::fs;
use std::path::{Path, PathBuf};

use rightkit_db::rusqlite::Connection;
use rightkit_repo_graph::graph_dir::graph_db_path;
use rightkit_repo_graph::{cli, model::Operation};

const SEEDS: u64 = 24;
const STEPS: usize = 5;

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

fn canonical_dump(root: &Path) -> Vec<String> {
    let db = graph_db_path(root);
    let connection =
        Connection::open_with_flags(&db, rightkit_db::rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY)
            .expect("open store read-only");
    let mut lines = Vec::new();
    for (label, sql) in [
        (
            "symbol",
            "SELECT id || '|' || kind || '|' || name || '|' || path FROM symbols",
        ),
        (
            "edge",
            "SELECT id || '|' || kind || '|' || source || '|' || COALESCE(target, '') FROM edges",
        ),
        ("file", "SELECT path || '|' || content_hash FROM files"),
    ] {
        let mut statement = connection.prepare(sql).expect("prepare dump");
        let rows = statement
            .query_map([], |row| row.get::<_, String>(0))
            .expect("query dump");
        for row in rows {
            lines.push(format!("{label}:{}", row.expect("row")));
        }
    }
    lines.sort();
    lines
}

fn scratch(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("rk-equivalence-{}-{name}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).expect("scratch dir");
    dir
}

#[test]
fn refreshed_store_equals_a_fresh_build() {
    for seed in 1..=SEEDS {
        let live = scratch(&format!("live-{seed}"));
        copy_tree(&fixture(), &live);
        let live_root = live.to_string_lossy().into_owned();
        cli::run_one_shot("eq-build", Operation::Build, live_root.clone(), None);
        let mut rng = Lcg(seed);
        for step in 0..STEPS {
            apply_edit(&live, &mut rng, step);
            cli::manual_refresh(live_root.clone(), None).expect("incremental refresh");
        }
        let fresh = scratch(&format!("fresh-{seed}"));
        copy_tree(&live, &fresh);
        cli::run_one_shot(
            "eq-fresh",
            Operation::Build,
            fresh.to_string_lossy().into_owned(),
            None,
        );
        let refreshed = canonical_dump(&live);
        let rebuilt = canonical_dump(&fresh);
        let strip = |lines: Vec<String>, root: &Path| -> Vec<String> {
            let marker = root.to_string_lossy().replace('\\', "/");
            lines
                .into_iter()
                .map(|line| line.replace(&marker, ""))
                .collect()
        };
        assert_eq!(
            strip(refreshed, &live),
            strip(rebuilt, &fresh),
            "seed {seed}: the refreshed store differs from a fresh build"
        );
        let _ = fs::remove_dir_all(&live);
        let _ = fs::remove_dir_all(&fresh);
    }
}
