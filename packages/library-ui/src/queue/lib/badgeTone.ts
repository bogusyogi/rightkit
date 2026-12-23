import type { JobInfo } from "../contract.js";

export type BadgeTone = "neutral" | "accent" | "ok" | "warn" | "bad";

// Nearest RightKit Badge tone per source kind; failures and sign-in needs override it.
const kindTone: Partial<Record<JobInfo["kind"], BadgeTone>> = {
  instagram_post: "accent",
  carousel: "accent",
  reel: "accent",
  threads: "accent",
  facebook: "accent",
  tiktok: "accent",
  youtube: "bad",
};

export function badgeTone(job: JobInfo): BadgeTone {
  if (job.stage === "error") return "bad";
  if (job.needs_auth) return "warn";
  return kindTone[job.kind] ?? "neutral";
}
