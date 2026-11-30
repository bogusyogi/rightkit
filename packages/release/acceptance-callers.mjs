// AA20 (restored NN13): every caller of `rightkit-gate check` in RightKit takes the installed gate's answer the way it is written (rightkit#1695:
// gate 0.6.67 made a content-only check exit 3; CI, publish admission, publish-app and every consumer app's check job read exit 0 and broke).
//
// Three parts, all decided here, none by the runner:
//   1. discovery: every file of RightKit that names `rightkit-gate` outside the gate's own package is listed in APP_CALLERS, either as a caller or as
//      a file that only names it (with the reason). A new file that names the gate fails AA20 until someone decides which it is.
//   2. drift: each caller's file still contains the exact command text APP_CALLERS records, so a caller that changed its call is looked at again.
//   3. the answer: each caller's command runs against a real app commit (or RightKit itself for RightKit callers) with the installed gate, and the
//      caller's own rule is applied to the result: "exit0" callers (a shell step under set -e, an npm script, the rendered check job) need exit 0;
//      "admission" callers apply their own exported verdict function, which must accept the full run and refuse the content-only run (PARTIAL).
import fs from "node:fs";
import path from "node:path";
import { pathToFileURL } from "node:url";
import { execFileSync, spawnSync } from "./background-process.mjs";

export const PASS = "pass";
export const FAIL = "fail";

export const APP_CALLERS = Object.freeze({
  callers: Object.freeze([
    Object.freeze({
      id: "ci",
      file: ".github/workflows/ci.yml",
      kind: "exit0",
      marker: 'pnpm exec rightkit-gate check --repo . --commit "${{ github.sha }}" --rule-tier release',
      args: ["check", "--repo", ".", "--commit", "{sha}"],
      why: "a bash step under set -euo pipefail: anything but 0 fails CI and skips every native shard",
      repo: "app",
    }),
    Object.freeze({
      id: "publish-app",
      file: ".github/workflows/publish-app.yml",
      kind: "exit0",
      marker: "run: pnpm exec rightkit-gate check --commit HEAD",
      args: ["check", "--commit", "{sha}"],
      why: "a workflow step: anything but 0 stops the app publish",
      repo: "app",
    }),
    Object.freeze({
      id: "consumer-check-job",
      file: "packages/ci/manifest.mjs",
      kind: "exit0",
      marker: "`      - run: ${gate} check --commit HEAD`",
      args: ["check", "--commit", "{sha}"],
      why: "the check job rendered into every consumer app's ci, qualification, package-smoke, release-candidate, swift-check and publish-npm lanes",
      repo: "app",
    }),
    Object.freeze({
      id: "desktop-app-template",
      file: "desktop-app-template/package.json",
      kind: "exit0",
      marker: '"check": "rightkit-gate check"',
      args: ["check"],
      why: "the template's npm check script",
      repo: "app",
    }),
    Object.freeze({
      id: "e2e-app",
      file: "e2e-app/package.json",
      kind: "exit0",
      marker: '"check": "rightkit-gate check"',
      args: ["check"],
      why: "the e2e app's npm check script",
      repo: "app",
    }),
    Object.freeze({
      id: "publish-admission",
      file: "scripts/ci/publish-admission.mjs",
      kind: "admission",
      marker: "rightkit-gate check --commit ${sha} --full-a --rule-tier release",
      verdictExport: "gateVerdict",
      args: ["check", "--repo", ".", "--commit", "{sha}", "--full-a", "--rule-tier", "release", "--scope", "packages/theme"],
      refuseArgs: ["check", "--repo", ".", "--commit", "{sha}", "--rule-tier", "release", "--scope", "packages/theme"],
      why: "admits an npm or crate publish: it must accept the full run and refuse a run that skipped the checks that execute code",
      repo: "rightkit",
      scope: ["packages/theme"],
    }),
  ]),
  namesOnly: Object.freeze({
    ".gitattributes": "attributes only",
    "INDEX.md": "the index names the package",
    "decisions.md": "a record",
    "ci/consumer-recipes.json": "consumer recipe data",
    "ci/consumers/npm/ci/consumer.mjs": "asserts the rendered --to compile door text; the rendered check job is the consumer-check-job caller",
    "ci/consumers/npm/outdated/consumer.mjs": "a stand-in gate script in a test of @rightkit/outdated",
    "ci/consumers/npm/release/consumer.mjs": "asserts the package's bin names",
    "desktop-app-template/deny.toml": "a comment",
    "e2e-app/deny.toml": "a comment",
    "packages/build-control-policy/src/host-gate.mjs": "locates the gate entry for the host hook; calls nothing",
    "packages/build-control-policy/src/index.mjs": "recognises a gate command line in the host hook; calls nothing",
    "packages/ci/sync.mjs": "the version floor of the rendered check job (consumer-check-job)",
    "packages/outdated/src/gate.ts": "runs the gate commands an app configures (exit 0 needed); the same plain check the exit0 callers prove",
    "packages/outdated/update.schema.json": "schema text",
    ".github/workflows/publish.yml": "reads the gate's qualification receipt and the admission receipt; publish-admission is the caller",
    ".github/workflows/qualify-direct.yml": "runs --to release --unit and keeps its exit with `|| true` (not a check caller; open review item: its exit is swallowed)",
    "scripts/ci/crate-scan-workspaces.mjs": "a comment",
    "scripts/ci/gate.mjs": "a coverage note",
    "scripts/ci/publish.mjs": "a comment",
    "scripts/ci/rightkit-dispatch.mjs": "reads the qualification receipt the gate writes",
    "scripts/ci/rk-pipeline.mjs": "reads the qualification receipt the gate writes",
    "scripts/ci/rk-release-canary-leg.mjs": "asks --route and --help (open review item: the route probe is not in the acceptance run)",
    "scripts/ci/rk-release-canary.mjs": "judges --route answers",
    "scripts/ci/run-deterministic-scans.mjs": "imports externalInputs from the gate",
    "scripts/ci/workflow-contract.mjs": "workflow text checks",
    "scripts/ci/workflow-yaml.mjs": "a comment",
    "scripts/linux-cloud-setup.sh": "a usage comment",
    "scripts/preflight.mjs": "comments",
    "scripts/sim/door-lifecycle.mjs": "a simulation importing main",
    "scripts/sim/door-policy.mjs": "hook policy simulation",
  }),
});

/** Files of `repo` (git-tracked) that name `rightkit-gate`, outside the gate's own package, its tests and the docs. */
export function filesNamingGate(repo, { git = (args) => execFileSync("git", ["-C", repo, ...args], { encoding: "utf8", maxBuffer: 64 * 1024 * 1024 }) } = {}) {
  let out = "";
  try { out = git(["grep", "-l", "rightkit-gate", "--", ".", ":!packages/release/**", ":!docs/**", ":!**/*.md", ":!**/*.test.mjs", ":!**/CHANGELOG*"]); } catch (e) { if (e.status !== 1) throw e; }
  return out.split(/\r?\n/).filter(Boolean).map((f) => f.replaceAll("\\", "/")).sort();
}

/** Discovery and drift: the problems with `defs` (APP_CALLERS by default) against the repository's files. */
export function callerListProblems(defs = APP_CALLERS, repo, { files = filesNamingGate(repo), read = (f) => fs.readFileSync(path.join(repo, f), "utf8") } = {}) {
  const problems = [];
  const listed = new Set([...(defs?.callers ?? []).map((c) => c.file), ...Object.keys(defs?.namesOnly ?? {})]);
  for (const f of files) if (!listed.has(f)) problems.push(`${f} names rightkit-gate and is in neither callers nor namesOnly of APP_CALLERS: decide whether it calls the gate`);
  for (const c of defs?.callers ?? []) {
    let text = null;
    try { text = read(c.file); } catch { problems.push(`caller ${c.id}: ${c.file} is gone`); continue; }
    if (!text.includes(c.marker)) problems.push(`caller ${c.id}: ${c.file} no longer contains its recorded call \`${c.marker}\`; the call changed and must be judged again`);
  }
  return problems;
}

/** Runs one gate invocation in `dir`; `{sha}` in an argument becomes `sha`. */
export function runGateFor(gate, dir, args, sha, { env = process.env, spawn = spawnSync } = {}) {
  const argv = args.map((a) => a.replaceAll("{sha}", sha));
  const r = spawn(process.execPath, [gate, ...argv], { cwd: dir, env, encoding: "utf8", maxBuffer: 256 * 1024 * 1024, windowsHide: true });
  return { sha, args: argv, status: r.status, stdout: String(r.stdout ?? ""), stderr: String(r.stderr ?? ""), error: r.error ?? null };
}

const tail = (r) => `${r.stderr}\n${r.stdout}`.trim().split(/\r?\n/).slice(-3).join(" / ").slice(0, 400);

/**
 * Judges every caller. `run(caller, args)` runs the gate where that caller runs and returns `{ sha, args, status, stdout, stderr, error }`;
 * `verdictOf(c)` loads an admission caller's verdict function.
 */
export async function judgeCallers(defs = APP_CALLERS, repo, { run, verdictOf = async (c) => (await import(pathToFileURL(path.join(repo, c.file)).href))[c.verdictExport], listProblems = callerListProblems(defs, repo) } = {}) {
  const fails = [...listProblems];
  const seen = [];
  for (const c of defs?.callers ?? []) {
    if (c.kind === "exit0") {
      const r = run(c, c.args);
      if (r.error || r.status !== 0) fails.push(`caller ${c.id} (${c.file}) needs exit 0 for clean commit ${r.sha?.slice(0, 12)} (${c.repo}); \`rightkit-gate ${r.args.join(" ")}\` exited ${r.error ? r.error.code ?? r.error.message : r.status}: ${tail(r)}`);
      else seen.push(c.id);
    } else if (c.kind === "admission") {
      let decide;
      try { decide = await verdictOf(c); } catch (e) { fails.push(`caller ${c.id}: cannot load ${c.verdictExport} from ${c.file}: ${e.message}`); continue; }
      if (typeof decide !== "function") { fails.push(`caller ${c.id}: ${c.file} exports no function ${c.verdictExport}`); continue; }
      const full = run(c, c.args);
      try { decide(full, full.sha, c.scope ?? []); seen.push(c.id); } catch (e) { const tail = `${full.stderr ?? ""}\n${full.stdout ?? ""}`.trim().split(/\r?\n/).slice(-3).join(" / ").slice(0, 600); fails.push(`caller ${c.id} (${c.file}) refused the full gate run of clean commit ${full.sha?.slice(0, 12)} (${c.repo}): ${e.message}${tail ? ` | gate tail: ${tail}` : ""}`); }
      const partial = run(c, c.refuseArgs);
      let admitted = false;
      try { decide(partial, partial.sha, c.scope ?? []); admitted = true; } catch { /* refused, as it must */ }
      if (admitted) fails.push(`caller ${c.id} (${c.file}) admitted the content-only run \`rightkit-gate ${partial.args.join(" ")}\` (exit ${partial.status}), which skipped the checks that execute repository code`);
    } else fails.push(`caller ${c.id}: unknown kind ${c.kind}`);
  }
  return fails.length
    ? { verdict: FAIL, why: fails.join("; ") }
    : { verdict: PASS, why: `${seen.length} caller(s) of rightkit-gate check take the installed gate's answer as written: ${seen.join(", ")}; every file naming the gate is listed` };
}
