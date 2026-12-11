import test from "node:test";
import assert from "node:assert/strict";
import path from "node:path";
import fs from "node:fs";
import { spawnSync } from "node:child_process";
import { fileURLToPath } from "node:url";
import { runGoDoor, wantsGoGate, locateGate, SWITCHED_STAGES, GO_STAGES, WAIT_TIMEOUT_S } from "./go-door.mjs";

const REPO = path.resolve("/repo");
const GATE_BIN = fileURLToPath(new URL("../bin/rightkit-gate.mjs", import.meta.url));

const quiet = () => {};
const fakeGate = (status, reply) => {
  const calls = [];
  const spawn = (cmd, args) => { calls.push([cmd, ...args]); return { status, stdout: reply === undefined ? "" : JSON.stringify(reply), stderr: "" }; };
  return { spawn, calls };
};
const io = (spawn, env = { RK_GATE: "/opt/gate/gate", PATH: "" }) => ({ cwd: REPO, env, spawn, exists: () => true, out: quiet, err: quiet });

test("G17: strictly three door stages (check, compile, ci) go to the Go gate; build/package/other are refused", () => {
  assert.deepEqual([...SWITCHED_STAGES], ["check", "compile", "ci"]);
  assert.deepEqual({ ...GO_STAGES }, { check: "check", compile: "build", ci: "ci" });
  for (const stage of SWITCHED_STAGES) {
    assert.equal(wantsGoGate(["--to", stage]), stage);
    assert.equal(wantsGoGate([`--to=${stage}`]), stage);
  }
  for (const rejected of ["build", "package", "dev"]) {
    assert.equal(wantsGoGate(["--to", rejected]), null, rejected);
    const g = fakeGate(0, { status: "pass" });
    assert.equal(runGoDoor(["--to", rejected], io(g.spawn)), 2, rejected);
    assert.equal(g.calls.length, 0, `${rejected} runs nothing, not the old gate`);
  }
  assert.equal(wantsGoGate(["check", "--commit", "abc"]), null);
});

test("R3: the door sends check and compile to the Go gate and never imports the legacy gate", () => {
  for (const [stage, target] of [["check", "check"], ["compile", "build"]]) {
    const g = fakeGate(0, { status: "pass", class_a: { checks: [] } });
    assert.equal(runGoDoor(["--to", stage], io(g.spawn)), 0, stage);
    assert.deepEqual(g.calls[0], ["/opt/gate/gate", "run", REPO, "--to", target, "--commit", "HEAD", "--json"]);
  }
  const src = fs.readFileSync(new URL("./go-door.mjs", import.meta.url), "utf8");
  assert.doesNotMatch(src, /import[^;]*legacy-main/, "the door does not import the legacy gate");
});

test("bare `rightkit-gate check` routes to the Go door, refuses `--to` smuggling, and preserves legacy check introspection", () => {
  const missingGate = path.join(REPO, "nonexistent-gate-bin");
  const r = spawnSync(process.execPath, [GATE_BIN, "check"], {
    env: { ...process.env, RK_GATE: missingGate, PATH: "" },
    encoding: "utf8",
    windowsHide: true,
  });
  assert.ifError(r.error);
  assert.equal(r.status, 2);
  assert.match(r.stderr, /RustRight gate is not installed/, "bare check must enter runGoDoor");

  // Smuggling `--to=compile` or `--to ci` behind `check` is refused before runGoDoor runs.
  for (const smuggled of [["check", "--to=compile"], ["check", "--to", "ci"]]) {
    const s = spawnSync(process.execPath, [GATE_BIN, ...smuggled], {
      env: { ...process.env, RK_GATE: missingGate, PATH: "" },
      encoding: "utf8",
      windowsHide: true,
    });
    assert.ifError(s.error);
    assert.equal(s.status, 2, smuggled.join(" "));
    assert.match(s.stderr, /cannot be combined with --to/, smuggled.join(" "));
  }

  // Legacy introspection flags still reach legacy-main cleanly instead of entering runGoDoor.
  const list = spawnSync(process.execPath, [GATE_BIN, "check", "--list"], {
    env: { ...process.env, RK_GATE: missingGate, PATH: "" },
    encoding: "utf8",
    windowsHide: true,
  });
  assert.ifError(list.error);
  assert.equal(list.status, 0, list.stderr);
  assert.doesNotMatch(list.stderr, /RustRight gate is not installed/);
});

test("--workspace ids are passed through unchanged, and malformed --workspace flags are refused (never widen to full repo)", () => {
  const g = fakeGate(0, { status: "pass" });
  assert.equal(runGoDoor(["--to", "check", "--workspace", "crate-x", "--workspace=Web_App.1"], io(g.spawn)), 0);
  assert.deepEqual(g.calls[0], ["/opt/gate/gate", "run", REPO, "--to", "check", "--commit", "HEAD", "--json", "--workspace", "crate-x", "--workspace", "Web_App.1"]);

  for (const bad of [
    ["--to", "compile", "--workspace"],
    ["--to", "compile", "--workspace="],
    ["--to", "compile", "--workspace", "--commit", "abc"],
    ["--to", "compile", "--workspace=--commit"],
  ]) {
    const fail = fakeGate(0, { status: "pass" });
    const errs = [];
    assert.equal(runGoDoor(bad, { ...io(fail.spawn), err: (l) => errs.push(String(l)) }), 2, bad.join(" "));
    assert.equal(fail.calls.length, 0, `must not spawn gate on malformed ${bad.join(" ")}`);
    assert.match(errs.join("\n"), /--workspace requires a non-empty workspace id/);
  }
});

test("R3: --unit and --units-file are explicitly refused in both spellings so a unit-scoped compile never silently widens", () => {
  for (const argv of [
    ["--to", "compile", "--unit", "cargo:crate-x"],
    ["--to", "compile", "--unit=cargo:crate-x"],
    ["--to", "check", "--unit", "npm:@rightkit/ci"],
    ["--to", "compile", "--units-file", "units.json"],
    ["--to", "compile", "--units-file=units.json"],
  ]) {
    const g = fakeGate(0, { status: "pass" });
    const errs = [];
    const code = runGoDoor(argv, { ...io(g.spawn), err: (l) => errs.push(String(l)) });
    assert.equal(code, 2, argv.join(" "));
    assert.equal(g.calls.length, 0, "must not spawn the gate when --unit/--units-file is passed");
    assert.match(errs.join("\n"), /--unit(?:s-file)? is refused.*--workspace/, "must tell caller to use --workspace");
  }
});

test("door: a pass is 0, a failed check is 1, and a local host asks the running service", () => {
  const pass = fakeGate(0, { status: "pass", class_a: { checks: [] } });
  assert.equal(runGoDoor(["--to", "check"], io(pass.spawn)), 0);
  assert.deepEqual(pass.calls[0], ["/opt/gate/gate", "run", REPO, "--to", "check", "--commit", "HEAD", "--json"]);
  const fail = fakeGate(1, { status: "class-a-failed", class_a: { checks: [{ id: "rustfmt", status: "fail", log: "/l" }] } });
  assert.equal(runGoDoor(["--to", "check"], io(fail.spawn)), 1);
});

test("door: hosted CI runs gate ci, and needs its own GATE_HOME", () => {
  const ci = fakeGate(0, { status: "pass", final: "pass" });
  assert.equal(runGoDoor(["--to", "check", "--commit", "abc"], io(ci.spawn, { RK_GATE: "/g", GITHUB_ACTIONS: "true", GATE_HOME: "/tmp/h" })), 0);
  assert.equal(ci.calls[0][1], "ci");
  const none = fakeGate(0, { status: "pass" });
  assert.equal(runGoDoor(["--to", "check"], io(none.spawn, { RK_GATE: "/g", GITHUB_ACTIONS: "true" })), 2);
  assert.equal(none.calls.length, 0);
});

test("door: the gate's 3 (down) and 4 (timed out), a refused list and a queued check are 2, never 0 or 3", () => {
  for (const [status, reply] of [[3, undefined], [4, { request: "r1" }], [2, { status: "bad-config", problems: ["x"] }], [0, { status: "queued", jobs: [{ job: "j" }] }], [0, undefined]]) {
    assert.equal(runGoDoor(["--to", "check"], io(fakeGate(status, reply).spawn)), 2, `gate exit ${status} ${JSON.stringify(reply)}`);
  }
});

test("door: no gate on the host is 2 with nothing run, and refused flags are refused in both spellings", () => {
  const g = fakeGate(0, { status: "pass" });
  assert.equal(runGoDoor(["--to", "check"], { ...io(g.spawn, { PATH: "" }), exists: () => false }), 2);
  for (const flag of ["--no-broker", "--all-units-exception", "--worktree", "--unit", "--units-file"]) {
    assert.equal(runGoDoor(["--to", "check", flag, "x"], io(g.spawn)), 2, flag);
    assert.equal(runGoDoor(["--to", "check", `${flag}=x`], io(g.spawn)), 2, `${flag}=x`);
  }
  assert.equal(g.calls.length, 0);
  const b = path.resolve("/b");
  assert.equal(locateGate({ env: { PATH: [path.resolve("/a"), b].join(path.delimiter) }, platform: process.platform, exists: (p) => p === path.join(b, process.platform === "win32" ? "gate.exe" : "gate") }), path.join(b, process.platform === "win32" ? "gate.exe" : "gate"));
});

test("T75: names others import still resolve after the door changed", async () => {
  const gateFile = await import("../bin/rightkit-gate.mjs");
  assert.equal(typeof gateFile.main, "function", "scripts/sim/door-lifecycle.mjs imports main");
  assert.equal(typeof gateFile.externalInputs, "function", "scripts/ci/run-deterministic-scans.mjs imports externalInputs");
  const door = await import("../door.mjs");
  assert.equal(typeof door.requireDoor, "function", "ScrapeRight imports requireDoor");
});

test("a queued compile waits for every job, and a workspace run keeps its ids", () => {
  const calls = [];
  const spawn = (cmd, args) => {
    calls.push([cmd, ...args]);
    if (args[0] === "run") return { status: 0, stdout: JSON.stringify({ status: "queued", jobs: [{ job: "j1", workspace: "app", new: true }] }), stderr: "" };
    return { status: 0, stdout: "pass: job j1\n", stderr: "" };
  };
  assert.equal(runGoDoor(["--to", "compile", "--workspace", "app", "--commit", "abc"], io(spawn)), 0);
  assert.deepEqual(calls[0], ["/opt/gate/gate", "run", REPO, "--to", "build", "--commit", "abc", "--json", "--workspace", "app"]);
  assert.deepEqual(calls[1], ["/opt/gate/gate", "wait", "j1", "--timeout", String(WAIT_TIMEOUT_S)]);
  assert.ok(WAIT_TIMEOUT_S <= 55 * 60, "the wait stops inside G16's hour");
});

test("a failed job is 1, a wait that runs out is 2 and cancels nothing, a queued answer with no job is 2", () => {
  const door = (waitStatus, runReply = { status: "queued", jobs: [{ job: "j1" }] }) => {
    const calls = [];
    const spawn = (cmd, args) => { calls.push(args[0]); return args[0] === "run" ? { status: 0, stdout: JSON.stringify(runReply), stderr: "" } : { status: waitStatus, stdout: "", stderr: "" }; };
    return { code: runGoDoor(["--to", "compile"], io(spawn)), calls };
  };
  assert.equal(door(1).code, 1);
  const late = door(4);
  assert.equal(late.code, 2);
  assert.ok(!late.calls.includes("cancel"));
  const empty = door(0, { status: "queued", jobs: [] });
  assert.equal(empty.code, 2);
  assert.deepEqual(empty.calls, ["run"]);
});

test("a compile with no gate installed is 2 with nothing run, and never falls back to the old gate", () => {
  const g = fakeGate(0, { status: "pass" });
  assert.equal(runGoDoor(["--to", "compile"], { ...io(g.spawn, { PATH: "" }), exists: () => false }), 2);
  assert.equal(g.calls.length, 0);
});

test("#2245: real RustRight gate CI dispatch replies (service.go:118 / cli.go:626) never exit 0", () => {
  // Real `gate run --to ci --json` reply shape from rustright/qualification-gate/src/service.go:118
  const realServiceReply = {
    status: "pass",
    to: "ci",
    repo: REPO,
    commit: "a".repeat(40),
    dispatch: {
      status: "dispatched",
      run_id: "01796977574291649400-abc123",
      commit: "a".repeat(40),
      tree: "b".repeat(40),
      workflow: "ci.yml",
      ref: "main",
      exit_code: 0,
      written_at: 1765470000,
    },
  };
  const errs = [];
  assert.equal(runGoDoor(["--to", "ci"], { ...io(fakeGate(0, realServiceReply).spawn), err: (l) => errs.push(String(l)) }), 2);
  assert.match(errs.join("\n"), /ci\.yml.*dispatched.*01796977574291649400-abc123/);

  // Real `gate ci --to ci --json` reply shape from rustright/qualification-gate/src/cli.go:626
  const realHostedReply = { ...realServiceReply, final: "pass" };
  assert.equal(runGoDoor(["--to", "ci"], io(fakeGate(0, realHostedReply).spawn, { RK_GATE: "/g", GITHUB_ACTIONS: "true", GATE_HOME: "/tmp/h" })), 2);

  // Refused / pending / failed dispatch records from service.go:118
  assert.equal(runGoDoor(["--to", "ci"], io(fakeGate(0, { status: "refused", dispatch: { status: "refused", workflow: "ci.yml", reason: "private repo" } }).spawn)), 2);
  assert.equal(runGoDoor(["--to", "ci"], io(fakeGate(0, { status: "pending", dispatch: { status: "pending", workflow: "ci.yml", reason: "timed out" } }).spawn)), 2);
  assert.equal(runGoDoor(["--to", "ci"], io(fakeGate(1, { status: "fail", dispatch: { status: "fail", workflow: "ci.yml", reason: "gh failed" } }).spawn)), 1);

  // Direct top-level `status: "dispatched"` (issue #2245 D4), bare `--to ci` pass, and `--to ci` queued must all refuse (never 0)
  assert.equal(runGoDoor(["--to", "ci"], io(fakeGate(0, { status: "dispatched" }).spawn)), 2);
  assert.equal(runGoDoor(["--to", "ci"], io(fakeGate(0, { status: "pass" }).spawn)), 2);
  const queuedCi = fakeGate(0, { status: "queued", jobs: [{ job: "j1" }] });
  assert.equal(runGoDoor(["--to", "ci"], io(queuedCi.spawn)), 2);
  assert.equal(queuedCi.calls.length, 1, "--to ci queued must not call `gate wait` and return exit 0");
});
