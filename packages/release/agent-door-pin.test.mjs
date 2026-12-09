import assert from "node:assert/strict";
import test from "node:test";
import { agentDoorViolation } from "../build-control-policy/src/index.mjs";
import { claudeDoorDecision, doorDenial } from "./door-policy.mjs";

const GATE = "D:/.rightkit-managed/trusted-gates/abc/node_modules/@rightkit/release/bin/rightkit-gate.mjs";
const OTHER = "D:/somewhere/else/rightkit-gate.mjs";
const host = (gateEntry) => ({
  platform: "win32",
  cwd: "D:\app",
  hasDoor: () => true,
  gateEntry,
  realpath: (p) => p,
});

test("the agent door trusts only the gate entry the launcher would run", () => {
  const options = host(() => GATE);
  assert.equal(agentDoorViolation(`node ${GATE} --to compile`, options), null, "the launcher's gate is the door");
  assert.equal(agentDoorViolation(`node ${OTHER} --to compile`, options), "untrusted-gate", "another gate entry is not");
});

test("a gate started through the run guard is judged as that gate: the wrapper hides nothing", () => {
  const options = host(() => GATE);
  const guard = 'py -3.11 "C:/Users/a/.claude/hooks/gate-guard.py" --out D:/scratch/run --';
  assert.equal(agentDoorViolation(`${guard} node ${GATE} --to package`, options), null, "the launcher's gate, guarded");
  assert.equal(agentDoorViolation(`${guard} rightkit-host-gate --to package`, options), null, "the host gate, guarded");
  assert.equal(agentDoorViolation(`${guard} node ${OTHER} --to package`, options), "untrusted-gate", "another gate entry stays refused");
  assert.equal(agentDoorViolation(`${guard} cargo build`, options), "cargo", "a build tool behind the guard stays refused");
});

test("with no usable installed gate the door still enforces: no gate entry is trusted", () => {
  for (const gateEntry of [() => null, () => { throw new Error("gate pointer install is missing"); }]) {
    const options = host(gateEntry);
    assert.equal(agentDoorViolation(`node ${GATE} --to compile`, options), "untrusted-gate");
    assert.equal(agentDoorViolation("rightkit-host-gate --to compile", options), null, "the launcher itself stays the door");
  }
});

test("a sealed staged candidate is a door too; an unsealed one, or another path under candidates, is not (GC-T17)", () => {
  const SHA = "c".repeat(64);
  const CAND = `D:/.rightkit-managed/trusted-gates/candidates/${SHA}/node_modules/@rightkit/release/bin/rightkit-gate.mjs`;
  const options = { ...host(() => GATE), candidateEntry: ({ install }) => (install === SHA ? CAND : null) };
  assert.equal(agentDoorViolation(`node ${CAND} --to package`, options), null);
  assert.equal(agentDoorViolation(`node ${CAND.replace(SHA, "d".repeat(64))} --to package`, options), "untrusted-gate");
  assert.equal(agentDoorViolation(`node D:/elsewhere/candidates/${SHA}/node_modules/@rightkit/release/bin/rightkit-gate.mjs --to package`, options), "untrusted-gate");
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

test("plain cargo passes the hook in a Linux cloud container and nowhere else (O3, D12)", () => {
  const cloud = { platform: "linux", env: { CLAUDE_CODE_REMOTE: "true" } };
  const ask = (command, host) => claudeDoorDecision({ tool_input: { command } }, host)?.hookSpecificOutput?.permissionDecision ?? "allow";
  for (const command of ["cargo check -p rightkit-fs", "cargo test -p rightkit-fs", "cargo clippy --all-targets -- -D warnings", "cargo build --release", "cd crates/x && cargo t"]) {
    assert.equal(ask(command, cloud), "allow", `${command}: allowed in a Linux cloud container`);
    assert.equal(ask(command, { platform: "linux", env: {} }), "deny", `${command}: refused on a Linux machine that is not a cloud container`);
    assert.equal(ask(command, { platform: "darwin", env: { CLAUDE_CODE_REMOTE: "true" } }), "deny", `${command}: refused on the Mac`);
    assert.equal(ask(command, { platform: "win32", env: { CLAUDE_CODE_REMOTE: "true" } }), "deny", `${command}: refused on Windows`);
  }
  for (const command of ["cargo run", "cargo install cargo-audit", "cargo tauri build", "cargo doc", "cargo bench", "pnpm build", "right-release build", "vite build"]) {
    assert.equal(ask(command, cloud), "deny", `${command}: still refused in a Linux cloud container`);
  }
  assert.equal(ask("cargo test && cargo tauri build", cloud), "deny", "a refused command beside an allowed one stays refused");
});
