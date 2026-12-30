#!/usr/bin/env node
// The everyday compile loop on GitHub: the named crates linted, built and tested together, on a target folder that is kept between
// runs. measure-build.mjs is the stopwatch, always cold and one crate at a time; this is what a crate's author waits for.
//   node scripts/ci/crate-loop.mjs fresh --crates "a b" [--part P]   after the cache is restored: only what changed since looks new to Cargo
//   node scripts/ci/crate-loop.mjs run --crates "a b" --out DIR [--part P]
// A part is all, tests (or a half: tests-1, tests-2), checks (lint and docs), lint or docs. Each has a machine and a kept build of its own. A part's kept build is never given to another: the list of what is
// built speaks only for the part that wrote it.
import { execFileSync, spawn, spawnSync } from "node:child_process";
import { createHash } from "node:crypto";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import { fileURLToPath } from "node:url";
import { crateList, gateFeatures } from "./measure-build.mjs";

// Each test process needs its own directory under the canonical system temp root.
export function testTempPrefix(root) {
  // Leave room for a daemon socket within the macOS 103-byte path limit.
  return path.join(root, "cl-");
}

const SOURCES = "crate-loop-sources.json";
// The slowest one known, the vault's password tests, takes 190 s in a debug build.
const TEST_LIMIT = 600_000;
export const PARTS = ["all", "tests", "tests-1", "tests-2", "checks", "lint", "docs"];

/** The crates one part takes: every second one for each half of the tests, all of them for the rest. */
export function cratesOf(part, crates) {
  const half = /^tests-([12])$/.exec(part);
  return half ? [...crates].sort().filter((_, i) => i % 2 === half[1] - 1) : crates;
}
// Older than anything Cargo builds, so a file with this time never makes a build look out of date.
const OLD = new Date("2020-01-01T00:00:00Z");

/** Which of the files in `now` ({ path: content hash }) differ from `then`, and the folders whose list of files or files changed. */
export function changedSince(then, now) {
  const files = new Set(Object.keys(now).filter((file) => then[file] !== now[file]));
  const folders = new Set();
  for (const file of [...files, ...Object.keys(then).filter((file) => !(file in now))]) {
    for (let folder = path.posix.dirname(file); ; folder = path.posix.dirname(folder)) {
      folders.add(folder);
      if (folder === ".") break;
    }
  }
  return { files, folders };
}

function tracked(root) {
  const list = execFileSync("git", ["ls-files", "-s", "-z"], { cwd: root, encoding: "utf8", maxBuffer: 256 * 1024 * 1024 });
  return Object.fromEntries(list.split("\0").filter(Boolean).map((line) => {
    const [head, file] = line.split("\t");
    return [file, head.split(" ")[1]];
  }));
}

/** One list of built files per selection. A crate that was only built because another uses it has no fresh test program, and the same
 * crate with other features is another build, so what one selection built says nothing for the next. */
export const selection = (part, crates, features) => createHash("sha256").update(JSON.stringify([part, [...crates].sort(), [...features].sort()])).digest("hex").slice(0, 16);

const readLists = (target) => {
  const file = path.join(target, SOURCES);
  const lists = fs.existsSync(file) ? JSON.parse(fs.readFileSync(file, "utf8")) : {};
  return Object.fromEntries(Object.entries(lists).filter(([, files]) => typeof files === "object"));
};

/** Puts a selection's list last and drops the oldest beyond twelve. Selections share the libraries they have in common, so another
 * one's list loses every file that is not what this run (`now`) built from: branch A's build must not answer for branch B's file. */
export function writeList(target, key, files, now) {
  const { [key]: _, ...others } = readLists(target);
  const still = Object.entries(others).slice(-11).map(([other, list]) => [other, Object.fromEntries(Object.entries(list).filter(([file, hash]) => now[file] === hash))]);
  fs.writeFileSync(path.join(target, SOURCES), JSON.stringify(Object.fromEntries([...still, [key, files]])));
}

const HASH = /[-/\\\\]([0-9a-f]{16})(?=[./\\\\"]|$)/g;

/** The units a run used, by the 16-digit hash in the paths that Cargo's JSON names: compiled now or found fresh. */
export function usedUnits(text) {
  const used = new Set();
  for (const line of text.split("\n")) if (line.startsWith("{")) for (const m of line.matchAll(HASH)) used.add(m[1]);
  return used;
}

/** Takes out of the profile folder what no unit of this run is: a kept build that began as another list's would carry that one's
 * files for ever, and GitHub keeps 10 GB in all. Too much taken only means that it compiles again. Returns the entries removed. */
export function prune(profile, used) {
  let removed = 0;
  const drop = (entry) => { fs.rmSync(entry, { recursive: true, force: true }); removed++; };
  const list = (dir) => (fs.existsSync(dir) ? fs.readdirSync(dir, { withFileTypes: true }) : []);
  for (const folder of ["deps", "build", ".fingerprint"]) {
    for (const entry of list(path.join(profile, folder))) {
      const full = path.join(profile, folder, entry.name);
      const hash = /-([0-9a-f]{16})(?:\.|$)/.exec(entry.name)?.[1];
      if (hash) { if (!used.has(hash)) drop(full); continue; }
      // Cargo's newer layout: build/<package>/<hash>.
      if (entry.isDirectory()) for (const unit of list(full)) if (/^[0-9a-f]{16}$/.test(unit.name) && !used.has(unit.name)) drop(path.join(full, unit.name));
    }
  }
  return removed;
}

/** Cargo goes by a file's time, and a checkout gives every file the time of now. Each file that is what it was at the kept build gets
 * an old time back; the rest stay new. Without a kept list nothing is touched and everything builds. */
export function freshen(root, target, key) {
  const kept = readLists(target)[key];
  if (!kept) return { kept: false, changed: null };
  const now = tracked(root);
  const { files, folders } = changedSince(kept, now);
  const seen = new Set();
  for (const file of Object.keys(now)) {
    const full = path.join(root, file);
    if (!files.has(file) && fs.existsSync(full) && !fs.lstatSync(full).isSymbolicLink()) fs.utimesSync(full, OLD, OLD);
    for (let folder = path.posix.dirname(file); !seen.has(folder); folder = path.posix.dirname(folder)) {
      seen.add(folder);
      if (folder === ".") break;
    }
  }
  for (const folder of seen) if (!folders.has(folder)) fs.utimesSync(path.join(root, folder), OLD, OLD);
  return { kept: true, changed: files.size };
}

/** The packages of the workspace that the Cargo calls finished: named by the JSON of one, not failed in either log, and not
 * resting on one that failed. `packages` is cargo metadata's list. */
export function finished(built, logs, packages) {
  const good = new Set();
  for (const line of built.split("\n")) {
    if (!line.startsWith("{")) continue;
    const m = JSON.parse(line);
    const owner = m.reason === "compiler-artifact" && packages.find((p) => p.id === m.package_id);
    if (owner) good.add(owner.name);
  }
  const bad = [...`${built}\n${logs}`.matchAll(/could not compile `([^`]+)`/g)].map((m) => m[1]);
  for (const name of bad) {
    good.delete(name);
    for (const p of packages) if (!bad.includes(p.name) && p.dependencies.some((d) => d.name === name)) bad.push(p.name);
  }
  return good;
}

/** What the next run may take as built: a file of a package that finished now, or one that is as it was in the kept list. Any other
 * is left out, so it looks new next time. Were a broken file kept, Cargo would take the last good build for it and pass. */
export function builtSources(kept, now, good, packages, root) {
  const folders = packages.map((p) => ({ name: p.name, dir: `${path.relative(root, path.dirname(p.manifest_path)).split(path.sep).join("/")}/` }))
    .filter((p) => p.dir !== "/").sort((a, b) => b.dir.length - a.dir.length);
  return Object.fromEntries(Object.entries(now).filter(([file, hash]) => {
    const owner = folders.find((p) => file.startsWith(p.dir));
    return kept[file] === hash || (owner ? good.has(owner.name) : Object.keys(kept).length === 0 && good.size > 0);
  }));
}

/** The features Gate builds each crate with, as one list for a Cargo call that names several packages. */
export function featureList(toml, crates) {
  return crates.flatMap((crate) => gateFeatures(toml, crate).split(/[,\s]+/).filter(Boolean).map((f) => (f.includes("/") ? f : `${crate}/${f}`)));
}

/** The test programs that Cargo's JSON lines name, each with the folder and name of its package. */
export function testPrograms(text, packages) {
  const found = new Map();
  for (const line of text.split("\n")) {
    if (!line.startsWith("{")) continue;
    const m = JSON.parse(line);
    if (m.reason !== "compiler-artifact" || !m.profile?.test || !m.executable) continue;
    const owner = packages.find((p) => p.id === m.package_id);
    if (owner) found.set(m.executable, { crate: owner.name, dir: path.dirname(owner.manifest_path), name: `${m.target.name} (${m.target.kind[0]})`, exe: m.executable });
  }
  return [...found.values()];
}

/** Runs one program with its output in a file. It ends with the program itself, not with what that leaves running, and after `limit`
 * milliseconds with code 124: one stuck test would otherwise hold the whole run until GitHub ends it, without a word about which. */
export function run(cmd, args, { cwd, env, log, limit }) {
  const started = performance.now();
  const fd = fs.openSync(log, "w");
  return new Promise((resolve) => {
    let over = false;
    const end = (code) => {
      if (over) return;
      over = true;
      clearTimeout(timer);
      fs.closeSync(fd);
      resolve({ code, seconds: Math.round((performance.now() - started) / 100) / 10 });
    };
    const child = spawn(cmd, args, { cwd, env, stdio: ["ignore", fd, fd] });
    const timer = limit && setTimeout(() => {
      fs.writeSync(fd, `\nfailures:\n\nnot finished after ${limit / 1000} s and ended; a test above without a result is the stuck one\n`);
      if (process.platform === "win32") spawnSync("taskkill", ["/T", "/F", "/PID", String(child.pid)], { stdio: "ignore" });
      else child.kill("SIGKILL");
      end(124);
    }, limit);
    child.on("error", () => end(127));
    child.on("exit", (code) => end(code ?? 128));
  });
}

export async function loop({ crates, root, target, out, part = "all", cargo = "cargo", lanes = Math.max(2, Math.floor(os.cpus().length / 2)) }) {
  if (!PARTS.includes(part)) throw new Error(`--part is one of ${PARTS.join(", ")}`);
  const does = (name) => part === "all" || part.split("-")[0] === name || (part === "checks" && name !== "tests");
  crates = cratesOf(part, crates);
  fs.mkdirSync(out, { recursive: true });
  fs.mkdirSync(target, { recursive: true });
  const env = { ...process.env, CARGO_TARGET_DIR: target, CARGO_INCREMENTAL: "0", CARGO_PROFILE_DEV_DEBUG: "0", CARGO_PROFILE_TEST_DEBUG: "0", CARGO_TERM_COLOR: "never" };
  const metadata = JSON.parse(execFileSync(cargo, ["metadata", "--no-deps", "--format-version", "1"], { cwd: root, encoding: "utf8", maxBuffer: 256 * 1024 * 1024 }));
  const missing = crates.filter((crate) => !metadata.packages.some((p) => p.name === crate));
  if (missing.length > 0) throw new Error(`not packages of this commit: ${missing.join(", ")}`);
  if (crates.length === 0) {
    console.log("no crate falls to this part");
    return { result: { part, crates, steps: [], programs: [] }, failed: [] };
  }
  const features = featureList(fs.readFileSync(path.join(root, ".gate.toml"), "utf8"), crates);
  const named = [...crates.flatMap((c) => ["-p", c]), ...(features.length > 0 ? ["--features", features.join(",")] : [])];
  const steps = [], failed = [];
  const step = async (name, args) => {
    const log = path.join(out, `${name}.log`);
    const r = await run(cargo, args, { cwd: root, env, log });
    const text = fs.readFileSync(log, "utf8");
    const compiled = text.split("\n").filter((line) => /^\s*(Compiling|Checking) /.test(line)).length;
    steps.push({ name, ...r, compiled });
    console.log(`${name}: ${r.code === 0 ? "pass" : "FAIL"} in ${r.seconds} s, ${compiled} crates compiled`);
    if (r.code !== 0) failed.push({ step: name, log });
    return text;
  };
  const key = selection(part, crates, features);
  const kept = readLists(target)[key] ?? {};
  const json = "--message-format=json-render-diagnostics";
  const built = does("tests") ? await step("tests-build", ["build", "--locked", "--tests", "--keep-going", json, ...named]) : "";
  const linted = does("lint") ? await step("clippy", ["clippy", "--locked", "--all-targets", "--no-deps", "--keep-going", json, ...named, "--", "-D", "warnings"]) : "";
  const now = tracked(root);
  const keep = (json, logs) => writeList(target, key, builtSources(kept, now, finished(json, logs, metadata.packages), metadata.packages, root), now);
  if (part !== "docs") keep(built || linted, linted);

  let spoken = built + linted;
  const programs = testPrograms(built, metadata.packages);
  const started = performance.now(), queue = [...programs], results = [];
  await Promise.all(Array.from({ length: Math.min(lanes, programs.length) }, async () => {
    while (queue.length > 0) {
      const program = queue.shift();
      // In the user's own temporary folder, by its long name: a sandboxed child may not read another drive's folders.
      const tmp = fs.mkdtempSync(testTempPrefix(fs.realpathSync.native(os.tmpdir())));
      const log = path.join(out, `${program.crate}-${program.name.replace(/[^A-Za-z0-9_-]+/g, "-")}.log`);
      const r = await run(program.exe, [], { cwd: program.dir, env: { ...process.env, CARGO_MANIFEST_DIR: program.dir, TMPDIR: tmp, TMP: tmp, TEMP: tmp }, log, limit: TEST_LIMIT });
      results.push({ crate: program.crate, program: program.name, ...r });
      if (r.code !== 0) failed.push({ step: `${program.crate} ${program.name}`, log });
    }
  }));
  if (does("tests")) {
    const wall = Math.round((performance.now() - started) / 100) / 10;
    steps.push({ name: "tests", code: results.some((r) => r.code !== 0) ? 1 : 0, seconds: wall, compiled: 0 });
    console.log(`tests: ${results.filter((r) => r.code === 0).length} of ${results.length} programs pass in ${wall} s`);
  }
  if (does("docs")) {
    const examples = await step("doc-examples", ["test", "--locked", "--doc", "--no-fail-fast", json, ...named]);
    if (part === "docs") keep(examples, "");
    spoken += `\n${examples}`;
  }
  // After a failed build the units behind it are not named, so nothing is taken then.
  if (steps.every((s) => s.name === "tests" || s.code === 0)) console.log(`${prune(path.join(target, "debug"), usedUnits(spoken))} files of other builds left out of the kept one`);
  const result = { schema: "rightkit.crate-loop/1", part, crates, steps, programs: results.sort((a, b) => b.seconds - a.seconds) };
  fs.writeFileSync(path.join(out, "crate-loop.json"), `${JSON.stringify(result, null, 2)}\n`);
  return { result, failed };
}

/** What a person needs of a failed log: the compiler's errors, or the failures a test program names. */
export function told(text, most = 400) {
  const lines = text.split("\n");
  const errors = [];
  for (let i = 0; i < lines.length && errors.length < most; i++) {
    if (!/^error(\[|:)/.test(lines[i])) continue;
    while (i < lines.length && lines[i].trim() !== "" && errors.length < most) errors.push(lines[i++]);
    errors.push("");
  }
  const at = lines.findIndex((line) => line === "failures:");
  // libtest says after a minute which test still runs.
  const slow = lines.filter((line) => /has been running for over \d+ seconds/.test(line));
  if (slow.length > 0 && at >= 0) return [...lines.filter((line) => /^test .* \.\.\. /.test(line)).slice(-most), ...slow, ...lines.slice(at, at + most)].join("\n");
  return (errors.length > 0 ? errors : at >= 0 ? lines.slice(at, at + most) : lines.slice(-80)).join("\n");
}

if (process.argv[1] && fs.realpathSync(process.argv[1]) === fileURLToPath(import.meta.url)) {
  const root = process.cwd(), target = path.join(root, "target");
  const option = (name) => (process.argv.includes(`--${name}`) ? process.argv[process.argv.indexOf(`--${name}`) + 1] : undefined);
  if (process.argv[2] === "fresh") {
    const part = option("part") ?? "all", crates = cratesOf(part, crateList(option("crates")));
    const { kept, changed } = freshen(root, target, selection(part, crates, featureList(fs.readFileSync(path.join(root, ".gate.toml"), "utf8"), crates)));
    console.log(kept ? `kept build found; ${changed} tracked files differ from it` : "no kept build of these crates: all of RightKit's own code they need compiles");
  } else if (process.argv[2] === "run") {
    const { result, failed } = await loop({ crates: crateList(option("crates")), root, target, out: option("out"), part: option("part") });
    for (const { step, log } of failed) console.log(`\n== ${step}\n${told(fs.readFileSync(log, "utf8"))}`);
    if (process.env.GITHUB_STEP_SUMMARY) {
      fs.appendFileSync(process.env.GITHUB_STEP_SUMMARY, ["| step | result | seconds | crates compiled |", "|---|---|---|---|",
        ...result.steps.map((s) => `| ${s.name} | ${s.code === 0 ? "pass" : "**FAIL**"} | ${s.seconds} | ${s.compiled} |`), ""].join("\n"));
    }
    if (failed.length > 0) {
      console.log(`::error::failed: ${failed.map((f) => f.step).join("; ")}`);
      process.exit(1);
    }
  } else {
    console.error('usage: crate-loop.mjs fresh|run --crates "a b" --out DIR [--part P]');
    process.exit(2);
  }
}
