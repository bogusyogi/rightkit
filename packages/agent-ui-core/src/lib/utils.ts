import type { PermissionMode } from "./daemon.js";
import type { CoreSandboxSettings } from "./types.js";
import { hostAppName } from "../appName.js";

export function projectName(path: string) {
  return path.split(/[\\/]/).filter(Boolean).at(-1) ?? path;
}

export function displayPath(path: string) {
  const plain = path.replace(/^[\\/]{2}\?[\\/]/, "").replace(/^UNC[\\/]/i, "\\\\");
  return /^[a-z]:/i.test(plain) || plain.startsWith("\\\\") ? plain.replaceAll("/", "\\") : plain;
}

/** Lowercases a Windows path (drive or UNC), whose case carries no meaning; others are kept as they are. */
export function foldWindowsPathCase(path: string): string {
  return /^(?:[a-z]:|[\\/]{2})/i.test(path) ? path.toLowerCase() : path;
}

export function workspaceMenuLabel(path: string) {
  const parts = path.split(/[\\/]/).filter(Boolean);
  const name = parts.at(-1) ?? path;
  const parent = parts.at(-2);
  return parent ? `${parent}/${name}` : name;
}

export function visibleWorkspacePaths(paths: string[]) {
  const seen = new Set<string>();
  return paths.filter((path) => {
    const normalized = path.trim().replaceAll("\\", "/");
    const key = foldWindowsPathCase(normalized);
    if (!normalized || seen.has(key) || isScratchWorkspace(normalized.toLowerCase())) return false;
    seen.add(key);
    return true;
  });
}

function isScratchWorkspace(path: string) {
  const name = path.split("/").filter(Boolean).at(-1);
  return (
    path.includes("/.codex-tmp/") || path.includes("/appdata/local/temp/") || name === ".test-ws"
  );
}

export type SetStatus = (status: string) => void;

export type SetCoreSandboxSettings = (settings: CoreSandboxSettings) => void;

export function messageOf(
  error: unknown,
  fallback = "The requested action could not be completed.",
): string {
  if (!(error instanceof Error)) return fallback;
  const message = error.message;
  const statusMatch = message.match(/failed:\s*(\d{3})\b/);
  if (statusMatch) {
    const status = Number(statusMatch[1]);
    if (status === 402) return `This feature needs ${hostAppName()} Pro.`;
    if (status === 401 || status === 403) return `Activate ${hostAppName()} to use this.`;
    if (status === 404) return fallback;
    if (status >= 500) {
      const detail = message
        .split(/\s+—\s+/)
        .slice(1)
        .join(" — ")
        .trim();
      return detail
        ? `${fallback} — ${detail}`
        : `${fallback} — the local engine returned an error.`;
    }
  }
  return message;
}

const PERMISSION_LABELS: Record<string, string> = {
  plan: "Plan only",
  "accept-edits": "Accept edits",
  "auto-safe": "Auto safe",
  bypass: "Full access",
};

export function permissionLabel(mode: PermissionMode | null): string {
  if (mode === null) return "";
  return PERMISSION_LABELS[mode] ?? "Ask first";
}

export function parseCommaList(value: string, options: { dedupe?: boolean } = {}): string[] {
  const parts = value
    .split(",")
    .map((part) => part.trim())
    .filter(Boolean);
  if (!options.dedupe) return parts;
  const seen = new Set<string>();
  return parts.filter((part) => {
    if (seen.has(part)) return false;
    seen.add(part);
    return true;
  });
}

/** Splits a typed tool list on spaces and commas. */
export function parseToolList(value: string): string[] {
  return value.split(/[\s,]+/).filter(Boolean);
}

/** A score held to 0..1. */
export function clampUnit(value: number): number {
  return Math.max(0, Math.min(1, value));
}

/** A number field shows 0 rather than NaN or infinity. */
export function finiteOrZero(value: number): number {
  return Number.isFinite(value) ? value : 0;
}

/** Typed input held to a count of at least one. */
export function atLeastOne(raw: string): number {
  return Math.max(1, Number(raw) || 1);
}

/** Typed input held to an amount of zero or more. */
export function atLeastZero(raw: string): number {
  return Math.max(0, Number(raw) || 0);
}

/** Radius, circumference and filled fraction of a progress ring with a 3px allowance for its stroke. */
export function ringGeometry(fraction: number, size: number) {
  const r = (size - 3) / 2;
  return { r, c: 2 * Math.PI * r, f: clampUnit(fraction) };
}

/** How long a process has been quiet, once that reaches a minute; null before. */
export function quietProcessMs(quietSeconds: number | undefined): number | null {
  return typeof quietSeconds === "number" && quietSeconds >= 60 ? quietSeconds * 1000 : null;
}

/** A score, confidence or rate as it is shown: a fixed number of decimals. */
export function formatScore(value: number, digits = 2): string {
  return value.toFixed(digits);
}

/** The latest line a process wrote, under whichever name the engine gave it. */
export function processOutputLine(process: { lastLine?: string; lastOutputLine?: string }): string | undefined {
  return process.lastLine || process.lastOutputLine;
}

/** The first of `brands` named in the workspace path, else the folder name up to its first - or _. */
export function projectBrandFor(workspaceRoot: string, brands: readonly string[]): string | null {
  const root = workspaceRoot.toLowerCase();
  if (!root) return null;
  const brand = brands.find((name) => root.includes(name));
  if (brand) return brand;
  const tail = root.replace(/\\/g, "/").split("/").filter(Boolean).pop() ?? null;
  return tail ? tail.split(/[-_]/)[0] : null;
}

/** Whether the composer has anything to show above its editor. */
export function hasComposerTopStrip(
  references: readonly unknown[],
  unrepresentedAttachments: readonly unknown[],
  stagedAttachments: readonly unknown[],
  templatesFailure: unknown,
): boolean {
  return (
    references.length > 0 ||
    unrepresentedAttachments.length > 0 ||
    stagedAttachments.length > 0 ||
    Boolean(templatesFailure)
  );
}

/** Where a tool stands against a session's allow and disallow lists. */
export function toolListStatus(
  name: string,
  allowedTools: readonly string[] | null | undefined,
  disallowedTools: readonly string[] | null | undefined,
): { allowList: "listed" | "unlisted" | "none"; disallowed: boolean } {
  const allowed = allowedTools ?? [];
  return {
    allowList: allowed.includes(name) ? "listed" : allowed.length ? "unlisted" : "none",
    disallowed: (disallowedTools ?? []).includes(name),
  };
}

export function capitalizeFirst(value: string): string {
  return value.charAt(0).toUpperCase() + value.slice(1);
}

/** The data URL of base64 `data` of the media type `mimeType`. */
export function dataUrl(mimeType: string, data: string): string {
  return `data:${mimeType};base64,${data}`;
}

/** The data URL of an image attachment; nothing for any other kind. */
export function imageSource(attachment: { type: string; mimeType: string; data: string }): string | undefined {
  return attachment.type === "image" ? dataUrl(attachment.mimeType, attachment.data) : undefined;
}
