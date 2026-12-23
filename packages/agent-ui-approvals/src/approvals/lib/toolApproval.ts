export function approvalDisplayDetail(_name: string, detail: string): string {
  try {
    const parsed = JSON.parse(detail) as Record<string, unknown>;
    if (typeof parsed.command === "string") return parsed.command;
    const path = parsed.path ?? parsed.filePath;
    if (typeof path === "string") return path;
  } catch {
    // Not JSON: the detail is already the text to show.
  }
  return detail;
}

export type ApprovalKind = "command" | "edit" | "browser" | "other";

export function approvalKind(name: string): ApprovalKind {
  if (name === "shell" || name === "powershell") return "command";
  if (["edit_file", "multi_edit", "write_file", "apply_patch"].includes(name)) return "edit";
  if (/browser|navigate|playwright|web_?fetch/i.test(name)) return "browser";
  return "other";
}

/** Reads a middleware's free-text decision. A refusal wins over any word of approval beside it. */
export function middlewareDecisionOutcome(decision: string): "deny" | "allow" | "neutral" {
  if (/deny|denied|block|reject/i.test(decision)) return "deny";
  if (/approve|allow|permit/i.test(decision)) return "allow";
  return "neutral";
}

export function approvalRequestPaths(
  detail: string,
  hunkPaths: Array<string | null | undefined> = [],
): string[] {
  const found = new Set<string>();
  for (const path of hunkPaths) if (path) found.add(path);
  try {
    const parsed = JSON.parse(detail) as Record<string, unknown>;
    const path = parsed.path ?? parsed.filePath ?? parsed.file_path ?? parsed.notebook_path;
    if (typeof path === "string" && path) found.add(path);
  } catch {
    // Not JSON: paths come from the diff or patch headers below.
  }
  for (const line of detail.split("\n")) {
    const diff = /^\+\+\+ (?:b\/)?(.+?)\s*$/.exec(line);
    if (diff && diff[1] !== "/dev/null") found.add(diff[1]);
    const patch = /^\*\*\* (?:Update|Add|Delete) File: (.+?)\s*$/.exec(line);
    if (patch) found.add(patch[1]);
  }
  return [...found];
}

/** What an approval card shows about a request: its kind, text, affected paths and reason. */
export function describeApprovalRequest(request: {
  name?: string;
  detail?: string;
  hunks?: ReadonlyArray<{ filePath?: string | null }>;
  effects?: { changes?: string[] | null } | null;
  riskLabel?: string | null;
}) {
  const name = request.name ?? "";
  const detail = request.detail ?? "";
  const effectPaths = request.effects?.changes ?? [];
  const rawReason = request.riskLabel?.trim();
  return {
    name,
    detail,
    kind: name ? approvalKind(name) : ("other" as const),
    shown: name ? approvalDisplayDetail(name, detail) : detail,
    paths:
      effectPaths.length > 0
        ? effectPaths
        : approvalRequestPaths(detail, (request.hunks ?? []).map((hunk) => hunk.filePath as string)),
    /** A risk label is a reason only when it reads as a sentence, not a code. */
    reason: rawReason && /\s/.test(rawReason) ? rawReason : undefined,
  };
}
