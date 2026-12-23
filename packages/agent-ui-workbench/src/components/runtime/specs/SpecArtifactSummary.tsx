import {
  EmptyState,
  Table,
  TableBody,
  TableCell,
  TableHead,
  TableHeaderCell,
  TableRow,
} from "@rightkit/react-shell/react";
import RuntimeStat from "../RuntimeStat.js";
import { buildSpecCoverageRows, coverageTotals } from "./coverage.js";
import { specEvidenceState } from "./derivations.js";
import type {
  SpecAnalysisBadgeProps,
  SpecArtifactSummaryProps,
  SpecCoverageMatrixProps,
  SpecCoverageStatusProps,
} from "./types.js";
import type {
  SpecAnalysisRun,
  SpecEvidence,
  SpecFinding,
  SpecTrace,
} from "@rightkit/agent-ui-core/lib/types";
import { presentSpecsLook, type SpecsLook } from "./specsLook.js";

function SpecAnalysisBadge({ status, look }: SpecAnalysisBadgeProps & { look?: Partial<SpecsLook> }) {
  const l = { ...presentSpecsLook, ...look };
  const color =
    status === "pass"
      ? "border-accent-2 text-accent-2"
      : status === "block"
        ? "border-danger text-danger"
        : "border-warning text-warning";
  return (
    <span className={`${l.analysisStatus} ${color}`}>
      {status}
    </span>
  );
}

function SpecCoverageStatus({ status, look }: SpecCoverageStatusProps & { look?: Partial<SpecsLook> }) {
  const l = { ...presentSpecsLook, ...look };
  const label = status === "covered" ? "covered" : status === "partial" ? "partial" : "missing";
  const className =
    status === "covered"
      ? "border-accent-2 text-accent-2"
      : status === "partial"
        ? "border-warning text-warning"
        : "border-line text-text-3";
  return (
    <span
      className={`${l.coverageStatus} ${className}`}
    >
      {label}
    </span>
  );
}

function SpecCoverageMatrix({ spec, tasks, trace, look }: SpecCoverageMatrixProps & { look?: Partial<SpecsLook> }) {
  const l = { ...presentSpecsLook, ...look };
  const rows = buildSpecCoverageRows(spec, tasks, trace);
  const { covered, partial } = coverageTotals(rows);
  return (
    <div className="mt-3 rounded-md border border-line bg-panel">
      <div className="flex items-center gap-3 border-b border-line px-3 py-2">
        <strong className="text-[12px] text-text">Coverage matrix</strong>
        <span className={l.coverageNote}>
          {covered}/{rows.length} covered · {partial} partial
        </span>
      </div>
      {rows.length === 0 ? (
        <div className="px-3 py-3 text-[12px] text-text-3">
          Coverage rows appear after the spec contains stories, requirements, criteria, or tasks.
        </div>
      ) : (
        <div className="max-h-72 overflow-y-auto">
          <Table dense label="Coverage matrix" className="table-fixed">
            <TableHead className="sticky top-0 bg-panel-2">
              <TableRow>
                <TableHeaderCell className="w-24">Kind</TableHeaderCell>
                <TableHeaderCell>Item</TableHeaderCell>
                <TableHeaderCell className="w-20">Tasks</TableHeaderCell>
                <TableHeaderCell className="w-24">Evidence</TableHeaderCell>
                <TableHeaderCell className="w-24">Status</TableHeaderCell>
              </TableRow>
            </TableHead>
            <TableBody>
              {rows.map((row) => (
                <TableRow key={`${row.kind}:${row.id}`}>
                  <TableCell className="align-top text-text-3">{row.kind}</TableCell>
                  <TableCell className="min-w-0 align-top">
                    <code className="mr-2 text-accent-2">{row.id}</code>
                    <span className="text-text-2">{row.label}</span>
                  </TableCell>
                  <TableCell className="align-top">{row.mappedTasks}</TableCell>
                  <TableCell className="align-top">{row.evidence}</TableCell>
                  <TableCell className="align-top">
                    <SpecCoverageStatus look={look} status={row.status} />
                  </TableCell>
                </TableRow>
              ))}
            </TableBody>
          </Table>
        </div>
      )}
    </div>
  );
}

function SpecAnalysisPanel({ analysis, look }: { analysis: SpecAnalysisRun } & { look?: Partial<SpecsLook> }) {
  const l = { ...presentSpecsLook, ...look };
  return (
    <div className="flex flex-col divide-y divide-line">
      <div className="px-5 py-3">
        <div className="flex items-center gap-2">
          <SpecAnalysisBadge look={look} status={analysis.status} />
          <code className={l.analysisId}>{analysis.id}</code>
        </div>
        <p className={l.analysisSummary}>
          {analysis.coverage.requirementsWithTasks}/{analysis.coverage.requirementCount}{" "}
          requirements mapped · {analysis.coverage.buildableCriteriaWithEvidence}/
          {analysis.coverage.successCriteriaCount} criteria proven
        </p>
      </div>
      {analysis.findings.length === 0 ? (
        <div className="px-5 py-3 text-[12px] text-text-2">No findings.</div>
      ) : (
        analysis.findings.map((finding: SpecFinding) => (
          <div className="px-5 py-3" key={finding.id}>
            <div className="flex items-center gap-2">
              <span className={l.findingSeverity}>
                {finding.severity}
              </span>
              <code className={l.findingKind}>{finding.kind}</code>
            </div>
            <p className="mt-1 text-[12px] leading-relaxed text-text-2">{finding.message}</p>
          </div>
        ))
      )}
    </div>
  );
}

function SpecEvidencePanel({ trace, look }: { trace: SpecTrace | null } & { look?: Partial<SpecsLook> }) {
  const l = { ...presentSpecsLook, ...look };
  if (!trace?.evidence.length) {
    return (
      <EmptyState title="No trace evidence">{"Hash-bound artifacts with spec metadata appear here after implementation work produces evidence."}</EmptyState>
    );
  }
  return (
    <div className="flex flex-col divide-y divide-line">
      {trace.evidence.map((item: SpecEvidence) => (
        <div className="px-5 py-3" key={item.id}>
          <div className="flex items-center gap-2">
            <strong className="min-w-0 flex-1 truncate text-[12px] text-text">{item.path}</strong>
            <span className={l.coverageNote}>
              {specEvidenceState(item)}
            </span>
          </div>
          <code className={l.evidenceHash}>{item.contentHash}</code>
        </div>
      ))}
    </div>
  );
}

export default function SpecArtifactSummary({
  specs,
  envelope,
  analysis,
  trace,
  look,
}: SpecArtifactSummaryProps & { look?: Partial<SpecsLook> }) {
  const l = { ...presentSpecsLook, ...look };
  const coverage = analysis?.coverage;
  const spec = envelope?.spec;
  return (
    <div className="min-w-0">
      <div className="grid grid-cols-5 gap-3 border-b border-line px-5 py-3">
        <RuntimeStat containerClassName={look?.statContainer} labelClassName={look?.statLabel} label="Specs" value={specs.length} />
        <RuntimeStat containerClassName={look?.statContainer} labelClassName={look?.statLabel} label="Tasks" value={envelope?.tasks.length ?? 0} />
        <RuntimeStat containerClassName={look?.statContainer} labelClassName={look?.statLabel} label="Req mapped" value={coverage?.requirementsWithTasks ?? 0} />
        <RuntimeStat containerClassName={look?.statContainer} labelClassName={look?.statLabel} label="Criteria proven" value={coverage?.buildableCriteriaWithEvidence ?? 0} />
        <RuntimeStat containerClassName={look?.statContainer} labelClassName={look?.statLabel} label="Trace links" value={trace?.links.length ?? 0} />
      </div>
      <div className={l.analysisHeading}>
        Analysis
      </div>
      {analysis ? (
        <SpecAnalysisPanel look={look} analysis={analysis} />
      ) : (
        <EmptyState title="No analysis">{"Run analysis to see requirement, task, and evidence coverage."}</EmptyState>
      )}
      <div className={l.evidenceHeading}>
        Evidence
      </div>
      <SpecEvidencePanel look={look} trace={trace} />
      {spec ? <SpecCoverageMatrix look={look} spec={spec} tasks={envelope?.tasks ?? []} trace={trace} /> : null}
    </div>
  );
}

export { SpecCoverageMatrix, SpecCoverageStatus, SpecAnalysisBadge, buildSpecCoverageRows };
