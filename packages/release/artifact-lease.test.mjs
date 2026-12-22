import assert from "node:assert/strict";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import test from "node:test";
import { artifactProcessIdentity, beginArtifactLease } from "./artifact-storage.mjs";

const lease = (first, second) => {
  const root = fs.realpathSync(fs.mkdtempSync(path.join(os.tmpdir(), "rk-lease-")));
  const begin = (ownerPid, startTime) => beginArtifactLease({ managedRoot: root, log: () => {}, app: "demo", version: "0.1.0", ownerPid, now: 1_000, processIdentity: () => ({ alive: true, startTime }) });
  try { begin(4242, first); return begin(process.pid, second); } finally { fs.rmSync(root, { recursive: true, force: true }); }
};

test("a live build keeps its lease when the second reading of its start time is cut to microseconds; a reused PID does not", () => {
  assert.throws(() => lease("639335043281446116", "639335043281446110"), /lease is held by PID 4242/);
  assert.throws(() => lease("639335043281446116", null), /lease is held by PID 4242/);
  assert.doesNotThrow(() => lease("639335043281446116", "639330844079432350"));
});

test("Windows asks the process list for a start time that Get-Process may not read", () => {
  let script = "";
  const run = (cmd, args) => { script = args.at(-1); return { status: 0, stdout: "639335043281446110\r\n" }; };
  assert.deepEqual(artifactProcessIdentity(4242, { platform: "win32", run, alive: () => true }), { alive: true, startTime: "639335043281446110" });
  assert.match(script, /Get-Process -Id 4242 .*catch.*Get-CimInstance Win32_Process -Filter 'ProcessId=4242'/);
});
