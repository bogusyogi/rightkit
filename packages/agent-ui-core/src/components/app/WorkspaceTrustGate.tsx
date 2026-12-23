import { displayPath } from "../../lib/utils.js";
import type { WorkspaceTrustLevel, WorkspaceTrustStatus } from "../../lib/types.js";

/** The levels a person can choose; "untrusted" is the state before a choice. */
export type WorkspaceTrustChoice = Exclude<WorkspaceTrustLevel, "untrusted">;

export interface WorkspaceTrustGateLabels {
  region: string;
  question: string;
  saving: string;
  choices: Record<WorkspaceTrustChoice, { label: string; title: string }>;
}

const DEFAULT_LABELS: WorkspaceTrustGateLabels = {
  region: "Folder trust",
  question: "Trust",
  saving: "Saving…",
  choices: {
    trusted: { label: "Trust", title: "Edit files and run commands, within your permission mode" },
    sandboxed: { label: "Sandbox", title: "Run commands in a sandbox" },
    locked: { label: "Lock", title: "Block edits and commands" },
  },
};

const LEVELS: ReadonlyArray<WorkspaceTrustChoice> = ["trusted", "sandboxed", "locked"];

export default function WorkspaceTrustGate({
  workspaceRoot,
  pending,
  onSetWorkspaceTrust,
  labels = DEFAULT_LABELS,
}: {
  workspaceRoot: string;
  trust: WorkspaceTrustStatus;
  pending: WorkspaceTrustLevel | null;
  onSetWorkspaceTrust: (trust: WorkspaceTrustLevel) => void;
  labels?: WorkspaceTrustGateLabels;
}) {
  const folder = displayPath(workspaceRoot);
  return (
    <section
      data-testid="workspace-trust-gate"
      aria-label={labels.region}
      className="mx-auto w-full max-w-[var(--cr-column)] shrink-0 px-[42px] pb-2"
    >
      <div className="flex flex-wrap items-center gap-x-4 gap-y-2 rounded-2xl border border-line px-4 py-2.5">
        <p className="m-0 min-w-0 flex-1 truncate text-[13px] text-text-2" title={folder}>
          {labels.question} <span className="font-medium text-text">{folder}</span>?
        </p>
        <div className="flex shrink-0 items-center gap-1">
          {LEVELS.map((level) => (
            <button
              key={level}
              type="button"
              title={labels.choices[level].title}
              disabled={pending !== null}
              onClick={() => onSetWorkspaceTrust(level)}
              className={`h-8 cursor-pointer rounded-[10px] border-0 px-3 text-[13px] font-medium disabled:opacity-40 ${
                level === "trusted" ? "bg-mist text-text hover:opacity-80" : "bg-transparent text-text-2 hover:bg-mist hover:text-text"
              }`}
            >
              {pending === level ? labels.saving : labels.choices[level].label}
            </button>
          ))}
        </div>
      </div>
    </section>
  );
}
