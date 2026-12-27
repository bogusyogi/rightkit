#!/usr/bin/env node
// Whether one crate may be published from one commit: every system the crate is written for needs a passed check of that crate, read
// job by job from GitHub. A check run is started from a branch, so it has two commits: the one it tested (named in its title) and the
// branch it was started from (head_sha). A run counts only when nothing that counts differs from the wanted commit: the code of the
// tested commit, and the check files of the branch.
//   publish-proof.mjs <commit> <crate> <run-id>...   prints { "commit", "proofs": { "<system>": "<run-id>" } }; refuses with the reason
import { spawnSync } from "node:child_process";
import fs from "node:fs";
import path from "node:path";
import { fileURLToPath, pathToFileURL } from "node:url";
import { systemsFor } from "./check-systems.mjs";
import { gitFile, listFiles, loadFiles, readWorkspace, redKeys, resolveCommit } from "./publish-batch.mjs";
import { githubGet } from "./github-read.mjs";

const ROOT = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "..", "..");
export const WORKFLOW = ".github/workflows/publish-crate-owner.yml";
const CRATE_NAME = /^[A-Za-z0-9_-]+$/;
const SYSTEMS = ["linux", "macos", "windows"];
const CHECK_JOB = /^check \(([A-Za-z0-9_-]+)(?:, (macos|windows))?\)$/;
// The title of a check run starts "publish-crate-owner check @ <commit>: ", the commit being the one it tested.
// GitHub cuts a title at 512 characters, so only its start is read: the commit it tested. The crates come from the jobs' names.
const CHECK_TITLE = /^publish-crate-owner check @ ([0-9a-f]{40}): /;
// The Linux-only checks, and the files they read from outside scripts/ci (by import, followed through imports, and by the explicit reads
// in TESTED_INPUTS). A change to any of them between the tested commit and the wanted one counts for every crate. The check takes only
// scripts/ci (and its workflow) from its own branch; everything else comes from the tested commit.
export const TESTED_ENTRIES = ["scripts/ci/linux-feature-rows.mjs", "scripts/ci/run-rows.mjs", "scripts/ci/check-pack.mjs"];
// Every file of these folders counts as an input of the tests: the release package's closure of imports is large, and any change in it can change a row.
export const TESTED_INPUT_DIRS = ["packages/release/"];
export function isTestedInput(file, tested = TESTED_INPUTS) {
  return tested.includes(file) || TESTED_INPUT_DIRS.some((dir) => file.startsWith(dir));
}
export const TESTED_INPUTS = [".cargo/config.toml", "clippy.toml", "rust-toolchain.toml", "Cargo.toml", ".gate.toml", "package.json", "pnpm-lock.yaml", "ci/gate.config.json", "ci/asset-gated.json", "packages/release/feature-sets.mjs"];
const IMPORT = /\b(?:from|import)\s*\(?\s*"(\.[^"]+)"/g;

/** Every file outside scripts/ci that the entries import, directly or through other imports, relative to the repository root. */
export function outsideImports(root, entries) {
  const found = new Set();
  const seen = new Set();
  const stack = [...entries];
  while (stack.length) {
    const file = stack.pop();
    if (seen.has(file)) continue;
    seen.add(file);
    if (!fs.existsSync(path.join(root, file))) continue;
    for (const match of fs.readFileSync(path.join(root, file), "utf8").matchAll(IMPORT)) {
      const target = path.posix.normalize(path.posix.join(path.posix.dirname(file), match[1]));
      if (!target.startsWith("scripts/ci/")) found.add(target);
      stack.push(target);
    }
  }
  return [...found].sort();
}

/** The outside imports that the list does not name. */
export function untrackedImports(root, entries, tested = TESTED_INPUTS) {
  return outsideImports(root, entries).filter((file) => !isTestedInput(file, tested));
}
const MAX_OUTPUT = 512 * 1024 * 1024;

/** The name of the job that checks one crate on one system: linux has the plain name, the others carry their system. */
export function checkJobName(crate, system) {
  if (!CRATE_NAME.test(crate)) throw new Error(`not a crate name: ${JSON.stringify(crate)}`);
  if (!SYSTEMS.includes(system)) throw new Error(`unknown system "${system}": use linux, macos or windows`);
  return system === "linux" ? `check (${crate})` : `check (${crate}, ${system})`;
}

/** The inverse of checkJobName: { crate, system } for a job name it makes, null for any other name. */
export function parseCheckJobName(name) {
  const match = CHECK_JOB.exec(name);
  return match ? { crate: match[1], system: match[2] ?? "linux" } : null;
}

const BATCH_JOB = /^check-batch \(\d+, (linux|macos|windows)\)$/;
const BATCH_SLOT = /^check slot \d+: ([A-Za-z0-9_-]+)$/;

/**
 * The results one job holds: [{ crate, system, name, conclusion, job }]. A check job is one crate; a check-batch job holds one crate per
 * slot step, each with its own conclusion. `job` is the workflow's key of the job. Any other job holds none.
 */
export function checkResults(job) {
  const one = parseCheckJobName(job.name);
  if (one) return [{ ...one, name: job.name, conclusion: job.conclusion, job: "check" }];
  const batch = BATCH_JOB.exec(job.name);
  if (!batch) return [];
  return (job.steps ?? []).flatMap((step) => {
    const slot = BATCH_SLOT.exec(step.name);
    return slot ? [{ crate: slot[1], system: batch[1], name: checkJobName(slot[1], batch[1]), conclusion: step.conclusion, job: "check-batch" }] : [];
  });
}

const github = (api, token, route, fetchImpl) => githubGet(api, token, route, fetchImpl);

/** The jobs of a run's latest attempt, all pages: a job that ran again is read as its last run. */
async function allJobs(api, token, repo, runId, fetchImpl) {
  const jobs = [];
  for (let page = 1; ; page += 1) {
    const body = await github(api, token, `/repos/${repo}/actions/runs/${runId}/jobs?filter=latest&per_page=100&page=${page}`, fetchImpl);
    jobs.push(...body.jobs);
    if (body.jobs.length === 0 || jobs.length >= body.total_count) return jobs;
  }
}

/** The full sha of `commit`, as resolveCommit gives it, with what a comparison reads of it already read: one listing and one read of git. */
function commitToCompare(root, commit) {
  let files = [];
  // A commit that cannot be listed is refused below, or where its files are compared, with git's own reason.
  if (/^[0-9a-f]{40}$/.test(commit)) try { files = [...listFiles(root, commit)]; } catch { files = []; }
  const read = files.filter((file) => file === WORKFLOW || file === "Cargo.toml" || file === "Cargo.lock" || file === "ci/known-red.json"
    || /^crates\/[^/]+\/Cargo\.toml$/.test(file) || (file.startsWith("scripts/ci/") && !TEST_FILE.test(file)));
  return resolveCommit(root, commit, read);
}

function changedFiles(root, from, to) {
  const result = spawnSync("git", ["-C", root, "diff", "--name-only", "--no-renames", from, to], { encoding: "utf8", maxBuffer: MAX_OUTPUT });
  if (result.status !== 0) throw new Error(`git diff ${from} ${to} failed: ${String(result.stderr).trim().slice(0, 300)}`);
  return result.stdout.split("\n").filter(Boolean);
}

/** The names of the crate and of every workspace crate it needs, directly or through others, path dependencies of any kind. */
function closureOf(workspace, crate) {
  const names = new Set([crate]);
  const stack = [crate];
  while (stack.length) {
    const name = stack.pop();
    for (const need of workspace.get(name)?.needs ?? []) {
      if (!names.has(need.name)) { names.add(need.name); stack.push(need.name); }
    }
  }
  return names;
}

/** Map "name version" -> { name, text, deps } for each [[package]] entry of a Cargo.lock. */
export function lockEntries(text) {
  const entries = new Map();
  if (text === null) return entries;
  for (const block of text.split(/^\[\[package\]\]\s*$/m).slice(1)) {
    const name = /^name = "([^"]+)"/m.exec(block)?.[1];
    const version = /^version = "([^"]+)"/m.exec(block)?.[1];
    if (!name || !version) continue;
    const listed = /^dependencies = \[([\s\S]*?)\]/m.exec(block)?.[1] ?? "";
    const deps = [...listed.matchAll(/"([^"]+)"/g)].map((match) => match[1]);
    entries.set(`${name} ${version}`, { name, text: block.trim(), deps });
  }
  return entries;
}

/** The keys of the lock entries that the named crates resolve to, through their dependencies. */
function resolvedKeys(entries, names) {
  const byName = new Map();
  for (const [key, entry] of entries) byName.set(entry.name, [...(byName.get(entry.name) ?? []), key]);
  const seen = new Set();
  const stack = [...names].flatMap((name) => byName.get(name) ?? []);
  while (stack.length) {
    const key = stack.pop();
    if (seen.has(key)) continue;
    seen.add(key);
    for (const dep of entries.get(key).deps) {
      const [name, version] = dep.split(" ");
      const candidates = version && !version.startsWith("(") ? [`${name} ${version}`] : byName.get(name) ?? [];
      stack.push(...candidates.filter((candidate) => entries.has(candidate)));
    }
  }
  return seen;
}

/** The entry of ci/known-red.json that names this crate, under every system it is listed for, as text. */
function redEntryOf(root, commit, crate) {
  const text = gitFile(root, commit, "ci/known-red.json");
  if (text === null) return "";
  const doc = JSON.parse(text);
  return JSON.stringify(Object.entries(doc).flatMap(([system, keys]) => Object.entries(keys ?? {}).filter(([key]) => redKeys(crate).includes(key)).map(([key, reason]) => [system, key, reason])));
}

/** The files under one folder at a commit, as git lists them. */
const treeFiles = (root, commit, dir) => [...listFiles(root, commit)].filter((file) => file.startsWith(`${dir}/`));

/** The text of every file under one folder at each of the commits (a file missing at one of them reads as empty). */
function folderTexts(root, commits, dir) {
  const texts = [];
  for (const commit of commits) {
    const files = treeFiles(root, commit, dir);
    loadFiles(root, commit, files);
    for (const file of files) texts.push(gitFile(root, commit, file) ?? "");
  }
  return texts;
}

/** The folder a file lies in: crates/<name> or packages/<name>, or null for a file outside every such folder. */
function folderOf(file) {
  return /^((?:crates|packages)\/[^/]+)\//.exec(file)?.[1] ?? null;
}

/**
 * Whether a changed file outside every crate and package folder counts for every crate. Docs, the markdown files at the root and the
 * workflows other than the check's own do not: a test may read any other file outside its folder (a fixture at the repository root).
 */
function countsForEvery(file) {
  if (file.startsWith("docs/")) return false;
  if (!file.includes("/") && file.endsWith(".md")) return false;
  if (file.startsWith(".github/workflows/") && file !== WORKFLOW) return false;
  return true;
}

const STRING_LITERAL = /"((?:[^"\\\n]|\\.)*)"/g;

/**
 * Whether the sources of a crate name a path that leads into `folder`: a string literal read from the crate's files (a relative path such
 * as "../x/data", a workspace path, or the join of CARGO_MANIFEST_DIR with one; include_str! and include_bytes! take such strings).
 * Every string is read as a path both from the crate's folder and from the repository root, so the test is conservative.
 */
function namesFolder(texts, crateDir, folder) {
  for (const text of texts) {
    for (const match of text.matchAll(STRING_LITERAL)) {
      for (const candidate of [path.posix.join(crateDir, match[1]), match[1].replace(/^\/+/, "")]) {
        const named = path.posix.normalize(candidate);
        if (named === "." || named.startsWith("..")) continue;
        if (named === folder || named.startsWith(`${folder}/`) || folder.startsWith(`${named}/`)) return true;
      }
    }
  }
  return false;
}

/** What differs between two commits in the code this crate is built from, or null: its own crate and the crates it needs, the root steering files, its Cargo.lock entries, and the files outside every folder or in another folder its sources name. */
function codeDifference(root, from, to, crate) {
  const differing = changedFiles(root, from, to);
  const before = readWorkspace(root, from);
  const after = readWorkspace(root, to);
  const names = new Set([...closureOf(before, crate), ...closureOf(after, crate)]);
  const dirs = [...names].map((name) => after.get(name)?.dir ?? before.get(name)?.dir ?? `crates/${name}`);
  dirs.push(`crates/${crate}`);
  let sources = null;
  for (const file of differing) {
    const dir = dirs.find((candidate) => file.startsWith(`${candidate}/`));
    if (dir) return `${file} is in ${dir}, the crate or a crate it needs`;
    if (isTestedInput(file)) return `${file} is an input of the tests`;
    if (file === "ci/known-red.json") {
      if (redEntryOf(root, from, crate) !== redEntryOf(root, to, crate)) return `${file}: the entry of ${crate} differs`;
      continue;
    }
    if (/^ci\/[^/]+\.json$/.test(file)) return `${file} is configuration of the tests`;
    if (file === "Cargo.lock") {
      const old = lockEntries(gitFile(root, from, "Cargo.lock"));
      const next = lockEntries(gitFile(root, to, "Cargo.lock"));
      const keys = [...new Set([...resolvedKeys(old, names), ...resolvedKeys(next, names)])];
      const changed = keys.filter((key) => old.get(key)?.text !== next.get(key)?.text).sort();
      if (changed.length) return `Cargo.lock: entries ${crate} resolves to differ: ${changed.join(", ")}`;
      continue;
    }
    const folder = folderOf(file);
    if (folder === null) {
      if (countsForEvery(file)) return `${file} is outside every crate and package folder, so it counts for every crate`;
      continue;
    }
    sources ??= folderTexts(root, [from, to], `crates/${crate}`);
    if (namesFolder(sources, `crates/${crate}`, folder)) return `${file} is in ${folder}, which the sources of ${crate} name`;
  }
  return null;
}

// The check job's lines in the workflow: the top-level env and defaults it reads, then the job from its line to the next job or
// top-level key. null when the workflow has no check job at that commit.
export function checkJobLines(text, job = "check") {
  if (text === null) return null;
  const lines = text.split("\n");
  const jobs = lines.indexOf("jobs:");
  const at = jobs < 0 ? -1 : lines.findIndex((line, i) => i > jobs && line === `  ${job}:`);
  if (at < 0) return null;
  let end = at + 1;
  while (end < lines.length && !/^(?: {2}\S|\S)/.test(lines[end])) end += 1;
  const top = [];
  for (const key of ["env:", "defaults:"]) {
    const start = lines.indexOf(key);
    if (start < 0) continue;
    let stop = start + 1;
    while (stop < lines.length && !/^\S/.test(lines[stop])) stop += 1;
    top.push(...lines.slice(start, stop));
  }
  return [...top, ...lines.slice(at, end)];
}

/** The check job as compared: trailing spaces, blank lines and whole-line comments dropped. null when there is no check job. */
export function normalisedCheckJob(text, job = "check") {
  const lines = checkJobLines(text, job);
  return lines === null ? null : lines.map((line) => line.replace(/\s+$/, "")).filter((line) => line !== "" && !line.trimStart().startsWith("#")).join("\n");
}

const SCRIPT_NAME = /scripts\/ci\/([A-Za-z0-9_./-]*)/g;
// A join of "scripts", "ci" and literal parts, as path.join(root, "scripts", "ci", "x.mjs") writes it: group 1 holds the literal
// parts after "ci", group 2 the character that follows them (")" when nothing is built at run time).
const SCRIPT_JOIN = /["'`]scripts["'`]\s*,\s*["'`]ci["'`]((?:\s*,\s*["'`][^"'`\n]*["'`])*)\s*(.)?/g;
const SCRIPT_FOLDER = /["'`]scripts\/ci["'`]/;
const ONE_LITERAL = /^\s*(["'])[^"'\n]*\1\s*$/;
const NAMES_SCRIPT = /["'`]scripts\/ci\/[A-Za-z0-9._/-]+\.(?:mjs|js|cjs)["'`]/;

/** Whether a text imports a file whose name is built at run time: an import( that is neither one string literal nor names its script in full. */
function importsUnknown(text) {
  for (const match of text.matchAll(/\bimport\s*\(/g)) {
    const start = match.index + match[0].length;
    let depth = 1;
    let end = start;
    while (end < text.length && depth > 0) {
      if (text[end] === "(") depth += 1;
      else if (text[end] === ")") depth -= 1;
      end += 1;
    }
    const argument = text.slice(start, end - 1);
    if (!ONE_LITERAL.test(argument) && !NAMES_SCRIPT.test(argument)) return true;
  }
  return false;
}
const RELATIVE_IMPORT = /\b(?:from|import)\s*\(?\s*(["'])(\.\.?\/[^"'\n]*)\1/g;
const TEST_FILE = /\.test\.mjs$/;

/** The scripts/ci files a text names, as repository paths; null when a name is built at run time or names a folder. */
function scriptsNamed(text, inCode = false) {
  const named = new Set();
  for (const match of text.matchAll(SCRIPT_JOIN)) {
    const parts = [...match[1].matchAll(/["'`]([^"'`\n]*)["'`]/g)].map((part) => part[1]);
    const name = parts.join("/");
    if (match[2] !== ")" || parts.length === 0 || name.endsWith("/")) return null;
    named.add(`scripts/ci/${name}`);
  }
  if (SCRIPT_FOLDER.test(text)) return null;
  if (inCode) {
    // In a script only a name that is a whole string is a path it uses; a sentence that mentions a script is a message.
    for (const match of text.matchAll(/(["'`])scripts\/ci\/([A-Za-z0-9_./-]+)\1/g)) {
      if (match[2].endsWith("/")) return null;
      named.add(`scripts/ci/${match[2]}`);
    }
    return /`scripts\/ci\/[^`]*\$\{/.test(text) ? null : named;
  }
  for (const match of text.matchAll(SCRIPT_NAME)) {
    const next = text.charAt(match.index + match[0].length);
    const name = match[1].replace(/\.+$/, "");
    if (next === "$" || next === "{" || name === "" || name.endsWith("/")) return null;
    named.add(`scripts/ci/${name}`);
  }
  return named;
}

/** A script's text without its comments: a script that a comment mentions is not read by it. Other files stay as they are. */
function withoutComments(file, text) {
  if (!/\.(?:mjs|js|cjs)$/.test(file)) return text;
  return text.split("\n").filter((line) => !/^\s*(?:\/\/|\/?\*)/.test(line)).map((line) => line.replace(/\s\/\/\s.*$/, "")).join("\n");
}

/** The files a script imports by a relative path, as repository paths. Only JavaScript imports; other files name no import. */
function relativeImports(file, text) {
  if (!/\.(?:mjs|js|cjs)$/.test(file)) return [];
  return [...text.matchAll(RELATIVE_IMPORT)].map((match) => path.posix.normalize(path.posix.join(path.posix.dirname(file), match[2])));
}

/**
 * The files of scripts/ci the check job reads, at any of the commits: the scripts its text names, every file they import (followed
 * through every import, by relative path) and every file a text names as "scripts/ci/...". Null when that cannot be worked out: the
 * job is missing at a commit, or a file names or imports something whose name is built at run time, or names a folder.
 */
function checkClosure(root, commits, job) {
  // Each entry: a file and how near it is to a script the job runs: 0 is run, 1 is loaded by one that is run, 2 is loaded further in.
  const queue = [];
  for (const commit of commits) {
    const lines = checkJobLines(gitFile(root, commit, WORKFLOW), job);
    const named = lines === null ? null : scriptsNamed(lines.join("\n"));
    if (named === null) return null;
    for (const file of named) queue.push([file, 0]);
  }
  const files = new Map();
  while (queue.length) {
    const [file, depth] = queue.shift();
    if (files.has(file) && files.get(file) <= depth) continue;
    files.set(file, depth);
    if (TEST_FILE.test(file)) continue;
    for (const commit of commits) {
      const text = gitFile(root, commit, file);
      if (text === null) continue;
      const code = withoutComments(file, text);
      for (const next of relativeImports(file, code)) queue.push([next, Math.min(depth + 1, 2)]);
      // Names of other scripts count in what the job runs and in what that loads directly. Further in, a module is shared with commands no
      // check runs, and the scripts it names are theirs. The release package counts whole (TESTED_INPUT_DIRS), so nothing in it is unknown.
      if (depth > 1 || TESTED_INPUT_DIRS.some((dir) => file.startsWith(dir))) continue;
      if (importsUnknown(code)) return null;
      const named = scriptsNamed(code, /\.(?:mjs|js|cjs)$/.test(file));
      if (named === null) return null;
      for (const next of named) queue.push([next, 0]);
    }
  }
  return new Set(files.keys());
}

/**
 * What differs between the branch and the wanted commit in the check itself, or null. Of the workflow only the check job (with the
 * top-level env and defaults) counts, so a change in another job keeps the proof. Of scripts/ci a script counts when the check job reads
 * it (checkClosure), never its own *.test.mjs. When the reads cannot be worked out, every script of scripts/ci counts, as before.
 */
function checkDifference(root, from, to, job) {
  const changed = changedFiles(root, from, to);
  const jobFrom = normalisedCheckJob(gitFile(root, from, WORKFLOW), job);
  if (changed.includes(WORKFLOW)) {
    if (jobFrom === null) return `${WORKFLOW} is the check's workflow, and it has no check job to compare`;
    if (jobFrom !== normalisedCheckJob(gitFile(root, to, WORKFLOW), job)) return `${WORKFLOW}: the check job changes (its block and the top-level env and defaults)`;
  }
  const closure = checkClosure(root, [from, to], job);
  for (const file of changed) {
    if (!file.startsWith("scripts/ci/")) continue;
    if (closure === null) return `${file} is the check's own script, and the scripts the check reads cannot be worked out`;
    if (closure.has(file) && !TEST_FILE.test(file)) return `${file} is a script the check job reads`;
  }
  return null;
}

/** The reason a difference check refuses, or null when it passes; a commit this checkout lacks is a reason too. */
function reasonOf(check) {
  try {
    return check();
  } catch (error) {
    return error.message;
  }
}

/**
 * The proof for one crate from one commit: for each system it is written for, the id of a named run with a passed job of this crate on
 * that system. Refuses with the system or the file that lacks it.
 */
export async function proveCrate({ root = ROOT, commit, crate, runIds, repo, api = "https://api.github.com", token, fetchImpl = fetch, cache = new Map() }) {
  if (!CRATE_NAME.test(crate)) throw new Error(`not a crate name: ${JSON.stringify(crate)}`);
  if (runIds.length === 0 || runIds.some((id) => !/^\d+$/.test(id))) throw new Error(`run ids must be numbers: ${JSON.stringify(runIds)}`);
  if (!token) throw new Error("no GitHub token: set GITHUB_TOKEN, which reads the checks");
  if (!repo) throw new Error("no repository: set GITHUB_REPOSITORY");
  const sha = commitToCompare(root, commit);
  const systems = systemsFor(crate, root);
  if (systems.length === 0) throw new Error(`${crate}: no system to prove: its platforms list names none`);
  const proofs = {};
  const problems = Object.fromEntries(systems.map((system) => [system, []]));
  // A run is read once for the whole publication: its record and all its job pages, shared by every crate through the cache.
  const readRun = (runId) => {
    if (!cache.has(runId)) {
      cache.set(runId, (async () => ({
        info: await github(api, token, `/repos/${repo}/actions/runs/${runId}`, fetchImpl),
        jobs: await allJobs(api, token, repo, runId, fetchImpl),
      }))());
    }
    return cache.get(runId);
  };
  for (const runId of runIds) {
    const { info, jobs } = await readRun(runId);
    if (info.repository?.full_name !== repo) throw new Error(`run ${runId} belongs to ${info.repository?.full_name ?? "no repository"}, not ${repo}`);
    if (info.path !== WORKFLOW) throw new Error(`run ${runId} runs ${info.path}, not ${WORKFLOW}`);
    const title = CHECK_TITLE.exec(String(info.display_title ?? ""));
    if (!title) throw new Error(`run ${runId} has the title ${JSON.stringify(String(info.display_title ?? "").slice(0, 200))}, not publish-crate-owner check @ <commit>: `);
    const publishing = jobs.find((job) => job.name.startsWith("publish") && job.conclusion !== "skipped");
    if (jobs.length === 0 || publishing) throw new Error(`run ${runId} would publish or has no jobs: ${publishing ? `job "${publishing.name}" is ${publishing.conclusion ?? "not finished"}` : "no jobs"}`);
    const results = jobs.flatMap(checkResults);
    const named = [...new Set(results.map((result) => result.crate))];
    if (!named.includes(crate)) {
      // A publication names several runs, one per system or part: a run that does not check this crate is the reason for the systems still open.
      for (const system of systems) if (!proofs[system]) problems[system].push(`run ${runId} does not check ${crate} (its check jobs name ${named.join(" ") || "no crate"})`);
      continue;
    }
    const tested = title[1] === sha ? null : reasonOf(() => codeDifference(root, commitToCompare(root, title[1]), sha, crate));
    // The run's own check files, compared for the job that gave the result: a change to one job keeps the other's passes.
    const checked = new Map();
    const checkedOf = (job) => {
      if (!checked.has(job)) checked.set(job, info.head_sha === sha ? null : reasonOf(() => checkDifference(root, commitToCompare(root, info.head_sha), sha, job)));
      return checked.get(job);
    };
    for (const system of systems) {
      if (proofs[system]) continue;
      const name = checkJobName(crate, system);
      const matching = results.filter((result) => result.name === name);
      if (matching.length === 0) { problems[system].push(`run ${runId}: no job ${name}`); continue; }
      const red = matching.find((result) => result.conclusion !== "success");
      if (red) { problems[system].push(`run ${runId}: job ${name} is ${red.conclusion ?? "not finished"}`); continue; }
      const reason = [tested, ...new Set(matching.map((result) => checkedOf(result.job)))].filter(Boolean).join("; ");
      if (reason) { problems[system].push(`run ${runId} (tested ${title[1]}, started from ${info.head_sha}): ${reason}`); continue; }
      proofs[system] = runId;
    }
  }
  const missing = systems.filter((system) => !proofs[system]);
  if (missing.length) {
    throw new Error(missing.map((system) => `${crate}: no passed check on ${system} (${checkJobName(crate, system)}): ${problems[system].join("; ") || "no run named"}`).join("\n"));
  }
  return { commit: sha, proofs };
}

/**
 * The proof for every crate of one publication, read in one process: each named run and its job pages are read once. A crate without
 * proof is named with its reason; then nothing is proved, and the refusal lists every crate that lacks it.
 * Returns { commit, crates: { <crate>: { <system>: <run id> } }, runs: { <crate>: "<run id> ..." } }.
 */
export async function proveCrates({ root = ROOT, commit, crates, runIds, repo, api = "https://api.github.com", token, fetchImpl = fetch }) {
  if (crates.length === 0) throw new Error("no crate named");
  const cache = new Map();
  const proofs = {};
  const refusals = [];
  for (const crate of crates) {
    try {
      const { proofs: found } = await proveCrate({ root, commit, crate, runIds, repo, api, token, fetchImpl, cache });
      proofs[crate] = found;
    } catch (error) {
      refusals.push(error.message);
    }
  }
  if (refusals.length) {
    const lacking = crates.filter((crate) => !proofs[crate]);
    throw new Error(`no proof for ${lacking.length} of ${crates.length} crates (${lacking.join(", ")}); nothing is published\n${refusals.join("\n")}`);
  }
  const sha = commitToCompare(root, commit);
  const runs = Object.fromEntries(crates.map((crate) => [crate, [...new Set(Object.values(proofs[crate]))].join(" ")]));
  return { commit: sha, crates: proofs, runs };
}

/**
 * The command: prints the proof, or names the refusal. Returns the exit code. Two forms: `<commit> <crate> <run-id>...` proves one crate;
 * `<commit> <crate>... -- <run-id>...` proves every crate of a publication in one read.
 */
export async function main(args, { env = process.env, root = ROOT, fetchImpl = fetch, out = (text) => process.stdout.write(text), err = (text) => process.stderr.write(text) } = {}) {
  const usage = "usage: publish-proof.mjs <commit> <crate> <run-id>...  or  publish-proof.mjs <commit> <crate>... -- <run-id>...\n";
  const separator = args.indexOf("--");
  const common = { root, repo: env.GITHUB_REPOSITORY ?? "", api: env.GITHUB_API_URL ?? "https://api.github.com", token: env.GITHUB_TOKEN ?? "", fetchImpl };
  try {
    if (separator >= 0) {
      const [commit, ...crates] = args.slice(0, separator);
      const runIds = args.slice(separator + 1);
      if (!commit || crates.length === 0 || runIds.length === 0) { err(usage); return 2; }
      out(`${JSON.stringify(await proveCrates({ ...common, commit, crates, runIds }), null, 2)}\n`);
      return 0;
    }
    const [commit, crate, ...runIds] = args;
    if (!commit || !crate || runIds.length === 0) { err(usage); return 2; }
    const result = await proveCrate({ ...common, commit, crate, runIds });
    out(`${JSON.stringify(result, null, 2)}\n`);
    return 0;
  } catch (error) {
    err(`publish-proof: ${error.message}\n`);
    return 1;
  }
}

if (process.argv[1] && import.meta.url === pathToFileURL(process.argv[1]).href) process.exitCode = await main(process.argv.slice(2));
