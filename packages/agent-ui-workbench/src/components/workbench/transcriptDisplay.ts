/** Cuts tool output to `limit` characters and reports whether anything was cut. */
export function truncateOutput(text: string, limit: number): { head: string; truncated: boolean } {
  return { head: text.slice(0, limit), truncated: text.length > limit };
}

/** The path a diff header shows, without the git `a/` or `b/` prefix. */
export function diffDisplayPath(filePath: string): string {
  return filePath.replace(/^(a|b)\//, "");
}
