// AA04 (Pulse Tier 1 t8): the sidecar staging ran only after every warm-up build had landed, then copied and checked all of them,
// 3.4 s between the broker's last build and the package's first request. It now runs beside the builds and stages each as it lands.
import test from "node:test";
import assert from "node:assert/strict";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import * as sidecar from "./stage-sidecar.mjs";

const entries = [{ index: 0, kind: "cargo-bin", bin: "a" }, { index: 1, kind: "cargo-bin", bin: "b" }, { index: 2, kind: "cargo-bin", bin: "c" }];

test("AA04: each sidecar is staged as its build lands, not after the last one", async () => {
  assert.equal(typeof sidecar.stageAsLanded, "function", "stage-sidecar stages as builds land");
  const landedAt = new Map([[1, 1], [0, 3], [2, 5]]); // poll round at which each result appears
  let round = 0; const order = []; let built = 0;
  await sidecar.stageAsLanded({
    pending: entries, over: () => round >= 6, pollMs: 0, sleep: async () => { round += 1; },
    landedOf: (list) => new Map(list.filter((e) => landedAt.get(e.index) <= round).map((e) => [e.index, { status: 0 }])),
    buildRest: async () => { built += 1; return new Map(); },
    stage: async (entry, result) => { order.push([entry.index, round, Boolean(result)]); },
  });
  assert.deepEqual(order, [[1, 1, true], [0, 3, true], [2, 5, true]], "staged in landing order, each in the round it landed");
  assert.equal(built, 0, "nothing the warm-up landed is sent again (AA18)");
});

test("AA04: what the warm-up did not land is built by the staging once the warm-up is over", async () => {
  let round = 0; const order = []; const sent = [];
  await sidecar.stageAsLanded({
    pending: entries, over: () => round >= 2, pollMs: 0, sleep: async () => { round += 1; },
    landedOf: (list) => new Map(list.filter((e) => e.index === 0).map((e) => [e.index, { status: 0 }])),
    buildRest: async (list) => { sent.push(...list.map((e) => e.index)); return new Map(list.map((e) => [e.index, { status: 0, own: true }])); },
    stage: async (entry, result) => { order.push([entry.index, result?.own === true]); },
  });
  assert.deepEqual(sent, [1, 2]);
  assert.deepEqual(order, [[0, false], [1, true], [2, true]]);
});

test("AA04: the warm-up keeps each result the moment its group lands and writes a done file", () => {
  const src = fs.readFileSync(new URL("./stage-sidecar.mjs", import.meta.url), "utf8");
  assert.match(src, /onLanded: land \}/, "prebuild-only keeps results per group");
  assert.match(src, /writeFileSync\(warmupDoneFile\(dir, ctx\.pid\)/, "the warm-up writes its done file");
  assert.match(src, /fs\.renameSync\(tmp, file\)/, "results are written whole, then renamed");
  const dir = fs.mkdtempSync(path.join(os.tmpdir(), "landed-"));
  assert.equal(sidecar.warmupDoneFile(dir, 42), path.join(dir, "warmup-done-42.json"));
});

test("AA04: the gate stages beside the warm-up, then settles it, and the staging walk takes the watcher's scope", () => {
  const gate = fs.readFileSync(new URL("./bin/rightkit-gate.mjs", import.meta.url), "utf8");
  const stageAt = gate.indexOf('else if (stage === "compile") {');
  const body = gate.slice(stageAt, gate.indexOf('else if (stage === "package") {', stageAt));
  const identity = body.indexOf("ok = await stageWindowsIdentityOnce(");
  const beside = body.indexOf("warmPids: sidecarWarm.pids");
  const settle = body.indexOf("finally { if (sidecarWarm) await sidecarWarm.settle(");
  assert.ok(identity > 0 && beside > identity && settle > beside, "identity < staging beside the warm-up < settle");
  const fn = gate.slice(gate.indexOf("async function stageSidecarsOnceUnlocked("), gate.indexOf("export const SIDECAR_PREBUILT_ENV"));
  assert.match(fn, /walked = await scopedDoorWalk\(o, ds, root, before\)/);
  assert.match(fn, /\[SIDECAR_WARMUP_PID_ENV\]: String\(warmPid\)/);
  assert.match(fn, /r = await \(o\.launchBackground \?\? launchBackground\)\(process\.execPath, stageArgs, stageOpts\)\.done/, "the staging beside the warm-up does not block the gate's event loop");
  assert.match(fn, /if \(warmPids\?\.get\(config\)\) \(ds\.sidecarKeeps \?\?= \[\]\)\.push\(keepState\(\)\);/, "the copy kept for the next run is written in the background");
  assert.match(fn, /await fs\.promises\.copyFile\(from, to\)/);
  const close = gate.slice(gate.indexOf("export async function closeSnapshotStage("), gate.indexOf("export async function closeSnapshotStage(") + 400);
  assert.match(close, /if \(ds\.sidecarKeeps\?\.length\) await Promise\.all\(ds\.sidecarKeeps\.splice\(0\)\);/, "the close waits for it");
});
