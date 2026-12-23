// rightkit#1301, one model (rustright#190): every compile of a snapshot stage is a carried request or nested under one. A pnpm, node or QA
// step of a snapshot stage is a carried ADAPTER job (carried-adapter-run.mjs, snapshot-broker.mjs carryBrokerAdapter); the job's children (a Tauri CLI's Cargo
// calls) run NESTED under it; the broker signs the list of those children and the gate verifies it (verifyBrokerLedger) and reads the bundle root from it
// (carriedOutputDir). Every adapter job here runs on the REAL installed RustRight broker (an isolated instance, test-support/real-broker.mjs) over the gate's
// real snapshot of a real git checkout, with the broker's own PATH and environment (RUSTRIGHT_PARENT_REQUEST_ID set, every other variable dropped). The
// child is `rightkit-node scripts/<x>.mjs`, a script committed in the checkout that makes the same nested `cargo` calls a Tauri CLI makes. The shape of the
// signed `nestedChildren` list is RustRight's (rustright#190): signed in snapshotEvidence, mirrored on the receipt; tests titled "data:" call the production
// verifier on constructed lists and are never broker evidence.
import "./test-support/broker-guard.mjs";
import assert from "node:assert/strict";
import path from "node:path";
import test from "node:test";
import { fileURLToPath } from "node:url";
import { buildLaunch, snapshotInstallSkip } from "./build-launch.mjs";
import { spawnSync } from "./background-process.mjs";
const HERE = path.dirname(fileURLToPath(import.meta.url));
const ADAPTER_RUN = path.join(HERE, "carried-adapter-run.mjs");
test("build-launch: a snapshot stage's pnpm and node steps are carried adapter jobs (QA is a direct step), an install step is skipped with a log line, and nothing changes without the snapshot route", () => {
  const CLIENT = "/managed/agent-bin/rustright";
  const base = { platform: "darwin", exists: (p) => p === CLIENT, which: (c) => (c === "rustright" ? [CLIENT] : []) };
  const snapshot = { ...base, env: { PATH: "/managed/agent-bin", RK_GATE_CHECKOUT: "/co" } };
  for (const args of [["install"], ["install", "--frozen-lockfile"], ["--dir", "hub", "install", "--frozen-lockfile"], ["-C", "hub", "i"]]) {
    assert.deepEqual(buildLaunch("pnpm", args, snapshot), { command: process.execPath, args: [ADAPTER_RUN, "--skip-install", ...args] }, args.join(" "));
    assert.ok(snapshotInstallSkip("pnpm", args, snapshot.env));
  }
  for (const args of [["run", "build"], ["--dir", "install", "run", "x"], ["exec", "install"], ["-r", "--workspace-concurrency=1", "run", "build"], ["pack"]]) assert.equal(snapshotInstallSkip("pnpm", args, snapshot.env), null, args.join(" "));
  // Not on the snapshot route (no map, no split): an install is the client's adapter job as before.
  assert.deepEqual(buildLaunch("pnpm", ["install"], { ...base, env: { PATH: "/managed/agent-bin" } }), { command: CLIENT, args: ["run", "rightkit-pnpm", "--", "install"] });
  // The skip is a log line and exit 0, running nothing.
  const skipped = spawnSync(process.execPath, [ADAPTER_RUN, "--skip-install", "--dir", "hub", "install", "--frozen-lockfile"], { encoding: "utf8" });
  assert.equal(skipped.status, 0);
  assert.match(skipped.stderr, /snapshot route: skipped `pnpm --dir hub install --frozen-lockfile`: the gate already installed/);
  // A direct (Linux) host's snapshot stage skips it too: the gate installed there as well.
  assert.deepEqual(buildLaunch("pnpm", ["install"], { env: { PATH: "/usr/bin", RK_GATE_CHECKOUT: "/co" }, platform: "linux", exists: () => false, which: () => [] }).args.slice(0, 2), [ADAPTER_RUN, "--skip-install"]);
});
