// What one sync pass answer means: the roster is checked first, which refusals lock, and when a pass counts as done.
import { test } from "node:test";
import assert from "node:assert/strict";
import { createRevocation, type Reconciled } from "./enroll/revocation.js";
import { runSyncPass, type SyncOutcome } from "./sync-pass.js";

async function run(code: string, opts: { serverRefused?: boolean; roster?: string | null; state?: Reconciled | Error } = {}) {
  const locks: string[] = [];
  const state = opts.state ?? "active";
  const outcome = await runSyncPass({
    pass: async () => ({ status: { code }, serverRefused: opts.serverRefused ?? false, problem: null, roster: opts.roster === undefined ? "[]" : opts.roster }),
    revocation: createRevocation(async () => {
      if (state instanceof Error) throw state;
      return { state };
    }),
    lock: (why) => locks.push(why),
  });
  return { outcome, locks };
}

test("an ok pass is done when its roster was checked or it carried none", async () => {
  assert.deepEqual(await run("ok"), { outcome: "done", locks: [] });
  assert.deepEqual(await run("ok", { roster: null }), { outcome: "done", locks: [] });
});

test("an ok pass whose roster cannot be checked is not done", async () => {
  assert.deepEqual(await run("ok", { state: new Error("bad roster") }), { outcome: "failed", locks: [] });
});

test("a revocation in the roster wins over an ok status", async () => {
  assert.deepEqual(await run("ok", { state: "revoked" }), { outcome: "revoked", locks: ["revoked"] });
});

test("self_revoked locks, a contradicted answer does not, and auth locks only when the server refused", async () => {
  const cases: [string, boolean, SyncOutcome, string[]][] = [
    ["self_revoked", false, "revoked", ["revoked"]],
    ["server_contradicts_roster", false, "contradicted", []],
    ["auth", true, "sign_in_refused", ["sign_in_refused"]],
    ["auth", false, "failed", []],
    ["rollback", false, "rollback", []],
  ];
  for (const [code, serverRefused, outcome, locks] of cases) assert.deepEqual(await run(code, { serverRefused }), { outcome, locks });
});
