import type {
  ConstitutionDecision,
  FeatureSpec,
  SessionSpecCompletion,
  SpecChecklistResponse,
  SpecClarifyResponse,
  SpecImplementResponse,
  SpecPlanResponse,
} from "@rightkit/agent-ui-core/lib/types";

export function selectSpecBinding(
  specs: FeatureSpec[],
  envelopeSpec: FeatureSpec | null | undefined,
  selectedSpecId: string | null,
  activeSessionSpecId: string | null,
) {
  const selected = envelopeSpec ?? specs.find((spec) => spec.id === selectedSpecId) ?? null;
  return {
    selected,
    selectedIsBound: Boolean(selected && activeSessionSpecId === selected.id),
    hasSessionBinding: Boolean(activeSessionSpecId),
  };
}

/** A spec the session is already bound to cannot be bound again. */
export function canBindSessionSpec(binding: { selectedIsBound: boolean }): boolean {
  return !binding.selectedIsBound;
}

export function specCompletionGate(completion: SessionSpecCompletion) {
  const tone: "ready" | "warnings" | "blocked" = completion.canComplete
    ? completion.warningCount > 0
      ? "warnings"
      : "ready"
    : "blocked";
  return {
    tone,
    findings: completion.canComplete ? completion.warnings.slice(0, 3) : completion.blockers,
  };
}

export function constitutionVerdictCounts(decisions: ConstitutionDecision[]) {
  return {
    violations: decisions.filter((decision) => decision.verdict === "violation").length,
    overrides: decisions.filter((decision) => decision.verdict === "overridden").length,
  };
}

export function clarifyRows(clarify: SpecClarifyResponse) {
  return clarify.questions.slice(0, 4).map((question) => ({
    id: question.id,
    label: question.sourceId,
    detail: question.question,
  }));
}

export function planRows(plan: SpecPlanResponse) {
  return plan.tasks.slice(0, 5).map((task) => ({
    id: task.id,
    label: task.id,
    detail: task.description,
  }));
}

export function openChecklistRows(checklist: SpecChecklistResponse) {
  return checklist.items
    .filter((item) => item.status !== "done")
    .slice(0, 5)
    .map((item) => ({ id: item.id, label: item.status, detail: item.detail }));
}

export function implementRow(implement: SpecImplementResponse, emptyPromptDetail: string) {
  return {
    id: "implement",
    label: implement.accepted ? "started" : implement.dryRun ? "dry-run" : "prepared",
    detail: implement.prompt.split("\n").find(Boolean) ?? emptyPromptDetail,
  };
}

export function specOpPending(pending: string | null, op: string, specId: string): boolean {
  return pending === `${op}:${specId}`;
}

export function canCreateSpec(draft: { description: string }, pending: string | null): boolean {
  return pending !== "create" && draft.description.trim().length > 0;
}

export function canAddSpecTask(draft: { description: string }, taskPending: boolean): boolean {
  return !taskPending && draft.description.trim().length > 0;
}

export function canRecordConstitutionDecision(draft: { rule: string }, pending: boolean): boolean {
  return !pending && draft.rule.trim().length > 0;
}

export function specEvidenceState(evidence: { verdictPassed?: boolean | null; shippable?: boolean }) {
  return evidence.verdictPassed === false ? "failed" : evidence.shippable ? "shippable" : "open";
}

export function specStatusTone(status: string): "good" | "danger" | "neutral" {
  if (status === "done" || status === "implementing") return "good";
  return status === "blocked" ? "danger" : "neutral";
}

/** Anything between a pass and a block is a warning. */
export function specAnalysisTone(status: string): "good" | "warn" | "danger" {
  if (status === "pass") return "good";
  return status === "block" ? "danger" : "warn";
}

export function constitutionVerdictTone(verdict: string): "good" | "warn" | "danger" {
  if (verdict === "compliant") return "good";
  return verdict === "overridden" ? "warn" : "danger";
}

/** Picking a constitution source fills the decision form with its path and hash. */
export function constitutionSourceDraft(source: { path: string; bodySha256: string }) {
  return { sourcePath: source.path, sourceSha256: source.bodySha256 };
}
