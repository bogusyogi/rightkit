import type { FeatureSpec, FeatureTask, SpecTrace } from "@rightkit/agent-ui-core/lib/types";
import type { SpecCoverageRow } from "./types.js";

function countTaskEvidence(tasks: FeatureTask[], evidenceByTask: Map<string, number>) {
  return tasks.reduce(
    (count, task) => count + (evidenceByTask.get(task.id) ?? task.evidenceIds.length),
    0,
  );
}

function coverageStatus(mappedTasks: number, evidence: number): SpecCoverageRow["status"] {
  if (mappedTasks > 0 && evidence > 0) return "covered";
  if (mappedTasks > 0) return "partial";
  return "missing";
}

export function buildSpecCoverageRows(
  spec: FeatureSpec,
  tasks: FeatureTask[],
  trace: SpecTrace | null,
): SpecCoverageRow[] {
  const evidenceByTask = new Map<string, number>();
  for (const evidence of trace?.evidence ?? []) {
    if (evidence.taskId) {
      evidenceByTask.set(evidence.taskId, (evidenceByTask.get(evidence.taskId) ?? 0) + 1);
    }
  }

  const rows: SpecCoverageRow[] = [];
  for (const story of spec.userStories) {
    const storyTasks = tasks.filter((task) => task.storyId === story.id);
    rows.push({
      id: story.id,
      kind: "story",
      label: story.title,
      mappedTasks: storyTasks.length,
      evidence: countTaskEvidence(storyTasks, evidenceByTask),
      status: coverageStatus(storyTasks.length, countTaskEvidence(storyTasks, evidenceByTask)),
    });
  }
  for (const requirement of spec.functionalRequirements) {
    const requirementTasks = tasks.filter((task) => task.requirementIds.includes(requirement.id));
    const evidenceCount = countTaskEvidence(requirementTasks, evidenceByTask);
    rows.push({
      id: requirement.id,
      kind: "requirement",
      label: requirement.text,
      mappedTasks: requirementTasks.length,
      evidence: evidenceCount,
      status: coverageStatus(requirementTasks.length, evidenceCount),
    });
  }
  for (const criterion of spec.successCriteria) {
    const criterionTasks = tasks.filter((task) => task.successCriterionIds.includes(criterion.id));
    const evidenceCount = countTaskEvidence(criterionTasks, evidenceByTask);
    rows.push({
      id: criterion.id,
      kind: criterion.buildable ? "criterion" : "criterion/ref",
      label: criterion.text,
      mappedTasks: criterionTasks.length,
      evidence: evidenceCount,
      status: criterion.buildable
        ? coverageStatus(criterionTasks.length, evidenceCount)
        : criterionTasks.length > 0
          ? "covered"
          : "partial",
    });
  }
  for (const task of tasks) {
    const mapped =
      Boolean(task.storyId) ||
      task.requirementIds.length > 0 ||
      task.successCriterionIds.length > 0 ||
      Boolean(task.foundationPhase);
    const evidenceCount = evidenceByTask.get(task.id) ?? task.evidenceIds.length;
    rows.push({
      id: task.id,
      kind: "task",
      label: task.description,
      mappedTasks: mapped ? 1 : 0,
      evidence: evidenceCount,
      status: mapped ? (evidenceCount > 0 ? "covered" : "partial") : "missing",
    });
  }
  return rows;
}

export function coverageTotals(rows: SpecCoverageRow[]) {
  const missing = rows.filter((row) => row.status === "missing").length;
  return {
    covered: rows.length - missing,
    partial: rows.filter((row) => row.status === "partial").length,
  };
}
