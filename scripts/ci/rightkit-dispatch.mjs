#!/usr/bin/env node
// rightkit-dispatch: the broker-admitted entry for hosted publication qualification (Adrian, 2026-10-22: every build enters
// through the RustRight broker; deterministic checks first; per-unit qualification on GitHub; direct publish).
// Registered as the `rightkit-dispatch` adapter (docs/contracts/attested-runs.md section 2): the broker pins this file, clears the environment
// (no token is forwarded; gh resolves its own host and keyring configuration under the broker-injected HOME), stamps RUSTRIGHT_JOB_ID and writes
// the receipt. This script proves the commit, dispatches ONE publish workflow run bound to that request, and prints one JSON record line with the
// hosted run id. It dispatches and publishes only: it compiles nothing, keeps no claim state on GitHub (the host's own pipeline state records
// each dispatch and never re-sends one), and never prints an environment value.
//
//   rightkit-dispatch --probe
//   rightkit-dispatch --workflow publish --registry crates|npm --unit <one name> --sha <40 hex> --qualification <file>
//                     [--allow-host-exclusion <s>] [--allow-no-test <s>] [--allow-ignored <s>] [--allow-missing-assets <s>]
//
// Probe sends nothing. The commit's real git tree (read from GitHub) is compared with the qualification receipt's tree BEFORE any POST.
//
// Exit 0: dispatched and discovered. Exit 2: refused or pending (usage, main moved, tree mismatch, no broker request id, typed admission refusal,
// run not found or ambiguous). Exit 3: gh failed. A pending outcome also prints one JSON line {"pending":true,...} (no runId): the dispatch may have
// been accepted and is NEVER re-sent.
import { spawnSync } from "node:child_process";
import path from "node:path";
import fs from "node:fs";
import { fileURLToPath, pathToFileURL } from "node:url";

export const REPO = "bogusyogi/rightkit";
export const WORKFLOWS = { publish: "publish.yml" };
const ALLOW_FLAGS = ["allow-host-exclusion", "allow-no-test", "allow-ignored", "allow-missing-assets"];
const DISCOVERY_MS = 60_000;
const POLL_MS = 3_000;

export function ghPath(platform = process.platform) {
  return platform === "win32" ? "C:\\Program Files\\GitHub CLI\\gh.exe" : "/opt/homebrew/bin/gh";
}

/** The child's environment: the broker-injected HOME (gh's own host/keyring configuration lives under it), temp
 * and system paths, no prompts, no update checks. No token is forwarded and no private config dir hides the host's gh setup. */
export const GH_TIMEOUT_MS = 60_000;
export const PROBE_TIMEOUT_MS = 30_000;
export function ghEnvironment(env = process.env) {
  const out = { GH_NO_UPDATE_NOTIFIER: "1", GH_PROMPT_DISABLED: "1" };
  for (const key of ["HOME", "USERPROFILE", "APPDATA", "LOCALAPPDATA", "TMPDIR", "TMP", "TEMP", "SYSTEMROOT", "SystemRoot", "PATH"]) if (env[key] !== undefined) out[key] = env[key];
  return out;
}

/** Runs `gh <args>` within GH_TIMEOUT_MS; returns { ok, stdout }. Nothing from the environment reaches the result. */
export function defaultGh(args, env = process.env, input = undefined) {
  const result = spawnSync(ghPath(), args, { encoding: "utf8", input, env: ghEnvironment(env), windowsHide: true, maxBuffer: 16 * 1024 * 1024, timeout: GH_TIMEOUT_MS });
  if (result.error) return { ok: false, stdout: "" };
  return { ok: result.status === 0, stdout: result.stdout ?? "" };
}

/** The probe: `gh api user --silent` with every stream discarded, within PROBE_TIMEOUT_MS; only ok/not ok comes back. */
export function defaultProbeGh(env = process.env) {
  const result = spawnSync(ghPath(), ["api", "user", "--silent"], { stdio: ["ignore", "ignore", "ignore"], env: ghEnvironment(env), windowsHide: true, timeout: PROBE_TIMEOUT_MS });
  return { ok: !result.error && result.status === 0, stdout: "" };
}

export function parseArgs(argv) {
  const opts = { allow: {} };
  for (let i = 0; i < argv.length; i += 1) {
    const arg = argv[i];
    const take = () => {
      const value = argv[i + 1];
      if (value === undefined || value.startsWith("--")) throw new Error(`${arg} needs a value`);
      i += 1;
      return value;
    };
    if (arg === "--probe") opts.probe = true;
    else if (arg === "--workflow") opts.workflow = take();
    else if (arg === "--registry") opts.registry = take();
    else if (arg === "--unit") opts.unit = take();
    else if (arg === "--sha") opts.sha = take();
    else if (arg === "--qualification") opts.qualification = take();
    else if (arg.startsWith("--") && ALLOW_FLAGS.includes(arg.slice(2))) opts.allow[arg.slice(2).replaceAll("-", "_")] = take();
    else throw new Error(`unknown argument ${arg}`);
  }
  if (opts.probe) return opts;
  if (typeof opts.workflow !== "string" || !Object.hasOwn(WORKFLOWS, opts.workflow)) throw new Error("--workflow must be publish (CI dispatch is `gate ci` / `gate remote`)");
  if (!/^[0-9a-f]{40}$/.test(opts.sha ?? "")) throw new Error("--sha must be the full 40-hex commit this request was admitted for");
  if (opts.workflow === "publish") {
    if (!["crates", "npm"].includes(opts.registry)) throw new Error("--registry must be crates or npm");
    if (!/^[@a-z0-9][a-z0-9._/-]*$/i.test(opts.unit ?? "") || /\s/.test(opts.unit)) throw new Error("--unit names exactly one crate or package");
    if (typeof opts.qualification !== "string" || !opts.qualification) throw new Error("--qualification <file> is required: the rightkit-gate unit qualification receipt for this commit and unit");
  }
  return opts;
}

/** The workflow_dispatch inputs for this request: correlation and the admitted commit are always present. */
export const QUALIFICATION_SCHEMA = "rightkit.unit-qualification/1";
/** The gate's qualification receipt, re-checked here (this adapter is the pinned, broker-run copy): commit, unit, stages, one sha. */
export function readQualification(file, { sha, unit, registry, readFile = (f) => fs.readFileSync(f, "utf8") }) {
  let q;
  try { q = JSON.parse(readFile(file)); } catch (error) { throw new Error(`cannot read the qualification receipt: ${error.message}`); }
  const kind = registry === "npm" ? "npm" : "cargo";
  if (q?.schema !== QUALIFICATION_SCHEMA) throw new Error(`qualification receipt schema is ${JSON.stringify(q?.schema)}, not ${QUALIFICATION_SCHEMA}`);
  if (q.commit !== sha) throw new Error(`qualification receipt is for ${String(q.commit).slice(0, 12)}, not the admitted ${sha.slice(0, 12)}`);
  if (q.unit?.kind !== kind || q.unit?.name !== unit) throw new Error(`qualification receipt covers ${q.unit?.kind}:${q.unit?.name}, not ${kind}:${unit}`);
  if (!/^[0-9a-f]{40}$/.test(q.tree ?? "") || !/^\d+\.\d+\.\d+/.test(q.unit?.version ?? "")) throw new Error("qualification receipt lacks a tree or a version");
  for (const stage of ["check", "compile", "package", "qualify"]) if (q.stages?.[stage]?.ok !== true) throw new Error(`qualification receipt: stage ${stage} is not ok`);
  for (const stage of ["compile", "package"]) if (!Array.isArray(q.stages[stage].receipts) || q.stages[stage].receipts.length < 1) throw new Error(`qualification receipt: stage ${stage} carries no signed broker receipts`);
  if (!/^[0-9a-f]{64}$/.test(q.artifactSha256 ?? "") || q.stages.qualify.artifactSha256 !== q.artifactSha256 || q.stages.package.artifactSha256 !== q.artifactSha256) throw new Error("qualification receipt does not bind one artifact sha256 across package and qualify");
  // What the workflow receives: the facts it verifies, nothing host-specific (no paths).
  return { schema: q.schema, commit: q.commit, tree: q.tree, runtime: q.runtime ?? null, executor: q.executor ?? null, unit: { kind: q.unit.kind, name: q.unit.name, version: q.unit.version },
    // The compile and package stages carry the broker's signed job receipts the gate collected; the hosted admission (publish-admission.mjs)
    // is what verifies them against the committed pins. They are forwarded as written, never trimmed or re-signed here.
    stages: Object.fromEntries(["check", "compile", "package", "qualify"].map((s) => [s, { ok: true, ...(s === "compile" || s === "package" ? { receipts: q.stages[s].receipts ?? [] } : {}) }])), artifactSha256: q.artifactSha256 };
}

export function dispatchInputs(opts, requestId, qualification = null) {
  const inputs = { request_id: requestId, expected_sha: opts.sha };
  inputs.registry = opts.registry;
  inputs.units = opts.unit;
  if (!qualification) throw new Error("a publish dispatch carries the qualification receipt");
  inputs.qualification = JSON.stringify(qualification);
  // workflow_dispatch refuses inputs over 65535 characters in all; say so here rather than as an opaque 422 after the broker job.
  if (JSON.stringify(inputs).length > 65_000) throw new Error("the qualification receipt with its broker receipts exceeds the workflow dispatch input limit");
  for (const key of ["allow_host_exclusion", "allow_no_test", "allow_ignored", "allow_missing_assets"]) inputs[key] = opts.allow[key] ?? "";
  return inputs;
}

/** The runs this request could have started: same workflow file, same commit, workflow_dispatch, and the request id
 * as one exact whitespace-delimited token of the run-name (never a substring of another token). */
export function matchingRuns(runs, { workflow, sha, requestId }) {
  const file = `.github/workflows/${WORKFLOWS[workflow]}`;
  return runs.filter((run) => run.head_sha === sha && run.event === "workflow_dispatch" && String(run.path ?? "").endsWith(file) && String(run.display_title ?? run.name ?? "").split(/\s+/).includes(requestId));
}

/** The one run this request started, or null when none or more than one matches (ambiguity is a refusal, never a guess). */
export function matchRun(runs, query) {
  const matches = matchingRuns(runs, query);
  return matches.length === 1 ? matches[0] : null;
}

const RUNS_PER_PAGE = 100;
const RUNS_MAX_PAGES = 10;
const parseJson = (text) => { try { return JSON.parse(text); } catch { return null; } };

/** Pages through the workflow_dispatch runs of one commit. complete is true only when every page was read; an error or a page cap is never "no runs". */
export function listRuns({ gh, env, repo, sha }) {
  const runs = [];
  for (let page = 1; page <= RUNS_MAX_PAGES; page += 1) {
    const listed = gh(["api", `repos/${repo}/actions/runs?event=workflow_dispatch&head_sha=${sha}&per_page=${RUNS_PER_PAGE}&page=${page}`], env);
    const body = listed.ok ? parseJson(listed.stdout) : null;
    if (!body || !Array.isArray(body.workflow_runs)) return { ok: false, complete: false, runs };
    runs.push(...body.workflow_runs);
    if (body.workflow_runs.length < RUNS_PER_PAGE || (Number.isInteger(body.total_count) && runs.length >= body.total_count)) return { ok: true, complete: true, runs };
  }
  return { ok: true, complete: false, runs };
}

// Admission: the committed helper that re-checks the local receipt, the broker provenance and the exception policy.
export async function requirePreflight(opts) {
  if (opts.workflow !== "publish" || !["crates", "npm"].includes(opts.registry)) throw Object.assign(new Error("only scoped crates/npm publication has local admission; general CI dispatch is not admitted"), { code: "ci-not-admitted" });
  const npm = opts.registry === "npm";
  if (npm && !/^@rightkit\/[a-z][a-z0-9-]{0,63}$/.test(opts.unit ?? "")) throw new Error("npm admission requires exactly one @rightkit/* package");
  // The broker runs the pinned copy of this file from its policy directory, so the repository is the adapter's
  // working directory (the request's workspace), never a path relative to this file.
  const root = process.cwd();
  const helper = path.join(root, "scripts", "ci", "rk-preflight.mjs");
  if (!fs.existsSync(helper) || !fs.existsSync(path.join(root, ".git"))) throw new Error(`working directory ${root} is not the RightKit checkout`);
  const npmHelper = path.join(root, "scripts", "ci", "rk-npm-preflight.mjs");
  const { receiptRefusal, exceptionAllowsets, crateRows, resolveRowWorkspace, verifyAttestation, recheckHostedAdmission, DEFAULT_OUT } = await import(pathToFileURL(helper));
  const git = (...args) => {
    const r = spawnSync("git", args, { cwd: root, encoding: "utf8", maxBuffer: 16 * 1024 * 1024 });
    if (r.status !== 0) throw new Error("cannot prove committed admission inputs");
    return r.stdout.trim();
  };
  if (git("rev-parse", "HEAD") !== opts.sha || git("status", "--porcelain", "--untracked-files=no")) throw new Error("checkout changed since local admission");
  const config = JSON.parse(git("show", `${opts.sha}:ci/gate.config.json`));
  const pipeline = JSON.parse(git("show", `${opts.sha}:ci/rk-pipeline.json`));
  let version;
  let rows;
  let expect;
  let packageDir;
  if (npm) {
    // The npm helper imports preflight; preflight never imports the npm helper.
    const { packageRows, readPackages, adapterExpectation } = await import(pathToFileURL(npmHelper));
    const pkg = readPackages(root).get(opts.unit);
    if (!pkg) throw new Error(`${opts.unit} is not a workspace package`);
    const manifestPath = path.join(root, pkg.dir, "package.json");
    const committed = git("show", `${opts.sha}:${pkg.dir}/package.json`);
    if (fs.readFileSync(manifestPath, "utf8").trim() !== committed) throw new Error("npm package manifest differs from requested commit");
    const manifest = JSON.parse(committed);
    if (manifest.name !== opts.unit || typeof manifest.version !== "string" || !manifest.version || manifest.version !== pkg.version) throw new Error("npm package name/version differs from requested commit");
    version = manifest.version;
    packageDir = pkg.dir;
    rows = packageRows(opts.unit, pkg, { storeDir: pipeline.tools?.pnpm?.[process.platform]?.storeDir });
    expect = adapterExpectation(pipeline.attestation?.[process.platform]);
  } else {
    const manifest = git("show", `${opts.sha}:crates/${opts.unit}/Cargo.toml`);
    version = manifest.match(/^version\s*=\s*"([^"]+)"/m)?.[1];
    rows = crateRows(opts.unit, config);
  }
  const receipt = JSON.parse(fs.readFileSync(path.join(DEFAULT_OUT, opts.sha, `${opts.unit.replaceAll("/", "__")}.json`), "utf8"));
  const reason = receiptRefusal(receipt, { ...opts, config, version, expectedRows: rows, packageDir, allowHostedCompile: !npm });
  if (reason) throw new Error(reason);
  const hostedCompile = !npm && receipt.mode === "hosted-compile";
  if (hostedCompile) {
    await recheckHostedAdmission({ receipt, root, sha: opts.sha, unit: opts.unit, rows, config, version });
    if (git("rev-parse", "HEAD") !== opts.sha || git("status", "--porcelain", "--untracked-files=no")) throw new Error("checkout changed during hosted admission");
  }
  // The receipt is writable JSON; the broker's signed provenance is not. Ask the broker about every row again, now,
  // and verify each envelope's signature against this host's enrolled key from the committed pipeline config.
  for (const [i, row] of (hostedCompile ? [] : rows).entries()) {
    const got = receipt.rows[i];
    const workspace = npm ? root : resolveRowWorkspace({ root, row, sha: opts.sha });
    const check = verifyAttestation(got.attestation?.requestId, { nonce: got.attestation?.nonce, argv: row.args, pins: pipeline.attestation?.[process.platform], expect, workspace });
    if (!check.verified) throw new Error(`row ${row.id}: broker provenance not verified (${check.reason})`);
  }
  // Registry-consumer stage (rk-consumer-stage.mjs): a crate dispatched from local rows must carry a passed local-source
  // fixture proof, and every brokered build or run in it is asked of the broker again, in its own check directory.
  if (!npm && !hostedCompile) {
    const stage = receipt.registryConsumer;
    if (!stage || stage.ok !== true || stage.unit !== opts.unit || stage.version !== version) throw new Error("registry consumer stage did not pass for this unit and version");
    const prefix = `.consumer-checks${path.sep}${opts.unit}-${opts.sha.slice(0, 12)}-`;
    if (typeof stage.checkDir !== "string" || !stage.checkDir.startsWith(prefix) || stage.checkDir.includes("..")) throw new Error("registry consumer check directory is not this unit's at this commit");
    const workspace = path.join(root, stage.checkDir);
    const brokered = [...(stage.build ?? []).map((b) => ({ label: b.argv, argv: b.argvList, attestation: b.attestation })), ...(stage.runs ?? []).filter((x) => x.via === "broker").map((x) => ({ label: `run ${x.id}`, argv: x.argvList, attestation: x.attestation }))];
    if (!(stage.build ?? []).length && (stage.runs ?? []).some((x) => x.status === "passed")) throw new Error("registry consumer runs passed without a brokered build");
    for (const item of brokered) {
      if (!Array.isArray(item.argv) || !item.argv.length) throw new Error(`registry consumer ${item.label}: no recorded argv to re-verify`);
      const check = verifyAttestation(item.attestation?.requestId, { nonce: item.attestation?.nonce, argv: item.argv, pins: pipeline.attestation?.[process.platform], workspace });
      if (!check.verified) throw new Error(`registry consumer ${item.label}: broker provenance not verified (${check.reason})`);
    }
    if ((stage.runs ?? []).some((x) => !["passed", "not-run-locally"].includes(x.status))) throw new Error("registry consumer stage recorded a failed run");
  }
  const policy = exceptionAllowsets(opts.unit, version, config, pipeline);
  for (const [key, value] of Object.entries(opts.allow)) {
    const supplied = value.split(/\s+/).filter(Boolean);
    if (supplied.some((unit) => !policy[key]?.includes(unit))) throw new Error(`unrecorded qualification exception ${key}`);
  }
}

export async function main(argv, deps = {}) {
  const gh = deps.gh ?? defaultGh;
  const env = deps.env ?? process.env;
  const sleep = deps.sleep ?? ((ms) => new Promise((resolve) => setTimeout(resolve, ms)));
  const now = deps.now ?? (() => Date.now());
  const out = deps.stdout ?? ((line) => process.stdout.write(`${line}\n`));
  const err = deps.stderr ?? ((line) => process.stderr.write(`${line}\n`));
  let opts;
  try {
    opts = parseArgs(argv);
  } catch (error) {
    err(`rightkit-dispatch: ${error.message}`);
    return 2;
  }
  const requestId = env.RUSTRIGHT_JOB_ID;
  if (!requestId) {
    err("rightkit-dispatch: no RUSTRIGHT_JOB_ID; this runs only as the broker's rightkit-dispatch adapter");
    return 2;
  }
  if (opts.probe) {
    const authenticated = (deps.probeGh ?? defaultProbeGh)(env).ok;
    out(JSON.stringify({ authenticated, brokerJobId: requestId }));
    return authenticated ? 0 : 3;
  }
  const head = gh(["api", `repos/${REPO}/commits/main`, "--jq", ".sha"], env);
  if (!head.ok) {
    err("rightkit-dispatch: cannot read origin main through gh");
    return 3;
  }
  const mainSha = head.stdout.trim();
  if (mainSha !== opts.sha) {
    err(`rightkit-dispatch: refused, main is ${mainSha.slice(0, 12)} but this request was admitted for ${opts.sha.slice(0, 12)}`);
    return 2;
  }
  try { await (deps.admission ?? requirePreflight)(opts); }
  catch (error) { err(`rightkit-dispatch: preflight refused${error.code ? ` [${error.code}]` : ""}: ${error.message}`); return 2; }
  let qualification;
  try { qualification = (deps.readQualification ?? readQualification)(opts.qualification, { sha: opts.sha, unit: opts.unit, registry: opts.registry }); }
  catch (error) { err(`rightkit-dispatch: refused, ${error.message}`); return 2; }
  // Bind the source before any effect. The commit's real git tree is read from GitHub (the source the workflow will run) and must be the tree the
  // qualification receipt was made for; a mismatch is refused here, before the POST, not left to the hosted admission.
  const treeRead = gh(["api", `repos/${REPO}/git/commits/${opts.sha}`], env);
  const commitBody = treeRead.ok ? parseJson(treeRead.stdout) : null;
  const tree = commitBody?.tree?.sha;
  if (!/^[0-9a-f]{40}$/.test(tree ?? "") || (commitBody.sha !== undefined && commitBody.sha !== opts.sha)) {
    err("rightkit-dispatch: cannot read the requested commit's tree through gh");
    return 3;
  }
  if (qualification.tree !== tree) {
    err(`rightkit-dispatch: refused [tree-mismatch]: the qualification receipt is for tree ${String(qualification.tree).slice(0, 12)}, but commit ${opts.sha.slice(0, 12)} has tree ${tree.slice(0, 12)}; nothing was sent`);
    return 2;
  }
  let inputs;
  try { inputs = dispatchInputs(opts, requestId, qualification); }
  catch (error) { err(`rightkit-dispatch: refused, ${error.message}`); return 2; }
  const workflow = WORKFLOWS.publish;
  const record = (extra) => JSON.stringify({ repo: REPO, workflow, sha: opts.sha, unit: opts.unit, registry: opts.registry, allowsets: opts.allow, ...extra });
  const discover = () => { const listed = listRuns({ gh, env, repo: REPO, sha: opts.sha }); return { ok: listed.ok, complete: listed.ok && listed.complete, runs: matchingRuns(listed.runs, { workflow: "publish", sha: opts.sha, requestId }) }; };
  // The dispatch names the branch, not the commit, so main is read again: a push since the first read would run another source.
  const still = gh(["api", `repos/${REPO}/commits/main`, "--jq", ".sha"], env);
  if (!still.ok || still.stdout.trim() !== opts.sha) {
    err(`rightkit-dispatch: refused [main-moved]: main is ${still.ok ? still.stdout.trim().slice(0, 12) : "unreadable"}, not ${opts.sha.slice(0, 12)}; nothing was sent`);
    return still.ok ? 2 : 3;
  }
  // One POST, never repeated: the run is found by the request id the workflow puts in its run name. A POST that did not confirm may still have been
  // accepted, so one listing is still taken (a dropped response with a visible run is a success); a confirmed POST is polled for until DISCOVERY_MS.
  const posted = gh(["api", "-X", "POST", `repos/${REPO}/actions/workflows/${workflow}/dispatches`, "-f", "ref=main", ...Object.entries(inputs).flatMap(([key, value]) => ["-f", `inputs[${key}]=${value}`])], env);
  const deadline = now() + (posted.ok ? DISCOVERY_MS : 0);
  let found;
  for (;;) {
    found = discover();
    if ((found.complete && found.runs.length > 0) || now() >= deadline) break;
    await sleep(POLL_MS);
  }
  if (found.complete && found.runs.length > 1) {
    err(`rightkit-dispatch: ambiguous, ${found.runs.length} ${workflow} runs for ${opts.sha.slice(0, 12)} carry the token ${requestId}; nothing is reported as this request's run`);
    return 2;
  }
  if (!(found.complete && found.runs.length === 1)) {
    // An empty or partial listing and a listing error are UNKNOWN, never "not sent".
    out(record({ pending: true, code: "dispatch-sent-or-unknown", requestId, accepted: posted.ok }));
    if (!posted.ok) {
      err(`rightkit-dispatch: GitHub did not confirm the ${workflow} dispatch; it may still have been accepted, so nothing is re-sent`);
      return 3;
    }
    err(`rightkit-dispatch: pending, dispatched but no ${workflow} run for ${opts.sha.slice(0, 12)} named ${requestId} is visible after ${DISCOVERY_MS / 1000}s${found.complete ? "" : " (the run listing is unavailable or incomplete)"}; nothing is re-sent`);
    return 2;
  }
  const run = found.runs[0];
  out(record({ requestId, runId: run.id, runAttempt: run.run_attempt, runUrl: run.html_url ?? null, dispatchedAt: new Date(now()).toISOString() }));
  return 0;
}

// Entry guard: main() runs only when this file is the program Node was started on. Both sides are compared as real paths: Node resolves the main
// module through links (macOS /var -> /private/var, an installed `current` link, a Windows junction), so import.meta.url is the target while
// argv[1] keeps the spelling it was started with. Comparing the raw spellings skipped main() for any launch through a link: exit 0, no output,
// no refusal, nothing dispatched. A side that cannot be resolved falls back to its resolved spelling, the comparison this guard made before.
const realOrSelf = (file) => { try { return fs.realpathSync(file); } catch { return path.resolve(file); } };
if (process.argv[1] && realOrSelf(process.argv[1]) === realOrSelf(fileURLToPath(import.meta.url))) {
  process.exit(await main(process.argv.slice(2)));
}
