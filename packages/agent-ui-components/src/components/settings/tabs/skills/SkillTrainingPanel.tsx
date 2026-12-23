import { selectTrainingRun } from "@rightkit/agent-ui-settings/components/settings/tabs/skills/skillViews";
import SkillTrainingRunDetail from "./SkillTrainingRunDetail.js";
import SkillTrainingRunForm from "./SkillTrainingRunForm.js";
import SkillTrainingRunList from "@rightkit/agent-ui-settings/components/settings/tabs/skills/SkillTrainingRunList";
import type { SkillTrainingPanelProps } from "./types.js";
import { skillsTabClasses, type SkillsTabLook } from "./skillsTabLook.js";

export function SkillTrainingPanel({
  runs,
  selectedRunId,
  runDraft,
  epochDraft,
  pendingId,
  skills,
  onSelectRun,
  onRunDraft,
  onEpochDraft,
  onCreateRun,
  onProposeCandidate,
  onExecuteEpoch,
  look,
}: SkillTrainingPanelProps) {
  const classes = skillsTabClasses(look);
  const { selectedRun, executePending, proposePending, createPending } = selectTrainingRun(
    runs,
    selectedRunId,
    pendingId,
  );
  return (
    <div className="grid min-h-[620px] grid-cols-[minmax(280px,0.8fr)_minmax(0,1.2fr)] gap-4">
      <SkillTrainingRunList {...classes.runList} Offline={classes.Offline} runs={runs} selectedRun={selectedRun} onSelectRun={onSelectRun} />
      <div className="flex min-w-0 flex-col gap-4 overflow-hidden">
        <SkillTrainingRunForm look={look}
          runDraft={runDraft}
          skills={skills}
          createPending={createPending}
          onRunDraft={onRunDraft}
          onCreateRun={onCreateRun}
        />
        <SkillTrainingRunDetail look={look}
          selectedRun={selectedRun}
          epochDraft={epochDraft}
          executePending={executePending}
          proposePending={proposePending}
          onEpochDraft={onEpochDraft}
          onProposeCandidate={onProposeCandidate}
          onExecuteEpoch={onExecuteEpoch}
        />
      </div>
    </div>
  );
}
