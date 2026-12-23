import type { JobInfo, MediaSpec } from "../contract.js";
import { useWorkbenchSelection } from "../controllers/useWorkbenchSelection.js";
import { PasteBar, type PasteBarHelpLabels } from "./PasteBar.js";
import { QueueBoard } from "./QueueBoard.js";
import { WorkbenchPreview } from "./WorkbenchPreview.js";

type QueueViewProps = {
  jobs: JobInfo[];
  // S-6: while the engine is recovering or down, the paste/file picker
  // affordances show as disabled so a click surfaces a visible cause
  // (the lifecycle banner) instead of vanishing an error in the toaster.
  submitBlocked?: boolean;
  onAdd: (inputs: string[], media?: MediaSpec) => Promise<boolean> | boolean;
  onPickFiles: () => void;
  onOpen: (id: string) => void;
  onRemove: (id: string) => void;
  onCancel: (id: string) => void;
  onRerun: (job: JobInfo) => void;
  onClearCompleted: () => void;
  onClearAll: () => void;
  onRetryAllFailed: () => void;
  onRetryAfterSignin: (job: JobInfo, options?: { skipExport?: boolean }) => void;
  onError: (message: string) => void;
  pasteLabels: PasteBarHelpLabels;
};

export function QueueView({
  jobs,
  submitBlocked = false,
  onAdd,
  onPickFiles,
  onOpen,
  onRemove,
  onCancel,
  onRerun,
  onClearCompleted,
  onClearAll,
  onRetryAllFailed,
  onRetryAfterSignin,
  onError,
  pasteLabels,
}: QueueViewProps) {
  const { selectedId, selectedJob, selectJob, closePreview } = useWorkbenchSelection(jobs);

  return (
    <main className="grid min-h-0 flex-1 grid-rows-[auto_auto_minmax(0,1fr)] gap-3 p-4">
      <PasteBar onAdd={onAdd} onPickFiles={onPickFiles} submitBlocked={submitBlocked} labels={pasteLabels} />

      <QueueBoard
        jobs={jobs}
        selectedId={selectedId}
        onSelect={selectJob}
        onOpen={onOpen}
        onRemove={onRemove}
        onCancel={onCancel}
        onRerun={onRerun}
        onClearCompleted={onClearCompleted}
        onClearAll={onClearAll}
        onRetryAllFailed={onRetryAllFailed}
        onRetryAfterSignin={onRetryAfterSignin}
        onError={onError}
        preview={
          <WorkbenchPreview
            job={selectedJob}
            onOpen={onOpen}
            onClose={closePreview}
            onRetryAfterSignin={onRetryAfterSignin}
            onError={onError}
          />
        }
      />
    </main>
  );
}
