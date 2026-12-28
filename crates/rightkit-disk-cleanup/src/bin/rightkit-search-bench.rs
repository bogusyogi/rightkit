//! File-search benchmark: scans a seeded scratch folder, searches the saved scan with a fresh
//! process per cold run and one loaded process for warm runs, checks every answer against the
//! files it made and writes a JSON receipt.
//!
//! `rightkit-search-bench [--files N] [--seed N] [--runs N] [--out FILE]`; the same command on
//! every system. It exits 1 when an answer was wrong.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use rightkit_disk_cleanup::model::ScanReport;
use rightkit_disk_cleanup::storage_index::{Config, Host, StorageIndex};
use rightkit_disk_cleanup::storage_search::Search;
use serde_json::{Value, json};

const USAGE: &str = "rightkit-search-bench [--files N] [--seed N] [--runs N] [--out FILE]";
const NAMES_FILE: &str = "names.bin";
const LARGE: u64 = 32 * 1024;
const LIMIT: usize = 100;

struct Query {
    name: &'static str,
    needle: &'static str,
    extension: Option<&'static str>,
    min_bytes: Option<u64>,
}

const fn query(name: &'static str, needle: &'static str) -> Query {
    Query {
        name,
        needle,
        extension: None,
        min_bytes: None,
    }
}

const QUERIES: [Query; 6] = [
    query("name", "quarterly"),
    Query {
        extension: Some("mov"),
        ..query("extension", "")
    },
    Query {
        extension: Some("pdf"),
        ..query("name-and-extension", "report")
    },
    Query {
        min_bytes: Some(LARGE),
        ..query("size-bound", "archive")
    },
    query("no-match", "nowhere-to-be-found"),
    query("over-the-limit", "filler"),
];

/// One file of the corpus: its path below the scanned folder, `/` separated, and its length.
struct Planned {
    path: String,
    len: u64,
}

fn corpus(files: usize, seed: u64) -> Vec<Planned> {
    let mut state = seed;
    let mut next = move |below: u64| {
        state = state.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let mut mixed = state;
        mixed = (mixed ^ (mixed >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        mixed = (mixed ^ (mixed >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        (mixed ^ (mixed >> 31)) % below
    };
    let mut planned = Vec::new();
    let mut add = |name: String, len: u64, next: &mut dyn FnMut(u64) -> u64| {
        let path = format!("d{:02}/s{}/{name}", next(20), next(5));
        planned.push(Planned { path, len });
    };
    for n in 0..12 {
        add(format!("Quarterly-{n:02}.txt"), 100, &mut next);
    }
    for n in 0..8 {
        add(format!("clip-{n:02}.MOV"), 200, &mut next);
        add(format!("clip-{n:02}.mp4"), 200, &mut next);
        add(format!("report-{n:02}.pdf"), 300, &mut next);
        add(format!("report-{n:02}.txt"), 300, &mut next);
    }
    for n in 0..5 {
        add(
            format!("archive-big-{n}.bin"),
            2 * LARGE + n * 4096,
            &mut next,
        );
    }
    for n in 0..20 {
        add(format!("archive-small-{n:02}.bin"), 100, &mut next);
    }
    let named = 12 + 8 * 4 + 5 + 20;
    for n in 0..files.saturating_sub(named) {
        let len = 1 + next(2000);
        add(format!("filler-{n:06}.dat"), len, &mut next);
    }
    planned
}

fn expected(planned: &[Planned], query: &Query) -> BTreeSet<String> {
    planned
        .iter()
        .filter(|file| {
            let name = file
                .path
                .rsplit('/')
                .next()
                .unwrap_or_default()
                .to_lowercase();
            name.contains(query.needle)
                && query
                    .extension
                    .is_none_or(|ext| name.ends_with(&format!(".{ext}")))
                && query.min_bytes.is_none_or(|min| file.len > min)
        })
        .map(|file| file.path.clone())
        .collect()
}

/// An answer is right when it holds only expected paths, each once, and as many as the limit
/// allows.
fn verdict(expected: &BTreeSet<String>, got: &[String]) -> Value {
    let found: BTreeSet<&String> = got.iter().collect();
    let unexpected = found
        .iter()
        .filter(|path| !expected.contains(**path))
        .count();
    let wanted = expected.len().min(LIMIT);
    let missing = wanted.saturating_sub(found.len() - unexpected);
    json!({
        "expected": wanted,
        "returned": got.len(),
        "missing": missing,
        "unexpected": unexpected,
        "correct": missing == 0 && unexpected == 0 && found.len() == got.len(),
    })
}

struct Bench(PathBuf);

impl Host for Bench {
    fn cache_dir(&self) -> PathBuf {
        self.0.join("cache")
    }
    fn home(&self) -> PathBuf {
        self.0.join("corpus")
    }
    fn root_label(&self, _root: &Path) -> String {
        "corpus".into()
    }
    fn scan_allowed(&self) -> Result<(), String> {
        Ok(())
    }
    fn log(&self, _line: &str) {}
    fn spawn_failed(&self, error: std::io::Error) {
        eprintln!("a search thread did not start: {error}");
    }
    fn saved_scan(&self, _root: &Path) -> Option<(ScanReport, u64)> {
        None
    }
}

fn open(base: &Path) -> &'static StorageIndex<Bench> {
    Box::leak(Box::new(StorageIndex::new(
        Bench(base.to_path_buf()),
        Config {
            format: 1,
            index_file: "index.bin",
            view_file: "view.json",
            names_file: NAMES_FILE,
            stale_file: "stale.json",
            interrupted_file: "interrupted.json",
            index_magic: *b"BNCH",
            index_version: 1,
            smaller_files: "Smaller files",
            saved_files: "Files",
            thread_prefix: "search-bench",
        },
    )))
}

struct Run {
    first_row_us: u64,
    complete_us: u64,
    paths: Vec<String>,
}

fn micros(duration: Duration) -> u64 {
    u64::try_from(duration.as_micros()).unwrap_or(u64::MAX)
}

/// One timed search. The answer arrives whole, so the first row is there when the call returns;
/// complete adds writing every row out as a host would send it.
fn search_once(
    store: &'static StorageIndex<Bench>,
    base: &Path,
    query: &Query,
    started: Instant,
) -> Result<Run, String> {
    let extensions = query.extension.map(|ext| vec![ext.to_string()]);
    let search = Search::new(query.needle, Some(LIMIT), extensions, query.min_bytes, None);
    let answer = store.search_live_first(&search, |_| None)?;
    let first_row = started.elapsed();
    serde_json::to_vec(&answer).map_err(|e| e.to_string())?;
    let complete = started.elapsed();
    let root = base.join("corpus");
    let paths = answer
        .rows
        .iter()
        .map(|row| {
            let below = row.path.strip_prefix(&root).unwrap_or(&row.path);
            below.to_string_lossy().replace('\\', "/")
        })
        .collect();
    Ok(Run {
        first_row_us: micros(first_row),
        complete_us: micros(complete),
        paths,
    })
}

fn cold_in_this_process(base: &Path, index: usize) -> Result<Run, String> {
    let query = QUERIES.get(index).ok_or("no such query")?;
    let started = Instant::now();
    search_once(open(base), base, query, started)
}

fn cold_in_a_new_process(base: &Path, index: usize) -> Result<Run, String> {
    let program = std::env::current_exe().map_err(|e| e.to_string())?;
    let output = Command::new(program)
        .arg("--cold-child")
        .arg(base)
        .arg(index.to_string())
        .output()
        .map_err(|e| format!("cold run did not start: {e}"))?;
    if !output.status.success() {
        return Err(String::from_utf8_lossy(&output.stderr).into_owned());
    }
    let reply: Value = serde_json::from_slice(&output.stdout).map_err(|e| e.to_string())?;
    let number = |key: &str| reply[key].as_u64().ok_or(format!("cold run gave no {key}"));
    Ok(Run {
        first_row_us: number("first_row_us")?,
        complete_us: number("complete_us")?,
        paths: serde_json::from_value(reply["paths"].clone()).map_err(|e| e.to_string())?,
    })
}

/// Nearest-rank percentiles, as `rightkit-bench` computes them.
fn percentiles(mut samples: Vec<u64>) -> Value {
    samples.sort_unstable();
    let at = |p: f64| {
        let index = (samples.len().saturating_sub(1) as f64 * p).round() as usize;
        samples.get(index).copied()
    };
    json!({"p50": at(0.50), "p95": at(0.95)})
}

fn times(runs: &[Run]) -> Value {
    json!({
        "first_row_us": percentiles(runs.iter().map(|run| run.first_row_us).collect()),
        "complete_us": percentiles(runs.iter().map(|run| run.complete_us).collect()),
    })
}

fn measure(
    base: &Path,
    files: usize,
    seed: u64,
    runs: usize,
    cold: fn(&Path, usize) -> Result<Run, String>,
) -> Result<Value, String> {
    let planned = corpus(files, seed);
    let root = base.join("corpus");
    std::fs::create_dir_all(base.join("cache")).map_err(|e| e.to_string())?;
    for file in &planned {
        let path = root.join(&file.path);
        let folder = path.parent().unwrap_or(&root);
        std::fs::create_dir_all(folder).map_err(|e| e.to_string())?;
        std::fs::write(&path, vec![b'x'; file.len as usize]).map_err(|e| e.to_string())?;
    }
    let store = open(base);
    let scanning = Instant::now();
    let ticket = store.scan_begin(Some(root.display().to_string()))?;
    store.scan_run(ticket, |_| {})?;
    let scan_ms = scanning.elapsed().as_millis() as u64;
    let waiting = Instant::now();
    while !base.join("cache").join(NAMES_FILE).exists() {
        if waiting.elapsed() > Duration::from_secs(60) {
            return Err("the scan was not saved within 60 s".into());
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    let mut queries = Vec::new();
    let mut all_correct = true;
    for (index, query) in QUERIES.iter().enumerate() {
        let expected = expected(&planned, query);
        let mut cold_runs = Vec::new();
        for _ in 0..runs {
            cold_runs.push(cold(base, index)?);
        }
        search_once(store, base, query, Instant::now())?;
        let mut warm_runs = Vec::new();
        for _ in 0..runs {
            warm_runs.push(search_once(store, base, query, Instant::now())?);
        }
        let wrong = cold_runs
            .iter()
            .chain(&warm_runs)
            .find(|run| verdict(&expected, &run.paths)["correct"] != json!(true));
        let shown = wrong.or(warm_runs.last()).ok_or("at least one run")?;
        all_correct &= wrong.is_none();
        queries.push(json!({
            "name": query.name,
            "answer": verdict(&expected, &shown.paths),
            "cold": times(&cold_runs),
            "warm": times(&warm_runs),
        }));
    }
    Ok(json!({
        "benchmark": "rightkit-disk-cleanup file search",
        "version": env!("CARGO_PKG_VERSION"),
        "os": std::env::consts::OS,
        "arch": std::env::consts::ARCH,
        "files": planned.len(),
        "seed": seed,
        "runs": runs,
        "source": "saved_scan",
        "cold_condition": "new process and index for each run; the OS file cache is not flushed",
        "first_row": "the answer returns whole, so this is when the search call returns",
        "scan_ms": scan_ms,
        "correct": all_correct,
        "queries": queries,
    }))
}

/// A new folder in the temporary folder, removed when dropped.
struct Scratch(PathBuf);

impl Scratch {
    fn new(label: &str) -> Result<Self, String> {
        let stamp = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |d| d.as_nanos());
        let dir = std::env::temp_dir().join(format!(
            "rk-search-bench-{label}-{}-{stamp}",
            std::process::id()
        ));
        std::fs::create_dir(&dir).map_err(|e| e.to_string())?;
        std::fs::canonicalize(&dir)
            .map(Self)
            .map_err(|e| e.to_string())
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        if let Err(error) = std::fs::remove_dir_all(&self.0) {
            eprintln!("the scratch folder was not removed: {error}");
        }
    }
}

fn run(arguments: &[String]) -> Result<bool, String> {
    if let [flag, base, index] = arguments
        && flag == "--cold-child"
    {
        let index = index.parse().map_err(|_| USAGE)?;
        let run = cold_in_this_process(Path::new(base), index)?;
        let reply = json!({
            "first_row_us": run.first_row_us,
            "complete_us": run.complete_us,
            "paths": run.paths,
        });
        println!("{reply}");
        return Ok(true);
    }
    let (mut files, mut seed, mut runs, mut out) = (10_000usize, 1u64, 10usize, None);
    for pair in arguments.chunks(2) {
        let [flag, value] = pair else {
            return Err(USAGE.into());
        };
        match flag.as_str() {
            "--files" => files = value.parse().map_err(|_| USAGE)?,
            "--seed" => seed = value.parse().map_err(|_| USAGE)?,
            "--runs" => runs = value.parse().map_err(|_| USAGE)?,
            "--out" => out = Some(PathBuf::from(value)),
            _ => return Err(USAGE.into()),
        }
    }
    if runs == 0 || files > 200_000 {
        return Err("runs must be at least 1 and files at most 200000".into());
    }
    let scratch = Scratch::new("run")?;
    let receipt = measure(&scratch.0, files, seed, runs, cold_in_a_new_process)?;
    let text = serde_json::to_string_pretty(&receipt).map_err(|e| e.to_string())?;
    match out {
        Some(path) => std::fs::write(path, text).map_err(|e| e.to_string())?,
        None => println!("{text}"),
    }
    Ok(receipt["correct"] == json!(true))
}

fn main() {
    let arguments: Vec<String> = std::env::args().skip(1).collect();
    let code = match run(&arguments) {
        Ok(true) => 0,
        Ok(false) => 1,
        Err(error) => {
            eprintln!("{error}");
            2
        }
    };
    std::process::exit(code);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_seeded_corpus_is_searched_correctly() {
        let scratch = Scratch::new("test").unwrap();
        let receipt = measure(&scratch.0, 400, 7, 1, cold_in_this_process).unwrap();
        assert_eq!(receipt["correct"], json!(true), "{receipt}");
        assert_eq!(receipt["queries"][3]["answer"]["returned"], 5);
    }

    #[test]
    fn a_missing_or_extra_row_is_not_correct() {
        let expected: BTreeSet<String> = ["a", "b"].map(String::from).into();
        let got = |paths: &[&str]| {
            let paths: Vec<String> = paths.iter().map(|p| (*p).to_string()).collect();
            verdict(&expected, &paths)["correct"] == json!(true)
        };
        assert!(got(&["b", "a"]));
        assert!(!got(&["a"]) && !got(&["a", "b", "c"]) && !got(&["a", "a"]));
    }
}
