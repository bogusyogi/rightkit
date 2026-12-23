import { Select } from "@rightkit/react-shell/react";
import { canRecordConstitutionDecision, constitutionVerdictCounts } from "./derivations.js";
import type { ConstitutionSource } from "@rightkit/agent-ui-core/lib/types";
import type { SpecConstitutionPanelProps, SpecConstitutionVerdictProps } from "./types.js";
import { presentSpecsLook, type SpecsLook } from "./specsLook.js";

function SpecConstitutionVerdict({ verdict, look }: SpecConstitutionVerdictProps & { look?: Partial<SpecsLook> }) {
  const l = { ...presentSpecsLook, ...look };
  const className =
    verdict === "compliant"
      ? "border-accent-2 text-accent-2"
      : verdict === "overridden"
        ? "border-warning text-warning"
        : "border-danger text-danger";
  return (
    <span
      className={`${l.verdictBadge} ${className}`}
    >
      {verdict}
    </span>
  );
}

function SpecConstitutionSources({
  sources,
  onDraft,
  look,
}: {
  sources: SpecConstitutionPanelProps["spec"]["constitutionSources"];
  onDraft: SpecConstitutionPanelProps["onDraft"];
} & { look?: Partial<SpecsLook> }) {
  const l = { ...presentSpecsLook, ...look };
  if (sources.length === 0) {
    return (
      <div className="px-3 py-3 text-[12px] text-text-3">
        No constitution source is attached to this spec.
      </div>
    );
  }
  return (
    <div className="flex flex-col divide-y divide-line">
      {sources.map((source: ConstitutionSource) => (
        <button
          className={l.sourceRow}
          key={`${source.path}:${source.bodySha256}`}
          type="button"
          onClick={() =>
            onDraft({
              sourcePath: source.path,
              sourceSha256: source.bodySha256,
            })
          }
        >
          <div className="flex items-center gap-2">
            <span className={l.sourceStatus}>
              {source.scope}
            </span>
            <code className={l.sourcePath}>{source.path}</code>
          </div>
          <code className={l.sourceHash}>{source.bodySha256}</code>
        </button>
      ))}
    </div>
  );
}

function SpecConstitutionDecisions({
  decisions,
  look,
}: {
  decisions: SpecConstitutionPanelProps["decisions"];
} & { look?: Partial<SpecsLook> }) {
  const l = { ...presentSpecsLook, ...look };
  if (decisions.length === 0) {
    return (
      <div className="px-3 py-3 text-[12px] text-text-3">
        No constitution decisions recorded yet.
      </div>
    );
  }
  return (
    <div className="max-h-64 overflow-y-auto">
      {decisions.map((decision) => (
        <div className="border-b border-line px-3 py-2 last:border-b-0" key={decision.id}>
          <div className="flex items-center gap-2">
            <SpecConstitutionVerdict look={look} verdict={decision.verdict} />
            <code className={l.decisionSource}>
              {decision.rule}
            </code>
          </div>
          <p className="mt-1 text-[12px] leading-relaxed text-text-2">
            {decision.rationale || "No rationale recorded."}
          </p>
          <p className={l.decisionRationale}>
            {decision.sourcePath} · evidence {decision.evidenceIds.join(", ") || "none"}
          </p>
        </div>
      ))}
    </div>
  );
}

function SpecConstitutionDraftForm({
  draft,
  pending,
  onDraft,
  onRecord,
  look,
}: {
  draft: SpecConstitutionPanelProps["draft"];
  pending: boolean;
  onDraft: SpecConstitutionPanelProps["onDraft"];
  onRecord: SpecConstitutionPanelProps["onRecord"];
} & { look?: Partial<SpecsLook> }) {
  const l = { ...presentSpecsLook, ...look };
  return (
    <div className="min-w-0 px-3 py-3">
      <div className="grid grid-cols-2 gap-2">
        <input
          aria-label="Source path"
          className={l.sourceField}
          placeholder="Source path"
          value={draft.sourcePath}
          onChange={(event) => onDraft({ sourcePath: event.target.value })}
        />
        <input
          aria-label="Source sha256"
          className={l.sourceField}
          placeholder="Source sha256"
          value={draft.sourceSha256}
          onChange={(event) => onDraft({ sourceSha256: event.target.value })}
        />
      </div>
      <input
        aria-label="Rule or requirement"
        className={l.evidenceField}
        placeholder="Rule or requirement"
        value={draft.rule}
        onChange={(event) => onDraft({ rule: event.target.value })}
      />
      <Select value={draft.verdict} options={[{ value: "compliant", label: "Compliant" }, { value: "violation", label: "Violation" }, { value: "overridden", label: "Overridden" }]} onChange={(value) => onDraft({ verdict: value as SpecConstitutionPanelProps["draft"]["verdict"] })} label="Verdict" className={l.verdictSelect} />
      <textarea
        aria-label="Rationale"
        className={l.rationaleField}
        placeholder="Rationale"
        value={draft.rationale}
        onChange={(event) => onDraft({ rationale: event.target.value })}
      />
      <input
        aria-label="Evidence IDs"
        className={l.evidenceIdsField}
        placeholder="Evidence IDs"
        value={draft.evidenceIds}
        onChange={(event) => onDraft({ evidenceIds: event.target.value })}
      />
      <button
        className="mt-2 inline-flex h-8 items-center rounded-md border border-line bg-raised px-3 text-[12px] font-semibold text-text disabled:cursor-not-allowed disabled:opacity-50"
        disabled={!canRecordConstitutionDecision(draft, pending)}
        type="button"
        onClick={onRecord}
      >
        {pending ? "Recording" : "Record decision"}
      </button>
    </div>
  );
}

export default function SpecConstitutionPanel({
  spec,
  decisions,
  draft,
  pending,
  onDraft,
  onRecord,
  look,
}: SpecConstitutionPanelProps & { look?: Partial<SpecsLook> }) {
  const l = { ...presentSpecsLook, ...look };
  const { violations, overrides } = constitutionVerdictCounts(decisions);
  return (
    <div className="mt-3 rounded-md border border-line bg-panel">
      <div className="flex items-center gap-3 border-b border-line px-3 py-2">
        <strong className="text-[12px] text-text">Constitution review</strong>
        <span className={l.decisionCount}>
          {spec.constitutionSources.length} sources · {decisions.length} decisions · {violations}{" "}
          violations · {overrides} overrides
        </span>
      </div>
      <div className="grid grid-cols-[minmax(0,0.52fr)_minmax(260px,0.48fr)] divide-x divide-line">
        <div className="min-w-0">
          <div className={l.sourcesHeading}>
            Sources
          </div>
          <SpecConstitutionSources look={look} sources={spec.constitutionSources} onDraft={onDraft} />
          <div className={l.decisionsHeading}>
            Decisions
          </div>
          <SpecConstitutionDecisions look={look} decisions={decisions} />
        </div>
        <SpecConstitutionDraftForm look={look}
          draft={draft}
          pending={pending}
          onDraft={onDraft}
          onRecord={onRecord}
        />
      </div>
    </div>
  );
}

export { SpecConstitutionVerdict };
