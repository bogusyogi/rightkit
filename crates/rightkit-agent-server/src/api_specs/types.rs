use super::*;

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct ListSpecsQuery {
    pub(super) workspace_root: Option<String>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct CreateSpecRequest {
    pub(super) workspace_root: String,
    pub(super) title: Option<String>,
    pub(super) description: String,
    pub(super) branch: Option<String>,
    #[serde(default)]
    pub(super) user_stories: Vec<UserStoryInput>,
    #[serde(default)]
    pub(super) functional_requirements: Vec<RequirementInput>,
    #[serde(default)]
    pub(super) success_criteria: Vec<SuccessCriterionInput>,
    #[serde(default)]
    pub(super) assumptions: Vec<String>,
    #[serde(default)]
    pub(super) edge_cases: Vec<String>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct PatchSpecRequest {
    pub(super) title: Option<String>,
    pub(super) status: Option<SpecStatus>,
    #[serde(default)]
    pub(super) assumptions: Option<Vec<String>>,
    #[serde(default)]
    pub(super) edge_cases: Option<Vec<String>>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct UserStoryInput {
    pub(super) id: Option<String>,
    pub(super) priority: Option<u8>,
    pub(super) title: String,
    pub(super) narrative: String,
    pub(super) independent_test: String,
    #[serde(default)]
    pub(super) acceptance_scenarios: Vec<AcceptanceScenario>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct RequirementInput {
    pub(super) id: Option<String>,
    pub(super) text: String,
    pub(super) source_story_id: Option<String>,
    #[serde(default)]
    pub(super) needs_clarification: bool,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct SuccessCriterionInput {
    pub(super) id: Option<String>,
    pub(super) text: String,
    #[serde(default = "default_true")]
    pub(super) buildable: bool,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct AddTasksRequest {
    #[serde(default)]
    pub(super) tasks: Vec<TaskInput>,
}

#[derive(Debug, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub(super) struct PlanSpecRequest {
    pub(super) constraints: Option<String>,
    #[serde(default = "default_true")]
    pub(super) include_verification: bool,
}

#[derive(Debug, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub(super) struct ChecklistSpecRequest {
    pub(super) focus: Option<String>,
}

#[derive(Debug, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub(super) struct ImplementSpecRequest {
    pub(super) title: Option<String>,
    #[serde(default)]
    pub(super) dry_run: bool,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct ConstitutionDecisionRequest {
    pub(super) id: Option<String>,
    pub(super) source_path: Option<String>,
    pub(super) source_sha256: Option<String>,
    pub(super) rule: String,
    pub(super) verdict: ConstitutionDecisionVerdict,
    pub(super) rationale: String,
    #[serde(default)]
    pub(super) evidence_ids: Vec<String>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct TaskInput {
    pub(super) id: Option<String>,
    pub(super) story_id: Option<String>,
    #[serde(default)]
    pub(super) requirement_ids: Vec<String>,
    #[serde(default)]
    pub(super) success_criterion_ids: Vec<String>,
    pub(super) foundation_phase: Option<String>,
    pub(super) description: String,
    #[serde(default)]
    pub(super) paths: Vec<String>,
    #[serde(default)]
    pub(super) parallelizable: bool,
    pub(super) status: Option<TaskStatus>,
    #[serde(default)]
    pub(super) evidence_ids: Vec<String>,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct SpecEnvelope {
    pub(super) spec: FeatureSpec,
    pub(super) tasks: Vec<FeatureTask>,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct SpecClarification {
    pub(super) id: String,
    pub(super) source_kind: rightkit_evidence::TraceKind,
    pub(super) source_id: String,
    pub(super) question: String,
    pub(super) required: bool,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct SpecClarifyResponse {
    pub(super) spec_id: String,
    pub(super) questions: Vec<SpecClarification>,
    pub(super) blocking: bool,
    pub(super) next_action: String,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct SpecPlanResponse {
    pub(super) spec: FeatureSpec,
    pub(super) tasks: Vec<FeatureTask>,
    pub(super) created_task_count: usize,
    pub(super) skipped_existing_count: usize,
    pub(super) analysis: rightkit_evidence::SpecAnalysisRun,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct SpecChecklistItem {
    pub(super) id: String,
    pub(super) label: String,
    pub(super) status: String,
    pub(super) source_kind: rightkit_evidence::TraceKind,
    pub(super) source_id: String,
    pub(super) detail: String,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct SpecChecklistResponse {
    pub(super) spec_id: String,
    pub(super) focus: Option<String>,
    pub(super) ready: bool,
    pub(super) blocker_count: usize,
    pub(super) warning_count: usize,
    pub(super) items: Vec<SpecChecklistItem>,
    pub(super) analysis: rightkit_evidence::SpecAnalysisRun,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct SpecImplementResponse {
    pub(super) spec_id: String,
    pub(super) session_id: Option<String>,
    pub(super) accepted: bool,
    pub(super) dry_run: bool,
    pub(super) prompt: String,
    pub(super) analysis: rightkit_evidence::SpecAnalysisRun,
}
