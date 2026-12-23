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

export function proposalFacts<Verdict extends { proposalId?: string | null }, Version extends { proposalId?: string | null }>(
  selectedProposal: { id: string } | null,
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
    ? pendingId === `proposal:quarantine:${selectedProposal.id}` ||
      pendingId === `proposal:benchmark:${selectedProposal.id}`
    : false;
  return { proposalVerdicts, latestVerdict, proposalVersions, pendingProposal };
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
