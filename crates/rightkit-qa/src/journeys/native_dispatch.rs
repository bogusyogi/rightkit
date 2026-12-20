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
