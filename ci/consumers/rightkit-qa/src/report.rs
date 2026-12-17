// The runner the 26a and 26b scenarios share: one PASS or FAIL line per scenario, a summary, and a
// non-zero exit when any scenario failed. A scenario that cannot run says why and fails; it is never
// skipped. TempDir is the scratch folder a scenario writes into, removed when it is dropped.
use std::fmt::Debug;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

#[derive(Default)]
pub struct Report {
    passed: u32,
    failed: u32,
    not_applicable: u32,
}

impl Report {
    pub fn new() -> Report {
        Report::default()
    }

    pub fn scenario(&mut self, name: &str, body: impl FnOnce() -> Result<(), String>) {
        match body() {
            Ok(()) => {
                self.passed += 1;
                println!("PASS {name}");
            }
            Err(why) => {
                self.failed += 1;
                println!("FAIL {name}: {why}");
            }
        }
    }

    /// A scenario this platform cannot host at all; said out loud, and not counted as a pass.
    #[cfg(not(target_os = "linux"))]
    pub fn not_applicable(&mut self, name: &str, why: &str) {
        self.not_applicable += 1;
        println!("N/A  {name}: {why}");
    }

    pub fn finish(self) {
        println!(
            "scenarios: {} passed, {} failed, {} not applicable",
            self.passed, self.failed, self.not_applicable
        );
        if self.failed > 0 {
            eprintln!("FAIL: {} scenario(s) failed", self.failed);
            std::process::exit(1);
        }
    }
}

pub fn ensure(ok: bool, why: impl FnOnce() -> String) -> Result<(), String> {
    if ok {
        Ok(())
    } else {
        Err(why())
    }
}

pub fn expect_eq<T: PartialEq + Debug>(what: &str, got: T, want: T) -> Result<(), String> {
    if got == want {
        Ok(())
    } else {
        Err(format!("{what}: got {got:?}, wanted {want:?}"))
    }
}

pub struct TempDir(PathBuf);

impl TempDir {
    pub fn new(label: &str) -> Result<TempDir, String> {
        let base = std::fs::canonicalize(std::env::temp_dir())
            .map_err(|e| format!("system temp directory: {e}"))?;
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let path = base.join(format!("{label}-{}-{nanos}", std::process::id()));
        std::fs::create_dir_all(&path).map_err(|e| format!("create {}: {e}", path.display()))?;
        Ok(TempDir(path))
    }

    pub fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}
