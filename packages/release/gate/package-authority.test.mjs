import test from "node:test";
import assert from "node:assert/strict";
import { gatePackageAuthority } from "./package-authority.mjs";

const C = "a".repeat(40);
const gateSays = (status, answer) => { const calls = []; return { calls, spawn: (cmd, args) => { calls.push([cmd, ...args]); return { status, stdout: JSON.stringify(answer) }; } }; };
const env = { GATE_LEASE: "l".repeat(32), GATE_COMMIT: C, RK_GATE: "/g" };
const locate = () => "/g";

test("step 5: only the gate's live package lease for this commit stands in for the app check", () => {
  const yes = gateSays(0, { allowed: true, operation: "compile", job: "j", workspace: "root", commit: C, stage: "package" });
  assert.deepEqual(gatePackageAuthority({ env, spawn: yes.spawn, locate }), { allowed: true, job: "j", workspace: "root", commit: C });
  assert.deepEqual(yes.calls[0], ["/g", "authorize", "--operation", "compile"]);
  for (const [why, status, answer] of [
    ["refused (a copied lease, outside the step's tree)", 1, { allowed: false, reason: "no live lease" }],
    ["a build-stage lease", 0, { allowed: true, commit: C, stage: "build" }],
    ["another commit", 0, { allowed: true, commit: "b".repeat(40), stage: "package" }],
    ["an answer that is not JSON", 0, undefined],
  ]) assert.equal(gatePackageAuthority({ env, spawn: gateSays(status, answer).spawn, locate }).allowed, false, why);
  assert.equal(gatePackageAuthority({ env: { GATE_COMMIT: C }, spawn: yes.spawn, locate }).allowed, false, "no lease: not inside a gate step");
  assert.equal(gatePackageAuthority({ env, spawn: yes.spawn, locate: () => null }).allowed, false, "no gate binary");
});
