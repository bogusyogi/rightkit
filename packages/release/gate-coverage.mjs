import fs from "node:fs";
import path from "node:path";

export const COVERAGE_SCHEMA = "rightkit.gate-coverage/1";

const duration = (value) => typeof value === "number" && Number.isFinite(value) && value >= 0 ? value : null;
function timingOf(value) {
  if (!value || typeof value !== "object" || typeof value.invocationId !== "string" || !value.invocationId) return null;
  return { invocationId: value.invocationId, elapsedMs: duration(value.elapsedMs), cacheLookupMs: duration(value.cacheLookupMs), executionMs: duration(value.executionMs) };
}
function telemetryOf(row) {
  const attempts = Array.isArray(row?.batchAttempts) ? row.batchAttempts.filter((entry) => entry && typeof entry.id === "string" && typeof entry.status === "string").map((entry) => ({ id: entry.id, status: entry.status, timing: timingOf(entry.timing) })) : [];
  const group = typeof row?.batchedWith?.id === "string" && row.batchedWith.id ? { group: row.batchedWith.id } : {};
  return { timing: timingOf(row?.timing), scanElapsedMs: duration(row?.scanElapsedMs), retryTiming: timingOf(row?.retried?.timing), batchAttempts: attempts, ...group };
}

export const isCrossTargetRow = (id) => /@[^@:]+$/.test(String(id));
export const limitedEvidenceOf = (report) => (report?.scans ?? []).filter((r) => r.evidence === "type-check-only").map((r) => ({ id: r.id, evidence: r.evidence }));

export function buildCoverageReport({ plan, scanResult, keys = new Map(), keyErrors = new Map(), cacheDisabled = null, classes = ["A", "B"], commit = null, startedAt = null, endedAt = null }) {
  const rows = new Map((scanResult?.scans ?? []).map((row) => [row.id, row]));
  const scans = (plan?.scans ?? []).map((scan) => {
    const row = rows.get(scan.id);
    const key = keys.get(scan.id) ?? null;
    const telemetry = telemetryOf(row);
    if (row) {
      const limited = isCrossTargetRow(scan.id) ? { evidence: "type-check-only" } : {};
      if (row.cached === true) return { id: scan.id, class: scan.class, ...telemetry, ...limited, coverage: "hit", status: row.status, key, reason: row.detail ?? "answered from the result cache" };
      if (row.status === "pass" || row.status === "fail") return { id: scan.id, class: scan.class, ...telemetry, ...limited, coverage: "ran", status: row.status, key, reason: key === null ? ((keyErrors.get(scan.id) ?? row.cacheKeyError) ? `no cache key: ${keyErrors.get(scan.id) ?? row.cacheKeyError}` : cacheDisabled ?? "no cache key (this scan is never cached, or no key could be formed)") : "no cached result for this key", ...(row.code ? { code: row.code } : {}) };
      return { id: scan.id, class: scan.class, ...telemetry, coverage: "skipped", status: row.status, key, reason: row.detail ?? row.status };
    }
    return { id: scan.id, class: scan.class, ...telemetry, coverage: "skipped", status: "not-in-pass", key, reason: classes.includes(scan.class) ? "planned but no result was returned" : `class ${scan.class} is not part of this pass (classes ${classes.join("+")})` };
  });
  const count = (what) => scans.filter((s) => s.coverage === what).length;
  return { schema: COVERAGE_SCHEMA, commit, startedAt, endedAt, ...(cacheDisabled ? { cacheDisabled } : {}), totals: { planned: scans.length, hit: count("hit"), ran: count("ran"), skipped: count("skipped") }, scans };
}

export function writeCoverageReport({ dir, name, report, write = fs.writeFileSync, mkdir = fs.mkdirSync }) {
  mkdir(dir, { recursive: true });
  const file = path.join(dir, `${name}.json`);
  write(file, `${JSON.stringify(report, null, 2)}\n`);
  return file;
}

export const seconds = (ms) => `${(Math.max(0, ms) / 1000).toFixed(1)}s`;
