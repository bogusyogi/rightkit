import fs from "node:fs";
import path from "node:path";
import { CARGO_METADATA_ARGS, cargoPackageArgs, localTestPlan, npmPackArgs, qualifyFmtArgs } from "./local-publish.mjs";
import { SWAP_HELPER_CARGO_ARGS, SWAP_HELPER_METADATA_ARGS, SWAP_HELPER_PACKAGE } from "./swap-helper-bundle.mjs";
import { splitStageArgs } from "./stage-seam.mjs";
import { cargoCommandIndex, directCargoShape, expandCargoAliases } from "./cargo-target-shim.mjs";

const NDK_VALUE_OPTIONS = new Set(["-t", "--target", "-o", "--output-dir", "-p", "--platform"]);
const NDK_INNER_LOCKED = new Set(["build", "b", "check", "c", "test", "t", "bench", "clippy", "doc", "rustc", "rustdoc", "run", "r"]);

function lockedNdkArgv(words) {
  const end = words.indexOf("--");
  const own = end < 0 ? words : words.slice(0, end);
  let i = words.findIndex((w) => w === "ndk");
  if (i < 0) return words;
  for (i += 1; i < own.length; i += 1) {
    const w = own[i];
    if (NDK_VALUE_OPTIONS.has(w)) { i += 1; continue; }
    if (w.startsWith("-")) continue;
    break;
  }
  if (i >= own.length || !NDK_INNER_LOCKED.has(own[i])) return words;
  if (own.slice(i + 1).some((w) => w === "--locked" || w === "--frozen")) return words;
  return [...words.slice(0, i + 1), "--locked", ...words.slice(i + 1)];
}

const LOCKED_COMMANDS = new Set(["build", "check", "test", "bench", "clippy", "doc", "run", "rustc", "rustdoc", "fix", "publish", "package", "nextest"]);

function lockedArgv(argv) {
  const words = expandCargoAliases(argv);
  const i = cargoCommandIndex(words);
  if (i === null) return words;
  if (words[i] === "ndk") return lockedNdkArgv(words);
  if (!LOCKED_COMMANDS.has(words[i])) return words;
  const end = words.indexOf("--");
  if ((end < 0 ? words : words.slice(0, end)).some((w) => w === "--locked" || w === "--frozen")) return words;
  return [...words.slice(0, i + 1), "--locked", ...words.slice(i + 1)];
}

export function carriedRequestOf(args, cwd = ".") {
  const split = splitStageArgs(args);
  if (split.refusal) return null;
  const dir = split.manifestPath === null ? cwd : path.posix.normalize(path.posix.join(cwd, path.posix.dirname(split.manifestPath.replaceAll("\\", "/"))));
  return { argv: lockedArgv(split.words), cwd: dir === "" ? "." : dir };
}

export const ANY_ABSOLUTE_PATH = Object.freeze({ anyAbsolutePath: true });
const PNPM = (...argvs) => ({ kind: "adapter", adapter: "rightkit-pnpm", argvs });
const CARGO = (cwd, ...argvs) => {
  const carried = argvs.map((argv) => carriedRequestOf(argv, cwd) ?? { argv, cwd });
  if (new Set(carried.map((c) => c.cwd)).size !== 1) throw new Error(`the spellings of one cargo command run in different directories: ${argvs.map((a) => a.join(" ")).join(" | ")}`);
  const direct = carried.every((c) => directCargoShape(c.argv));
  return { kind: "cargo", argvs: carried.map((c) => c.argv), cwd: carried[0].cwd, ...(direct ? { direct: true } : {}) };
};

export const describeCommand = (row) => `${row.kind === "adapter" ? "pnpm" : "cargo"} ${row.argvs[0].map((a) => (typeof a === "string" ? a : "<scratch>")).join(" ")}`;

export function expectedStageCommands({ kind, unit, config, manifest, platform }) {
  const dir = kind === "npm" ? `packages/${unit.slice("@rightkit/".length)}` : `crates/${unit}`;
  const plan = localTestPlan({ kind, unit, dir, config, manifest, batch: false, platform });
  const crateDir = `crates/${unit}`;
  const compile = plan.steps.map((step) => (step.command === "pnpm" ? PNPM(step.args) : CARGO(step.args.includes("--manifest-path") ? "." : crateDir, step.args)));
  const pack = [];
  if (kind === "npm") {
    if (unit === SWAP_HELPER_PACKAGE && platform !== "linux") pack.push(CARGO(".", SWAP_HELPER_CARGO_ARGS), CARGO(".", SWAP_HELPER_METADATA_ARGS));
    pack.push(PNPM(npmPackArgs(dir, ANY_ABSOLUTE_PATH)));
  } else {
    compile.unshift(CARGO(crateDir, qualifyFmtArgs(unit)));
    pack.push(CARGO(crateDir, cargoPackageArgs(unit, true, config?.rust?.[unit], platform)), CARGO(crateDir, [...CARGO_METADATA_ARGS], CARGO_METADATA_ARGS.filter((arg) => arg !== "--offline")));
  }
  return { compile, package: pack };
}

const argvMatches = (expected, actual) => Array.isArray(actual) && expected.length === actual.length
  && expected.every((want, i) => (want === ANY_ABSOLUTE_PATH ? typeof actual[i] === "string" && (path.posix.isAbsolute(actual[i]) || /^[A-Za-z]:[\\/]/.test(actual[i])) : want === actual[i]));

const posixOf = (p) => String(p ?? "").replaceAll("\\", "/").replace(/\/+$/, "");
const realOf = (p) => { try { return fs.realpathSync.native(p); } catch { return path.resolve(p); } };

export function rootOfWorkspace(workspace, cwd) {
  const where = posixOf(workspace);
  if (cwd === undefined || cwd === ".") return where;
  return where.endsWith(`/${cwd}`) ? where.slice(0, -(cwd.length + 1)) : null;
}

function workspaceIs(workspace, row, checkout) {
  if (row.cwd === undefined) return true;
  if (typeof workspace !== "string" || !workspace) return false;
  if (checkout) {
    const want = path.join(checkout, ...(row.cwd === "." ? [] : row.cwd.split("/")));
    return posixOf(workspace) === posixOf(want) || posixOf(realOf(workspace)) === posixOf(realOf(want));
  }
  return rootOfWorkspace(workspace, row.cwd) !== null;
}

export function requestIs(payload, row, { checkout = null } = {}) {
  const request = payload?.request;
  return Boolean(request && typeof request === "object" && request.kind === row.kind && (row.adapter === undefined || request.adapter === row.adapter) && row.argvs.some((argv) => argvMatches(argv, request.requestedArgv)) && workspaceIs(request.workspace, row, checkout));
}

export function assignJobs(rows, jobs, options = {}) {
  const free = rows.filter((row) => row.direct !== true).map((row) => ({ row, taken: false }));
  const assigned = new Map(), unmatched = [];
  for (const job of jobs) {
    const slot = free.find((s) => !s.taken && requestIs(job.payload, s.row, options));
    if (slot) { slot.taken = true; assigned.set(job.id, slot.row); } else unmatched.push(job.id);
  }
  return { assigned, unmatched, missing: free.filter((s) => !s.taken).map((s) => s.row) };
}

export function directRowsNotRun(rows, entries) {
  const pool = (entries ?? []).filter((e) => e?.direct === true && e.status === "ran");
  const problems = [];
  for (const row of rows.filter((r) => r.direct === true)) {
    const matching = pool.filter((e) => {
      const split = splitStageArgs(Array.isArray(e.argv) ? e.argv : []);
      if (split.refusal) return false;
      const dir = posixOf(split.manifestPath === null ? e.cwd : path.resolve(String(e.cwd), path.dirname(split.manifestPath)));
      const words = lockedArgv(split.words);
      return row.argvs.some((argv) => argv.length === words.length && argv.every((w, i) => w === words[i])) && (row.cwd === "." ? dir !== "" : dir.endsWith(`/${row.cwd}`) || dir === row.cwd);
    });
    const ran = matching.find((e) => e.exit === 0);
    if (ran) { pool.splice(pool.indexOf(ran), 1); continue; }
    problems.push({ row, why: matching.length ? `ran with exit ${matching[0].exit}` : "has no recorded direct run" });
  }
  return problems;
}
