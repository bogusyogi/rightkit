// The compile stage for a set of crates, built together (design sections 6 to 11 and 17). Glue only: it reads the crates from the
// snapshot, plans the calls (calls.mjs), runs them through the broker seam (run-calls.mjs), runs the test programs (tests.mjs) and
// returns one result per crate. The caller holds the snapshot lock and has already written the Class A verdict.
import crypto from "node:crypto";
import fs from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";
import { spawnSync as nodeSpawnSync } from "node:child_process";
import { DOC_DENY, osOfTriple, planCalls, planNotes } from "./calls.mjs";
import { fileStore, resultsByCrate, runCallsAsync } from "./run-calls.mjs";
import { contentIndex, dirSource, gitSource } from "./call-content.mjs";
import { runSeamCargoCallAsync } from "./send-async.mjs";
import { runTests } from "./tests.mjs";
import { CROSS_TARGETS, hostTarget } from "../cross-targets.mjs";
import { resolveBrokerClient } from "../broker-client.mjs";
import { runtimeManifestPathOf } from "../seam-broker.mjs";
import { codeClosure } from "../code-closure.mjs";

export const UNIT_RESULT_SCHEMA = "rightkit.unit-result/1";
const HERE = path.dirname(fileURLToPath(import.meta.url));

/** What the call planner needs to know about one crate, read from its manifest in the snapshot and from ci/gate.config.json. */
export function crateInfo(snapshot, name, rustConfig = {}, { readFile = (f) => fs.readFileSync(f, "utf8"), exists = fs.existsSync } = {}) {
  const dir = path.join(snapshot, "crates", name);
  const manifest = readFile(path.join(dir, "Cargo.toml"));
  const features = /^\[features\]\s*$([\s\S]*?)(?=^\[|(?![\s\S]))/m.exec(manifest)?.[1] ?? "";
  const declaresFeatures = features.split(/\r?\n/).some((l) => /^\s*[A-Za-z0-9_-]+\s*=/.test(l) && !/^\s*default\s*=/.test(l));
  const cfg = rustConfig[name];
  return { name, dir, hasLib: exists(path.join(dir, "src", "lib.rs")) || /^\[lib\]/m.test(manifest), declaresFeatures, platforms: cfg?.platforms, config: cfg, quiet: cfg?.quietTests === true, serialToo: cfg?.alsoSerial === true, // Named only by a written reason, as on the per-crate rows: `true` or an empty string names nothing.
    allowIgnored: typeof cfg?.allowIgnored === "string" && cfg.allowIgnored.trim() !== "" };
}

/**
 * Every file of this package the build-together path loads: the files of `dir` (tests excluded) and every file they import by a
 * relative path, followed to the end. A change to any of them (the broker seam, the test environment) must void remembered passes.
 * An import that cannot be read throws: a pass is never remembered under a hash that skipped a file.
 */
export function gateCodeFiles(dir = HERE, { readFile = (f) => fs.readFileSync(f, "utf8"), list = (d) => fs.readdirSync(d) } = {}) {
  return codeClosure(list(dir).filter((n) => n.endsWith(".mjs") && !n.endsWith(".test.mjs")).map((n) => path.join(dir, n)), dir, { readFile });
}

/**
 * The identity a passed call is remembered under: the toolchain the snapshot pins, the host and the installed broker (run-calls.mjs callKey adds what the call reads
 * and a hand-bumped schema). `commit` and `gate` (a hash of this code) are still reported but no longer in the key; the fallback test scope is the only reader.
 * The broker is named by its exact build (`brokerDigest` of the runtime manifest beside the client), never by a version label, which two builds
 * can share. `brokerKnown` is false when that digest cannot be read; then nothing is remembered and nothing remembered is reused.
 */
export function gateIdentity({ commit, snapshot, platform, client, readFile = (f) => fs.readFileSync(f, "utf8"), realpath = fs.realpathSync.native }) {
  let toolchain = "unpinned";
  for (const file of ["rust-toolchain.toml", "rust-toolchain"]) { try { toolchain = crypto.createHash("sha256").update(readFile(path.join(snapshot, file))).digest("hex").slice(0, 16); break; } catch { /* next */ } }
  let broker = "none";
  if (client) { try { const m = JSON.parse(readFile(runtimeManifestPathOf(client, { platform, read: readFile, realpath }))); broker = typeof m.brokerDigest === "string" && /^[0-9a-f]{64}$/.test(m.brokerDigest) ? m.brokerDigest : "unknown"; } catch { broker = "unknown"; } }
  const code = crypto.createHash("sha256");
  for (const f of gateCodeFiles(HERE)) code.update(f.name).update("\0").update(f.text).update("\0");
  return { commit, toolchain, host: platform, broker, brokerKnown: /^[0-9a-f]{64}$/.test(broker), gate: code.digest("hex").slice(0, 16) };
}

/**
 * The build of the broker that is RUNNING and that this run's jobs will reach, asked once through the client's read-only health command
 * (`<client> doctor --json --no-scan`: a STATUS probe) with the same environment the jobs are sent with, so it is the broker those jobs meet.
 * The answering broker's handshake digest, or null when the client cannot be run, prints no JSON, or no broker answered. The command's exit
 * code is not read (it is non-zero for unrelated health findings), and what the manifest on disk expects is not read as "running".
 */
export function runningBrokerDigest({ client, env, spawnSync = nodeSpawnSync }) {
  if (!client) return null;
  let r; try { r = spawnSync(client, ["doctor", "--json", "--no-scan"], { encoding: "utf8", timeout: 60_000, windowsHide: true, env }); } catch { return null; }
  if (!r || r.error) return null;
  let doctor; try { doctor = JSON.parse(String(r.stdout)); } catch { return null; }
  const a = doctor?.answeringBroker; const d = a?.handshakeRuntime?.brokerDigest;
  return a?.answered === true && typeof d === "string" && /^[0-9a-f]{64}$/.test(d) ? d : null;
}

/**
 * The environment one call is sent with. A docs call denies rustdoc warnings, as CI does: the broker adds nothing itself and admits exactly this
 * value on doc calls. Every other call is sent without RUSTDOCFLAGS, whatever the launching session had set.
 */
export function callEnv(env, call) {
  const out = { ...env }; delete out.RUSTDOCFLAGS;
  if (call.stage === "docs") out.RUSTDOCFLAGS = DOC_DENY;
  return out;
}

/** The target linted on this host: its native target triple only (no cross-target fan-out, Amendment 1.2). */
export function targetsFor(platform = process.platform, arch = process.arch) {
  const hostTriple = hostTarget(platform, arch);
  return { hostTriple, otherTriples: [] };
}

const STAGES = ["lint", "test-build", "docs"];

/**
 * The calls that must have ended, tests included, before `call` is sent (run-calls.mjs runCallsAsync `waitsFor`): for a test build, the earlier test
 * builds that name one of the same crates, because a later build of a crate replaces the binaries its earlier build's tests start from the shared
 * target directory. No other call waits for anything: lint and docs calls and test builds of other crates go to the broker at once.
 */
export function testBuildWaits(call, index, calls) {
  if (call.stage !== "test-build") return [];
  return calls.flatMap((c, j) => (j < index && c.stage === "test-build" && c.crates.some((x) => call.crates.some((y) => y.name === x.name)) ? [j] : []));
}

/**
 * Compiles `crates` (names) of the snapshot together and runs their tests.
 * `send`: optional replacement for the broker call (tests); it may return a Promise. `onUnsettled`: called for a broker job that ended without a settled outcome (the caller keeps the snapshot lock).
 * Every call that is not remembered is handed to the broker at once; a test build's programs run when that build's own result is in.
 * What a remembered pass is tied to is the content the call reads (call-content.mjs), read from the commit's git objects when `gitDir` (the repository's
 * git directory) is given, else from the snapshot, which holds exactly that commit's files. `metadata`: the parsed `cargo metadata --no-deps` of the
 * workspace, when the caller has it (its path dependencies join those read from the manifests). `signal`: an AbortSignal that stops the run: calls
 * not yet sent are not sent, calls with the broker have their client stopped (reported unsettled).
 * Returns { code, byCrate: { name: { result, stages: { lint, "test-build", docs, tests } } }, counts, notes, calls }.
 */
export async function compileTogether({ snapshot, commit, crates, rustConfig = {}, platform = process.platform, arch = process.arch, client = "rustright", env = process.env, verdictFile, storeDir, out = () => {}, onUnsettled = () => {}, send = null, runTestsWith = runTests, identityOf = gateIdentity, askBroker = runningBrokerDigest, gitDir = null, metadata = null, contentSource = null, indexOf = contentIndex, signal = null }) {
  // The client as it is spawned (broker-client.mjs): a win32 `.cmd` shim resolves to its target `.exe` here, once, so the identity's manifest,
  // the running-broker probe and every seam call name the `.exe`; an unresolvable shim refuses before anything is looked up or sent.
  if (client) client = resolveBrokerClient(client, { platform }).file;
  // ci/asset-gated.json of the commit: a listed crate runs its tests with RIGHTKIT_REQUIRE_ASSETS=0, every other with 1, as on the per-crate rows.
  let gated = {};
  try { gated = JSON.parse(fs.readFileSync(path.join(snapshot, "ci", "asset-gated.json"), "utf8")).crates ?? {}; } catch { gated = {}; }
  const infos = crates.map((name) => ({ ...crateInfo(snapshot, name, rustConfig), assetGated: Object.hasOwn(gated, name) }));
  const { hostTriple, otherTriples } = targetsFor(platform, arch);
  const calls = planCalls({ crates: infos, host: platform, hostTriple, otherTriples });
  const notes = planNotes({ crates: infos, host: platform });
  const identity = identityOf({ commit, snapshot, platform, client });
  // Without the broker's exact build there is nothing sound to remember a pass under, and no remembered pass can be shown to be this broker's.
  const seamEnv = { ...env, RUSTRIGHT_GATE_COMMIT: commit, RUSTRIGHT_CLASS_A: verdictFile };
  // Once per run, before anything is looked up: the broker that is running must be the installed build the key names. The key's digest is read
  // from disk; a broker replaced or started from elsewhere answers with another one. Unknown or different: no store for this run.
  let storeOff = !storeDir ? "no store was asked for" : !identity.brokerKnown ? "the installed broker's build (brokerDigest of its runtime manifest) cannot be read" : null;
  if (!storeOff) { const live = askBroker({ client, env: seamEnv }); if (live !== identity.broker) storeOff = live ? `the running broker is ${live}, the installed runtime is ${identity.broker}` : "the running broker did not state its build"; }
  // What each call reads, taken from the commit (not the working tree), once: the key of a remembered call carries it instead of the commit.
  let contentOf = null;
  if (!storeOff) {
    try { contentOf = (await indexOf({ source: contentSource ?? (gitDir ? gitSource({ gitDir, commit }) : dirSource({ root: snapshot })), calls, metadata })).contentOf; }
    catch (error) { storeOff = `what the calls read cannot be taken from the commit (${error.message})`; }
  }
  let store = storeOff ? null : fileStore(storeDir);
  if (storeDir && storeOff) out(`nothing is remembered or reused in this run: ${storeOff}`);
  // What a remembered test pass belongs to: this commit on this toolchain, host, broker and gate code, the same identity a remembered call has.
  const testScope = crypto.createHash("sha256").update(JSON.stringify(["commit", "toolchain", "host", "broker", "gate"].map((k) => identity[k]))).digest("hex");
  // Stops the run: a call not yet sent is not sent, a call with the broker has its client stopped.
  const controller = new AbortController();
  if (signal) { if (signal.aborted) controller.abort(); else signal.addEventListener("abort", () => controller.abort(), { once: true }); }
  const sendCall = send ?? (async (call) => {
    const { result, ledger } = await runSeamCargoCallAsync(call.args, { cwd: path.join(snapshot, call.cwd ?? "."), env: callEnv(seamEnv, call), client, signal: controller.signal });
    if (ledger?.settled === false) onUnsettled(call, ledger);
    return result;
  });
  const sendOne = (call) => (controller.signal.aborted && send ? { status: 125, stdout: "", stderr: "", refusal: { code: "CANCELLED", message: "the run was stopped before this call was sent" } } : sendCall(call));
  out(`together compile: ${infos.length} crate(s), ${calls.length} call(s) planned (${calls.filter((c) => c.crates.length > 1).length} name more than one crate; the largest names ${Math.max(0, ...calls.map((c) => c.crates.length))})`);
  const started = Date.now();
  const tests = {}; const testCounts = { programs: 0, ran: 0, cached: 0, unreaped: 0 };
  // Test programs: from the receipt of a test-build call's evidence job, for the crates that passed that call. They run as soon as that call's
  // result is in (not after the other calls), one test run at a time. A test that starts its crate's own binary (CARGO_BIN_EXE_<name>) reads it
  // from the shared target directory, where a later test build of the same crate with other features replaces it (Dell, 2026-11-11:
  // rightkit-agent-tools' default-build test ran against the binary of the later `demo` build and failed). So a test-build call is not sent while an
  // earlier test-build call that names one of its crates is still running or its tests are (`waitsFor` below); everything else goes at once.
  // A remembered test pass belongs to the same content as the call that built the programs (callScope), not to a commit.
  const callScope = (call) => (contentOf ? crypto.createHash("sha256").update(JSON.stringify(["content", identity.toolchain, identity.host, identity.broker, contentOf(call)])).digest("hex") : testScope);
  // A remembered test build keeps the programs its receipt listed (the receipt itself may be gone by the time a later commit reuses the build).
  const executablesOfJob = new Map();
  const runTestsOf = async (o) => {
    const green = o.results.filter((r) => r.result === "passed").map((r) => infos.find((i) => i.name === r.crate));
    if (!green.length) return;
    let executables = null;
    try { executables = JSON.parse(fs.readFileSync(o.evidence.receipt, "utf8")).testExecutables ?? null; } catch { executables = null; }
    if (executables === null && Array.isArray(executablesOfJob.get(o.evidence?.requestId))) executables = executablesOfJob.get(o.evidence.requestId);
    const ran = await runTestsWith({ executables, crates: green, env, store, scope: callScope(o.call) });
    for (const [name, r] of Object.entries(ran.byCrate)) {
      const cur = tests[name];
      if (!cur || (cur.result === "passed" && r.result !== "passed")) tests[name] = { ...r, round: o.call.round };
      else if (cur.result === "passed") tests[name] = { ...cur, programs: cur.programs + r.programs, passed: cur.passed + r.passed, ignored: cur.ignored + r.ignored };
    }
    for (const k of Object.keys(testCounts)) testCounts[k] += ran.counts[k] ?? 0;
    // A test program that could not be proven stopped may still write in the snapshot: the caller keeps the snapshot lock, as for an unsettled broker job.
    if (ran.counts.unreaped) onUnsettled(o.call, { settled: false, reason: `${ran.counts.unreaped} test program(s) timed out and are not proven stopped` });
  };
  let stopped = null;
  // The store the calls see: it follows `store`, which goes to null when the broker changes under the run.
  const callStore = store ? {
    get: (key) => { const rec = store?.get(key) ?? null; if (rec && Array.isArray(rec.testExecutables) && rec.job?.requestId) executablesOfJob.set(rec.job.requestId, rec.testExecutables); return rec; },
    put: (key, rec) => {
      let full = rec;
      if (rec?.call?.args?.[0] === "test") { try { full = { ...rec, testExecutables: JSON.parse(fs.readFileSync(rec.job.receipt, "utf8")).testExecutables ?? null }; } catch { full = rec; } }
      store?.put(key, full);
    },
  } : null;
  // One test run at a time, in the order the results arrive.
  let testRuns = Promise.resolve();
  const queueTests = (o) => { const run = testRuns.then(() => runTestsOf(o)); testRuns = run.catch(() => {}); return run; };
  const onCall = async (o) => {
    if (o.notRemembered) out(`not remembered ${o.call.id}: ${o.notRemembered}`);
    const red = o.results.filter((r) => r.result !== "passed");
    out(`${o.state === "skipped" ? "skipped" : red.length ? "red    " : "passed "} ${o.call.id} (${o.call.crates.length} crate(s)${o.jobs.length > 1 ? ", green rerun sent" : ""})${red.length ? `: ${red.slice(0, 8).map((r) => `${r.crate} ${r.result}`).join(", ")}${red.length > 8 ? `, +${red.length - 8} more` : ""}` : ""}`);
    // A job of this run was signed by another broker build than the key names: the broker changed under the run. Nothing more is remembered or reused.
    if (store && o.brokerChanged) { store = null; out("the broker's build changed during this run: nothing further is remembered or reused"); }
    if (o.call.stage === "test-build") await queueTests(o);
    // A test program not proven stopped may still be reading or writing the shared build folder: no further Cargo call is sent into it, and every
    // call not yet answered is stopped.
    if (testCounts.unreaped && !stopped) { stopped = `stopped after ${o.call.id}: ${testCounts.unreaped} test program(s) timed out and are not proven stopped; calls not yet answered were stopped`; out(stopped); controller.abort(); }
  };
  const ranCalls = await runCallsAsync({ calls, send: sendOne, store: callStore, identity, hostTriple, env: (c) => callEnv(seamEnv, c), contentOf, waitsFor: testBuildWaits, onCall });
  const { outcomes, counts } = ranCalls;
  const perStage = resultsByCrate(outcomes);

  const byCrate = {};
  for (const info of infos) {
    const stages = {};
    for (const s of STAGES) if (perStage[info.name]?.[s]) stages[s] = perStage[info.name][s];
    if (stages["test-build"]) stages.tests = stages["test-build"].result === "passed" ? (tests[info.name] ?? { result: "unknown", detail: "its tests were not run" }) : { result: "not-built", detail: "the test build did not pass" };
    const words = Object.values(stages).map((s) => s.result);
    const planned = words.length > 0;
    // A stopped run did not send every call: a crate with nothing red is unknown, never passed.
    if (stopped && planned && !words.includes("failed")) { byCrate[info.name] = { result: "unknown", detail: stopped, stages }; continue; }
    byCrate[info.name] = { result: !planned ? (notes.notOnThisHost.includes(info.name) ? "not-on-this-host" : "unknown") : words.every((w) => w === "passed") ? "passed" : words.includes("failed") ? "failed" : words.includes("not-built") ? "not-built" : "unknown", stages };
  }
  const allCounts = { ...counts, tests: testCounts, seconds: Math.round((Date.now() - started) / 1000) };
  out(`together compile: calls ${counts.ran} ran, ${counts.skipped} skipped, ${counts.jobs} broker job(s), ${counts.greenReruns} green rerun(s); test programs ${testCounts.ran} ran, ${testCounts.cached} cached; ${allCounts.seconds} s`);
  const owed = Object.entries(byCrate).filter(([, v]) => v.result !== "not-on-this-host");
  const code = owed.length > 0 && owed.every(([, v]) => v.result === "passed") ? 0 : 1;
  return { code, byCrate, counts: allCounts, notes, calls: outcomes.map((o) => ({ id: o.call.id, stage: o.call.stage, cwd: o.call.cwd ?? ".", args: o.call.args, state: o.state, jobs: o.jobs, evidence: o.evidence, crates: o.results })) };
}

/** The result file of one unit: what a publisher or CI admission reads. A unit that passed has one even when another unit of the run failed. */
export function unitResult({ selector, commit, tree, platform, crate, run }) {
  const mine = run.byCrate[crate];
  return {
    schema: UNIT_RESULT_SCHEMA, unit: selector, commit, tree, host: platform, stage: "compile",
    result: mine?.result ?? "unknown",
    stages: mine?.stages ?? {},
    calls: run.calls.filter((c) => c.crates.some((r) => r.crate === crate)).map((c) => ({ id: c.id, stage: c.stage, cwd: c.cwd, args: c.args, state: c.state, result: c.crates.find((r) => r.crate === crate).result, evidence: c.evidence })),
  };
}
