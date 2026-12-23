import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import test from "node:test";
import { processIdentity } from "./gate-seam.mjs";

// AA18 (accept-l, 2 Dec): every gate asked the OS for its own birth time twice, once for the seam lock body and once for the
// snapshot lock; a process's birth time never changes, so the second answer comes from memory.
test("the gate reads its own birth identity once: the seam lock's read serves the snapshot lock's", async () => {
  const { seamLockFor } = await import("./bin/rightkit-gate.mjs");
  const probes = [];
  const counted = (cmd, args, opts) => { if (/powershell|(^|\/)ps$/i.test(cmd)) probes.push(cmd); return spawnSync(cmd, args, { ...opts, encoding: "utf8", windowsHide: true }); };
  const dir = fs.mkdtempSync(path.join(os.tmpdir(), "self-identity-"));
  try {
    const o = { platform: process.platform, env: { PATH: process.env.PATH ?? process.env.Path ?? "" }, exists: fs.existsSync, readFile: (f) => fs.readFileSync(f, "utf8"), spawn: counted, err: () => {}, out: () => {}, resolveExecutor: () => ({ kind: "direct" }) };
    seamLockFor({ o, root: dir, snapshotsAt: dir, commit: "a".repeat(40), snap: path.join(dir, "snap"), tag: "test:" });
    const first = probes.length;
    if (process.platform !== "linux") assert.equal(first, 1, "the seam lock reads this process's birth time once");
    const again = processIdentity(process.pid, { platform: process.platform, spawnSync: counted, memoSelf: true });
    assert.equal(probes.length, first, "the snapshot lock's read is answered from memory, no second OS process");
    if (process.platform !== "linux") assert.match(String(again), new RegExp(`^${process.platform}:${process.pid}:`));
  } finally { fs.rmSync(dir, { recursive: true, force: true }); }
});
