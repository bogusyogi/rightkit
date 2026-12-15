import fs from "node:fs";
import path from "node:path";
import { pathToFileURL } from "node:url";
import { execFileSync, spawnSync } from "./background-process.mjs";

export const PASS = "pass";
export const FAIL = "fail";

export const APP_CALLERS = Object.freeze({
  callers: Object.freeze([
    Object.freeze({
      id: "packaged-launcher-check",
      file: "scripts/ci/qualify-gate-package.mjs",
      kind: "exit0",
      marker: 'run(["--to", "preflight"], 0);',
      args: ["--to", "preflight", "--repo", ".", "--commit", "{sha}"],
      why: "both native consumers require a passing check from the gate-produced archive",
      repo: "rightkit",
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
      marker: "`      - run: ${gate} --to preflight --commit HEAD`",
      args: ["--to", "preflight", "--commit", "{sha}"],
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
      marker: "rightkit-gate --to check --commit ${sha}",
      verdictExport: "gateVerdict",
      args: ["check", "--repo", ".", "--commit", "{sha}"],
      why: "admits an npm or crate publish: it must accept the gate's run of the commit. The door has no content-only run (no --full-a, --scope or --rule-tier release), so there is no run to refuse",
      repo: "rightkit",
      scope: ["packages/theme"],
    }),
  ]),
  namesOnly: Object.freeze({
    ".gitattributes": "attributes only",
    "INDEX.md": "the index names the package",
    "decisions.md": "a record",
    "gate.json": "names the entry file in a `node --check` step; runs no gate",
    "ci/class-a-coverage.json": "the Class A coverage map (G36) names the r22 proof steps; calls nothing",
    "ci/consumer-recipes.json": "consumer recipe data",
    "ci/consumers/npm/ci/consumer.mjs": "asserts the rendered --to compile door text; the rendered check job is the consumer-check-job caller",
    "ci/consumers/npm/outdated/consumer.mjs": "a stand-in gate script in a test of @rightkit/outdated",
    "ci/consumers/npm/release/consumer.mjs": "asserts the package's bin names",
    "desktop-app-template/deny.toml": "a comment",
    "e2e-app/deny.toml": "a comment",
    "infrastructure/rightkit-cli/cmd/rightkit/main.go": "Go CLI door (M0) translates drop-in rightkit-gate arguments onto the RustRight gate; does not call legacy rightkit-gate",
    "packages/build-control-policy/src/host-gate.mjs": "locates the gate entry for the host hook; calls nothing",
    "packages/build-control-policy/src/index.mjs": "recognises a gate command line in the host hook; calls nothing",
    "packages/ci/sync.mjs": "the version floor of the rendered check job (consumer-check-job)",
    "packages/outdated/src/gate.ts": "runs the gate commands an app configures (exit 0 needed); the same plain check the exit0 callers prove",
    "packages/outdated/update.schema.json": "schema text",
    ".github/workflows/r22-qualification-proof.yml": "matched gate qualification runs the original packed entry through its native witnesses; packaged-launcher-check is the ordinary successful preflight caller",
    "scripts/ci/gate-qualification.mjs": "asserts that a workflow the package qualification renders names the gate; calls nothing",
    "scripts/ci/gate-live-ci-only.mjs": "qualification-only CI-only and compile callers, requiring a canonical fixture, authentic active parent and original package pair; executed by the mandatory live dispatch/cache witness, not an ordinary app check",
    "scripts/ci/gate-toolchain-journey.mjs": "qualification-only preflight refusal and compile/recovery callers using an initially empty isolated Rustup root; executed by the mandatory native toolchain witness, not an ordinary successful app check",
    "scripts/ci/ci-scans-contract.mjs": "the contract that no job of ci.yml runs Class A (G17): it names the forbidden rightkit-gate --to check step, never runs it",
    ".github/workflows/publish.yml": "reads the gate's qualification receipt and the admission receipt; publish-admission is the caller",
    ".github/workflows/qualify-direct.yml": "asks the door for a release stage the door no longer has and fails with a named reason (not a check caller; the publication route is right-release publish)",
    "scripts/ci/crate-scan-workspaces.mjs": "a comment",
    "scripts/ci/gate.mjs": "a coverage note",
    "scripts/ci/merge-batch.mjs": "the merge route (B07) runs `--to check --commit` on RightKit and needs its pass line (merge-batch.test.mjs); not an app check caller, and the ci caller proves the same call",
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
    "scripts/sim/door-policy.mjs": "hook policy simulation",
  }),
});

export function filesNamingGate(repo, { git = (args) => execFileSync("git", ["-C", repo, ...args], { encoding: "utf8", maxBuffer: 64 * 1024 * 1024 }) } = {}) {
  let out = "";
  const pathspec = ["--", ".", ":!packages/release/**", ":!docs/**", ":!**/*.md", ":!**/*.test.mjs", ":!**/CHANGELOG*"];
  try { out = git(["grep", "-l", "rightkit-gate", ...pathspec]); } catch (e) {
    if (e.status === 128 && /not a git repository/.test(String(e.stderr ?? e.message ?? ""))) {
      try { out = git(["grep", "--no-index", "--exclude-standard", "-l", "rightkit-gate", ...pathspec]); } catch (inner) { if (inner.status !== 1) throw inner; }
    } else if (e.status !== 1) throw e;
  }
  return out.split(/\r?\n/).filter(Boolean).map((f) => f.replaceAll("\\", "/")).sort();
}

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

export function runGateFor(gate, dir, args, sha, { env = process.env, spawn = spawnSync } = {}) {
  const argv = args.map((a) => a.replaceAll("{sha}", sha));
  const r = spawn(process.execPath, [gate, ...argv], { cwd: dir, env, encoding: "utf8", maxBuffer: 256 * 1024 * 1024, windowsHide: true });
  return { sha, args: argv, status: r.status, stdout: String(r.stdout ?? ""), stderr: String(r.stderr ?? ""), error: r.error ?? null };
}

const tail = (r) => `${r.stderr}\n${r.stdout}`.trim().split(/\r?\n/).slice(-3).join(" / ").slice(0, 400);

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
      if (!c.refuseArgs) continue;
      const partial = run(c, c.refuseArgs);
      let admitted = false;
      try { decide(partial, partial.sha, c.scope ?? []); admitted = true; } catch {  }
      if (admitted) fails.push(`caller ${c.id} (${c.file}) admitted the content-only run \`rightkit-gate ${partial.args.join(" ")}\` (exit ${partial.status}), which skipped the checks that execute repository code`);
    } else fails.push(`caller ${c.id}: unknown kind ${c.kind}`);
  }
  return fails.length
    ? { verdict: FAIL, why: fails.join("; ") }
    : { verdict: PASS, why: `${seen.length} caller(s) of rightkit-gate check take the installed gate's answer as written: ${seen.join(", ")}; every file naming the gate is listed` };
}
