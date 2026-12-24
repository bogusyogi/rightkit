/** What a finished render's card says about it: frame shape, delivered loudness and QA verdict. The host words them. */
import type { QaReportRow, RenderFile } from "./media.js";

export type RenderAspect = "16:9" | "9:16" | "1:1";

const PRESET_ASPECT: Record<string, RenderAspect> = { youtube: "16:9", reels: "9:16", tiktok: "9:16", square: "1:1" };

/** The frame a render preset delivers; an unknown or absent preset reads as landscape. */
export const renderAspect = (preset: string | null | undefined): RenderAspect => PRESET_ASPECT[preset ?? ""] ?? "16:9";

/** Integrated loudness of the file: after normalising, else as measured; null when neither is a number. */
export function renderLoudness(record: RenderFile["record"]): number | null {
  const lufs = record?.loudness?.after?.input_i ?? record?.loudness?.measured?.input_i;
  return lufs != null && Number.isFinite(lufs) ? lufs : null;
}

/** The checks a card counts against a render. A `not_applicable` check (captions on a render without any, speech
 *  nobody asked for) is neither a pass nor an issue; `qa.list` counts the same way. */
export const failedQaChecks = <Check extends { status?: string }>(checks: readonly Check[] | undefined): Check[] =>
  (checks ?? []).filter((check) => check.status !== "pass" && check.status !== "not_applicable");

/** A render passes only when the report's status is `pass` and it counts no issues. */
export const qaVerdict = (report: QaReportRow) => ({
  passed: report.status === "pass" && report.issues === 0,
  failed: failedQaChecks(report.checks),
});

/** Which short-form platform an engine platform id is for; null when it names none of them. */
export function shortsPlatform(id: string): "shorts" | "reels" | "tiktok" | null {
  const s = id.toLowerCase();
  if (s.includes("short")) return "shorts";
  if (s.includes("reel")) return "reels";
  if (s.includes("tiktok")) return "tiktok";
  return null;
}
