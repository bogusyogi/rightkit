import type { ResourceLimitsDraft, ResourceLimitsChange, ExecutionBackendConfig } from "./types.js";
import { ResourceLimitInput } from "./TextSettingInput.js";
import Icon from "@rightkit/agent-ui-core/components/Icon";
import { parseResourceLimitsDraft } from "./drafts.js";
import { resourceLimitsFormState } from "./useExecutionDrafts.js";

interface ExecutionBackendLimitsFormProps {
  backend: ExecutionBackendConfig;
  draft: ResourceLimitsDraft;
  pending: boolean;
  onDraftChange: (update: (draft: ResourceLimitsDraft) => ResourceLimitsDraft) => void;
  onSave: ResourceLimitsChange;
}

export function ExecutionBackendLimitsForm({
  backend,
  draft,
  pending,
  onDraftChange,
  onSave,
  mutedClassName = "text-[12px] text-text-3",
  buttonClassName = "inline-flex items-center justify-center gap-2 h-8 px-3 rounded-lg border border-line bg-transparent text-text-2 text-[13px] cursor-pointer hover:bg-panel hover:text-text disabled:opacity-40 whitespace-nowrap",
  chipClassName = "px-2 py-0.5 rounded-full border border-line bg-panel text-[11px] text-text-2",
  fieldClassName,
}: ExecutionBackendLimitsFormProps & { mutedClassName?: string; buttonClassName?: string; chipClassName?: string; fieldClassName?: string }) {
  const { dirty, valid } = resourceLimitsFormState(backend, draft);
  const formatted = formatResourceLimits(backend);
  return (
    <div className="flex flex-col gap-2 min-w-0">
      <span className="text-[11px] uppercase tracking-[0.08em] text-text-3">Capabilities</span>
      <CapabilitiesList mutedClassName={mutedClassName} chipClassName={chipClassName} backend={backend} />
      <span className={mutedClassName}>Resources: {formatted}</span>
      <div className="grid grid-cols-3 gap-2">
        <ResourceLimitInput fieldClassName={fieldClassName}
          label="CPU"
          value={draft.cpu}
          onChange={(cpu) => onDraftChange((current) => ({ ...current, cpu }))}
        />
        <ResourceLimitInput fieldClassName={fieldClassName}
          label="RAM MB"
          value={draft.memoryMb}
          onChange={(memoryMb) => onDraftChange((current) => ({ ...current, memoryMb }))}
        />
        <ResourceLimitInput fieldClassName={fieldClassName}
          label="Disk MB"
          value={draft.diskMb}
          onChange={(diskMb) => onDraftChange((current) => ({ ...current, diskMb }))}
        />
      </div>
      <button
        type="button"
        className={buttonClassName}
        disabled={!dirty || pending || !valid}
        onClick={() => onSave(parseResourceLimitsDraft(draft))}
      >
        <Icon name="check" />
        {pending ? "Saving caps" : "Apply caps"}
      </button>
    </div>
  );
}

function CapabilitiesList({ backend, mutedClassName, chipClassName }: { backend: ExecutionBackendConfig
  mutedClassName: string;
  chipClassName: string;
}) {
  const labels = Object.entries(backend.supports)
    .filter(([, enabled]) => enabled)
    .map(([name]) => capabilityLabel(name));
  if (labels.length === 0) {
    return <span className={mutedClassName}>No live controls advertised</span>;
  }
  return (
    <div className="flex flex-wrap gap-1.5">
      {labels.map((label) => (
        <span
          key={label}
          className={chipClassName}
        >
          {label}
        </span>
      ))}
    </div>
  );
}

function capabilityLabel(value: string) {
  return value.replace(/([A-Z])/g, " $1").replace(/^./, (match) => match.toUpperCase());
}

function formatResourceLimits(backend: ExecutionBackendConfig) {
  const limits = backend.resourceLimits;
  const parts = [
    limits.cpu ? `${limits.cpu} CPU` : null,
    limits.memoryMb ? `${limits.memoryMb} MB RAM` : null,
    limits.diskMb ? `${limits.diskMb} MB disk` : null,
  ].filter(Boolean);
  return parts.length ? parts.join(" · ") : "not capped";
}
