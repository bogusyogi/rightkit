// G46: every RightKit Rust crate, workspace NPM package, and non-C Swift library target must have tests,
// and regressions.json must exist, conform to Legion regression schema 1, and carry a frozen seal.
//
// PENDING_TEST_BACKFILL is a strict bidirectional ratchet for units that lacked tests when G46 was
// introduced on batch/audit-1229. Any unlisted unit without tests fails immediately, and any listed
// unit that now has tests (or was removed) also fails until its entry is deleted from the ratchet.
import fs from "node:fs";
import path from "node:path";

const TEST_ATTR = /#\[\s*(?:cfg\s*\([^)]*\btest\b|(?:\w+::)*test\b)/;
const NPM_TEST_FILE = /(?:\.(?:test|spec)\.[cm]?[jt]sx?$|\/test_[^/]+\.py$|_test\.py$)/;
const IGNORED_SUBDIR = /(?:^|\/)(?:node_modules|target|\.build|dist|dist-test)\//;
const NOOP_TEST_SCRIPT = /^(?:echo\b.*no test.*|true|exit\s+0|:)$/i;
const COMMIT_SHA = /^(?:[0-9a-f]{40}|[0-9a-f]{64})$/;
const FROZEN_SEAL = /^(\S+)\s+[0-9a-f]{64}$/;

/** Documented C/FFI Swift library targets that cannot host a standalone `<Name>Tests` target. */
export const SWIFT_C_FFI_EXCLUSIONS = new Map([
  ["RightKitPillCABI", "pure C ABI callback table and export macro target (no Swift sources)"],
  ["RightKitVaultProviderFFI", "host-linked FFI wrapper over rightkit-vault-provider-ffi static library; symbols are unresolved outside a host app"],
  ["RightKitEngine", "host-linked FFI wrapper over CRightKitEngine static library; symbols are unresolved outside a host app"],
]);

/**
 * Bidirectional backfill ratchet for units that had no tests on batch/audit-1229 when G46 landed.
 * Delete each entry as soon as its regression-test PR merges; leaving a tested unit listed fails G46.
 */
export const PENDING_TEST_BACKFILL = Object.freeze({
  rust: new Set(),
  npm: new Set(),
  swift: new Set(),
});

function readFile(root, rel) {
  try {
    return fs.readFileSync(path.join(root, rel), "utf8");
  } catch {
    return null;
  }
}

function hasRealTestScript(manifest) {
  const cmd = typeof manifest?.scripts?.test === "string" ? manifest.scripts.test.trim() : "";
  return cmd.length > 0 && !NOOP_TEST_SCRIPT.test(cmd);
}

/**
 * Go tests of the crate's built program stand for Rust tests when Gate runs them on macOS and Windows:
 * `[workspace.<crate>] extra_tests` has exactly GO_PROGRAM_TEST for each system, and a test there, built on every system, starts one
 * of the crate's own programs. Without `-args <folder>` those tests skip, and any other flag could leave them out.
 */
const GO_PROGRAM_TEST = {
  macos: /^go -C qa\/go test -count=1 \.\/programs\/([\w-]+) -args "\$GATE_TARGET_DIR"$/,
  windows: /^go -C qa\/go test -count=1 \.\/programs\/([\w-]+) -args "%GATE_TARGET_DIR%"$/,
};
function hasGoProgramTests({ dir, files, read, settings, parseToml }) {
  const steps = settings[dir]?.extra_tests ?? [];
  const manifest = parseToml(read(`crates/${dir}/Cargo.toml`) ?? "");
  const programs = [manifest.package?.name, ...(manifest.bin ?? []).map((bin) => bin.name)].filter(Boolean);
  const startsOwnProgram = (pkg) => files
    .filter((file) => file.startsWith(`qa/go/programs/${pkg}/`) && /^[a-z0-9]+_test\.go$/.test(file.slice(`qa/go/programs/${pkg}/`.length)))
    .some((file) => {
      const text = (read(file) ?? "").replace(/^\s*\/\/.*$/gm, "");
      return !/^\/\/go:build\b/m.test(read(file) ?? "") && /^func Test(?!Main\b)\w*\(\w+ \*testing\.T\)/m.test(text) && programs.some((name) => text.includes(`programs.Path(t, "${name}")`));
    });
  return ["macos", "windows"].every((system) => steps.some((step) => {
    const cmd = typeof step === "string" ? step : step.cmd ?? "";
    if (typeof step !== "string" && step.systems && !step.systems.includes(system)) return false;
    const pkg = GO_PROGRAM_TEST[system].exec(cmd)?.[1];
    return Boolean(pkg) && startsOwnProgram(pkg);
  }));
}

/** Validate `regressions.json` presence, schema 1 structure, and non-empty frozen seal. */
export function regressionsRegisterProblems({ root, files, read = (rel) => readFile(root, rel) }) {
  if (!files.includes("regressions.json")) {
    return [{
      file: "regressions.json",
      subject: "regressions-register",
      problem: "regressions.json is missing at the repository root",
      fix: "commit a validated, frozen Legion regressions.json (legion regression check && legion regression freeze)",
    }];
  }
  const raw = read("regressions.json");
  let data;
  try {
    data = JSON.parse(raw ?? "");
  } catch (error) {
    return [{
      file: "regressions.json",
      subject: "regressions-register",
      problem: `regressions.json is not valid JSON: ${error.message}`,
      fix: "fix the JSON syntax and re-verify with legion regression check --register regressions.json",
    }];
  }
  const problems = [];
  const push = (problem, fix = "update regressions.json and run legion regression freeze --register regressions.json") => {
    problems.push({ file: "regressions.json", subject: "regressions-register", problem, fix });
  };
  if (!data || typeof data !== "object" || Array.isArray(data)) {
    push("regressions.json must be a JSON object");
    return problems;
  }
  if (data.schema !== 1) push(`regressions.json schema must be 1, found ${JSON.stringify(data.schema)}`);
  if (typeof data.project !== "string" || !data.project.trim()) push("regressions.json project must be a non-empty string");
  if (typeof data.version !== "string" || !data.version.trim()) push("regressions.json version must be a non-empty string");
  const seal = typeof data.frozen === "string" ? FROZEN_SEAL.exec(data.frozen.trim()) : null;
  if (!seal) {
    push("regressions.json has no frozen seal (missing or malformed `frozen` field)", "run legion regression freeze --register regressions.json and commit the frozen register");
  } else if (typeof data.version === "string" && seal[1] !== data.version) {
    push(`regressions.json frozen seal version (${seal[1]}) does not match version (${data.version})`, "re-freeze regressions.json with legion regression freeze --register regressions.json");
  }
  if (!Array.isArray(data.cases) || data.cases.length === 0) {
    push("regressions.json must contain a non-empty cases array");
    return problems;
  }
  const seenIds = new Set();
  for (const c of data.cases) {
    const cid = typeof c?.id === "string" ? c.id : "<missing-id>";
    if (typeof c?.id !== "string" || !/^[A-Za-z0-9][A-Za-z0-9_-]{0,63}$/.test(c.id)) {
      push(`regressions.json case has invalid id ${JSON.stringify(c?.id)}`);
      continue;
    }
    if (seenIds.has(c.id)) push(`regressions.json has duplicate case id ${c.id}`);
    seenIds.add(c.id);
    for (const field of ["cause", "trigger", "expected", "observed", "entry"]) {
      if (typeof c[field] !== "string" || !c[field].trim()) push(`regressions.json case ${cid} is missing required string field ${field}`);
    }
    if (!["any", "windows", "macos", "linux"].includes(c.platform)) {
      push(`regressions.json case ${cid} has invalid platform ${JSON.stringify(c.platform)}`);
    }
    if (!COMMIT_SHA.test(String(c.broken ?? ""))) push(`regressions.json case ${cid} has invalid broken commit SHA`);
    if (!COMMIT_SHA.test(String(c.fixed ?? ""))) push(`regressions.json case ${cid} has invalid fixed commit SHA`);
    if (!["high", "medium", "low"].includes(c.impact)) push(`regressions.json case ${cid} has invalid impact ${JSON.stringify(c.impact)}`);
    if (!Number.isInteger(c.recurrence) || c.recurrence < 1) push(`regressions.json case ${cid} recurrence must be a positive integer`);
    if (!Array.isArray(c.sources) || c.sources.length === 0) push(`regressions.json case ${cid} must list at least one source`);
  }
  return problems;
}

/** Parse library target names and test target names from `swift/RightKitSwift/Package.swift`. */
export function parseSwiftPackageTargets(text) {
  const libraryTargets = new Set();
  for (const m of String(text ?? "").matchAll(/\.library\s*\([\s\S]*?targets\s*:\s*\[([^\]]*)\]/g)) {
    for (const t of m[1].matchAll(/"([^"]+)"/g)) libraryTargets.add(t[1]);
  }
  const testTargets = new Set([...String(text ?? "").matchAll(/\.testTarget\s*\([\s\S]*?name\s*:\s*"([^"]+)"/g)].map((m) => m[1]));
  return { libraryTargets: [...libraryTargets].sort(), testTargets };
}

/**
 * G46 rule implementation:
 * - Every Rust crate under crates/<dir>/ has Rust tests, or Go tests of its built program that Gate runs
 * - Every NPM package under packages/<dir>/ has tests (test file or real scripts.test)
 * - Every non-C/FFI Swift library target in swift/RightKitSwift/Package.swift has a <Name>Tests target
 * - regressions.json exists, is valid schema 1, and is frozen
 * - Bidirectional ratchet enforcement on pending (PENDING_TEST_BACKFILL by default)
 */
export function unitTestsPresentProblems({
  root,
  files,
  read = (rel) => readFile(root, rel),
  pending = PENDING_TEST_BACKFILL,
  swiftExclusions = SWIFT_C_FFI_EXCLUSIONS,
  parseToml = null,
}) {
  const out = [];
  const settings = parseToml ? parseToml(read(".gate.toml") ?? "").workspace ?? {} : {};

  // 1. Rust crates under crates/*/
  const rustCrates = new Map();
  for (const file of files) {
    const m = /^crates\/([^/]+)\/(.+)$/.exec(file);
    if (!m) continue;
    const [, dir, rel] = m;
    if (!rustCrates.has(dir)) rustCrates.set(dir, { hasManifest: false, files: [] });
    const entry = rustCrates.get(dir);
    if (rel === "Cargo.toml") entry.hasManifest = true;
    entry.files.push(rel);
  }
  const presentRust = new Set();
  for (const dir of [...rustCrates.keys()].sort()) {
    const entry = rustCrates.get(dir);
    if (!entry.hasManifest) continue;
    presentRust.add(dir);
    const hasTests = entry.files.some((rel) => {
      if (IGNORED_SUBDIR.test(rel)) return false;
      if (/^tests\/.*\.rs$/.test(rel)) return true;
      if (!rel.endsWith(".rs")) return false;
      return TEST_ATTR.test(read(`crates/${dir}/${rel}`) ?? "");
    }) || (parseToml !== null && hasGoProgramTests({ dir, files, read, settings, parseToml }));
    const inBackfill = pending.rust.has(dir);
    if (!hasTests && !inBackfill) {
      out.push({
        file: `crates/${dir}/Cargo.toml`,
        subject: dir,
        problem: `crates/${dir} has no tests (no Rust test, and no Go test of its built program that Gate runs on macOS and Windows)`,
        fix: `add a Go test of its program in qa/go/programs and run it from [workspace.${dir}] extra_tests in .gate.toml, as rightkit-catalog does`,
      });
    } else if (hasTests && inBackfill) {
      out.push({
        file: "scripts/ci/unit-tests-present.mjs",
        subject: dir,
        problem: `crates/${dir} now has tests and must be removed from PENDING_TEST_BACKFILL.rust`,
        fix: `delete "${dir}" from PENDING_TEST_BACKFILL.rust in scripts/ci/unit-tests-present.mjs`,
      });
    }
  }
  if (presentRust.size > 0) {
    for (const dir of [...pending.rust].sort()) {
      if (!presentRust.has(dir)) {
        out.push({
          file: "scripts/ci/unit-tests-present.mjs",
          subject: dir,
          problem: `PENDING_TEST_BACKFILL.rust lists "${dir}", which is no longer a crate under crates/`,
          fix: `delete "${dir}" from PENDING_TEST_BACKFILL.rust in scripts/ci/unit-tests-present.mjs`,
        });
      }
    }
  }

  // 2. NPM packages under packages/*/
  const npmPackages = new Map();
  for (const file of files) {
    const m = /^packages\/([^/]+)\/(.+)$/.exec(file);
    if (!m) continue;
    const [, dir, rel] = m;
    if (!npmPackages.has(dir)) npmPackages.set(dir, { hasManifest: false, files: [] });
    const entry = npmPackages.get(dir);
    if (rel === "package.json") entry.hasManifest = true;
    entry.files.push(rel);
  }
  const presentNpm = new Set();
  for (const dir of [...npmPackages.keys()].sort()) {
    const entry = npmPackages.get(dir);
    if (!entry.hasManifest) continue;
    presentNpm.add(dir);
    let manifest = null;
    try { manifest = JSON.parse(read(`packages/${dir}/package.json`) ?? ""); } catch { manifest = null; }
    const hasTests = entry.files.some((rel) => !IGNORED_SUBDIR.test(rel) && NPM_TEST_FILE.test(`/${rel}`))
      || hasRealTestScript(manifest);
    const inBackfill = pending.npm.has(dir);
    if (!hasTests && !inBackfill) {
      out.push({
        file: `packages/${dir}/package.json`,
        subject: manifest?.name ?? dir,
        problem: `packages/${dir} (${manifest?.name ?? dir}) has no test files (*.test.* / *.spec.*) and no real scripts.test command`,
        fix: `add unit/regression tests under packages/${dir} and wire them into .gate.toml`,
      });
    } else if (hasTests && inBackfill) {
      out.push({
        file: "scripts/ci/unit-tests-present.mjs",
        subject: dir,
        problem: `packages/${dir} now has tests and must be removed from PENDING_TEST_BACKFILL.npm`,
        fix: `delete "${dir}" from PENDING_TEST_BACKFILL.npm in scripts/ci/unit-tests-present.mjs`,
      });
    }
  }
  if (presentNpm.size > 0) {
    for (const dir of [...pending.npm].sort()) {
      if (!presentNpm.has(dir)) {
        out.push({
          file: "scripts/ci/unit-tests-present.mjs",
          subject: dir,
          problem: `PENDING_TEST_BACKFILL.npm lists "${dir}", which is no longer a package under packages/`,
          fix: `delete "${dir}" from PENDING_TEST_BACKFILL.npm in scripts/ci/unit-tests-present.mjs`,
        });
      }
    }
  }

  // 3. Swift library targets in swift/RightKitSwift/Package.swift
  const swiftManifest = "swift/RightKitSwift/Package.swift";
  if (files.includes(swiftManifest)) {
    const { libraryTargets, testTargets } = parseSwiftPackageTargets(read(swiftManifest) ?? "");
    const presentSwift = new Set(libraryTargets);
    for (const target of libraryTargets) {
      if (target.startsWith("CRightKit") || swiftExclusions.has(target)) continue;
      const hasTests = testTargets.has(`${target}Tests`);
      const inBackfill = pending.swift.has(target);
      if (!hasTests && !inBackfill) {
        out.push({
          file: swiftManifest,
          subject: target,
          problem: `Swift library target ${target} in ${swiftManifest} has no ${target}Tests testTarget`,
          fix: `add .testTarget(name: "${target}Tests", dependencies: ["${target}"]) and tests under swift/RightKitSwift/Tests/${target}Tests/`,
        });
      } else if (hasTests && inBackfill) {
        out.push({
          file: "scripts/ci/unit-tests-present.mjs",
          subject: target,
          problem: `Swift library target ${target} now has ${target}Tests and must be removed from PENDING_TEST_BACKFILL.swift`,
          fix: `delete "${target}" from PENDING_TEST_BACKFILL.swift in scripts/ci/unit-tests-present.mjs`,
        });
      }
    }
    for (const target of [...pending.swift].sort()) {
      if (!presentSwift.has(target)) {
        out.push({
          file: "scripts/ci/unit-tests-present.mjs",
          subject: target,
          problem: `PENDING_TEST_BACKFILL.swift lists "${target}", which is no longer a library target in ${swiftManifest}`,
          fix: `delete "${target}" from PENDING_TEST_BACKFILL.swift in scripts/ci/unit-tests-present.mjs`,
        });
      }
    }
  }

  // 4. Frozen regressions.json register at repo root
  out.push(...regressionsRegisterProblems({ root, files, read }));

  return out;
}
