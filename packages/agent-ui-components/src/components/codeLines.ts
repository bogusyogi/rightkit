export interface CodeLine {
  text: string;
  lineNumber?: number | null;
  isInfo?: boolean;
  type?: "context" | "added" | "removed";
}

/** The number shown beside a line; an informational line has none. */
export function codeLineNumber(line: CodeLine): number | "" {
  return !line.isInfo && line.lineNumber != null ? line.lineNumber : "";
}
