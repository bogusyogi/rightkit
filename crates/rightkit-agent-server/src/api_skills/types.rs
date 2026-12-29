use super::*;

#[derive(Clone)]
pub(super) struct SkillItem {
    pub(super) slug: String,
    pub(super) name: String,
    pub(super) description: String,
    pub(super) trigger: String,
    pub(super) enabled: bool,
    pub(super) lifecycle: SkillLifecycle,
    pub(super) version: Option<String>,
    pub(super) author: Option<String>,
    pub(super) compatibility: Vec<String>,
    pub(super) platforms: Vec<String>,
    pub(super) required_environment_variables: Vec<String>,
    pub(super) metadata: rightkit_agent_skills::manifest::SkillPackageMetadata,
    pub(super) category: SkillCategory,
    pub(super) priority: i32,
    pub(super) disable_model_invocation: bool,
    pub(super) tags: Vec<String>,
    pub(super) path_affinity: Vec<String>,
    pub(super) effects: SkillEffects,
    pub(super) path: PathBuf,
    pub(super) directory: PathBuf,
    pub(super) kind: String,
    pub(super) valid: bool,
    pub(super) error: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct InstallSkillRequest {
    pub(super) slug: String,
    pub(super) content: String,
    pub(super) name: Option<String>,
    pub(super) description: Option<String>,
    pub(super) trigger: Option<String>,
    pub(super) enabled: Option<bool>,
    pub(super) category: Option<SkillCategory>,
    pub(super) priority: Option<i32>,
    pub(super) tags: Option<Vec<String>>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct SkillProvenanceReviewRequest {
    pub(super) source_url: String,
    pub(super) content: String,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct SkillProvenanceFinding {
    pub(super) severity: &'static str,
    pub(super) code: &'static str,
    pub(super) message: String,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct SkillProvenanceReviewResponse {
    pub(super) ok: bool,
    pub(super) source_url: String,
    pub(super) normalized_source_url: Option<String>,
    pub(super) content_hash: String,
    pub(super) manifest_name: Option<String>,
    pub(super) manifest_description: Option<String>,
    pub(super) recommended_lifecycle: String,
    pub(super) findings: Vec<SkillProvenanceFinding>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct SaveSkillRequest {
    pub(super) content: String,
    /// The `fingerprint` of the text the client read; another one on disk answers 409.
    pub(super) expected_fingerprint: String,
    pub(super) enabled: Option<bool>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct SkillLifecycleRequest {
    pub(super) reason: Option<String>,
    pub(super) operator_override: Option<bool>,
}

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct SkillAuditEntry {
    pub(super) slug: String,
    pub(super) action: String,
    pub(super) lifecycle: SkillLifecycle,
    pub(super) actor: String,
    pub(super) reason: Option<String>,
    pub(super) operator_override: bool,
    pub(super) timestamp_unix_secs: u64,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct SkillGovernanceStore {
    pub(super) proposals: Vec<SkillProposalRecord>,
    pub(super) versions: Vec<SkillVersionRecord>,
    pub(super) benchmark_verdicts: Vec<SkillBenchmarkVerdict>,
    pub(super) audit_log: Vec<SkillGovernanceAuditEntry>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct SkillProposalRecord {
    pub(super) id: String,
    pub(super) slug: String,
    pub(super) title: String,
    pub(super) summary: String,
    pub(super) proposed_content: String,
    pub(super) content_hash: String,
    pub(super) status: SkillProposalStatus,
    pub(super) source_session_id: Option<String>,
    pub(super) source_task_id: Option<String>,
    pub(super) created_at_unix_secs: u64,
    pub(super) updated_at_unix_secs: u64,
}

#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub(super) enum SkillProposalStatus {
    Proposed,
    Quarantined,
    Benchmarked,
    Active,
    Retired,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct SkillVersionRecord {
    pub(super) id: String,
    pub(super) slug: String,
    pub(super) version: u32,
    pub(super) content_hash: String,
    pub(super) parent_hash: Option<String>,
    /// The skill text this version replaced.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) previous_content: Option<String>,
    pub(super) proposal_id: Option<String>,
    pub(super) change_reason: String,
    pub(super) created_at_unix_secs: u64,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct SkillBenchmarkVerdict {
    pub(super) id: String,
    pub(super) slug: String,
    pub(super) proposal_id: Option<String>,
    pub(super) benchmark_id: String,
    pub(super) gate_mode: rightkit_agent_skills::SkillGateMode,
    pub(super) score_continuous: f64,
    pub(super) passed: bool,
    pub(super) verdict_hash: String,
    pub(super) created_at_unix_secs: u64,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct SkillGovernanceAuditEntry {
    pub(super) id: String,
    pub(super) target_type: String,
    pub(super) target_id: String,
    pub(super) slug: Option<String>,
    pub(super) action: String,
    pub(super) reason: Option<String>,
    pub(super) actor: String,
    pub(super) operator_override: bool,
    pub(super) timestamp_unix_secs: u64,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct CreateSkillProposalRequest {
    pub(super) id: Option<String>,
    pub(super) slug: String,
    pub(super) title: Option<String>,
    pub(super) summary: String,
    pub(super) content: String,
    pub(super) source_session_id: Option<String>,
    pub(super) source_task_id: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct SkillProposalQuarantineRequest {
    pub(super) reason: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct SkillBenchmarkRequest {
    pub(super) slug: Option<String>,
    pub(super) benchmark_id: String,
    pub(super) gate_mode: Option<rightkit_agent_skills::SkillGateMode>,
    pub(super) score_continuous: Option<f64>,
    pub(super) passed: bool,
    pub(super) verdict: Option<serde_json::Value>,
    pub(super) reason: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct SkillProposalBenchmarkRunRequest {
    /// `role` uses `/runtime/benchmark`; `terminalBench` uses `/runtime/terminal-bench/run`.
    #[serde(default)]
    pub(super) kind: Option<String>,
    #[serde(default)]
    pub(super) session_id: Option<String>,
    #[serde(default)]
    pub(super) role: Option<String>,
    #[serde(default)]
    pub(super) model: Option<String>,
    #[serde(default)]
    pub(super) goal: Option<String>,
    #[serde(default)]
    pub(super) repeats: Option<u32>,
    #[serde(default)]
    pub(super) task_id: Option<String>,
    #[serde(default)]
    pub(super) agent: Option<String>,
    #[serde(default)]
    pub(super) benchmark_id: Option<String>,
    #[serde(default)]
    pub(super) gate_mode: Option<rightkit_agent_skills::SkillGateMode>,
    #[serde(default)]
    pub(super) threshold: Option<f64>,
    #[serde(default)]
    pub(super) reason: Option<String>,
}
