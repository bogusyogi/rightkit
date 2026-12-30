import assert from "node:assert/strict";
import { test } from "node:test";
import type { EngineCall } from "./engine.js";
import { createGrantList, type GrantCommand } from "./grantsController.js";

// Stands in for the engine's answers; the rules are the engine's.
test("revoking reads the list again, and a refused revoke shows", async () => {
  const calls: unknown[] = [];
  let refuse = false;
  const call = (async (method: string, params?: unknown) => {
    calls.push([method, params]);
    if (method === "vault.grant.revoke" && refuse) throw new Error("no");
    return { grants: [] };
  }) as EngineCall<GrantCommand>;
  const list = createGrantList(call);
  await list.revoke("g1");
  assert.deepEqual(calls, [["vault.grant.revoke", { grant_id: "g1" }], ["vault.grant.list", undefined]]);
  assert.equal(list.getState().failed, false);
  refuse = true;
  await list.revokeAll();
  assert.equal(list.getState().failed, true);
});
