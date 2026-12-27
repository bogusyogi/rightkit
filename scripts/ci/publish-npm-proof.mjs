#!/usr/bin/env node
// Whether one npm package may be published from one commit: a named run of publish-npm-owner.yml that checked this package (its title
// is "publish-npm-owner check @ <commit>: <package>", its job "check (<package>)") must have passed, and nothing that counts may
// differ between the commit it tested and the commit to publish. What counts: the package's own folder, the workspace packages it needs
// (directly or through others), pnpm-lock.yaml, the root package.json, pnpm-workspace.yaml, scripts/ci, the workflow file, what the packing
// reads outside scripts/ci (followed from scripts/ci/pack-npm.sh), and what the package's own sources, scripts and tests import outside its
// folder (followed through every import).
// A run that published, that was cancelled, skipped or red, that ran another workflow, or that checked another package is no proof.
//   publish-npm-proof.mjs <commit> <package> <run-id>...   prints { "commit", "run" }; refuses with the reasons
import { spawnSync } from "node:child_process";
import path from "node:path";
import { fileURLToPath, pathToFileURL } from "node:url";
import * as checkSystems from "./check-systems.mjs";
import { gitFile, knownRed, listFiles, loadFiles, resolveCommit as commitOf } from "./publish-batch.mjs";
import { githubGet } from "./github-read.mjs";

const ROOT = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "..", "..");
export const WORKFLOW = ".github/workflows/publish-npm-owner.yml";
const PACKAGE = /^packages\/[a-z0-9][a-z0-9-]*$/;
const COMMIT = /^[0-9a-f]{40}$/;
const TITLE = /^publish-npm-owner check @ ([0-9a-f]{40}): (packages\/[a-z0-9][a-z0-9-]*)$/;
// Files that steer every package's build or its check, whatever the package.
const COUNTING_FILES = ["pnpm-lock.yaml", "package.json", "pnpm-workspace.yaml", WORKFLOW];
const COUNTING_FOLDERS = ["scripts/ci/"];
const PACK_SCRIPT = "scripts/ci/pack-npm.sh";
const MAX_OUTPUT = 512 * 1024 * 1024;

const SYSTEMS = ["linux", "macos", "windows"];

/** The name of the job that checks one package on one system: "check (<package>)" on linux, "check (<package>, <system>)" elsewhere. */
export function checkJobName(packageDir, system = "linux") {
  if (!PACKAGE.test(packageDir)) throw new Error(`not a package folder: ${JSON.stringify(packageDir)}`);
  if (!SYSTEMS.includes(system)) throw new Error(`unknown system ${JSON.stringify(system)}: use linux, macos or windows`);
  return system === "linux" ? `check (${packageDir})` : `check (${packageDir}, ${system})`;
}

/**
 * The systems a package is written for, as check-systems.mjs names them (npmSystemsFor): every system of the list, linux first.
 */
export function systemsOfPackage(packageDir, root = ROOT) {
  // npmSystemsFor takes the folder name under packages/, not the path.
  return checkSystems.npmSystemsFor(packageDir.replace(/^packages\//, ""), root);
}


function git(root, args) {
  const result = spawnSync("git", ["-C", root, ...args], { windowsHide: true, encoding: "utf8", maxBuffer: MAX_OUTPUT });
  if (result.status !== 0) throw new Error(`git ${args[0]} failed: ${String(result.stderr).trim().slice(0, 300)}`);
  return result.stdout;
}

/** The full sha of `commit` in this checkout; throws when it is not a commit of it. */
export function resolveCommit(root, commit, files = []) {
  if (!COMMIT.test(commit)) throw new Error(`not a full commit sha: ${JSON.stringify(commit)}`);
  try { return commitOf(root, commit, files); } catch { throw new Error(`not a commit of this checkout: ${commit}`); }
}

/** The workspace packages at one commit: folder -> { name, deps } for every packages/<folder>/package.json. */
function workspacePackages(root, commit) {
  const packages = new Map();
  const folders = [...listFiles(root, commit)].filter((file) => /^packages\/[^/]+\/package\.json$/.test(file)).map((file) => path.posix.dirname(file));
  loadFiles(root, commit, ["ci/known-red.json", ...folders.map((folder) => `${folder}/package.json`)]);
  for (const folder of folders) {
    const text = gitFile(root, commit, `${folder}/package.json`);
    if (text === null) continue;
    const manifest = JSON.parse(text);
    const deps = [manifest.dependencies, manifest.devDependencies, manifest.peerDependencies, manifest.optionalDependencies]
      .flatMap((section) => Object.keys(section ?? {}));
    packages.set(folder, { name: manifest.name, deps });
  }
  return packages;
}

/** The folder of the package and of every workspace package it needs, directly or through others, at one commit. */
export function neededFolders(root, commit, packageDir) {
  const packages = workspacePackages(root, commit);
  const byName = new Map([...packages].map(([folder, info]) => [info.name, folder]));
  const needed = new Set([packageDir]);
  const stack = [packageDir];
  while (stack.length) {
    const current = stack.pop();
    for (const dep of packages.get(current)?.deps ?? []) {
      const next = byName.get(dep);
      if (next && !needed.has(next)) {
        needed.add(next);
        stack.push(next);
      }
    }
  }
  return needed;
}

const IMPORT = /\b(?:from|import)\s*\(?\s*"(\.[^"]+)"/g;
// A literal path a file reads: a quoted string with a slash and a known extension, taken from the file's folder and from the root.
const READ = /["'`]([^"'`\s]+\/[^"'`\s]+\.(?:json|mjs|js|cjs|sh|toml|txt|md))["'`]/g;
// A node script a shell script runs.
const RUNS = /\bnode\s+([^\s"'`;|&)]+\.(?:mjs|js|cjs))\b/g;

/**
 * The files outside scripts/ci that the packing reads at one commit: from pack-npm.sh, each script it runs, and each import and literal
 * path of those, followed as publish-proof follows the imports of its scripts. Files are read at the commit, not in the checkout.
 */
export function outsideReads(root, commit, entries = [PACK_SCRIPT]) {
  const tracked = listFiles(root, commit);
  const found = new Set();
  const seen = new Set();
  const stack = [...entries];
  while (stack.length) {
    const file = stack.pop();
    if (seen.has(file)) continue;
    seen.add(file);
    loadFiles(root, commit, [file, ...stack].filter((name) => tracked.has(name)));
    const text = tracked.has(file) ? gitFile(root, commit, file) : null;
    if (text === null) continue;
    const named = [...text.matchAll(IMPORT), ...text.matchAll(READ), ...text.matchAll(RUNS)].map((match) => match[1]);
    const targets = named.flatMap((name) => [path.posix.join(path.posix.dirname(file), name), name]);
    for (const raw of targets) {
      const target = path.posix.normalize(raw);
      if (!tracked.has(target)) continue;
      if (!target.startsWith("scripts/ci/")) found.add(target);
      stack.push(target);
    }
  }
  return found;
}

const SOURCE_FILE = /\.(?:m?[jt]sx?|cjs|cts|mts|sh)$/;
// A relative import, require or dynamic import of a file (quoted with " or ').
const RELATIVE_IMPORT = /\b(?:from|import|require)\s*\(?\s*["'](\.{1,2}\/[^"']+)["']/g;

/** The tracked file a relative import names: the path itself, or with the extension or index file a resolver tries; null when none is tracked. */
function resolveImport(tracked, file, name) {
  const base = path.posix.normalize(path.posix.join(path.posix.dirname(file), name));
  for (const candidate of [base, `${base}.mjs`, `${base}.js`, `${base}.cjs`, `${base}.ts`, `${base}/index.mjs`, `${base}/index.js`]) {
    if (tracked.has(candidate)) return candidate;
  }
  return null;
}

/**
 * The files outside `packageDir` that the package's own sources, scripts and tests import by a relative path at one commit, followed
 * through every import to the end (an outside file's own imports are followed too). Read at the commit, not in the checkout.
 */
export function packageReads(root, commit, packageDir) {
  const tracked = listFiles(root, commit);
  const found = new Set();
  const seen = new Set();
  const stack = [...tracked].filter((file) => file.startsWith(`${packageDir}/`) && SOURCE_FILE.test(file));
  while (stack.length) {
    const file = stack.pop();
    if (seen.has(file)) continue;
    seen.add(file);
    loadFiles(root, commit, [file, ...stack]);
    const text = gitFile(root, commit, file);
    if (text === null) continue;
    for (const match of text.matchAll(RELATIVE_IMPORT)) {
      const target = resolveImport(tracked, file, match[1]);
      if (target === null) continue;
      if (!target.startsWith(`${packageDir}/`)) found.add(target);
      stack.push(target);
    }
  }
  return found;
}

// Cheap, necessary conditions for a proof. Only the publisher walks both dependency graphs and external imports.
export function npmStartDifferences(root, head, commit, dirs) {
  if (!COMMIT.test(head) || !COMMIT.test(commit)) throw new Error("expected two full commit SHAs");
  for (const dir of dirs) if (!PACKAGE.test(dir)) throw new Error(`not a package folder: ${JSON.stringify(dir)}`);
  if (head === commit) return [];
  const files = git(root, ["diff", "--name-only", "-z", "--no-renames", head, commit, "--", ...COUNTING_FILES, ...COUNTING_FOLDERS, ...dirs]);
  return files.split("\0").filter(Boolean);
}

/** The first difference that counts between two commits for one package, or null when nothing that counts differs. */
export function countingDifference(root, from, to, packageDir) {
  const changed = git(root, ["diff", "--name-only", "--no-renames", from, to]).split("\n").filter(Boolean);
  // One read of each commit: the package manifests, the scripts the packing may reach, and the package's own sources.
  for (const commit of [from, to]) {
    loadFiles(root, commit, [...listFiles(root, commit)].filter((file) => /^packages\/[^/]+\/package\.json$/.test(file)
      || (SOURCE_FILE.test(file) && !file.endsWith(".test.mjs") && (file.startsWith("scripts/") || file.startsWith(`${packageDir}/`)))));
  }
  const folders = new Set([...neededFolders(root, from, packageDir), ...neededFolders(root, to, packageDir)]);
  const outside = new Set([
    ...outsideReads(root, from), ...outsideReads(root, to),
    ...packageReads(root, from, packageDir), ...packageReads(root, to, packageDir),
  ]);
  const counts = (file) => COUNTING_FILES.includes(file)
    || COUNTING_FOLDERS.some((folder) => file.startsWith(folder))
    || [...folders].some((folder) => file.startsWith(`${folder}/`))
    || outside.has(file);
  const hit = changed.filter(counts);
  return hit.length ? `these changed between ${from.slice(0, 12)} and ${to.slice(0, 12)}: ${hit.join(", ")}` : null;
}

const github = (api, token, route, fetchImpl) => githubGet(api, token, route, fetchImpl);

/** The jobs of a run's latest attempt, all pages. */
async function allJobs(api, token, repo, runId, fetchImpl) {
  const jobs = [];
  for (let page = 1; ; page += 1) {
    const body = await github(api, token, `/repos/${repo}/actions/runs/${runId}/jobs?filter=latest&per_page=100&page=${page}`, fetchImpl);
    jobs.push(...body.jobs);
    if (body.jobs.length === 0 || jobs.length >= body.total_count) return jobs;
  }
}

/**
 * The proof for one package from one commit: for every system the package is written for, a named run whose check job for that system
 * passed, with nothing that counts differing. Refuses with the reason of every named run when a system has none.
 */
export async function proveNpmPackage({ root = ROOT, commit, packageDir, runIds, repo, api = "https://api.github.com", token, fetchImpl = fetch, systems: given }) {
  if (!PACKAGE.test(packageDir)) throw new Error(`not a package folder: ${JSON.stringify(packageDir)}`);
  if (runIds.length === 0 || runIds.some((id) => !/^\d+$/.test(id))) throw new Error(`run ids must be numbers: ${JSON.stringify(runIds)}`);
  if (!token) throw new Error("no GitHub token: set GITHUB_TOKEN, which reads the checks");
  if (!repo) throw new Error("no repository: set GITHUB_REPOSITORY");
  const sha = resolveCommit(root, commit, [`${packageDir}/package.json`, "ci/known-red.json"]);
  // A package the commit's ci/known-red.json lists is no publication, whatever checks passed: the reason is the entry's.
  const manifest = gitFile(root, sha, `${packageDir}/package.json`);
  const name = manifest === null ? "" : JSON.parse(manifest).name ?? "";
  const listed = knownRed(root, sha, name, { dir: packageDir });
  if (listed) {
    const reason = JSON.parse(gitFile(root, sha, "ci/known-red.json"))[listed.system][listed.key];
    throw new Error(`${packageDir} is listed in ci/known-red.json under ${listed.system} (${listed.key}): ${reason}; a publication is refused`);
  }
  const systems = given ?? systemsOfPackage(packageDir, root);
  const proved = new Map();
  const problems = [];
  for (const runId of runIds) {
    try {
      const info = await github(api, token, `/repos/${repo}/actions/runs/${runId}`, fetchImpl);
      if (info.repository?.full_name !== repo) throw new Error(`run ${runId} belongs to ${info.repository?.full_name ?? "no repository"}, not ${repo}`);
      if (info.path !== WORKFLOW) throw new Error(`run ${runId} runs ${info.path}, not ${WORKFLOW}`);
      const title = TITLE.exec(String(info.display_title ?? ""));
      if (!title) throw new Error(`run ${runId} has the title ${JSON.stringify(String(info.display_title ?? "").slice(0, 200))}, not publish-npm-owner check @ <commit>: <package>`);
      if (title[2] !== packageDir) throw new Error(`run ${runId} checks ${title[2]}, not ${packageDir}`);
      const jobs = await allJobs(api, token, repo, runId, fetchImpl);
      if (jobs.length === 0) throw new Error(`run ${runId} has no jobs`);
      const publishing = jobs.find((job) => job.name === "publish" && job.conclusion !== "skipped");
      if (publishing) throw new Error(`run ${runId} publishes: its job "publish" is ${publishing.conclusion ?? "not finished"}`);
      // One run checks one system: its check job is named for that system. Every such job of the run must have passed.
      const checked = systems.filter((system) => jobs.some((job) => job.name === checkJobName(packageDir, system)));
      if (checked.length === 0) throw new Error(`run ${runId} has no job "${systems.map((s) => checkJobName(packageDir, s)).join('" or "')}"`);
      for (const system of checked) {
        const name = checkJobName(packageDir, system);
        const red = jobs.filter((job) => job.name === name).find((job) => job.conclusion !== "success");
        if (red) throw new Error(`run ${runId}: job "${name}" is ${red.conclusion ?? "not finished"}`);
      }
      const reasons = [];
      if (title[1] !== sha) reasons.push(countingDifference(root, resolveCommit(root, title[1]), sha, packageDir));
      if (info.head_sha !== sha) reasons.push(countingDifference(root, resolveCommit(root, info.head_sha), sha, packageDir));
      const reason = reasons.filter(Boolean).join("; ");
      if (reason) throw new Error(`run ${runId} (tested ${title[1]}, started from ${info.head_sha}): ${reason}`);
      for (const system of checked) if (!proved.has(system)) proved.set(system, runId);
    } catch (error) {
      problems.push(error.message);
    }
  }
  const missing = systems.filter((system) => !proved.has(system));
  if (missing.length) throw new Error(`${packageDir}: no passed check on ${sha} for ${missing.join(", ")}:\n${problems.join("\n")}`);
  return { commit: sha, run: [...new Set(proved.values())].join(" ") };
}

/** The command: prints the proof, or names the refusals. Returns the exit code. */
export async function main(args, { env = process.env, root = ROOT, fetchImpl = fetch, out = (text) => process.stdout.write(text), err = (text) => process.stderr.write(text) } = {}) {
  const [commit, packageDir, ...runIds] = args;
  if (!commit || !packageDir || runIds.length === 0) { err("usage: publish-npm-proof.mjs <commit> <package> <run-id>...\n"); return 2; }
  try {
    const result = await proveNpmPackage({ root, commit, packageDir, runIds, repo: env.GITHUB_REPOSITORY ?? "", api: env.GITHUB_API_URL ?? "https://api.github.com", token: env.GITHUB_TOKEN ?? "", fetchImpl });
    out(`${JSON.stringify(result, null, 2)}\n`);
    return 0;
  } catch (error) {
    err(`publish-npm-proof: ${error.message}\n`);
    return 1;
  }
}

if (process.argv[1] && import.meta.url === pathToFileURL(process.argv[1]).href) process.exitCode = await main(process.argv.slice(2));
