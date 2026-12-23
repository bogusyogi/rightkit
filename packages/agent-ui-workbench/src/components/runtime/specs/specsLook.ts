export type SpecsLook = {
  analysisStatus: string;
  coverageStatus: string;
  coverageNote: string;
  analysisId: string;
  analysisSummary: string;
  findingSeverity: string;
  findingKind: string;
  evidenceHash: string;
  analysisHeading: string;
  evidenceHeading: string;
  metricLabel: string;
  workflowCard: string;
  workflowTitle: string;
  workflowMeta: string;
  workflowRowLabel: string;
  workflowRowDetail: string;
  workflowEmpty: string;
  gateBadge: string;
  gateMeta: string;
  gateNote: string;
  findingRow: string;
  findingKindCode: string;
  findingMessage: string;
  gateEmpty: string;
  headerSummary: string;
  headerId: string;
  statusBadge: string;
  createTitle: string;
  createBody: string;
  rowIdle: string;
  rowMeta: string;
  rowId: string;
  listHeading: string;
  taskHeading: string;
  taskBody: string;
  taskField: string;
  taskId: string;
  taskStatus: string;
  taskDetail: string;
  verdictBadge: string;
  sourceRow: string;
  sourceStatus: string;
  sourcePath: string;
  sourceHash: string;
  decisionSource: string;
  decisionRationale: string;
  sourceField: string;
  evidenceField: string;
  verdictSelect: string;
  rationaleField: string;
  evidenceIdsField: string;
  decisionCount: string;
  sourcesHeading: string;
  decisionsHeading: string;
  statContainer?: string;
  statLabel?: string;
  action?: string;
};
export const presentSpecsLook: SpecsLook = {
  analysisStatus:
    "rounded border bg-panel px-2 py-0.5 text-[10px] font-semibold",
  coverageStatus:
    "inline-flex rounded border bg-bg px-2 py-0.5 text-[10px] font-semibold uppercase",
  coverageNote:
    "text-[11px] text-text-3",
  analysisId:
    "truncate text-[11px] text-text-3",
  analysisSummary:
    "mt-2 text-[11px] text-text-3",
  findingSeverity:
    "rounded border border-line bg-panel px-2 py-0.5 text-[10px] text-text-3",
  findingKind:
    "truncate text-[11px] text-accent-2",
  evidenceHash:
    "mt-1 block truncate text-[11px] text-accent-2",
  analysisHeading:
    "border-b border-line px-5 py-2 text-[11px] font-semibold uppercase text-text-3",
  evidenceHeading:
    "border-y border-line px-5 py-2 text-[11px] font-semibold uppercase text-text-3",
  metricLabel:
    "block text-[10px] font-semibold uppercase text-text-3",
  workflowCard:
    "rounded border border-line bg-bg px-2.5 py-2",
  workflowTitle:
    "shrink-0 text-[11px] text-text-2",
  workflowMeta:
    "min-w-0 truncate text-[10px] text-text-3",
  workflowRowLabel:
    "text-[10px] text-accent-2",
  workflowRowDetail:
    "min-w-0 truncate text-[11px] text-text-2",
  workflowEmpty:
    "mt-1.5 text-[11px] text-text-3",
  gateBadge:
    "rounded border bg-bg px-2 py-0.5 text-[10px] font-semibold",
  gateMeta:
    "shrink-0 text-[11px] text-text-3",
  gateNote:
    "mt-2 text-[11px] text-text-3",
  findingRow:
    "grid grid-cols-[auto_minmax(0,1fr)] gap-2 rounded border border-line bg-bg px-2 py-1.5",
  findingKindCode:
    "text-[10px] text-accent-2",
  findingMessage:
    "min-w-0 truncate text-[11px] text-text-2",
  gateEmpty:
    "mt-2 text-[11px] text-text-3",
  headerSummary:
    "mt-1 truncate text-[11px] text-text-3",
  headerId:
    "mt-1 block truncate text-[11px] text-accent-2",
  statusBadge:
    "rounded border bg-panel px-2 py-0.5 text-[10px] font-semibold",
  createTitle:
    "mb-2 h-8 w-full rounded-md border border-line bg-panel px-3 text-[12px] text-text outline-none placeholder:text-text-3",
  createBody:
    "min-h-24 w-full resize-y rounded-md border border-line bg-panel px-3 py-2 text-[12px] leading-relaxed text-text outline-none placeholder:text-text-3",
  rowIdle:
    "bg-transparent hover:bg-panel",
  rowMeta:
    "mt-1 truncate text-[11px] text-text-3",
  rowId:
    "mt-1 block truncate text-[11px] text-accent-2",
  listHeading:
    "border-b border-line px-5 py-2 text-[11px] font-semibold uppercase text-text-3",
  taskHeading:
    "border-b border-line px-5 py-2 text-[11px] font-semibold uppercase text-text-3",
  taskBody:
    "min-h-20 w-full resize-y rounded-md border border-line bg-panel px-3 py-2 text-[12px] leading-relaxed text-text outline-none placeholder:text-text-3",
  taskField:
    "h-8 rounded-md border border-line bg-panel px-3 text-[12px] text-text outline-none placeholder:text-text-3",
  taskId:
    "rounded border border-line bg-panel px-2 py-0.5 text-[10px] text-accent-2",
  taskStatus:
    "text-[11px] text-text-3",
  taskDetail:
    "mt-1 truncate text-[11px] text-text-3",
  verdictBadge:
    "rounded border bg-bg px-2 py-0.5 text-[10px] font-semibold uppercase",
  sourceRow:
    "min-w-0 px-3 py-2 text-left hover:bg-panel-2",
  sourceStatus:
    "rounded border border-line bg-bg px-2 py-0.5 text-[10px] uppercase text-text-3",
  sourcePath:
    "min-w-0 flex-1 truncate text-[11px] text-accent-2",
  sourceHash:
    "mt-1 block truncate text-[10px] text-text-3",
  decisionSource:
    "min-w-0 flex-1 truncate text-[11px] text-accent-2",
  decisionRationale:
    "mt-1 truncate text-[10px] text-text-3",
  sourceField:
    "h-8 rounded-md border border-line bg-bg px-3 text-[12px] text-text outline-none placeholder:text-text-3",
  evidenceField:
    "mt-2 h-8 w-full rounded-md border border-line bg-bg px-3 text-[12px] text-text outline-none placeholder:text-text-3",
  verdictSelect:
    "mt-2 h-8 w-full rounded-md border border-line bg-bg px-3 text-[12px] text-text outline-none",
  rationaleField:
    "mt-2 min-h-20 w-full resize-y rounded-md border border-line bg-bg px-3 py-2 text-[12px] leading-relaxed text-text outline-none placeholder:text-text-3",
  evidenceIdsField:
    "mt-2 h-8 w-full rounded-md border border-line bg-bg px-3 text-[12px] text-text outline-none placeholder:text-text-3",
  decisionCount:
    "text-[11px] text-text-3",
  sourcesHeading:
    "border-b border-line px-3 py-2 text-[10px] font-semibold uppercase text-text-3",
  decisionsHeading:
    "border-y border-line px-3 py-2 text-[10px] font-semibold uppercase text-text-3",
};
