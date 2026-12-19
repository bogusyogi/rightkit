import assert from "node:assert/strict";
import test from "node:test";
import { agentDoorViolation, claudeHookDecision } from "../build-control-policy/src/index.mjs";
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
    for (const route of ["preflight", "compile", "ci", "ci-only"]) {
      assert.equal(agentDoorViolation("rightkit-host-gate --to " + route, options), null, route);
    }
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

for (const platform of ["win32", "darwin"]) {
  const inspect = (command) => claudeHookDecision({ platform, cwd: import.meta.dirname, tool_input: { command } });

  test(`${platform}: the door admits only the script-free pnpm lock operations`, () => {
    const options = { ...host(() => GATE), platform };
    for (const command of [
      "pnpm install --ignore-scripts --frozen-lockfile",
      "pnpm install --lockfile-only --ignore-scripts",
      "pnpm install --lockfile-only --ignore-scripts --offline",
      "pnpm --dir apps/client install --offline --ignore-scripts --lockfile-only",
      "pnpm install --ignore-workspace --lockfile-only --ignore-scripts",
      "pnpm install --frozen-lockfile --lockfile-only --ignore-pnpmfile --ignore-scripts",
    ]) assert.equal(agentDoorViolation(command, options), null, command);
    const base = "pnpm install --lockfile-only --ignore-scripts --offline";
    for (const command of [
      "pnpm install", "pnpm install --ignore-scripts", "pnpm install --frozen-lockfile --ignore-scripts --offline",
      "pnpm --ignore-scripts=false install --lockfile-only --ignore-scripts",
      "pnpm --unknown install --lockfile-only --ignore-scripts",
      "pnpm install --lockfile-only --ignore-scripts --unknown",
      "pnpm install --lockfile-only --ignore-scripts --ignore-pnpmfile",
      "pnpm install --lockfile-only --ignore-scripts --ignore-scripts",
      `${base} --ignore-scripts=false`, `${base} --config.ignore-scripts=false`, `${base} --no-ignore-scripts`,
      `${base} package-name`, `${base} && pnpm run build`, "pnpm build",
    ]) assert.ok(agentDoorViolation(command, options), command);
    const reason = inspect("pnpm install --lockfile-only --offline").hookSpecificOutput?.permissionDecisionReason;
    assert.match(reason, /--lockfile-only.*--ignore-scripts/);
    assert.doesNotMatch(reason, /--to compile|--to package/);
    assert.match(inspect("cargo generate-lockfile --offline").hookSpecificOutput?.permissionDecisionReason, /rustright-managed-build:block/);
  });

  test(`${platform}: the hook refuses shim help and points to the trusted launcher`, () => {
    const inspection = String.raw`cd /d/Claude/pulse && grep -n -i "cargo\|gate\|lock" docs/agent-rules/workspace.md | cut -c1-240 | head -20; ls /c/Users/dev/AppData/Local/RustRight/bin | head`;
    const shim = "/c/Users/dev/AppData/Local/pnpm/bin/rightkit-gate --help";
    assert.equal(inspect(inspection).decision, "allow");
    for (const command of [shim, `${inspection}; ${shim} 2>&1 | head -30`]) {
      const result = inspect(command).hookSpecificOutput;
      assert.equal(result?.permissionDecision, "deny");
      assert.match(result.permissionDecisionReason, /untrusted-gate/);
      assert.match(result.permissionDecisionReason, /rightkit-host-gate --help/);
      assert.doesNotMatch(result.permissionDecisionReason, /--to compile|--to package/);
    }
    assert.equal(inspect("rightkit-host-gate --help").decision, "allow");
  });
}

test("the agent hook gives all four current routes and never recommends a retired command", () => {
  for (const violation of ["cargo build", "cargo clippy", "right-release dev", "right-release test", "tauri dev", "right-release qa", "right-release upload", "right-release publish", "right-release build", "tauri build", "xcodebuild archive", "gradle assembleRelease"]) {
    const text = doorDenial(violation);
    for (const stage of ["preflight", "compile", "ci", "ci-only"]) {
      const command = `rightkit-gate --to ${stage}`;
      assert.ok(text.includes(command), violation);
      assert.deepEqual(claudeDoorDecision({ tool_input: { command } }), {});
      assert.equal(claudeDoorDecision({ tool_input: { command: command + " && cargo build" } }, { platform: "darwin" }).hookSpecificOutput.permissionDecision, "deny");
    }
    assert.doesNotMatch(text, /--to (dev|test|qualify|release|package|check)\b|--platform|rustright cargo/, violation);
    assert.match(text, /public/i);
  }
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

test("the sign half is admitted for the app's agent: package for mac|win and installed QA; every other form and release command stays behind the door", () => {
  const allowed = ["pnpm exec right-release package --platform mac --config right-release.config.mjs", "pnpm --dir app exec right-release package --platform=win", "right-release qa --stage installed --platform mac"];
  for (const command of allowed) {
    assert.equal(agentDoorViolation(command, {}), null, command);
    assert.deepEqual(claudeDoorDecision({ tool_input: { command } }), {}, command);
  }
  const refused = ["pnpm exec right-release package", "pnpm exec right-release package --platform ios", "pnpm exec right-release package --platform android", "pnpm exec right-release build --platform mac"];
  for (const command of refused) assert.equal(claudeDoorDecision({ tool_input: { command } }).hookSpecificOutput?.permissionDecision, "deny", command);
  for (const command of ["pnpm exec right-release qa --stage e2e", "pnpm exec right-release qa", "pnpm exec right-release upload --platform mac", "pnpm exec right-release publish cargo"]) {
    assert.equal(claudeDoorDecision({ tool_input: { command } }).hookSpecificOutput?.permissionDecision, "deny", command);
  }
});
