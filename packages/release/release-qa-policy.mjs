import { requireRunnerOwner } from "./qa-runner-presence.mjs";
import { createHash, createHmac, timingSafeEqual } from "node:crypto";
import { existsSync, mkdirSync, readFileSync, realpathSync, renameSync, writeFileSync } from "node:fs";
import path from "node:path";
import { realHostPaths } from "./managed-roots.mjs";
import { fileURLToPath, pathToFileURL } from "node:url";
import { spawnSync } from "./background-process.mjs";
import { canonicalJson } from "./ownership-approval.mjs";
import { createCredentialStore } from "./protected-credentials.mjs";

const here = path.dirname(fileURLToPath(import.meta.url));
const HEX64 = /^[a-f0-9]{64}$/;
const DATE = /^\d{4}-\d{2}-\d{2}$/;

export const QA_ADMISSION_POLICY_FILE = "qa-admission-policy.json";
export const QA_POLICY_BASELINE_REF_ENV = "RIGHT_RELEASE_QA_POLICY_BASELINE_REF";
export const ADMISSION_MODES = Object.freeze(["warn", "refuse"]);
export const ADMISSION_STAGES = Object.freeze(["installed"]);
export const RUNNER_PLATFORMS = Object.freeze(["mac", "win"]);
export const POLICY_OWNER = "adrian";
export const HOST_RUNNER_APPROVALS_FILE = "qa-runner-approvals.json";
const HOST_APPROVAL_DOMAIN = "rightkit-qa-runner-approval/1\n";

export class QaPolicyError extends Error {
  constructor(message) {
    super(message);
    this.name = "QaPolicyError";
    this.code = "QA_POLICY_INVALID";
  }
}

const isObject = (value) => Boolean(value) && typeof value === "object" && !Array.isArray(value);
const nonEmpty = (value) => typeof value === "string" && value.trim() !== "";

function validateModeEntry(entry, label, problems) {
  if (!ADMISSION_MODES.includes(entry.mode)) problems.push(`${label} mode must be warn or refuse`);
  if (typeof entry.since !== "string" || !DATE.test(entry.since)) problems.push(`${label} since must be YYYY-MM-DD`);
  if (!nonEmpty(entry.set_by)) problems.push(`${label} set_by is required`);
}

function validateRunnerEntry(runner, problems) {
  const label = `approvedRunners entry ${runner.sha256.slice(0, 16)}`;
  if (runner.version !== undefined && !nonEmpty(runner.version)) problems.push(`${label} version must be a non-empty string`);
  if (runner.platform !== undefined && !RUNNER_PLATFORMS.includes(runner.platform)) problems.push(`${label} platform must be ${RUNNER_PLATFORMS.join(" or ")}`);
  if (runner.set_by !== undefined && !nonEmpty(runner.set_by)) problems.push(`${label} set_by must be a non-empty string`);
  if (runner.since !== undefined && (typeof runner.since !== "string" || !DATE.test(runner.since))) problems.push(`${label} since must be YYYY-MM-DD`);
  if (runner.note !== undefined && typeof runner.note !== "string") problems.push(`${label} note must be a string`);
}

export function validateAdmissionPolicy(policy) {
  const problems = [];
  if (!isObject(policy)) return ["policy must be an object"];
  if (policy.schema !== 1) problems.push("policy schema must be 1");
  if (!isObject(policy.apps)) problems.push("policy apps must be an object");
  else {
    for (const [app, entry] of Object.entries(policy.apps)) {
      const label = `policy app ${app}`;
      if (!app.trim()) problems.push("policy app name is empty");
      if (!entry || typeof entry !== "object") { problems.push(`${label} must be an object`); continue; }
      if (entry.stages !== undefined) {
        if (!isObject(entry.stages)) problems.push(`${label} stages must be an object`);
        else {
          if (!Object.keys(entry.stages).length && entry.mode === undefined) problems.push(`${label} needs a mode or a non-empty stages object`);
          for (const [stage, stageEntry] of Object.entries(entry.stages)) {
            if (!ADMISSION_STAGES.includes(stage)) { problems.push(`${label} has unknown stage ${JSON.stringify(stage)} (expected ${ADMISSION_STAGES.join(" or ")})`); continue; }
            if (!isObject(stageEntry)) { problems.push(`${label} stage ${stage} must be an object`); continue; }
            validateModeEntry(stageEntry, `${label} stage ${stage}`, problems);
          }
        }
      }
      if (entry.mode !== undefined || entry.stages === undefined) validateModeEntry(entry, label, problems);
    }
  }
  if (policy.revokedRunners !== undefined && (!Array.isArray(policy.revokedRunners)
    || policy.revokedRunners.some((sha) => typeof sha !== "string" || !HEX64.test(sha)))) {
    problems.push("revokedRunners must be an array of lowercase SHA-256 digests");
  }
  if (!Array.isArray(policy.approvedRunners)) problems.push("policy approvedRunners must be an array");
  else {
    for (const runner of policy.approvedRunners) {
      if (!runner || typeof runner.sha256 !== "string" || !HEX64.test(runner.sha256)) problems.push("approvedRunners entries need a lowercase 64-hex sha256");
      else validateRunnerEntry(runner, problems);
    }
  }
  return problems;
}

function decidingEntry(policy, app, stage) {
  const entry = policy?.apps?.[app];
  return entry?.stages?.[stage] ?? (entry?.mode ? entry : undefined);
}

const runnerKey = (runner) => `${runner?.sha256}|${runner?.platform ?? ""}`;

export function checkPolicyTransition(previous, next) {
  const grouped = new Map();
  const note = (app, stage, body) => {
    const key = `${app}\u0000${body}`;
    if (!grouped.has(key)) grouped.set(key, { app, body, stages: [] });
    grouped.get(key).stages.push(stage);
  };
  for (const app of Object.keys(previous?.apps ?? {})) {
    for (const stage of ADMISSION_STAGES) {
      if (decidingEntry(previous, app, stage)?.mode !== "refuse") continue;
      const after = decidingEntry(next, app, stage);
      if (after?.mode === "refuse") continue;
      if (!after) note(app, stage, `the refuse entry was removed; only ${POLICY_OWNER} may move an app back to warn (set mode warn with set_by "${POLICY_OWNER}")`);
      else if (after.set_by !== POLICY_OWNER) note(app, stage, `refuse -> warn requires set_by "${POLICY_OWNER}", got ${JSON.stringify(after.set_by)}`);
    }
  }
  const problems = [...grouped.values()].map(({ app, body, stages }) => `${app} (${stages.join(", ")}): ${body}`);
  for (const sha of previous?.revokedRunners ?? []) {
    if (!next?.revokedRunners?.includes(sha)) problems.push("revoked runner removed from policy: " + sha);
  }
  const known = new Set((previous?.approvedRunners ?? []).map(runnerKey));
  for (const runner of next?.approvedRunners ?? []) {
    if (known.has(runnerKey(runner)) || runner?.set_by === POLICY_OWNER) continue;
    problems.push(`approvedRunners: runner ${String(runner?.sha256).slice(0, 16)}${runner?.platform ? ` (${runner.platform})` : ""} is new with set_by ${JSON.stringify(runner?.set_by ?? null)}; only ${POLICY_OWNER} may approve a runner (set_by "${POLICY_OWNER}")`);
  }
  return problems;
}

const digestOf = (policy) => createHash("sha256").update(canonicalJson(policy)).digest("hex");
const sha256Of = (bytes) => createHash("sha256").update(bytes).digest("hex");

function parsePolicyText(text, label) {
  let policy;
  try { policy = JSON.parse(text); } catch (error) { throw new QaPolicyError(`QA admission policy is unreadable (${label}): ${error.message}`); }
  const problems = validateAdmissionPolicy(policy);
  if (problems.length) throw new QaPolicyError(`QA admission policy is invalid (${label}): ${problems.join("; ")}`);
  return policy;
}

function gitBaselineText({ dir, ref, runner = spawnSync }) {
  try {
    const result = runner("git", ["-C", dir, "show", `${ref}:./${QA_ADMISSION_POLICY_FILE}`], { encoding: "utf8", windowsHide: true });
    if (result?.status === 0) return { text: String(result.stdout) };
    return { text: null, detail: String(result?.stderr ?? "").trim().split(/\r?\n/)[0] || `git exited ${result?.status ?? "without a status"}` };
  } catch (error) { return { text: null, detail: error.message }; }
}

const realOrResolve = (target) => { try { return realpathSync(target); } catch { return path.resolve(target); } };

/**
 * Where this host keeps the owner's runner approvals: beside the QA receipt key, outside every checkout and package. An approval made
 * here needs no new package, pin, lockfile or commit, so the release that passed QA is the release that publishes.
 */
export function hostRunnerApprovalsPath({ env = process.env, platform = process.platform } = {}) {
  if (platform === "win32") return path.win32.join(realHostPaths({ env, platform }).appData, "RightKit", HOST_RUNNER_APPROVALS_FILE);
  return path.join(realHostPaths({ env, platform }).home, "Library", "Application Support", "RightKit", HOST_RUNNER_APPROVALS_FILE);
}

const hostKey = (env) => () => createCredentialStore({ env }).read("qa-receipt-key");
const keyOf = (key) => (typeof key === "function" ? key() : key);
const hostEntryBody = ({ sha256, version, platform, set_by, since, note }) => ({ sha256, version, platform, set_by, since, ...(note ? { note } : {}) });
const hostEntryMac = (key, entry) => createHmac("sha256", key).update(`${HOST_APPROVAL_DOMAIN}${canonicalJson(hostEntryBody(entry))}`).digest("hex");

/**
 * The runners the owner approved on this host. Every entry is sealed with the host's QA receipt key, so a file copied from another
 * host or edited by hand is refused whole: a bad entry is never skipped. No file means no host approvals.
 */
export function loadHostRunnerApprovals({ file = hostRunnerApprovalsPath(), key = hostKey(process.env) } = {}) {
  if (!existsSync(file)) return [];
  const again = "approve the runner again on this host: right-release qa policy approve-runner --host";
  let doc;
  try { doc = JSON.parse(readFileSync(file, "utf8")); } catch (error) { throw new QaPolicyError(`host runner approvals are unreadable (${file}): ${error.message}; ${again}`); }
  if (doc?.schema !== 1 || !Array.isArray(doc.approvedRunners)) throw new QaPolicyError(`host runner approvals are malformed (${file}): expected { schema: 1, approvedRunners: [] }; ${again}`);
  const secret = keyOf(key);
  const problems = [];
  for (const entry of doc.approvedRunners) {
    if (!entry || typeof entry.sha256 !== "string" || !HEX64.test(entry.sha256)) { problems.push("an entry has no lowercase 64-hex sha256"); continue; }
    const label = `entry ${entry.sha256.slice(0, 16)}`;
    validateRunnerEntry(entry, problems);
    if (entry.set_by !== POLICY_OWNER) problems.push(`${label} set_by must be ${POLICY_OWNER}`);
    if (!RUNNER_PLATFORMS.includes(entry.platform) || !nonEmpty(entry.version) || !nonEmpty(entry.since)) problems.push(`${label} needs platform, version and since`);
    const want = Buffer.from(hostEntryMac(secret, entry), "hex");
    const have = Buffer.from(HEX64.test(entry.mac ?? "") ? entry.mac : "", "hex");
    if (have.length !== want.length || !timingSafeEqual(have, want)) problems.push(`${label} was not written by this host's approve-runner (seal does not verify)`);
  }
  if (problems.length) throw new QaPolicyError(`host runner approvals are invalid (${file}): ${problems.join("; ")}; ${again}`);
  return doc.approvedRunners.map((entry) => ({ ...hostEntryBody(entry), source: "host" }));
}

function approveOnHost(entry, { file = hostRunnerApprovalsPath(), key = hostKey(process.env) } = {}) {
  const secret = keyOf(key);
  const current = loadHostRunnerApprovals({ file, key: secret });
  const present = current.find((item) => item.sha256 === entry.sha256 && item.platform === entry.platform);
  if (present) return present;
  const next = [...current, entry].sort((a, b) => a.sha256.localeCompare(b.sha256) || a.platform.localeCompare(b.platform)).map((item) => ({ ...hostEntryBody(item), mac: hostEntryMac(secret, item) }));
  mkdirSync(path.dirname(file), { recursive: true });
  const temp = `${file}.${process.pid}.tmp`;
  writeFileSync(temp, `${JSON.stringify({ schema: 1, approvedRunners: next }, null, 2)}\n`);
  renameSync(temp, file);
  return { ...entry, source: "host" };
}

/**
 * The shipped policy, plus this host's approvals when it is the running package's own policy (`host` unset and `dir` the package), or
 * when `host` names the file and key. A policy read from another directory (a checkout being edited) is shown as written.
 */
export function loadAdmissionPolicy({ dir = here, baseline, baselineRef, env = process.env, gitRunner, host } = {}) {
  const file = path.join(dir, QA_ADMISSION_POLICY_FILE);
  if (!existsSync(file)) throw new QaPolicyError(`QA admission policy is missing (${QA_ADMISSION_POLICY_FILE}); it ships with @rightkit/release and is never optional`);
  const policy = parsePolicyText(readFileSync(file, "utf8"), QA_ADMISSION_POLICY_FILE);
  let source = "none";
  let baselineText = null;
  if (typeof baseline === "string") { baselineText = baseline; source = "supplied"; }
  else if (baseline !== false) {
    const requested = [baselineRef, env?.[QA_POLICY_BASELINE_REF_ENV]].find(nonEmpty);
    const ref = requested ?? "HEAD";
    const found = gitBaselineText({ dir, ref, runner: gitRunner });
    if (found.text === null && requested) throw new QaPolicyError(`QA admission policy baseline ${ref} cannot be read (${found.detail}); refusing to continue without the comparison that was requested`);
    baselineText = found.text;
    if (baselineText !== null) source = "git";
  }
  if (baselineText !== null) {
    const problems = checkPolicyTransition(parsePolicyText(baselineText, "baseline"), policy);
    if (problems.length) throw new QaPolicyError(`QA admission policy weakens its baseline: ${problems.join("; ")}`);
  }
  const hostSource = host === undefined ? (realOrResolve(dir) === realOrResolve(here) ? {} : false) : host;
  const hostRunners = hostSource === false ? [] : loadHostRunnerApprovals({ file: hostSource.file ?? hostRunnerApprovalsPath({ env }), key: hostSource.key ?? hostKey(env) });
  const shipped = new Set(policy.approvedRunners.map(runnerKey));
  const approvedRunners = [...policy.approvedRunners, ...hostRunners.filter((runner) => !shipped.has(runnerKey(runner)))]
    .filter((runner) => !policy.revokedRunners?.includes(runner.sha256));
  return { policy: { ...policy, approvedRunners }, digest: digestOf(policy), baseline: source, hostApprovals: hostRunners.length };
}

export function admissionModeFor(policy, app, stage) {
  const entry = stage ? decidingEntry(policy, app, stage) : policy?.apps?.[app];
  return entry?.mode === "refuse" ? { mode: "refuse", since: entry.since, set_by: entry.set_by } : { mode: "warn", since: entry?.since ?? null, set_by: entry?.set_by ?? null };
}

export const approvedRunnerDigests = (policy) => (policy?.approvedRunners ?? []).map((runner) => runner.sha256);

export function assertWritablePolicyDir(dir) {
  let resolved = path.resolve(dir);
  try { resolved = realpathSync(resolved); } catch {  }
  const segments = resolved.split(/[\\/]+/).map((segment) => segment.toLowerCase());
  const refuse = (where) => { throw new QaPolicyError(`QA admission policy writes target a RightKit checkout, not ${where}: ${resolved}; pass --repo <rightkit checkout> or --dir <checkout>/packages/release`); };
  if (segments.includes("node_modules")) refuse("an installed package (node_modules)");
  if (segments.includes("trusted-gates") || segments.includes(".rightkit-managed")) refuse("a trusted-gates root");
  return resolved;
}

function writePolicy(file, policy) {
  const sorted = {
    ...policy,
    apps: Object.fromEntries(Object.entries(policy.apps).sort(([a], [b]) => a.localeCompare(b))),
    approvedRunners: [...policy.approvedRunners].sort((a, b) => a.sha256.localeCompare(b.sha256) || (a.platform ?? "").localeCompare(b.platform ?? "")),
  };
  mkdirSync(path.dirname(file), { recursive: true });
  const temp = `${file}.${process.pid}.tmp`;
  writeFileSync(temp, `${JSON.stringify(sorted, null, 2)}\n`);
  renameSync(temp, file);
}

function assertAllowed(current, next) {
  const problems = [...checkPolicyTransition(current, next), ...validateAdmissionPolicy(next)];
  if (problems.length) throw new QaPolicyError(`QA admission policy change refused: ${problems.join("; ")}`);
}

export function setAdmissionMode({ app, mode, setBy, stage, dir = here, now = () => new Date() }) {
  if (!app || !String(app).trim()) throw new QaPolicyError("app is required");
  if (!ADMISSION_MODES.includes(mode)) throw new QaPolicyError("mode must be warn or refuse");
  if (!setBy || !String(setBy).trim()) throw new QaPolicyError("set_by is required");
  if (stage !== undefined && !ADMISSION_STAGES.includes(stage)) throw new QaPolicyError(`stage must be ${ADMISSION_STAGES.join(" or ")}`);
  assertWritablePolicyDir(dir);
  const file = path.join(dir, QA_ADMISSION_POLICY_FILE);
  const current = parsePolicyText(readFileSync(file, "utf8"), QA_ADMISSION_POLICY_FILE);
  const entry = { mode, since: now().toISOString().slice(0, 10), set_by: String(setBy) };
  let written;
  if (stage) {
    const stages = { ...current.apps[app]?.stages, [stage]: entry };
    written = { ...current.apps[app], stages: Object.fromEntries(ADMISSION_STAGES.filter((name) => stages[name]).map((name) => [name, stages[name]])) };
  } else written = entry;
  const next = { ...current, apps: { ...current.apps, [app]: written } };
  assertAllowed(current, next);
  writePolicy(file, next);
  return entry;
}

function readRunnerBytes(file) {
  try { return readFileSync(file); } catch (error) { throw new QaPolicyError(`runner file is unreadable (${file}): ${error.message}`); }
}

export function approveRunner({
  runner, version, platform, expectedSha256, note, dir = here, now = () => new Date(), spawn = spawnSync, versionsFile = path.join(here, "rightkit-versions.json"), host = null,
}) {
  const setBy = POLICY_OWNER;
  if (!HEX64.test(expectedSha256 ?? "")) throw new QaPolicyError("runner approval requires --sha256 from the reviewed binary and local owner authentication");
  if (!RUNNER_PLATFORMS.includes(platform)) throw new QaPolicyError(`platform must be ${RUNNER_PLATFORMS.join(" or ")}`);
  if (!runner || !String(runner).trim()) throw new QaPolicyError("runner is required");
  if (!nonEmpty(version)) throw new QaPolicyError("version is required");
  if (note !== undefined && typeof note !== "string") throw new QaPolicyError("note must be a string");
  let published; let staged;
  try { const feed = JSON.parse(readFileSync(versionsFile, "utf8")); published = feed.registry?.cargo?.["rightkit-qa"]; staged = feed.stagedCargo?.["rightkit-qa"]; }
  catch (error) { throw new QaPolicyError(`the published rightkit-qa version cannot be read (${versionsFile}): ${error.message}`); }
  if (published !== version && staged !== version) throw new QaPolicyError(`rightkit-qa ${version} is not the published version (rightkit-versions.json registry.cargo has ${published ?? "no rightkit-qa"}); only the published runner can be approved`);
  const file = path.resolve(String(runner));
  const sha256 = sha256Of(readRunnerBytes(file));
  if (sha256 !== expectedSha256) throw new QaPolicyError("runner SHA-256 differs from the reviewed binary");
  const policyFile = path.join(dir, QA_ADMISSION_POLICY_FILE);
  const current = parsePolicyText(readFileSync(policyFile, "utf8"), QA_ADMISSION_POLICY_FILE);
  if (current.revokedRunners?.includes(sha256)) throw new QaPolicyError("Cannot approve a revoked runner");
  requireRunnerOwner({ platform, version, sha256 });
  if (sha256Of(readRunnerBytes(file)) !== sha256) throw new QaPolicyError("runner changed during approval");
  const run = spawn(file, ["--version"], { encoding: "utf8", windowsHide: true });
  const output = String(run?.stdout ?? "").trim();
  if (run?.status !== 0 || output !== `rightkit-qa ${version}`) {
    throw new QaPolicyError(`${file} --version reported ${JSON.stringify(output.slice(0, 80))} (exit ${run?.status ?? run?.error?.message ?? "none"}), expected "rightkit-qa ${version}"`);
  }
  if (sha256Of(readRunnerBytes(file)) !== sha256) throw new QaPolicyError(`${file} changed while its version was being checked; nothing was approved`);
  // On the host: the same owner, version and file checks, written beside the QA receipt key instead of into the package.
  if (host) return approveOnHost({ sha256, version, platform, set_by: setBy, since: now().toISOString().slice(0, 10), ...(note ? { note } : {}) }, host === true ? {} : host);
  assertWritablePolicyDir(dir);
  if (digestOf(parsePolicyText(readFileSync(policyFile, "utf8"), QA_ADMISSION_POLICY_FILE)) !== digestOf(current)) {
    throw new QaPolicyError("Policy changed during approval");
  }
  const present = current.approvedRunners.find((item) => item.sha256 === sha256 && (item.platform ?? null) === platform);
  if (present) return present;
  const entry = { sha256, version, platform, set_by: setBy, since: now().toISOString().slice(0, 10), ...(note ? { note } : {}) };
  const next = { ...current, approvedRunners: [...current.approvedRunners, entry] };
  assertAllowed(current, next);
  writePolicy(policyFile, next);
  return entry;
}

export function main(args, {
  stdout = (text) => console.log(text), stderr = (text) => console.error(text), dir: injectedDir, env, now, spawn, versionsFile: injectedVersionsFile, host: injectedHost, program = "release-qa-policy.mjs",
} = {}) {
  const value = (flag) => { const index = args.indexOf(flag); return index >= 0 ? args[index + 1] : undefined; };
  try {
    if (args.includes("--dir") && args.includes("--repo")) throw new QaPolicyError("give --dir or --repo, not both");
    for (const flag of ["--dir", "--repo"]) if (args.includes(flag) && !nonEmpty(value(flag))) throw new QaPolicyError(`${flag} needs a value`);
    const named = args.includes("--dir") ? path.resolve(value("--dir")) : args.includes("--repo") ? path.join(path.resolve(value("--repo")), "packages", "release") : undefined;
    const dir = named ?? injectedDir;
    const onHost = args[0] === "approve-runner" && args.includes("--host");
    if (onHost && named !== undefined) throw new QaPolicyError("--host writes this host's approvals; it takes no --repo or --dir");
    if (!onHost && named === undefined && injectedDir === undefined && (args[0] === "set" || args[0] === "approve-runner")) {
      throw new QaPolicyError(`${args[0]} writes the policy: name the RightKit checkout with --repo <checkout> (or --dir <checkout>/packages/release); it never writes the installed package`);
    }
    const versionsFile = injectedVersionsFile ?? (named ? path.join(named, "rightkit-versions.json") : undefined);
    if (args[0] === "show") { stdout(JSON.stringify(loadAdmissionPolicy({ dir, env }).policy, null, 2)); return 0; }
    if (args[0] === "set") {
      const stage = args.includes("--stage") ? value("--stage") ?? "" : undefined;
      const entry = setAdmissionMode({ app: value("--app"), mode: value("--mode"), setBy: value("--set-by"), stage, dir, now });
      stdout(`qa admission: ${value("--app")}${stage ? ` (${stage} stage)` : ""} -> ${entry.mode} (since ${entry.since}, set_by ${entry.set_by})`);
      return 0;
    }
    if (args[0] === "approve-runner") {
      const entry = approveRunner({ runner: value("--runner"), version: value("--version"), platform: value("--platform"), expectedSha256: value("--sha256"), note: value("--note"), dir, now, spawn, versionsFile, host: onHost ? (injectedHost ?? { file: hostRunnerApprovalsPath({ env }), key: hostKey(env ?? process.env) }) : null });
      stdout(`qa runner approved${onHost ? " on this host" : ""}: ${entry.sha256} rightkit-qa ${entry.version} (${entry.platform ?? "any platform"}, since ${entry.since}, set_by ${entry.set_by})`);
      return 0;
    }
    stderr(`usage: ${program} show [--repo <checkout> | --dir <dir>]\n       ${program} set --repo <checkout> --app <app> --mode warn|refuse --set-by <name> [--stage installed]\n       ${program} approve-runner --repo <checkout> --runner <file> --version <v> --platform mac|win --sha256 <reviewed-digest> [--note <text>]\n       ${program} approve-runner --host --runner <file> --version <v> --platform mac|win --sha256 <reviewed-digest> [--note <text>]\n       (--dir <dir> names the directory holding ${QA_ADMISSION_POLICY_FILE} instead; a write inside node_modules or a trusted-gates root is refused)`);
    return 2;
  } catch (error) {
    stderr(`release-qa-policy: ${error.message}`);
    return 1;
  }
}

if (process.argv[1] && import.meta.url === pathToFileURL(process.argv[1]).href) process.exit(main(process.argv.slice(2)));
