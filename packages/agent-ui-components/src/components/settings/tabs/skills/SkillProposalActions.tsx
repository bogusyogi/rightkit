import Icon from "@rightkit/agent-ui-core/components/Icon";
import type { SkillItem, SkillProposalRecord } from "@rightkit/agent-ui-core/lib/types";
import { OfflinePanel } from "@rightkit/agent-ui-settings/components/settings/tabs/shared";
import type { SkillProposalActionsProps } from "./types.js";
import { skillsTabClasses, type SkillsTabLook } from "./skillsTabLook.js";

export function SkillProposalActions({
  selectedProposal,
  installedSkill,
  pendingId,
  onSelectInstalledSkill,
  onQuarantineProposal,
  onRunBenchmark,
  look,
}: SkillProposalActionsProps) {
  const classes = skillsTabClasses(look);
  if (!selectedProposal) return null;
  const pendingProposal =
    pendingId === `proposal:quarantine:${selectedProposal.id}` ||
    pendingId === `proposal:benchmark:${selectedProposal.id}`;
  return (
    <div className="flex flex-wrap justify-end gap-2">
      {installedSkill ? (
        <button
          type="button"
          className={classes.openButton}
          onClick={() => onSelectInstalledSkill(installedSkill.slug)}
        >
          <Icon name="edit" size={13} /> Open
        </button>
      ) : null}
      <button
        type="button"
        className={classes.actionButton}
        disabled={pendingProposal || selectedProposal.status !== "proposed"}
        onClick={onQuarantineProposal}
      >
        <Icon name="lock" size={13} /> Quarantine
      </button>
      <button
        type="button"
        className={classes.actionButton}
        disabled={pendingProposal}
        onClick={onRunBenchmark}
      >
        <Icon name="check" size={13} /> Run benchmark
      </button>
    </div>
  );
}

export function SkillProposalList({
  proposals,
  selectedProposal,
  onSelectProposal,
  look,
}: {
  proposals: SkillProposalRecord[];
  selectedProposal: SkillProposalRecord | null;
  onSelectProposal: (id: string) => void;
  look?: SkillsTabLook;
}) {
  const classes = skillsTabClasses(look);
  return (
    <div className={classes.proposalListCard}>
      <div className="flex min-h-0 flex-col divide-y divide-line overflow-auto">
        {proposals.length ? (
          proposals.map((proposal) => (
            <button
              type="button"
              key={proposal.id}
              className={`grid grid-cols-[minmax(0,1fr)_auto] gap-3 border-0 px-4 py-3 text-left cursor-pointer ${
                selectedProposal?.id === proposal.id
                  ? "bg-panel-2 text-text"
                  : classes.proposalIdle
              }`}
              onClick={() => onSelectProposal(proposal.id)}
            >
              <span className="min-w-0">
                <strong className="block truncate text-[13px] font-semibold">
                  {proposal.title || proposal.slug}
                </strong>
                <span className="block truncate text-[12px] text-text-3">{proposal.summary}</span>
                <span className="block truncate text-[11px] font-mono text-text-3">
                  {proposal.contentHash}
                </span>
              </span>
              <span className="flex flex-col items-end gap-1">
                <code className={classes.proposalTag}>
                  {proposal.status}
                </code>
              </span>
            </button>
          ))
        ) : (
          <classes.Offline
            title="No skill proposals."
            action="Learning proposals will appear here after promotion."
          />
        )}
      </div>
    </div>
  );
}

export function SkillProposalEmpty({ installedSkill, look }: { installedSkill: SkillItem | null; look?: SkillsTabLook }) {
  const classes = skillsTabClasses(look);
  if (installedSkill) return null;
  return (
    <classes.Offline
      title="No installed skill matches the selected proposal."
      action="Install a skill to enable comparison."
    />
  );
}
