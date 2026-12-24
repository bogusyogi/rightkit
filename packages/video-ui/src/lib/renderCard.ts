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

/** The checks a card counts against a render. The speech check is on every report and is `not_applicable` when
 *  nobody asked for it, which is not an issue; `qa.list` counts the same way. */
export const failedQaChecks = <Check extends { id?: string; status?: string }>(checks: readonly Check[] | undefined): Check[] =>
  (checks ?? []).filter((check) => check.status !== "pass" && !(check.id === "speech.retranscription" && check.status === "not_applicable"));

/** A render passes only when the report's status is `pass` and it counts no issues. */
export const qaVerdict = (report: QaReportRow) => ({
  passed: report.status === "pass" && report.issues === 0,
  failed: failedQaChecks(report.checks),
});
