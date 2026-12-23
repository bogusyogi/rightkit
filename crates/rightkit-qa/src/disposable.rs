//! A disposable target for a journey that writes. The test creates a fresh data folder itself and passes its path to the
//! engine and the app through one environment key. The target counts as disposable only when the engine's own `doctor`
//! answer names the tester identity and a data root inside that folder. No flag or environment switch says "this is a
//! test". Every other answer is an error, so a journey stops before anything is typed or written.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use serde_json::Value;

use crate::engine::{CliOptions, EngineTarget};
use crate::process::Tracker;

static COUNTER: AtomicU64 = AtomicU64::new(0);

/// A data folder this test created. Creation fails when the name exists, so no earlier folder is ever adopted.
#[derive(Debug)]
pub struct Disposable {
    root: PathBuf,
}

impl Disposable {
    /// A new empty folder under `parent`. The name carries the clock, the process id and a counter.
    pub fn create(parent: &Path, label: &str) -> Result<Disposable, String> {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |d| d.as_nanos());
        let count = COUNTER.fetch_add(1, Ordering::Relaxed);
        let root = parent.join(format!(
            "disposable-{label}-{nanos:x}-{}-{count}",
            std::process::id()
        ));
        std::fs::create_dir(&root)
            .map_err(|error| format!("create the disposable data folder: {error}"))?;
        Ok(Disposable { root })
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    /// The launch environment of the engine and the app: the one key that names this folder.
    pub fn env(&self, key: &str) -> Vec<(String, String)> {
        vec![(key.to_owned(), self.root.display().to_string())]
    }
}

/// What the app's tester build must report before its folder is trusted.
#[derive(Debug, Clone)]
pub struct IdentityProof<'a> {
    /// The environment key that names the data folder. Only the tester build reads it.
    pub env_key: &'a str,
    /// The `identity` the tester build's `doctor` reports.
    pub identity: &'a str,
    /// The engine arguments that run the one-shot `doctor`, which opens no user data.
    pub doctor_args: &'a [&'a str],
    /// The owner's real data folder, which the disposable folder must not overlap.
    pub real_data_root: &'a Path,
    pub timeout: Duration,
}

fn canonical(path: &Path) -> Result<PathBuf, String> {
    std::fs::canonicalize(path).map_err(|error| format!("resolve {}: {error}", path.display()))
}

/// Proves from the engine's own report that it serves the tester identity from inside `target`, and that `target` is
/// apart from the owner's real data folder.
pub fn prove(
    engine: &EngineTarget,
    target: &Disposable,
    proof: &IdentityProof<'_>,
    tracker: &Tracker,
) -> Result<(), String> {
    let opts = CliOptions {
        env: target.env(proof.env_key),
        timeout: Some(proof.timeout),
        ..Default::default()
    };
    let args: Vec<String> = proof
        .doctor_args
        .iter()
        .map(|arg| (*arg).to_owned())
        .collect();
    let reply = engine
        .cli(&args, &opts, tracker)
        .map_err(|error| format!("run the engine's doctor: {error}"))?;
    judge(reply.code, &reply.json, target, proof)
}

fn judge(
    code: Option<i32>,
    reply: &Value,
    target: &Disposable,
    proof: &IdentityProof<'_>,
) -> Result<(), String> {
    if code != Some(0) {
        return Err(format!(
            "BLOCKED: the engine's doctor exited with {code:?}; nothing was typed or written"
        ));
    }
    let identity = reply
        .get("identity")
        .and_then(Value::as_str)
        .unwrap_or_default();
    if identity != proof.identity {
        return Err(format!(
            "BLOCKED: the engine reports no tester identity ({identity:?}, need {:?}); \
             the installed engine ignores {} and would use the owner's real data; nothing was typed or written",
            proof.identity, proof.env_key
        ));
    }
    let reported = reply
        .get("app_data")
        .and_then(Value::as_str)
        .ok_or_else(|| {
            "BLOCKED: the engine's doctor names no data root; nothing was written".to_owned()
        })?;
    let root = canonical(target.root())?;
    let data = canonical(Path::new(reported))?;
    if !data.starts_with(&root) {
        return Err(
            "BLOCKED: the engine's data root is not the disposable folder; nothing was written"
                .to_owned(),
        );
    }
    let real = canonical(proof.real_data_root)?;
    if root.starts_with(&real) || real.starts_with(&root) {
        return Err(
            "BLOCKED: the disposable folder overlaps the owner's real data; nothing was written"
                .to_owned(),
        );
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn only_the_tester_identity_inside_the_folder_and_apart_from_real_data_passes() {
        let base = Disposable::create(&std::env::temp_dir(), "test-base").unwrap();
        let target = Disposable::create(base.root(), "target").unwrap();
        let real = Disposable::create(base.root(), "real").unwrap();
        let proof = IdentityProof {
            env_key: "QA_ROOT",
            identity: "tester",
            doctor_args: &["doctor"],
            real_data_root: real.root(),
            timeout: Duration::from_secs(1),
        };
        let inside = json!({"identity": "tester", "app_data": target.root()});
        judge(Some(0), &inside, &target, &proof).unwrap();

        assert!(judge(Some(1), &inside, &target, &proof).is_err());
        assert!(judge(None, &inside, &target, &proof).is_err());
        let other = json!({"identity": "shipped", "app_data": target.root()});
        assert!(judge(Some(0), &other, &target, &proof).is_err());
        let unnamed = json!({"identity": "tester"});
        assert!(judge(Some(0), &unnamed, &target, &proof).is_err());
        let outside = json!({"identity": "tester", "app_data": real.root()});
        assert!(judge(Some(0), &outside, &target, &proof).is_err());
        let overlapping = IdentityProof {
            real_data_root: base.root(),
            ..proof.clone()
        };
        assert!(judge(Some(0), &inside, &target, &overlapping).is_err());
        std::fs::remove_dir_all(base.root()).unwrap();
    }
}
