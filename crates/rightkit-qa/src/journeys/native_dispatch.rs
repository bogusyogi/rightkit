//! Run one selected protocol-2 journey under the runner's existing lock,
//! deadline, process tracker, snapshot and pre/post binary checks.
use super::adapter::{self, JourneyResult, Record, Selection};
use super::bridge::{BridgeEnv, BridgeOptions, Exec, Invocation};
use super::{receipt, JourneyStatus, PROTOCOL};
use crate::binary::LaunchCheck;
use crate::util::{err, Result};
use std::path::Path;

pub(super) struct Dispatch<'a> {
    pub selection: &'a Selection,
    pub root: &'a Path,
    pub cwd: &'a Path,
    pub adapter: &'a str,
    pub id: &'a str,
    pub binary: &'a LaunchCheck,
}

impl Dispatch<'_> {
    pub fn execute(
        &self,
        env: &BridgeEnv,
        opts: &BridgeOptions,
        exec: Exec<'_>,
    ) -> Result<Vec<JourneyResult>> {
        let _lock = opts
            .run_lock
            .as_ref()
            .map(|(dir, options)| crate::lock::acquire(dir, self.adapter, options))
            .transpose()?;
        env.validate()?;
        let snapshot = env
            .extra
            .iter()
            .find(|(k, _)| k == adapter::ENV_SNAPSHOT_ID)
            .map(|(_, v)| v.as_str())
            .filter(|s| !s.is_empty())
            .ok_or_else(|| crate::util::Error("native journey requires armed snapshot".into()))?;
        let mut selection = self.selection.clone();
        selection.journeys.retain(|j| j.id == self.id);
        if selection.journeys.len() != 1 {
            return err("expected one selected journey");
        }
        let dir = self
            .root
            .join(format!("adapter-{}", super::run::new_nonce()?));
        std::fs::create_dir(&dir)?;
        let input = dir.join("selection.json");
        let output = dir.join("results.jsonl");
        let bytes = serde_json::to_vec(&selection)?;
        Selection::parse(&bytes)?;
        std::fs::write(&input, &bytes)?;
        std::fs::File::create_new(&output)?;
        let mut vars = env.for_process("adapter");
        vars.extend([
            (adapter::ENV_PROTOCOL.to_string(), PROTOCOL.to_string()),
            (
                adapter::ENV_SELECTION.to_string(),
                input.display().to_string(),
            ),
            (
                adapter::ENV_RESULTS.to_string(),
                output.display().to_string(),
            ),
        ]);
        let app = match crate::signing::app_binary() {
            Some(path) if path.is_absolute() => {
                let path = path.canonicalize()?;
                let digest = super::ArtifactDigest::of("app", &path)?;
                Some((path, digest))
            }
            Some(_) => return err("expected an absolute app executable path"),
            None if std::env::var_os("RIGHT_RELEASE_QA_INSTALLED_KIND").is_some() => {
                return err("installed journey requires the sealed app executable")
            }
            None => None,
        };
        let raw = exec(&Invocation {
            program: self.binary.path.display().to_string(),
            args: vec![],
            env: vars,
            cwd: Some(self.cwd.to_path_buf()),
            timeout: opts.timeout,
            label: self.adapter.to_string(),
        })?;
        if raw.timed_out || raw.code != Some(0) {
            return err(format!(
                "adapter {} failed (exit {:?}, timeout {})",
                self.adapter, raw.code, raw.timed_out
            ));
        }
        if std::fs::read(input)? != bytes || !std::fs::symlink_metadata(&output)?.is_file() {
            return err("adapter changed its selection or returned a non-file");
        }
        let (records, problems) = receipt::parse_results(&std::fs::read(&output)?);
        let [Record::Start(start), Record::Journey(j), Record::End(end)] = records.as_slice()
        else {
            return err("expected exactly start, journey and end from adapter");
        };
        if let Some((path, expected)) = app {
            let mut apps = start.artifacts.iter().filter(|item| item.role == "app");
            let Some(actual) = apps.next() else {
                return err("adapter omitted app identity");
            };
            if apps.next().is_some()
                || actual.sha256 != expected.sha256
                || Path::new(&actual.path).canonicalize()? != path
                || super::ArtifactDigest::of("app", &path)? != expected
            {
                return err("adapter did not exercise the selected app executable");
            }
        }
        if !problems.is_empty()
            || start.protocol != PROTOCOL
            || start.adapter != self.adapter
            || start.adapter_version.trim().is_empty()
            || start.snapshot_id != snapshot
            || !start.artifacts.iter().any(|a| {
                a.role == "adapter"
                    && a.sha256 == self.binary.sha256
                    && Path::new(&a.path)
                        .canonicalize()
                        .ok()
                        .is_some_and(|path| Some(path) == self.binary.path.canonicalize().ok())
            })
            || [&start.run_id, &j.run_id, &end.run_id]
                .iter()
                .any(|id| **id != selection.run_id)
            || [&start.nonce, &j.nonce, &end.nonce]
                .iter()
                .any(|n| **n != selection.nonce)
            || j.id != self.id
            || end.selected != 1
            || end.reported != 1
            || !j.units.consistent()
            || j.status == JourneyStatus::Missing
            || (j.status == JourneyStatus::Passed && !j.units.supports_pass())
        {
            return err(
                "adapter result does not match selection, executable, snapshot or unit counts",
            );
        }
        let mut evidence = j.evidence.clone();
        evidence.extend(super::run::evidence_of(
            self.root,
            &output,
            super::EvidenceKind::Report,
        ));
        Ok(vec![JourneyResult {
            id: j.id.clone(),
            status: j.status,
            started_at: j.started_at.clone(),
            duration_ms: j.duration_ms,
            units: j.units,
            evidence,
            reason: j.reason.clone(),
        }])
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::journeys::{
        adapter::{Reporter, SelectedJourney, StartInfo, UnitOutcome},
        ArtifactDigest,
    };
    use crate::process::Tracker;

    // Exercise the same protocol writer the installed app adapters use, in another process.
    #[test]
    fn reporter_round_trip() -> Result<()> {
        let path = std::env::current_exe()?;
        let digest = ArtifactDigest::of("adapter", &path)?;
        if std::env::var_os("RK_REPORTER_CHILD").is_some() {
            let selected = Selection::read()?;
            let mut writer = Reporter::from_env(&selected)?;
            writer.start(StartInfo {
                adapter: "roundtrip".into(),
                adapter_version: "1".into(),
                artifacts: vec![digest],
                snapshot_id: adapter::snapshot_id_from_env()?,
            })?;
            writer.journey(&adapter::journey_from_units(
                "J",
                &[UnitOutcome::Passed, UnitOutcome::Failed("refusal".into())],
            ))?;
            return writer.end();
        }
        let root = std::env::temp_dir().join(super::super::run::new_nonce()?);
        std::fs::create_dir(&root)?;
        let selection = Selection {
            protocol: PROTOCOL,
            run_id: "roundtrip".into(),
            nonce: super::super::run::new_nonce()?,
            app: "test".into(),
            platform: std::env::consts::OS.into(),
            tier: "fast".into(),
            manifest_sha256: digest.sha256.clone(),
            journeys: vec![SelectedJourney {
                id: "J".into(),
                entry: "test".into(),
            }],
        };
        let binary = LaunchCheck {
            size: path.metadata()?.len(),
            path,
            sha256: digest.sha256,
            qa_marker: false,
        };
        let request = Dispatch {
            selection: &selection,
            root: &root,
            cwd: &root,
            adapter: "roundtrip",
            id: "J",
            binary: &binary,
        };
        let env = BridgeEnv {
            world_marker_name: "RK_WORLD".into(),
            world_marker_value: "one".into(),
            run_token_name: "RK_TEST_TOKEN".into(),
            run_token_value: selection.nonce.clone(),
            extra: vec![
                (adapter::ENV_SNAPSHOT_ID.into(), "test-snapshot".into()),
                ("RK_REPORTER_CHILD".into(), "1".into()),
            ],
        };
        let exec = super::super::bridge::owned_exec(Tracker::new());
        let run = |inv: &Invocation| {
            let mut child = inv.clone();
            child.args = vec![
                "--exact".into(),
                "journeys::native_dispatch::tests::reporter_round_trip".into(),
            ];
            exec(&child)
        };
        let result = request.execute(&env, &BridgeOptions::default(), &run);
        std::fs::remove_dir_all(&root)?;
        let rows = result?;
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].status, JourneyStatus::Failed);
        assert_eq!(rows[0].units.total, 2);
        assert_eq!(rows[0].units.failed, 1);
        Ok(())
    }
}
