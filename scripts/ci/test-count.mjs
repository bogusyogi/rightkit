#!/usr/bin/env node
// Counts the tests that ran, so a check in which no test ran is red:
//   test-count.mjs crate <crate> <system> <cargo output file>   for publish-crate-owner.yml
//   test-count.mjs npm <package folder> <test runner output file>   for publish-npm-owner.yml
// Prints "tests ran: N (ignored M)" and appends it to the step summary. Exits 1 with the red reason when no test ran where one is due.
import fs from "node:fs";
import path from "node:path";
import { pathToFileURL, fileURLToPath } from "node:url";
import { hostOf, namesPlatformCode } from "./check-systems.mjs";

const ROOT = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "..", "..");
const RUST_RESULT = /^test result: (?:ok|FAILED)\. (\d+) passed; \d+ failed; (\d+) ignored/gm;
const NODE_PASS = /^(?:# |ℹ )pass (\d+)\r?$/gm;
const NODE_SKIP = /^(?:# |ℹ )skipped (\d+)\r?$/gm;
const VITEST = /^\s*Tests\s+(.+?)\r?$/gm;
const RUST_TEST = /#\[\s*(?:[A-Za-z_][A-Za-z0-9_]*::)*test\b|#\[\s*rstest\b/;
const DOC_FENCE = /^\s*(?:\/\/\/|\/\/!)\s*```([^\s`]*)\s*$/;
const RUNNABLE_FENCE = /^(?:rust|should_panic|edition\d+)?$/;
const TEST_FILE = /(?:^|\/)(?:[^/]*\.(?:test|spec)\.[cm]?[jt]sx?|(?:test|tests|__tests__)\/[^/]+\.[cm]?[jt]sx?)$/;
const SKIPPED_DIRS = new Set(["node_modules", "dist", "dist-test", "target", ".git"]);
// The words that name each system's own code in a file; a file that names a platform and none of these is for another system.
const NAMES_SYSTEM = Object.freeze({
  linux: /\blinux\b|target_os\s*=\s*"linux"|\bunix\b/,
  macos: /\bmacos\b|\bdarwin\b|target_os\s*=\s*"macos"|\bunix\b/,
  windows: /\bwindows\b|\bwin32\b|target_os\s*=\s*"windows"/,
});

const sum = (text, re) => [...text.matchAll(re)].reduce((total, m) => total + Number(m[1]), 0);

/** The passed and ignored tests of cargo's own result lines, one per test program and doc test. */
/**
 * Cargo's own lines only. With --show-output a test's printed text follows a "---- <name> stdout ----" header and runs to the next
 * "successes:" or "failures:" line; a "test result:" line printed there is the test's, not cargo's, and is dropped.
 */
export function cargoOwnLines(text) {
  const kept = [];
  let captured = false;
  for (const line of text.split("\n")) {
    if (/^---- .* stdout ----\r?$/.test(line)) captured = true;
    else if (/^(?:successes|failures):\r?$/.test(line)) captured = false;
    if (!captured) kept.push(line);
  }
  return kept.join("\n");
}

export function rustCounts(text) {
  let ran = 0;
  let ignored = 0;
  for (const m of cargoOwnLines(text).matchAll(RUST_RESULT)) {
    ran += Number(m[1]);
    ignored += Number(m[2]);
  }
  return { ran, ignored };
}

/** The passed and skipped tests of a test runner's summary: node --test (TAP or spec reporter) and vitest's "Tests" line. */
export function npmCounts(coloured) {
  const text = coloured.replace(/\u001b\[[0-9;]*m/g, ""); // vitest colours its summary on GitHub
  const vitest = [...text.matchAll(VITEST)].map((m) => m[1]);
  return {
    ran: sum(text, NODE_PASS) + vitest.reduce((total, line) => total + Number(/(\d+) passed/.exec(line)?.[1] ?? 0), 0),
    ignored: sum(text, NODE_SKIP) + vitest.reduce((total, line) => total + Number(/(\d+) skipped/.exec(line)?.[1] ?? 0), 0),
  };
}

/** Whether a Rust source holds a test: #[test], #[<path>::test], #[rstest] or a runnable doc test. */
export function holdsTest(text) {
  if (RUST_TEST.test(text)) return true;
  // A doc block opens with a fence and closes with one: only an opening fence whose info is runnable is a doc test.
  let open = null;
  for (const line of text.split("\n")) {
    const fence = DOC_FENCE.exec(line);
    if (!fence) continue;
    if (open === null) {
      if (RUNNABLE_FENCE.test(fence[1])) return true;
      open = fence[1];
    } else {
      open = null;
    }
  }
  return false;
}

/** Whether a file names platform code and no code of `system`: it is for another system, so its absence on this system is no gap. */
export function namesOnlyOtherSystem(text, system) {
  hostOf(system);
  return namesPlatformCode(text) && !NAMES_SYSTEM[system].test(text);
}

const GATED_MOD = /#\[cfg\(([^\]]*)\)\]\s*(?:#\[[^\]]*\]\s*)*(?:pub(?:\([^)]*\))?\s+)?mod\s+(\w+)\s*;/g;
const ANY_MOD = /(?:^|\n)\s*(?:#\[[^\]]*\]\s*)*(?:pub(?:\([^)]*\))?\s+)?mod\s+(\w+)\s*;/g;
/** Whether a cfg names exactly one system, plainly, and it is not this one: windows, target_os = "...". Everything else is not judged. */
const forAnother = (cfg, system) => {
  const only = /^\s*(?:(windows)|target_os\s*=\s*"(windows|macos|linux)")\s*$/.exec(cfg);
  return only !== null && (only[1] ?? only[2]) !== system;
};

/** The files of a crate that a parent module, or the crate itself, compiles for another system only, with every module below them. */
export function modulesOfOtherSystems(files, system) {
  const byPath = new Map(files.map((f) => [f.path.split(path.sep).join("/"), f]));
  const found = new Set();
  const below = (from, name) => {
    const dir = /\/(?:lib|main|mod)\.rs$/.test(from) ? path.posix.dirname(from) : from.replace(/\.rs$/, "");
    return [`${dir}/${name}.rs`, `${dir}/${name}/mod.rs`].filter((p) => byPath.has(p));
  };
  const take = (file) => {
    if (found.has(file)) return;
    found.add(file);
    for (const match of byPath.get(file).text.matchAll(ANY_MOD)) below(file, match[1]).forEach(take);
  };
  for (const [file, { text }] of byPath) {
    const whole = /^\s*#!\[cfg\(([^\]]*)\)\]/m.exec(text);
    if (whole && forAnother(whole[1], system)) take(file);
    for (const match of text.matchAll(GATED_MOD)) if (forAnother(match[1], system)) below(file, match[2]).forEach(take);
  }
  return found;
}

/** The verdict of a crate: red when a test is in its sources, none ran, and some file with a test is not for another system. */
export function crateVerdict({ system, holders, ran, elsewhere = new Set() }) {
  if (ran > 0) return { red: null, note: "" };
  if (holders.length === 0) return { red: null, note: "the crate's sources hold no test" };
  const others = holders.filter((h) => elsewhere.has(h.path) || namesOnlyOtherSystem(h.text, system));
  if (others.length === holders.length) return { red: null, note: `every test file is for another system: ${holders.map((h) => h.path).join(", ")}` };
  const own = holders.filter((h) => !others.includes(h)).map((h) => h.path);
  return { red: `no test ran on ${system}; test files without other-system code: ${own.join(", ")}`, note: "" };
}

/** The verdict of a package: red when it has no test file, and red when its runner's summary counts no passing test. */
export function npmVerdict({ hasTestFiles, ran }) {
  if (!hasTestFiles) return { red: "has no tests: no test file is in the package", note: "" };
  if (ran === 0) return { red: "no test ran: the test runner's summary counts no passing test", note: "" };
  return { red: null, note: "" };
}

function walk(dir, keep) {
  if (!fs.existsSync(dir)) return [];
  const found = [];
  for (const entry of fs.readdirSync(dir, { withFileTypes: true })) {
    if (entry.isDirectory()) {
      if (!SKIPPED_DIRS.has(entry.name)) found.push(...walk(path.join(dir, entry.name), keep));
    } else if (keep(entry.name, path.join(dir, entry.name))) found.push(path.join(dir, entry.name));
  }
  return found;
}

/** The Rust source files of a crate folder, its build script included. */
export function rustFiles(dir) {
  return walk(dir, (name) => name.endsWith(".rs") || name === "build.rs");
}

/** The test files of a package folder: *.test.* and *.spec.* files, and files in a test or tests folder. */
export function packageTestFiles(dir) {
  return walk(dir, (name, full) => TEST_FILE.test(path.relative(dir, full).split(path.sep).join("/")));
}

function main(argv, env, out) {
  const [kind, ...rest] = argv;
  const readOr = (file) => (file && fs.existsSync(file) ? fs.readFileSync(file, "utf8") : "");
  let line;
  let verdict;
  if (kind === "crate") {
    const [crate, system, file] = rest;
    const { ran, ignored } = rustCounts(readOr(file));
    const files = rustFiles(path.join(ROOT, "crates", crate))
      .map((full) => ({ path: path.relative(ROOT, full).split(path.sep).join("/"), text: fs.readFileSync(full, "utf8") }));
    const holders = files.filter((h) => holdsTest(h.text));
    verdict = crateVerdict({ system, holders, ran, elsewhere: modulesOfOtherSystems(files, system) });
    line = `${crate} on ${system}: tests ran: ${ran} (ignored ${ignored})`;
  } else if (kind === "npm") {
    const [pkg, file] = rest;
    const { ran, ignored } = npmCounts(readOr(file));
    const hasTestFiles = packageTestFiles(path.resolve(ROOT, pkg)).length > 0;
    verdict = npmVerdict({ hasTestFiles, ran });
    line = `${pkg}: tests ran: ${ran} (ignored ${ignored})`;
  } else {
    throw new Error("usage: test-count.mjs crate <crate> <system> <file> | npm <package folder> <file>");
  }
  out(`${line}\n`);
  if (env.GITHUB_STEP_SUMMARY) fs.appendFileSync(env.GITHUB_STEP_SUMMARY, `- ${line}${verdict.note ? ` (${verdict.note})` : ""}\n`);
  if (verdict.note) out(`${verdict.note}\n`);
  if (verdict.red) {
    out(`::error::${verdict.red}\n`);
    return 1;
  }
  return 0;
}

if (process.argv[1] && import.meta.url === pathToFileURL(process.argv[1]).href) {
  process.exitCode = main(process.argv.slice(2), process.env, (text) => process.stdout.write(text));
}
