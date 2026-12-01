import assert from "node:assert/strict";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import test from "node:test";
import { runRecipeBuild } from "./recipe-build.mjs";

const gateSource = fs.readFileSync(new URL("./bin/rightkit-gate.mjs", import.meta.url), "utf8");

test("compile never re-runs app-check after check passed on the same snapshot (classAEarlier)", () => {
  assert.match(gateSource, /if \(snapshot && !classAOnly && !o\.classAEarlier\) \{/);
});

test("compile main runs use the same appScope as check (no pnpm reinstall wipe)", () => {
  assert.match(gateSource, /Array\.isArray\(o\.seamScope\) && o\.seamScope\.length/);
  const calls = gateSource.split("\n").filter((l) => l.includes('"--snapshot", ds.path, ...appScope'));
  assert.equal(calls.length, 2);
  for (const c of calls) assert.match(c, /\.\.\.appScope/);
});

test("acceptance runner fails fast after first/repeat and clears first receipts; compile sealed skip is scoped", () => {
  const runner = fs.readFileSync(new URL("./app-acceptance-run.mjs", import.meta.url), "utf8");
  assert.match(runner, /let stoppedEarly = null;/);
  assert.match(runner, /set-aside", "first-receipts"/);
  assert.match(runner, /badRepeat = phases\.repeat\.filter\(\(r\) => runExitOf\(r\) !== 0 \|\| \(r\.jobs \?\? \[\]\)\.length > 0\)/);
  assert.match(runner, /!stoppedEarly && probesWanted\.includes\("crossGate"\)/);
  assert.match(gateSource, /existingSealed && \(sealedIntact \|\| o\.env\?\.RK_GATE_SEALED_REUSE === "1"\)/);
  assert.match(gateSource, /OVERRUN HARD:/);
});

test("recipe-build prepare skips web-build and stage-sidecar the gate already staged", (t) => {
  const appRoot = fs.mkdtempSync(path.join(os.tmpdir(), "rk-recipe-skip-"));
  t.after(() => fs.rmSync(appRoot, { recursive: true, force: true }));
  let spawns = 0;
  const spawnSync = () => { spawns += 1; return { status: 0 }; };
  const plan = {
    version: 1,
    steps: [
      { phase: "prepare", cmd: "right-release", args: ["web-build", "--config", "right-release.config.mjs"] },
      { phase: "prepare", cmd: "right-release", args: ["stage-sidecar", "--config", "right-release.config.mjs", "--target", "x86_64-pc-windows-msvc"] },
      { phase: "build", cmd: "right-release", args: ["tauri", "build"] },
    ],
  };
  const out = runRecipeBuild(plan, { appRoot, env: { RK_GATE_WEB_BUILT: appRoot, RK_GATE_SIDECARS_STAGED: appRoot }, spawnSync, log: () => {} });
  assert.equal(spawns, 1);
  assert.deepEqual(out.steps.map((s) => s.skipped ?? null), ["gate-staged", "gate-staged", null]);
});

test("recipe-build prepare still runs web-build when the gate has not staged it", (t) => {
  const appRoot = fs.mkdtempSync(path.join(os.tmpdir(), "rk-recipe-run-"));
  t.after(() => fs.rmSync(appRoot, { recursive: true, force: true }));
  let spawns = 0;
  const spawnSync = () => { spawns += 1; return { status: 0 }; };
  const plan = { version: 1, steps: [{ phase: "prepare", cmd: "right-release", args: ["web-build", "--config", "right-release.config.mjs"] }, { phase: "build", cmd: "right-release", args: ["tauri", "build"] }] };
  runRecipeBuild(plan, { appRoot, env: {}, spawnSync, log: () => {} });
  assert.equal(spawns, 2);
});
