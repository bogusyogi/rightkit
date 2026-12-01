import assert from "node:assert/strict";
import test from "node:test";
import { agentDoorViolation } from "../build-control-policy/src/index.mjs";
import { doorDenial } from "./door-policy.mjs";

const GATE = "D:/.rightkit-managed/trusted-gates/abc/node_modules/@rightkit/release/bin/rightkit-gate.mjs";
const OTHER = "D:/somewhere/else/rightkit-gate.mjs";
const host = (config) => ({
  platform: "win32",
  cwd: "D:\\app",
  hasDoor: () => true,
  read: () => JSON.stringify(config),
  realpath: (p) => p,
});

test("the agent door reads the pinned gate from admission.trustedEntry", () => {
  const options = host({ admission: { trustedEntry: { path: GATE, sha256: "a".repeat(64) } } });
  assert.equal(agentDoorViolation(`node ${GATE} --to compile`, options), null, "the pinned gate is the door");
  assert.equal(agentDoorViolation(`node ${OTHER} --to compile`, options), "untrusted-gate", "another gate entry is not");
});

test("the deleted buildRules.checkAdmission.trustedGate pin is no longer read", () => {
  const options = host({ buildRules: { checkAdmission: { trustedGate: { path: GATE, sha256: "a".repeat(64) } } } });
  assert.equal(agentDoorViolation(`node ${OTHER} --to compile`, options), null, "no admission.trustedEntry means no pin, so the door does not enforce one");
});

test("the door denial names only stages that exist: compile and package", () => {
  for (const violation of ["cargo build", "right-release dev", "right-release test", "tauri dev", "right-release qa", "right-release upload", "right-release publish", "right-release build", "tauri build", "xcodebuild archive", "gradle assembleRelease"]) {
    const text = doorDenial(violation);
    const stage = /rightkit-gate --to (\w+)/.exec(text)?.[1];
    assert.ok(["compile", "package"].includes(stage), `${violation} -> ${stage}`);
    assert.doesNotMatch(text, /--to (dev|test|qualify|release)\b/, violation);
  }
  assert.match(doorDenial("right-release dev"), /--to compile(?! --platform)/);
  assert.match(doorDenial("right-release build"), /--to package --platform mac\|win/);
  assert.match(doorDenial("xcodebuild archive"), /--to package --platform ios/);
});
