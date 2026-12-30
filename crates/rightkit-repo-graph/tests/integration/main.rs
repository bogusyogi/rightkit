//! The one integration test binary of this crate.
//!
//! The state root is set once per process and some journeys set environment variables, so every
//! test runs alone in a child process of this binary.
mod bounded_answers;
mod construction_queue;
mod dirty_overlay_scope;
mod e2e_repo_intelligence;
mod file_inputs;
mod findings_bound;
mod generation_cache_policy;
mod grammar_catalog;
mod hybrid_task_seeds;
mod incremental_equivalence;
mod native_watch;
mod offline_scip_facts;
mod older_store;
mod one_source_policy;
mod orientation_populated;
mod package_pin_bridge;
mod paging_receipts;
mod prune_orphaned_graphs;
mod refresh_matches_build;
mod refresh_resume;
mod refresh_runs_again;
mod refresh_rust_inputs;
mod refresh_transient_paths;
mod repo_journeys;
mod rust_imports;
mod search_ranking;
mod secret_and_excluded_scope;
mod service_last_error;
mod status_during_rebuild;
mod watch_transient_noise;

/// True in the child that runs `name` by itself. The parent starts that child, requires that it
/// ran exactly this one test and passed, and returns false.
fn alone(name: &str) -> bool {
    const ALONE: &str = "RK_REPO_GRAPH_TEST_ALONE";
    let name = name.split_once("::").expect("a test inside a module").1;
    if std::env::var(ALONE).is_ok_and(|running| running == name) {
        return true;
    }
    let _turn = Turn::take(name.split_once("::").map_or(name, |(module, _)| module));
    let output = std::process::Command::new(std::env::current_exe().expect("test binary"))
        .args(["--exact", name, "--test-threads=1", "--include-ignored"])
        .env(ALONE, name)
        .output()
        .expect("start the test alone");
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(
        output.status.success() && stdout.contains("test result: ok. 1 passed"),
        "{name} alone: {}\n{stdout}\n{}",
        output.status,
        String::from_utf8_lossy(&output.stderr)
    );
    false
}

/// The modules whose tests also run one at a time. A lock inside a test is held by its child
/// process only, so it cannot keep two children apart.
const ONE_AT_A_TIME: [&str; 3] = [
    "construction_queue",
    "e2e_repo_intelligence",
    "repo_journeys",
];

/// The module whose children run now, and how many of them.
static RUNNING: std::sync::Mutex<(String, usize)> = std::sync::Mutex::new((String::new(), 0));
static TURN_ENDED: std::sync::Condvar = std::sync::Condvar::new();

/// One module's children run at a time, as when each module was a program of its own. The journeys
/// check real deadlines, which every module's children at once would exceed.
struct Turn;

impl Turn {
    fn take(module: &str) -> Self {
        let mut running = RUNNING
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        while running.1 > 0 && (running.0 != module || ONE_AT_A_TIME.contains(&module)) {
            running = TURN_ENDED
                .wait(running)
                .unwrap_or_else(std::sync::PoisonError::into_inner);
        }
        if running.1 == 0 {
            running.0 = module.to_owned();
        }
        running.1 += 1;
        Self
    }
}

impl Drop for Turn {
    fn drop(&mut self) {
        let mut running = RUNNING
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        running.1 -= 1;
        TURN_ENDED.notify_all();
    }
}
mod unsupported_store;
