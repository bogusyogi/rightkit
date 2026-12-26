import type {
  SkillGovernanceResponse,
  SkillItem,
  SkillOptimizationRun,
} from "@rightkit/agent-ui-core/lib/types";

export function selectSkillGovernance(input: {
  skills: SkillItem[];
  selectedSlug: string | null;
  selectedContent: string;
  governance: SkillGovernanceResponse | null;
  selectedProposalId: string | null;
}) {
  const { skills, selectedSlug, selectedContent, governance, selectedProposalId } = input;
  const selected = skills.find((skill) => skill.slug === selectedSlug) ?? null;
  const proposals = governance?.proposals ?? [];
  const versions = governance?.versions ?? [];
  const verdicts = governance?.benchmarkVerdicts ?? [];
  const selectedProposal =
    proposals.find((proposal) => proposal.id === selectedProposalId) ?? proposals[0] ?? null;
  const installedSkill = selectedProposal
    ? (skills.find((skill) => skill.slug === selectedProposal.slug) ?? null)
    : null;
  const installedContent =
    selectedProposal && selected?.slug === selectedProposal.slug ? selectedContent : "";
  return { selected, proposals, versions, verdicts, selectedProposal, installedSkill, installedContent };
}

/** A quarantine or a benchmark of this proposal is running. */
export function isProposalPending(pendingId: string | null, proposalId: string): boolean {
  return pendingId === `proposal:quarantine:${proposalId}` || pendingId === `proposal:benchmark:${proposalId}`;
}

/** Only a proposal still in the proposed state, with nothing running on it, can be quarantined. */
export function canQuarantineProposal(proposal: { id: string; status: string }, pendingId: string | null): boolean {
  return proposal.status === "proposed" && !isProposalPending(pendingId, proposal.id);
}

export function proposalFacts<Verdict extends { proposalId?: string | null }, Version extends { proposalId?: string | null }>(
  selectedProposal: { id: string; status: string } | null,
  verdicts: Verdict[],
  versions: Version[],
  pendingId: string | null,
) {
  const proposalVerdicts = selectedProposal
    ? verdicts.filter((v) => v.proposalId === selectedProposal.id)
    : [];
  const latestVerdict = proposalVerdicts.at(-1) ?? null;
  const proposalVersions = selectedProposal
    ? versions.filter((v) => v.proposalId === selectedProposal.id)
    : [];
  const pendingProposal = selectedProposal
    ? isProposalPending(pendingId, selectedProposal.id)
    : false;
  const canQuarantine = selectedProposal ? canQuarantineProposal(selectedProposal, pendingId) : false;
  return { proposalVerdicts, latestVerdict, proposalVersions, pendingProposal, canQuarantine };
}

/** "active" while the skill is in use, else its lifecycle stage, else "disabled". */
export function skillState(
  skill: Pick<SkillItem, "active" | "enabled" | "lifecycle">,
): NonNullable<SkillItem["lifecycle"]> | "disabled" {
  return (skill.active ?? skill.enabled) ? "active" : (skill.lifecycle ?? "disabled");
}

export function isSkillPending(pendingId: string | null, slug: string): boolean {
  return (
    pendingId === `read:${slug}` ||
    pendingId === `save:${slug}` ||
    pendingId === `toggle:${slug}` ||
    pendingId === `delete:${slug}`
  );
}

export function selectTrainingRun<Run extends Pick<SkillOptimizationRun, "id">>(
  runs: Run[],
  selectedRunId: string | null,
  pendingId: string | null,
) {
  const selectedRun = runs.find((r) => r.id === selectedRunId) ?? runs[0] ?? null;
  const executePending = selectedRun ? pendingId === `training:execute:${selectedRun.id}` : false;
  const proposePending = selectedRun ? pendingId === `training:propose:${selectedRun.id}` : false;
  const createPending = pendingId === "training:create";
  return { selectedRun, executePending, proposePending, createPending };
}

export function trainingRunFacts<Candidate extends { accepted: boolean }, Proposal>(run: {
  candidates: Candidate[];
  pendingCandidateProposals: Proposal[];
}) {
  return {
    latestCandidate: run.candidates.at(-1) ?? null,
    latestProposal: run.pendingCandidateProposals.at(-1) ?? null,
    acceptedCount: run.candidates.filter((c) => c.accepted).length,
  };
}

export function skillEffectsText(skill: SkillItem): string {
  const effects = skill.effects;
  const parts: (string | null)[] = [skill.disableModelInvocation ? "user-only" : null];
  if (!effects) return parts.filter(Boolean).join(" · ");
  parts.push(
    effects.executionMode ? `mode ${effects.executionMode}` : null,
    effects.allowedTools?.length ? `allow ${effects.allowedTools.join(",")}` : null,
    effects.disallowedTools?.length ? `deny ${effects.disallowedTools.join(",")}` : null,
    effects.prompt ? effects.prompt : null,
  );
  return parts.filter(Boolean).join(" · ");
}

export function filterSkills(skills: SkillItem[], query: string): SkillItem[] {
  const normalized = query.trim().toLowerCase();
  if (!normalized) return skills;
  return skills.filter((skill) =>
    `${skill.name} ${skill.slug} ${skill.description} ${skill.trigger} ${skill.tags.join(" ")} ${skill.path}`
      .toLowerCase()
      .includes(normalized),
  );
}

export function proposalCounts(proposals: { status: string }[]) {
  return {
    benchmarked: proposals.filter((p) => p.status === "benchmarked").length,
    active: proposals.filter((p) => p.status === "active").length,
  };
}

export function latestVerdictFor<Verdict extends { proposalId?: string | null }>(
  verdicts: Verdict[],
  proposalId: string,
): Verdict | null {
  return verdicts.filter((v) => v.proposalId === proposalId).at(-1) ?? null;
}

export function trainingRunTotals(runs: { candidates: { accepted: boolean }[] }[]) {
  const candidates = runs.flatMap((run) => run.candidates);
  const accepted = candidates.filter((c) => c.accepted).length;
  return { accepted, rejected: candidates.length - accepted };
}

export function canReviewSkillDraft(
  draft: { sourceUrl: string; content: string },
  pendingId: string | null,
): boolean {
  return pendingId !== "install:provenance" && Boolean(draft.sourceUrl.trim()) && Boolean(draft.content.trim());
}


/** Who may start a skill: only the user, or the model, named by its trigger when it has one. */
export function skillInvocationLabel(
  skill: { disableModelInvocation?: boolean; trigger?: string | null },
  labels: { userOnly: string; model: string },
): string {
  if (skill.disableModelInvocation) return labels.userOnly;
  return skill.trigger || labels.model;
}

export type VerdictOutcome = "passed" | "failed" | "none";

/** "none" until a benchmark has judged the proposal. */
export function verdictOutcome(verdict: { passed: boolean } | null | undefined): VerdictOutcome {
  if (!verdict) return "none";
  return verdict.passed ? "passed" : "failed";
}

/** Activating by hand overrides the lifecycle gate; the other moves do not. */
export function skillTransitionArgs<Action extends string>(
  action: Action,
): [action: Action, operatorOverride?: boolean] {
  return action === "activate" ? [action, true] : [action];
}

export function skillReadPending(pendingId: string | null, slug: string): boolean {
  return pendingId === `read:${slug}`;
}

export function skillInstallPending(pendingId: string | null) {
  return { reviewing: pendingId === "install:provenance", installing: pendingId === "install" };
}

export function provenanceSourceUrl(review: { normalizedSourceUrl?: string | null; sourceUrl: string }): string {
  return review.normalizedSourceUrl || review.sourceUrl;
}

export function skillTrainingStatusTone(status: string): "good" | "danger" | "neutral" {
  if (status === "accepted" || status === "running") return "good";
  return status === "rejected" || status === "cancelled" ? "danger" : "neutral";
}

export function canExecuteTrainingEpoch(draft: { proposedBody: string }, pending: boolean): boolean {
  return !pending && Boolean(draft.proposedBody.trim());
}

const GUIDANCE_SHOWN = 3;
const HISTORY_SHOWN = 6;

/** The newest meta-skill guidance and history of a training run. */
export function trainingRunRecent<Entry>(run: {
  metaSkill: { guidance: readonly string[] };
  history: readonly Entry[];
}) {
  return {
    guidance: run.metaSkill.guidance.slice(-GUIDANCE_SHOWN),
    history: run.history.slice(-HISTORY_SHOWN),
  };
}
