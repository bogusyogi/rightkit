// The report a host makes of its crash reports and log errors: the records, how each source reads, and the plain-text copy.
// The commands, the source names and the wording are the host's.

export interface DiagnosticRow {
  id: string;
  timeMs: number;
  process: string;
  kind: string;
  source: string;
  summary: string;
}

export type DiagnosticSourceState = 'ok' | 'empty' | 'partial' | 'unavailable' | 'unsupported' | 'withheld';

export interface DiagnosticSource {
  source: string;
  state: DiagnosticSourceState | (string & {});
  count: number;
  reason: string | null;
}

export interface DiagnosticReport {
  rows: DiagnosticRow[];
  sources: DiagnosticSource[];
  generatedMs: number;
}

/** `ok` when a source was read, `warn` when it was not or only in part; undefined when it does not apply. */
export const diagnosticSourceLevel = (state: string): 'ok' | 'warn' | undefined =>
  state === 'ok' || state === 'empty' ? 'ok' : state === 'partial' || state === 'unavailable' ? 'warn' : undefined;

/** A source can be shown in the file manager unless it does not exist on this system. */
export const diagnosticSourceRevealable = (state: string): boolean => state !== 'unsupported';

/** The report as text to paste: a line for each source, then a line for each row. */
export const diagnosticReportText = (report: DiagnosticReport, sourceTitle: (source: string) => string): string =>
  [
    ...report.sources.map((s) => `${sourceTitle(s.source)}: ${s.state}${s.reason ? ` (${s.reason})` : ''}, ${s.count}`),
    '',
    ...report.rows.map((r) => `${new Date(r.timeMs).toISOString()}  ${r.process}  ${r.kind}  ${r.summary}`),
  ].join('\n');
