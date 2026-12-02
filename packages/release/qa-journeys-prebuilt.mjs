import { createHash } from "node:crypto";
import fs from "node:fs";
import path from "node:path";
import { readReceipt } from "./gate-stages.mjs";
import { journeyBinariesProblem } from "./step1c.mjs";

export const PREBUILT_SCHEMA = "rightkit.journeys.prebuilt-input/1";
export const BUILD_PLAN_SCHEMA = "rightkit.journeys.build-plan/1";
export const LISTING_FLAG = "--from-cargo-json";
export const ATTESTATION_FLAG = "--prebuilt-attestation";
export const PLAN_FLAG = "--print-build-plan";
export const BROKER_PROGRAM = "rustright";

const sha256 = (data) => createHash("sha256").update(data).digest("hex");
const OWN_FLAGS = [LISTING_FLAG, ATTESTATION_FLAG, PLAN_FLAG];
const flagOf = (word) => { const at = word.indexOf("="); return at > 0 && word.startsWith("--") ? word.slice(0, at) : word; };

const fail = (code, message) => Object.assign(new Error(`${code}: ${message}`), { code });

export function journeysStepRefusal(args) {
  const named = OWN_FLAGS.find((flag) => args.map(String).filter((w) => w.startsWith("-")).map(flagOf).includes(flag));
  return named ? `${named} is the release QA stage's own: a journeys step names no listing, attestation or plan flag (the stage hands the runner the compile stage's verified input)` : null;
}

export function compileEvidence(receipt, { commit }) {
  const compile = receipt?.stages?.compile;
  if (!receipt || receipt.commit !== commit) return { problem: `no gate receipt for commit ${commit}: run the gate to compile before QA` };
  if (compile?.ok !== true) return { problem: "the gate receipt's compile stage did not pass: QA runs only the journey binaries a passing compile stage recorded" };
  const listProblem = journeyBinariesProblem(compile.journeyBinaries);
  if (listProblem) return { problem: listProblem };
  if (typeof compile.direct?.requestId !== "string" || !compile.direct.requestId) return { problem: "the compile stage recorded no request id, so the journey binaries cannot be attested" };
  return { compile };
}

export function parseBuildPlan(result) {
  if (result?.error) throw fail("RK_QA_JOURNEYS_PLAN", `rightkit-qa did not start (${result.error.message})`);
  if (result?.status !== 0) throw fail("RK_QA_JOURNEYS_PLAN", `rightkit-qa exited ${result?.status}: ${String(result?.stderr ?? "").trim().slice(0, 600) || "no message"}; nothing was built`);
  let plan;
  try { plan = JSON.parse(String(result.stdout).trim().split(/\r?\n/).filter(Boolean).pop() ?? ""); } catch { throw fail("RK_QA_JOURNEYS_PLAN", "rightkit-qa printed no build plan"); }
  if (plan?.schema !== BUILD_PLAN_SCHEMA || !Array.isArray(plan.command) || !Array.isArray(plan.artifacts)) throw fail("RK_QA_JOURNEYS_PLAN", `the build plan is not a ${BUILD_PLAN_SCHEMA} document`);
  return plan;
}

export function buildPrebuiltInput({ compile, plan, readFile = (file) => fs.readFileSync(file) }) {
  if (plan.artifacts.length === 0) throw fail("RK_QA_JOURNEYS_EMPTY", "the journeys declare no artifact: an empty journey set is never green");
  const recorded = compile.journeyBinaries;
  const lines = [];
  const outputs = new Map();
  for (const role of plan.artifacts) {
    const matches = recorded.filter((entry) => (role.cargo_target ? entry.target === role.cargo_target : true) && (role.cargo_package ? entry.package === role.cargo_package : true) && (role.cargo_target || role.cargo_package));
    if (matches.length !== 1) throw fail("RK_QA_JOURNEYS_PLACE", `role ${role.role} (cargo_target ${role.cargo_target ?? "none"}, cargo_package ${role.cargo_package ?? "none"}) matches ${matches.length} journey binaries the compile stage recorded; QA launches only those, and the installed package is the app`);
    const [entry] = matches;
    let bytes;
    try { bytes = readFile(entry.path); } catch (error) { throw fail("RK_QA_JOURNEYS_PLACE", `${entry.path} cannot be read (${error.message})`); }
    if (sha256(bytes) !== entry.sha256) throw fail("RK_QA_JOURNEYS_CHANGED", `${entry.path} changed since the compile stage recorded it (${entry.sha256.slice(0, 12)})`);
    outputs.set(entry.path, { path: entry.path, sha256: entry.sha256 });
    const name = entry.package ?? role.cargo_package ?? role.cargo_target;
    lines.push(JSON.stringify({
      reason: "compiler-artifact", package_id: `path+file:///${name}#${name}@0.0.0`, target: { kind: ["bin"], name: entry.target ?? role.cargo_target ?? name },
      profile: { test: false }, features: [], executable: entry.path, fresh: true,
    }));
  }
  lines.push(JSON.stringify({ reason: "build-finished", success: true }));
  const listing = `${lines.join("\n")}\n`;
  const [program, ...rest] = plan.command.map(String);
  const attestation = {
    schema: PREBUILT_SCHEMA,
    request_id: compile.direct.requestId,
    request_sha256: sha256(JSON.stringify(compile.direct)),
    listing_sha256: sha256(Buffer.from(listing)),
    command: program === BROKER_PROGRAM ? rest : [program, ...rest],
    outputs: [...outputs.values()],
  };
  return { listing, attestation };
}

export function prepareJourneyInput({ runnerFile, runCwd, args, env, commonDir, commit, app, dir, spawn, read = readReceipt }) {
  const refused = journeysStepRefusal(args);
  if (refused) throw fail("RK_QA_JOURNEYS_FLAG", refused);
  const { compile, problem } = compileEvidence(read({ commonDir, commit, app }), { commit });
  if (problem) throw fail("RK_QA_JOURNEYS_NO_COMPILE", problem);
  const base = ["journeys", "run", "--root", runCwd, ...args];
  const plan = parseBuildPlan(spawn(runnerFile, [...base, PLAN_FLAG], { cwd: runCwd, env, encoding: "utf8", windowsHide: true, maxBuffer: 1 << 26 }));
  const { listing, attestation } = buildPrebuiltInput({ compile, plan });
  fs.mkdirSync(dir, { recursive: true, mode: 0o700 });
  const stem = path.join(dir, `${commit.slice(0, 12)}-${process.pid}-${Date.now().toString(36)}`);
  const listingFile = `${stem}.jsonl`;
  const attestationFile = `${stem}.attestation.json`;
  fs.writeFileSync(listingFile, listing, { mode: 0o600 });
  fs.writeFileSync(attestationFile, JSON.stringify(attestation), { mode: 0o600 });
  return {
    args: [...base, LISTING_FLAG, listingFile, ATTESTATION_FLAG, attestationFile],
    attestation,
    cleanup: () => { for (const file of [listingFile, attestationFile]) { try { fs.rmSync(file, { force: true }); } catch {  } } },
  };
}
