/** The arguments besides `command` that change how or where a shell tool runs it, vendor shells' included. */
const SHELL_SETTINGS = [
  "run_in_background",
  "workdir",
  "cwd",
  "execution_channel",
  "pty_size",
  "timeout_ms",
  "timeout",
  "dangerouslyDisableSandbox",
  "sandbox_permissions",
  "with_escalated_permissions",
  "additional_permissions",
];

/**
 * A shell command with the settings it asks for. They come first, so a long command cannot push them
 * out of view, and as JSON, so a value cannot add a line of its own.
 */
function shellText(args: Record<string, unknown>, command: string): string {
  const settings = SHELL_SETTINGS.filter(
    (key) => args[key] !== undefined && args[key] !== null && args[key] !== false,
  ).map((key) => `${key}: ${JSON.stringify(args[key])}`);
  return settings.length > 0 ? `${settings.join("\n")}\n\n${command}` : command;
}

/**
 * The text to show for a request. The tool's true name chooses which arguments sum it up: the
 * command of a shell tool with its settings, the path of a file tool. The model can add any key,
 * so every other tool is shown with all its arguments.
 */
export function approvalDisplayDetail(name: string, detail: string): string {
  try {
    const parsed = JSON.parse(detail) as Record<string, unknown>;
    const kind = approvalKind(name);
    if (kind === "command" && typeof parsed.command === "string") return shellText(parsed, parsed.command);
    // A patch names its own files; a `path` beside it is text the tool ignores.
    if (name === "apply_patch") return typeof parsed.patch === "string" ? parsed.patch : detail;
    if (kind === "edit" && typeof parsed.path === "string") return parsed.path;
  } catch {
    // Not JSON: the detail is already the text to show.
  }
  return detail;
}

export type ApprovalKind = "command" | "edit" | "browser" | "other";

export function approvalKind(name: string): ApprovalKind {
  if (["shell", "powershell", "Bash", "bash"].includes(name)) return "command";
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

/** What the engine says decided this approval: the policy's source, else the risk label. */
export function approvalPolicySource(
  approval: { policySource?: string | null; riskLabel?: string | null },
  fallback: string,
): string {
  return approval.policySource || approval.riskLabel || fallback;
}

export function approvalRequestPaths(
  detail: string,
  hunkPaths: Array<string | null | undefined> = [],
  name = "",
): string[] {
  const found = new Set<string>();
  for (const path of hunkPaths) if (path) found.add(path);
  try {
    const parsed = JSON.parse(detail) as Record<string, unknown>;
    const path = parsed.path ?? parsed.filePath ?? parsed.file_path ?? parsed.notebook_path;
    if (name === "apply_patch") {
      // Only the headers in the patch count; a `path` beside it is text the tool ignores.
      const patch = typeof parsed.patch === "string" ? parsed.patch : "";
      for (const line of patch.split("\n")) {
        const header = /^\*\*\* (?:(?:Update|Add|Delete) File: )?(.+?)\s*$/.exec(line)?.[1];
        if (header && !/^(Begin Patch|End Patch|End of File)$/.test(header)) found.add(header);
      }
      return [...found];
    }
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
        : approvalRequestPaths(
            detail,
            (request.hunks ?? []).map((hunk) => hunk.filePath as string),
            name,
          ),
    /** A risk label is a reason only when it reads as a sentence, not a code. */
    reason: rawReason && /\s/.test(rawReason) ? rawReason : undefined,
  };
}

/** The vendor's own title, description and reason, trimmed; null when it sent none of them. */
export function vendorApprovalWords(
  details: { title?: unknown; description?: unknown; reason?: unknown } | null | undefined,
): { title: string; description: string; reason: string } | null {
  const words = (value: unknown) => (typeof value === "string" ? value.trim() : "");
  const title = words(details?.title);
  const description = words(details?.description);
  const reason = words(details?.reason);
  return title || description || reason ? { title, description, reason } : null;
}

/** A request's own summary heads its card, else the host's title for the tool, else the host's fallback. */
export function approvalCardTitle(
  summary: string | null | undefined,
  name: string,
  words: { forTool: (name: string) => string; fallback: string },
): string {
  return summary?.trim() || (name ? words.forTool(name) : words.fallback);
}

export type ApprovalChangesFact =
  | { kind: "path"; path: string }
  | { kind: "files"; count: number }
  | { kind: "summary"; summary: string }
  | { kind: "none" };

/** What a request changes: the paths it names come before the engine's summary. */
export function approvalChangesFact(
  paths: readonly string[],
  summary: string | null | undefined,
): ApprovalChangesFact {
  if (paths.length === 1) return { kind: "path", path: paths[0] as string };
  if (paths.length > 1) return { kind: "files", count: paths.length };
  return summary ? { kind: "summary", summary } : { kind: "none" };
}

export function approvalHunkText(hunk: { patch?: string | null; filePath?: string | null; header: string }): string {
  return hunk.patch || hunk.filePath || hunk.header;
}
