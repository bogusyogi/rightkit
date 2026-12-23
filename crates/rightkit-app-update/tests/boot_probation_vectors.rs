//! The boot probation rules as steps in `boot_probation_vectors.json`. `@rightkit/app-update` runs the same file
//! against `createBootProbation`, so the two owners of one record cannot drift.

use std::path::PathBuf;

use rightkit_app_update::{BootDecision, BootProbation};
use serde_json::{json, Map, Value};

fn text<'a>(value: &'a Value, field: &str) -> &'a str {
    value[field].as_str().expect("a text field")
}

fn shown(decision: BootDecision) -> Value {
    match decision {
        BootDecision::None => json!({ "kind": "none" }),
        BootDecision::Stale => json!({ "kind": "stale" }),
        BootDecision::Probation {
            to_version,
            boot_attempts,
        } => json!({ "kind": "probation", "toVersion": to_version, "bootAttempts": boot_attempts }),
        BootDecision::ReinstallRequired(failure) => {
            let mut out = Map::new();
            out.insert("kind".into(), json!("reinstallRequired"));
            out.insert("failedVersion".into(), json!(failure.failed_version));
            out.insert("fromVersion".into(), json!(failure.from_version));
            out.insert("bootAttempts".into(), json!(failure.boot_attempts));
            if let Some(path) = failure.install_path {
                out.insert("installPath".into(), json!(path));
            }
            if let Some(stage) = failure.last_stage {
                out.insert("lastStage".into(), json!(stage));
            }
            Value::Object(out)
        }
    }
}

#[test]
fn every_shared_vector_holds() {
    let vectors: Vec<Value> =
        serde_json::from_str(include_str!("boot_probation_vectors.json")).expect("vectors");
    let dir = PathBuf::from(env!("CARGO_TARGET_TMPDIR"));
    for (index, vector) in vectors.iter().enumerate() {
        let name = text(vector, "name");
        let file = dir.join(format!(
            "boot-probation-{}-{index}.json",
            std::process::id()
        ));
        let attempts = vector["maxBootAttempts"].as_u64().expect("attempts") as u32;
        let probation = BootProbation::new(&file)
            .max_boot_attempts(attempts)
            .expect("attempts");
        for (at, step) in vector["steps"]
            .as_array()
            .expect("steps")
            .iter()
            .enumerate()
        {
            let place = format!("{name}, step {at}");
            if let Some(begin) = step.get("begin") {
                let begun = probation.begin(
                    text(begin, "from"),
                    text(begin, "to"),
                    begin.get("installPath").and_then(Value::as_str),
                );
                assert_eq!(begun.is_err(), step.get("refused").is_some(), "{place}");
            } else if let Some(version) = step.get("boot") {
                let decision = probation
                    .evaluate_boot(version.as_str().expect("version"))
                    .expect("evaluated");
                assert_eq!(shown(decision), step["expect"], "{place}");
            } else if let Some(record) = step.get("record") {
                std::fs::write(&file, record.to_string()).expect("record");
            } else if step.get("healthy").is_some() {
                probation.acknowledge_healthy().expect("acknowledged");
            } else {
                let stored = std::fs::read(&file).ok().map_or(Value::Null, |bytes| {
                    serde_json::from_slice(&bytes).expect("stored record")
                });
                assert_eq!(
                    &stored,
                    step.get("stored").expect("a known step"),
                    "{place}"
                );
            }
        }
        let _ = std::fs::remove_file(&file);
    }
}
