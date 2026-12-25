/** What a project list card says about a project: its name, age and status. The host words them. */
import type { ProjectCard } from "./media.js";
import { baseName } from "./project.js";

/** The stored project name, else the folder name without `folderSuffix` and de-slugged. */
export function projectDisplayName(dir: string, name: string | null | undefined, folderSuffix = ""): string {
  if (name) return name;
  const base = baseName(dir);
  const folder = folderSuffix && base.endsWith(folderSuffix) ? base.slice(0, -folderSuffix.length) : base;
  const words = folder.replace(/[-_]+/g, " ").trim();
  return words.length > 0 ? words[0]!.toUpperCase() + words.slice(1) : folder;
}

export type ProjectAge = { unit: "now" } | { unit: "minutes" | "hours" | "days"; value: number };

/** Age of an edit time in unix seconds; null when there is none. Under 90 s is "now". */
export function projectAge(editedS: number | null | undefined, nowMs = Date.now()): ProjectAge | null {
  if (!editedS) return null;
  const s = Math.max(0, nowMs / 1000 - editedS);
  if (s < 90) return { unit: "now" };
  if (s < 3600) return { unit: "minutes", value: Math.round(s / 60) };
  if (s < 86400) return { unit: "hours", value: Math.round(s / 3600) };
  return { unit: "days", value: Math.round(s / 86400) };
}

const PROJECT_STATUSES = ["finished", "needs_review", "media_only", "missing_media"] as const;
export type ProjectStatus = (typeof PROJECT_STATUSES)[number];

/** The engine's status when known; else missing media for a card with an error, else media only. */
export function projectStatus(card: Pick<ProjectCard, "status" | "error">): ProjectStatus {
  return PROJECT_STATUSES.find((s) => s === card.status) ?? (card.error ? "missing_media" : "media_only");
}
