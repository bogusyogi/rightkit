// Repeated work: what the gate and recipe-build must not do twice. Every test here runs the real function with temp
// directories and an injected sender or spawner; none reads another module's source text.
import assert from "node:assert/strict";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import test from "node:test";
import { fileScanCache, scanCacheKey } from "./deterministic-scans.mjs";
import { planCalls } from "./gate/calls.mjs";
import { CALL_KEY_ENV, callKey, fileStore, runCalls } from "./gate/run-calls.mjs";
import { runRecipeBuild, stagedSidecarTargetMatches } from "./recipe-build.mjs";

const WIN = "x86_64-pc-windows-msvc";
const MAC = "aarch64-apple-darwin";
const tmp = (t, label) => {
  const dir = fs.mkdtempSync(path.join(os.tmpdir(), `rk-repeated-${label}-`));
  t.after(() => fs.rmSync(dir, { recursive: true, force: true }));
  return dir;
};

// A cargo JSON stream the way the broker returns it: one artifact line per crate target, then build-finished.
const line = (value) => JSON.stringify(value);
const packageId = (name) => `path+file:///D:/ws/crates/${name}#0.1.0`;
const artifact = (name, triple) => line({ reason: "compiler-artifact", package_id: packageId(name), target: { kind: ["lib"], name }, filenames: [`D:\\t\\${triple}\\release\\deps\\lib${name}.rmeta`], fresh: false });
const failure = (name) => line({ reason: "compiler-message", package_id: packageId(name), target: { kind: ["lib"], name }, message: { level: "error", rendered: "error: mismatched types\n" } });
const finished = (success) => line({ reason: "build-finished", success });

function broker({ red = [] } = {}) {
  const sent = [];
  const send = (call) => {
    sent.push(call);
    const lines = [];
    let failed = false;
    for (const c of call.crates) {
      if (red.includes(c.name)) { lines.push(failure(c.name)); failed = true; continue; }
      for (const target of c.targets) lines.push(artifact(c.name, target));
    }
    lines.push(finished(!failed));
    return { status: failed ? 101 : 0, stdout: lines.join("\n"), stderr: failed ? "error: could not compile\n" : "", requestId: `job-${sent.length}`, receipt: `/r/job-${sent.length}.json`, receiptSha256: "0".repeat(64) };
  };
  return { send, sent };
}

const crate = (name) => ({ name, hasLib: true, declaresFeatures: false });
const plan = (...names) => planCalls({ crates: names.map(crate), host: "win32", hostTriple: WIN });
const IDENTITY = { toolchain: "1.99.1", host: "win32", protocol: "rustright.build-control.client.v2" };
const CONTENT = "c".repeat(64);
const contentOf = () => CONTENT;
const run = (options) => runCalls({ forwarded: () => [], signedBroker: (job, identity) => identity.broker, identity: IDENTITY, hostTriple: WIN, contentOf, ...options });

test("callKey is stable for the same call and moves only with what the call reads or runs", () => {
  const [call] = plan("a");
  const base = callKey(call, IDENTITY, { TZ: "UTC" }, CONTENT);
  assert.match(base, /^[0-9a-f]{64}$/);
  assert.equal(callKey(call, IDENTITY, { TZ: "UTC" }, CONTENT), base, "same inputs, same key");
  assert.equal(callKey(call, IDENTITY, { TZ: "UTC", TERM: "dumb", NO_COLOR: "1", PATH: "/elsewhere" }, CONTENT), base, "display and inherited noise is not in the key");
  assert.equal(callKey(call, { ...IDENTITY, commit: "b".repeat(40), gate: "anything" }, { TZ: "UTC" }, CONTENT), base, "neither the commit nor the gate folder is in the key");
  assert.notEqual(callKey(call, IDENTITY, { TZ: "UTC" }, "d".repeat(64)), base, "what the call reads is in the key");
  assert.notEqual(callKey(call, { ...IDENTITY, toolchain: "1.99.2" }, { TZ: "UTC" }, CONTENT), base, "the toolchain is in the key");
  for (const name of CALL_KEY_ENV) assert.notEqual(callKey(call, IDENTITY, { TZ: "UTC", [name]: "changed" }, CONTENT), base, `${name} is in the key`);
  assert.throws(() => callKey(call, IDENTITY, {}, undefined), /content is missing/);
});

test("callKey carries no broker digest: another broker build does not change it", () => {
  const [call] = plan("a");
  assert.equal(callKey(call, { ...IDENTITY, broker: "rustright-aaaaaaaa" }, {}, CONTENT), callKey(call, { ...IDENTITY, broker: "rustright-bbbbbbbb" }, {}, CONTENT));
  assert.equal(callKey(call, IDENTITY, {}, CONTENT), callKey(call, { ...IDENTITY, broker: "rustright-aaaaaaaa" }, {}, CONTENT), "a key can be made without a broker identity at all");
});

test("the same call run twice reaches the broker once: the second run is answered from the call store", (t) => {
  const calls = plan("a", "b", "c");
  const store = fileStore(tmp(t, "calls"));
  const b = broker();
  const first = run({ calls, send: b.send, store });
  assert.equal(first.counts.ran, calls.length);
  assert.equal(b.sent.length, calls.length);
  const second = run({ calls, send: b.send, store });
  assert.equal(second.counts.ran, 0);
  assert.equal(second.counts.skipped, calls.length);
  assert.equal(b.sent.length, calls.length, "the repeat sent nothing");
  assert.ok(second.outcomes.every((o) => o.state === "skipped" && o.results.every((r) => r.result === "passed")));
});

test("other content sends every call again", (t) => {
  const calls = plan("a");
  const store = fileStore(tmp(t, "content"));
  const b = broker();
  run({ calls, send: b.send, store });
  run({ calls, send: b.send, store, contentOf: () => "d".repeat(64) });
  assert.equal(b.sent.length, 2 * calls.length);
});

test("a red crate is judged from the one job that ran: no second job is sent and a failure is not remembered", (t) => {
  const calls = plan("a", "b", "c").filter((c) => c.id === "lint:default:win32");
  assert.equal(calls.length, 1);
  const store = fileStore(tmp(t, "red"));
  const b = broker({ red: ["a"] });
  const first = run({ calls, send: b.send, store });
  assert.equal(b.sent.length, 1, "one job, no rerun of the crates that passed");
  assert.ok(!first.counts.greenReruns, "no green rerun");
  assert.equal(first.outcomes[0].results.find((r) => r.crate === "a").result, "failed");
  run({ calls, send: b.send, store });
  assert.equal(b.sent.length, 2, "the red call ran again: a failure is never answered from the store");
});

test("a scan cache key is stable and moves with the tool version, command, digest and environment", () => {
  const input = { id: "clippy:rust:a", command: "cargo clippy -p a", toolVersion: "1.2.3 + broker-protocol:rustright.build-control.client.v2", env: { A: "1", B: "2" }, inheritedEnv: "e".repeat(64), digest: "f".repeat(64) };
  const key = scanCacheKey(input);
  assert.match(key, /^[0-9a-f]{64}$/);
  assert.equal(scanCacheKey({ ...input, env: { B: "2", A: "1" } }), key, "environment order is not in the key");
  assert.notEqual(scanCacheKey({ ...input, toolVersion: "1.2.4 + broker-protocol:rustright.build-control.client.v2" }), key);
  assert.notEqual(scanCacheKey({ ...input, toolVersion: "1.2.3 + broker-protocol:rustright.build-control.client.v3" }), key, "the broker protocol is part of the tool version");
  assert.notEqual(scanCacheKey({ ...input, command: "cargo clippy -p b" }), key);
  assert.notEqual(scanCacheKey({ ...input, digest: "0".repeat(64) }), key);
  assert.notEqual(scanCacheKey({ ...input, env: { A: "1" } }), key);
});

test("the scan cache answers the second read from disk and refuses a damaged entry", (t) => {
  const dir = tmp(t, "scan-cache");
  const cache = fileScanCache(dir);
  const key = scanCacheKey({ id: "x", command: "x", toolVersion: "1", env: {}, inheritedEnv: "e".repeat(64), digest: "a".repeat(64) });
  assert.equal(cache.read(key), null, "first call: nothing stored");
  cache.write(key, { id: "x", status: "pass" });
  const hit = cache.read(key);
  assert.equal(hit?.key, key);
  assert.deepEqual(hit?.row, { id: "x", status: "pass" });
  assert.deepEqual(fileScanCache(dir).read(key)?.row, { id: "x", status: "pass" }, "a new cache over the same directory hits too");
  const file = path.join(dir, `${key}.json`);
  fs.writeFileSync(file, fs.readFileSync(file, "utf8").replace('"pass"', '"fail"'));
  assert.equal(cache.read(key), null, "an edited entry fails its checksum");
  assert.equal(cache.readOutcome(key).issue, "cache entry checksum failed");
});

const recipe = (steps) => ({ version: 1, steps });
const webBuild = { phase: "prepare", cmd: "right-release", args: ["web-build", "--config", "right-release.config.mjs"] };
const sidecar = (...target) => ({ phase: "prepare", cmd: "right-release", args: ["stage-sidecar", "--config", "right-release.config.mjs", ...target] });
const buildStep = { phase: "build", cmd: "right-release", args: ["tauri", "build"] };

function recipeRun(t, steps, env, extra = {}) {
  const appRoot = tmp(t, "recipe");
  let spawns = 0;
  const spawnSync = () => { spawns += 1; return { status: 0 }; };
  const out = runRecipeBuild(recipe(steps), { appRoot, env: env(appRoot), spawnSync, log: () => {}, hostTriple: () => WIN, ...extra });
  return { out, spawns, skipped: out.steps.map((s) => s.skipped ?? null) };
}

test("recipe-build prepare skips web-build and stage-sidecar the gate already staged for this app root and target", (t) => {
  const { spawns, skipped } = recipeRun(t, [webBuild, sidecar("--target", WIN), buildStep], (root) => ({ RK_GATE_WEB_BUILT: root, RK_GATE_SIDECARS_STAGED: root, RK_GATE_SIDECARS_TARGET: WIN }));
  assert.equal(spawns, 1);
  assert.deepEqual(skipped, ["gate-staged", "gate-staged", null]);
});

test("recipe-build still runs web-build when the gate has not staged it, or staged another root", (t) => {
  assert.equal(recipeRun(t, [webBuild, buildStep], () => ({})).spawns, 2);
  const other = tmp(t, "other-root");
  assert.equal(recipeRun(t, [webBuild, buildStep], () => ({ RK_GATE_WEB_BUILT: other })).spawns, 2);
});

test("recipe-build runs stage-sidecar when its --target is not the target the gate staged", (t) => {
  const env = (root) => ({ RK_GATE_SIDECARS_STAGED: root, RK_GATE_SIDECARS_TARGET: WIN });
  assert.deepEqual(recipeRun(t, [sidecar("--target", MAC), buildStep], env).skipped, [null, null], "another triple runs");
  assert.deepEqual(recipeRun(t, [sidecar("--target", "package"), buildStep], env).skipped, [null, null], "the recipe decides package, so it runs");
  assert.deepEqual(recipeRun(t, [sidecar("--target", WIN), buildStep], (root) => ({ RK_GATE_SIDECARS_STAGED: root })).skipped, [null, null], "no recorded target: stage again");
  assert.deepEqual(recipeRun(t, [sidecar("--target", WIN), buildStep], () => ({ RK_GATE_SIDECARS_TARGET: WIN })).skipped, [null, null], "no staged root: stage again");
  assert.deepEqual(recipeRun(t, [sidecar("--target", WIN), buildStep], env, { hostTriple: () => MAC }).skipped, ["gate-staged", null], "an explicit triple needs no host");
});

test("stage-sidecar --target host and no --target mean this host's triple", () => {
  const env = { RK_GATE_SIDECARS_TARGET: WIN };
  const host = (triple) => () => triple;
  assert.equal(stagedSidecarTargetMatches(["stage-sidecar", "--target", "host"], env, host(WIN)), true);
  assert.equal(stagedSidecarTargetMatches(["stage-sidecar", "--target", "host"], env, host(MAC)), false);
  assert.equal(stagedSidecarTargetMatches(["stage-sidecar"], env, host(WIN)), true);
  assert.equal(stagedSidecarTargetMatches(["stage-sidecar"], env, host(MAC)), false);
  assert.equal(stagedSidecarTargetMatches(["stage-sidecar", "--target"], env, host(WIN)), false, "a dangling --target is not a match");
  assert.equal(stagedSidecarTargetMatches(["stage-sidecar", "--target", "host"], {}, host(WIN)), false, "no staged target");
  assert.equal(stagedSidecarTargetMatches(["stage-sidecar", "--target", "host"], env, () => { throw new Error("no triple for this host"); }), false);
});
