import { spawnSync } from "node:child_process";
import { mkdtempSync, readFileSync, rmSync } from "node:fs";
import os from "node:os";
import path from "node:path";
import { CliError, Report, usageError } from "./cli-error.mjs";

export const BASELINE_PATH = path.join("ci", "deadcode-baseline.json");

export const REQUIRED_KNIP_CATEGORIES = Object.freeze([
  "binaries", "catalog", "catalogReferences", "cycles", "dependencies", "devDependencies", "duplicates", "enumMembers",
  "exports", "files", "namespaceMembers", "nsExports", "nsTypes", "optionalPeerDependencies", "types", "unlisted", "unresolved",
]);

const isCount = (value) => typeof value === "number" && Number.isFinite(value) && value >= 0;

export function validateKnipBaseline(knip) {
  if (!knip || typeof knip !== "object" || Array.isArray(knip)) throw new Error("baseline.knip must be an object");
  for (const kind of new Set([...REQUIRED_KNIP_CATEGORIES, ...Object.keys(knip)])) {
    if (!isCount(knip[kind])) throw new Error(`baseline.knip.${kind} must be a finite non-negative number`);
  }
  return knip;
}

export function validateJscpdBaseline(jscpd) {
  if (!jscpd || typeof jscpd !== "object" || Array.isArray(jscpd)) throw new Error("baseline.jscpd must be an object");
  for (const kind of ["clones", "percentage"]) {
    if (!isCount(jscpd[kind])) throw new Error(`baseline.jscpd.${kind} must be a finite non-negative number`);
  }
  return jscpd;
}

export function parseJsonFromStdout(stdout) {
  const text = (stdout ?? "").toString().trim();
  if (!text) throw new Error("empty stdout");
  const candidates = [text, text.split("\n").filter((line) => line.trimStart().startsWith("{")).pop()];
  for (const candidate of candidates) {
    if (!candidate) continue;
    try {
      return JSON.parse(candidate);
    } catch (error) {
      if (!(error instanceof SyntaxError)) throw error;
    }
  }
  const start = text.indexOf("{");
  const end = text.lastIndexOf("}");
  if (start >= 0 && end > start) return JSON.parse(text.slice(start, end + 1));
  throw new Error("no JSON object found in stdout");
}

function countValue(value) {
  if (Array.isArray(value)) return value.length;
  if (typeof value === "number" && Number.isFinite(value)) return value;
  if (value && typeof value === "object") return Object.keys(value).length;
  return 0;
}

export function knipTotals(report) {
  const totals = {};
  for (const entry of report?.issues ?? []) {
    for (const [key, value] of Object.entries(entry ?? {})) {
      if (key === "file" || key === "owners") continue;
      totals[key] = (totals[key] ?? 0) + countValue(value);
    }
  }
  if (Array.isArray(report?.files)) totals.files = report.files.length;
  return totals;
}

export function knipRegressions(totals, baselineKnip) {
  const kinds = new Set([...Object.keys(baselineKnip ?? {}), ...Object.keys(totals ?? {})]);
  return [...kinds]
    .map((kind) => ({ kind, actual: totals?.[kind] ?? 0, allowed: baselineKnip?.[kind] ?? 0 }))
    .filter(({ actual, allowed }) => actual > allowed);
}

export function jscpdTotals(report) {
  const { clones, percentage } = report?.statistics?.total ?? {};
  if (!isCount(clones) || !isCount(percentage)) throw new Error("report missing statistics.total.clones/percentage");
  return { clones, percentage };
}

export function jscpdRegressions({ clones, percentage }, baseline) {
  const regressions = [];
  if (clones > baseline.clones) regressions.push({ kind: "clones", actual: clones, allowed: baseline.clones });
  if (percentage > baseline.percentage + 0.01) regressions.push({ kind: "percentage", actual: percentage, allowed: baseline.percentage });
  return regressions;
}

function runPnpm(args, cwd) {
  const windows = process.platform === "win32";
  return spawnSync(windows ? "pnpm.cmd" : "pnpm", args, { cwd, encoding: "utf8", shell: windows, windowsHide: true, maxBuffer: 1 << 28 });
}

function readBaseline(file) {
  try {
    const baseline = JSON.parse(readFileSync(file, "utf8"));
    if (!baseline || typeof baseline !== "object" || Array.isArray(baseline)) throw new Error("baseline must be an object");
    validateKnipBaseline(baseline.knip);
    validateJscpdBaseline(baseline.jscpd);
    return baseline;
  } catch (error) {
    throw new CliError(`deadcode check: invalid baseline ${file}: ${error.message}`);
  }
}

export function runDeadcode(command, options, { run = runPnpm } = {}) {
  if (command !== "check" || options.update || options.paths?.length) throw usageError("usage: rightkit-lint deadcode check [--root <dir>] [--baseline <file>]");
  const root = options.root ?? process.cwd();
  const baseline = readBaseline(path.resolve(root, options.baseline ?? BASELINE_PATH));
  const report = new Report();
  const tool = (name, args) => {
    const result = run(args, root);
    if (result.error) throw new CliError(`deadcode check: failed to run ${name}: ${result.error.message}`);
    return result;
  };

  const knip = tool("knip", ["exec", "knip", "--reporter", "json"]);
  let totals;
  try {
    totals = knipTotals(parseJsonFromStdout(knip.stdout));
  } catch (error) {
    throw new CliError(`deadcode check: could not parse knip JSON output: ${error.message}\n${knip.stderr?.slice(0, 2000) ?? ""}`);
  }
  for (const { kind, actual, allowed } of knipRegressions(totals, baseline.knip)) {
    report.errLine(`deadcode check: knip "${kind}" regressed: ${actual} > baseline ${allowed}`);
    report.fail();
  }

  const outDir = mkdtempSync(path.join(os.tmpdir(), "jscpd-"));
  let duplication;
  try {
    const jscpd = tool("jscpd", ["exec", "jscpd", "--reporters", "json", "--output", outDir, "."]);
    try {
      duplication = jscpdTotals(JSON.parse(readFileSync(path.join(outDir, "jscpd-report.json"), "utf8")));
    } catch (error) {
      throw new CliError(`deadcode check: could not read the jscpd report: ${error.message}\n${jscpd.stderr?.slice(0, 2000) ?? ""}`);
    }
  } finally {
    rmSync(outDir, { recursive: true, force: true });
  }
  for (const { kind, actual, allowed } of jscpdRegressions(duplication, baseline.jscpd)) {
    report.errLine(kind === "clones"
      ? `deadcode check: jscpd clone count regressed: ${actual} > baseline ${allowed}`
      : `deadcode check: jscpd duplication regressed: ${actual.toFixed(2)}% > baseline ${allowed}%`);
    report.fail();
  }

  if (report.code) report.errLine("deadcode check: FAILED. Remove the new dead code or duplication, or change the baseline in the same commit with the reason.");
  else report.outLine(`deadcode check: OK (knip within baseline; jscpd ${duplication.clones} clones / ${duplication.percentage.toFixed(2)}%)`);
  return report;
}
