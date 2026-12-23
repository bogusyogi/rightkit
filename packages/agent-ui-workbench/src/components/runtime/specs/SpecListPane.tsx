import { EmptyState } from "@rightkit/react-shell/react";
import { canCreateSpec } from "./derivations.js";
import type {
  SpecCreateDraftProps,
  SpecListPaneProps,
  SpecSelectionCallbacks,
  SpecStatusBadgeProps,
} from "./types.js";
import { presentSpecsLook, type SpecsLook } from "./specsLook.js";

function SpecStatusBadge({ status, look }: SpecStatusBadgeProps & { look?: Partial<SpecsLook> }) {
  const l = { ...presentSpecsLook, ...look };
  const color =
    status === "done"
      ? "border-accent-2 text-accent-2"
      : status === "blocked"
        ? "border-danger text-danger"
        : status === "implementing"
          ? "border-accent-2 text-accent-2"
          : "border-line text-text-3";
  return (
    <span className={`${l.statusBadge} ${color}`}>
      {status}
    </span>
  );
}

function SpecCreateForm({ draft, pending, onDraft, onCreate, look }: SpecCreateDraftProps & { look?: Partial<SpecsLook> }) {
  const l = { ...presentSpecsLook, ...look };
  return (
    <div className="border-b border-line px-5 py-3">
      <input
        aria-label="Title"
        className={l.createTitle}
        placeholder="Title"
        value={draft.title}
        onChange={(event) => onDraft({ title: event.target.value })}
      />
      <textarea
        aria-label="Feature description"
        className={l.createBody}
        placeholder="Feature description"
        value={draft.description}
        onChange={(event) => onDraft({ description: event.target.value })}
      />
      <button
        className="mt-2 inline-flex h-8 items-center rounded-md border border-line bg-raised px-3 text-[12px] font-semibold text-text disabled:cursor-not-allowed disabled:opacity-50"
        disabled={!canCreateSpec(draft, pending)}
        type="button"
        onClick={onCreate}
      >
        {pending === "create" ? "Creating" : "Create spec"}
      </button>
    </div>
  );
}

function SpecListItems({
  specs,
  selectedSpecId,
  onSelect,
  look,
}: SpecSelectionCallbacks & {
  specs: SpecListPaneProps["specs"];
  selectedSpecId: SpecListPaneProps["selectedSpecId"];
} & { look?: Partial<SpecsLook> }) {
  const l = { ...presentSpecsLook, ...look };
  return (
    <div className="flex flex-col divide-y divide-line">
      {specs.map((spec) => (
        <button
          className={`min-w-0 px-5 py-3 text-left ${
            selectedSpecId === spec.id ? "bg-raised" : l.rowIdle
          }`}
          key={spec.id}
          type="button"
          onClick={() => onSelect(spec.id)}
        >
          <div className="flex items-center gap-2">
            <strong className="min-w-0 flex-1 truncate text-[13px] font-semibold text-text">
              {spec.title}
            </strong>
            <SpecStatusBadge look={look} status={spec.status} />
          </div>
          <p className={l.rowMeta}>
            {spec.functionalRequirements.length} req · {spec.successCriteria.length} criteria
          </p>
          <code className={l.rowId}>{spec.id}</code>
        </button>
      ))}
    </div>
  );
}

export default function SpecListPane({
  specs,
  selectedSpecId,
  draft,
  pending,
  onSelect,
  onDraft,
  onCreate,
  look,
}: SpecListPaneProps & { look?: Partial<SpecsLook> }) {
  const l = { ...presentSpecsLook, ...look };
  return (
    <div className="min-w-0">
      <div className={l.listHeading}>
        Specs
      </div>
      <SpecCreateForm look={look} draft={draft} pending={pending} onDraft={onDraft} onCreate={onCreate} />
      {specs.length === 0 ? (
        <EmptyState title="No specs">{"Spec-bound feature work appears here after an operator creates a feature spec."}</EmptyState>
      ) : (
        <SpecListItems look={look} specs={specs} selectedSpecId={selectedSpecId} onSelect={onSelect} />
      )}
    </div>
  );
}

export { SpecStatusBadge };
