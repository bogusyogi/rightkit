// The admission reads the lines the door really prints (packages/release/gate/go-door.mjs), not the old gate's pass lines.
import assert from "node:assert/strict";
import test from "node:test";
import { gateArgs, gateVerdict } from "./publish-admission.mjs";
import { GATE_COMMIT } from "../../packages/release/gate/gate-pin.mjs";

const SHA = "a".repeat(40);
const PASS = [
  `rightkit-gate: the RustRight gate: commit ${GATE_COMMIT}, /g sha256 00`,
  "rightkit-gate: Class A: 12 checks: 3 ran, 9 from the gate's cache, 4.2 s",
  "rightkit-gate: --to check: pass (RustRight gate, Class A on the commit)",
  "",
].join("\n");

test("the door's real pass lines admit, and the receipt records the Class A count", () => {
  assert.deepEqual(gateArgs(SHA), ["--commit", SHA]);
  assert.deepEqual(gateVerdict({ status: 0, stdout: PASS }, SHA), { command: `rightkit-gate --to check --commit ${SHA}`, exit: 0, classAScans: 12 });
});

test("a non-zero exit, a missing pass line, no Class A line or a failed check admits nothing", () => {
  const refused = (result) => assert.throws(() => gateVerdict(result, SHA), /did not pass/);
  refused({ status: 1, stdout: PASS });
  refused({ status: 0, stdout: PASS.replace(/^rightkit-gate: --to check: pass.*\n/m, "") });
  refused({ status: 0, stdout: PASS.replace(/^rightkit-gate: Class A:.*\n/m, "") });
  refused({ status: 0, stdout: PASS.replace("3 ran", "2 ran, 1 failed") });
  refused({ status: 0, stdout: "check: aaaaaaaaaaaa passed 3 rules (release tier) in 1s\nrightkit-gate: class A full pass: 4 deterministic check(s), the ones that execute repository code included, over 9 file(s) of " + SHA + "\n" });
});
