import test from "node:test";
import assert from "node:assert/strict";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import { fileURLToPath } from "node:url";
import { spawnSync } from "node:child_process";
import { createHash } from "node:crypto";
import { jobFailureLines, runGoDoor, wantsGoGate, locateManagedGate, SWITCHED_STAGES, DOOR_BUDGET_S, REQUEST_POLLS, MAX_ASKS, CI_FIND_S, CI_POLL_S, CI_READ_FAILURES, runNameCarries, classASummary, CLASS_A_SLOWEST } from "./go-door.mjs";
import { GATE_COMMIT, MIN_GATE_VERSION } from "./gate-pin.mjs";

const REPO = path.resolve("/repo");
const entryFile = fileURLToPath(new URL("../bin/rightkit-gate.mjs", import.meta.url));

const quiet = () => {};
const SHA_A = "a".repeat(40);
const preflight = { status: "pass", counts: { total: 1, cached: 1, ran: 0, failed: 0, skipped: 0 }, checks: [{ id: "standard", status: "cached" }] };
const checked = { status: "pass", to: "check", commit: SHA_A, class_a: preflight };
const compiled = { ...checked, to: "build" };
const fakeGate = (status, reply) => {
  const calls = [];
  const spawn = (cmd, args) => { calls.push([cmd, ...args]); return { status, stdout: reply === undefined ? "" : JSON.stringify(reply), stderr: "" }; };
  return { spawn, calls };
};
// The managed gate these tests run: the door's locating is replaced (managedGate), and `gate version` answers the pinned
// commit without being counted among the calls the tests read. locateManagedGate itself is tested below.
const MANAGED = "/opt/gate/gate";
const GATE_BYTES = Buffer.from("the managed gate program");
const GATE_SHA256 = createHash("sha256").update(GATE_BYTES).digest("hex");
const IDENTITY_LINE = /^rightkit-gate: the RustRight gate: commit /;
const managedGate = ({ exists }) => (exists(MANAGED) ? { gate: MANAGED } : { problem: "the RustRight gate is not installed on this host (test stand-in)" });
const versionOf = (commit) => ({ status: 0, stdout: `simple-gate 0.5.0 ${commit}\n`, stderr: "" });
const pinned = (spawn) => (cmd, args, opts) => (args[0] === "version" ? versionOf(GATE_COMMIT) : spawn(cmd, args, opts));
const io = (spawn, env = { PATH: "" }) => ({ cwd: REPO, env, spawn: pinned(spawn), exists: () => true, readFile: () => GATE_BYTES, managedGate, out: quiet, err: quiet });

test("G17: preflight, compile, ci and ci-only are the door's stages and all go to the Go gate; package is not a door stage", () => {
  assert.deepEqual([...SWITCHED_STAGES], ["preflight", "compile", "ci", "ci-only"]);
  assert.equal(wantsGoGate(["--to", "check"]), "preflight");
  for (const stage of SWITCHED_STAGES) {
    assert.equal(wantsGoGate(["--to", stage]), stage);
    assert.equal(wantsGoGate([`--to=${stage}`]), stage);
  }
  assert.equal(wantsGoGate(["--to", "package"]), null);
  assert.equal(wantsGoGate(["check", "--commit", "abc"]), null);
  const g = fakeGate(0, { status: "pass" });
  assert.equal(runGoDoor(["--to", "package"], io(g.spawn)), 2);
  assert.equal(g.calls.length, 0, "a stage the door does not offer runs nothing, not the old gate");
  // RK-01 PR-3: `--to package` and `--to tool` (and any other word) say so, with nothing spawned, in either spelling.
  for (const stage of ["package", "tool", "release", "build"]) {
    for (const argv of [["--to", stage], [`--to=${stage}`, "--commit", "abc"]]) {
      const lines = [];
      const code = runGoDoor(argv, { ...io(g.spawn), err: (l) => lines.push(l) });
      assert.equal(code, 2, argv.join(" "));
      assert.equal(lines.length, 1, argv.join(" "));
      assert.match(lines[0], new RegExp(`^rightkit-gate: unsupported stage --to ${stage}; use --to preflight, --to compile, --to ci, or --to ci-only`), argv.join(" "));
    }
  }
  assert.equal(g.calls.length, 0, "no stage the door does not offer spawned anything");
});

// What the gate says for each subcommand, in the shapes cli.go sends. run: [exit, reply, stderr]; wait: [exit, stderr];
// runSeq: the answers of `gate run` in turn instead of `run` (the last is repeated); statuses: per job or request id, the bodies `gate status <id> --json` gives in turn (the last is repeated; none is a
// read that fails). `takes` is how long `gate run` takes on the fake clock, in ms.
function scripted(argv, { run = [0, checked], runSeq = null, wait = [0], statuses = {}, cancel = 0, takes = 0, env, noGate = false } = {}) {
  const calls = [];
  const lines = [];
  const slept = [];
  const reads = {};
  let clock = 1000;
  let asked = 0;
  const spawn = (cmd, args) => {
    calls.push([cmd, ...args]);
    if (args[0] === "run" || args[0] === "ci") { clock += takes; const answer = runSeq ? runSeq[Math.min(asked, runSeq.length - 1)] : run; asked += 1; return { status: answer[0], stdout: answer[1] === undefined ? "" : JSON.stringify(answer[1]), stderr: answer[2] ?? "" }; }
    if (args[0] === "wait") return { status: wait[0], stdout: "", stderr: wait[1] ?? "" };
    if (args[0] === "cancel") return { status: cancel, stdout: "", stderr: "" };
    if (args[0] === "status") {
      const bodies = statuses[args[1]];
      if (!bodies) return { status: 1, stdout: "", stderr: "unknown id" };
      const n = reads[args[1]] ?? 0;
      reads[args[1]] = n + 1;
      return { status: 0, stdout: JSON.stringify(bodies[Math.min(n, bodies.length - 1)]), stderr: "" };
    }
    return { status: 1, stdout: "", stderr: "" };
  };
  const code = runGoDoor(argv, { ...io(spawn, env), exists: () => !noGate, now: () => clock, sleep: (ms) => { slept.push(ms); clock += ms; }, out: (l) => lines.push(l), err: (l) => lines.push(l) });
  const subs = (name) => calls.filter((c) => c[1] === name);
  return { code, calls, lines, slept, text: lines.join("\n"), runs: subs("run"), waits: subs("wait"), cancels: subs("cancel"), statusReads: subs("status") };
}
const THIS_REQUEST = "this request is r1, and `gate status r1` gives its answer\n";

test("a pass needs complete preflight evidence and the requested stage and commit", () => {
  for (const stage of ["preflight", "check"]) {
    const argv = ["--to", stage, "--commit", SHA_A];
    const good = scripted(argv, { run: [0, checked] });
    assert.equal(good.code, 0, good.text);
    assert.equal(good.calls[0][4], "check");
    assert.match(good.text, stage === "check" ? /Class A: 1 checks/ : /Preflight: 1 checks/);
    for (const extra of [
      { class_a: null }, { class_a: { ...preflight, status: "fail" } }, { class_a: { ...preflight, checks: [] } },
      { class_a: { ...preflight, checks: [{ id: "standard", status: "not-run" }] } },
      { class_a: { ...preflight, counts: { ...preflight.counts, failed: 1 } } },
      { commit: SHA_B }, { to: "build" }, { to: undefined }, { commit: undefined }, { jobs: [{ job: "unexpected" }] }, { dispatch: {} },
    ]) {
      const bad = scripted(argv, { run: [0, { ...checked, ...extra }] });
      assert.equal(bad.code, 2, bad.text);
      assert.doesNotMatch(bad.text, /: pass \(/);
    }
  }
});

test("door: a pass is 0, a failed check is 1, and a local host asks the running service with the budget as its timeout", () => {
  const pass = fakeGate(0, checked);
  assert.equal(runGoDoor(["--to", "check"], { ...io(pass.spawn), now: () => 5000 }), 0);
  assert.deepEqual(pass.calls[0], ["/opt/gate/gate", "run", REPO, "--to", "check", "--commit", "HEAD", "--json", "--timeout", String(DOOR_BUDGET_S)]);
  const fail = fakeGate(1, { status: "class-a-failed", class_a: { checks: [{ id: "rustfmt", status: "fail", log: "/l" }] } });
  assert.equal(runGoDoor(["--to", "check"], io(fail.spawn)), 1);
});

test("a nonzero gate exit cannot be upgraded to success by waiting on queued jobs", () => {
  const answer = { ...compiled, status: "queued", jobs: [{ job: "j1" }] };
  const refused = scripted(["--to", "compile"], { run: [2, answer], wait: [0] });
  assert.equal(refused.code, 2);
  assert.equal(refused.waits.length, 0);
});

test("door: hosted CI runs gate ci, and needs its own GATE_HOME", () => {
  const ci = fakeGate(0, { ...checked, final: "pass" });
  assert.equal(runGoDoor(["--to", "check", "--commit", "abc"], io(ci.spawn, { RK_GATE: "/g", GITHUB_ACTIONS: "true", GATE_HOME: "/tmp/h" })), 0);
  assert.equal(ci.calls[0][1], "ci");
  assert.ok(!ci.calls[0].includes("--timeout"), "gate ci ends its own jobs at its timeout; the door gives it none");
  const none = fakeGate(0, { status: "pass" });
  assert.equal(runGoDoor(["--to", "check"], io(none.spawn, { RK_GATE: "/g", GITHUB_ACTIONS: "true" })), 2);
  assert.equal(none.calls.length, 0);
});

test("door: hosted compile reads the gate's final answer, not its pre-run queued status", () => {
  const env = { RK_GATE: "/g", GITHUB_ACTIONS: "true", GATE_HOME: "/tmp/h" };
  const pass = fakeGate(0, { ...compiled, status: "queued", final: "pass" });
  assert.equal(runGoDoor(["--to", "compile"], io(pass.spawn, env)), 0);
  const fail = fakeGate(1, { status: "queued", final: "fail" });
  assert.equal(runGoDoor(["--to", "compile"], io(fail.spawn, env)), 1);
});

test("door: hosted CI never reads or polls a request after the gate's exit 4: 2, nothing asked again", () => {
  const env = { RK_GATE: "/g", GITHUB_ACTIONS: "true", GATE_HOME: "/tmp/h" };
  for (const stage of SWITCHED_STAGES) {
    const g = scripted(["--to", stage], { run: [4, undefined, THIS_REQUEST], statuses: { r1: [{ status: "queued", jobs: [{ job: "j1", new: true }] }] }, env });
    assert.equal(g.code, 2, stage);
    assert.equal(g.calls.length, 1, "only the one gate ci call: no status read, no cancel");
    assert.equal(g.calls[0][1], "ci");
    assert.equal(g.statusReads.length, 0);
    assert.equal(g.cancels.length, 0);
    assert.match(g.text, /gave no answer in time; not asked again/);
  }
});

test("door: the gate's 3 (down), a refused list and a queued check are 2, never 0 or 3", () => {
  for (const [status, reply] of [[3, undefined], [2, { status: "bad-config", problems: ["x"] }], [0, { status: "queued", jobs: [{ job: "j" }] }], [0, undefined]]) {
    assert.equal(runGoDoor(["--to", "check"], io(fakeGate(status, reply).spawn)), 2, `gate exit ${status} ${JSON.stringify(reply)}`);
  }
});

// The gate's exit 4 prints only a sentence on stderr and no JSON (cli.go): the door reads the request id from it.
test("RK-01: a gate that gave no answer in time is read by its request id; the jobs it queued are cancelled and nothing is asked again", () => {
  // Class A still running: nothing can be cancelled, and the door says so.
  const checking = scripted(["--to", "compile"], { run: [4, undefined, THIS_REQUEST], statuses: { r1: [{ status: "checking" }] } });
  assert.equal(checking.code, 2);
  assert.equal(checking.runs.length, 1, "one request, never asked again");
  assert.equal(checking.statusReads.length, REQUEST_POLLS);
  assert.deepEqual(checking.slept, Array(REQUEST_POLLS - 1).fill(1000), "one second apart");
  assert.equal(checking.cancels.length, 0);
  assert.match(checking.text, /request r1: no answer yet: when last read \(`gate status r1`\) preflight was still running; nothing is cancelled, because the gate has no request-level cancel[^\n]*the request may still finish; not asked again/);
  // --to ci: the CLI's ask timed out from the send, the service answers nothing yet and may start CI later; the door says so and claims no cancel.
  const ciChecking = scripted(["--to", "ci"], { run: [4, undefined, THIS_REQUEST], statuses: { r1: [{ status: "checking" }] } });
  assert.equal(ciChecking.code, 2);
  assert.equal(ciChecking.cancels.length, 0);
  assert.match(ciChecking.text, /no answer yet/);
  assert.match(ciChecking.text, /CI may still start/);
  assert.doesNotMatch(ciChecking.text, /Class A is still running/);
  // The service finished just after the CLI gave up: its jobs that this request queued are cancelled, and only those.
  const late = scripted(["--to", "compile"], { run: [4, undefined, THIS_REQUEST], statuses: { r1: [{ status: "checking" }, { status: "queued", jobs: [{ job: "j1", new: true }, { job: "j2" }, { job: "j3", new: true }] }] } });
  assert.equal(late.code, 2);
  assert.equal(late.runs.length, 1);
  assert.equal(late.statusReads.length, 2, "it stops reading once there is an answer");
  assert.deepEqual(late.cancels, [["/opt/gate/gate", "cancel", "j1"], ["/opt/gate/gate", "cancel", "j3"]]);
  assert.match(late.text, /gate cancel j1: cancelled/);
  // No id on stderr: the door cannot read or cancel anything, and says so.
  const unknown = scripted(["--to", "check"], { run: [4, undefined, "something else\n"] });
  assert.equal(unknown.code, 2);
  assert.match(unknown.text, /request id unknown/);
  assert.equal(unknown.statusReads.length + unknown.cancels.length, 0);
  // A request that never answers does not outlast the budget: no read after the time is gone.
  const spent = scripted(["--to", "check"], { run: [4, undefined, THIS_REQUEST], takes: DOOR_BUDGET_S * 1000, statuses: { r1: [{ status: "checking" }] } });
  assert.equal(spent.code, 2);
  assert.equal(spent.statusReads.length, 1);
});

test("RK-01: a service reply of timeout cancels its own new jobs on a local --to ci, and asks no second run", () => {
  const timeout = { status: "timeout", to: "ci", repo: REPO, commit: SHA_A, jobs: [{ job: "j1", new: true }, { job: "j2", new: true }, { job: "j3" }] };
  const direct = scripted(["--to", "ci", "--commit", SHA_A], { run: [4, timeout] });
  assert.equal(direct.code, 2);
  assert.deepEqual(direct.cancels, [["/opt/gate/gate", "cancel", "j1"], ["/opt/gate/gate", "cancel", "j2"]], "j3 belongs to another request");
  assert.equal(direct.runs.length, 1);
  // The CLI gave up first and the service's reply, with status timeout, was written after.
  const viaStatus = scripted(["--to", "ci", "--commit", SHA_A], { run: [4, undefined, THIS_REQUEST], statuses: { r1: [{ status: "checking" }, timeout] } });
  assert.equal(viaStatus.code, 2);
  assert.deepEqual(viaStatus.cancels, direct.cancels);
  assert.equal(viaStatus.runs.length, 1);
  assert.deepEqual(viaStatus.calls.map((c) => c[1]).filter((c) => c === "run" || c === "ci" || c === "wait"), ["run"]);
  // A cancel that is answered "finished first" or not at all is reported, and is still 2.
  assert.match(scripted(["--to", "ci", "--commit", SHA_A], { run: [4, timeout], cancel: 1 }).text, /gate cancel j1: not cancelled: it had finished/);
  assert.match(scripted(["--to", "ci", "--commit", SHA_A], { run: [4, timeout], cancel: 4 }).text, /gate cancel j1: no answer in time/);
});

test("door: no gate on the host is 2 with nothing run, and refused flags are refused", () => {
  const g = fakeGate(0, { status: "pass" });
  assert.equal(runGoDoor(["--to", "check"], { ...io(g.spawn, { PATH: "" }), exists: () => false }), 2);
  // A tier the gate does not run is refused, not taken and dropped; a value that is no tier is named as such.
  const release = scripted(["--to", "check", "--rule-tier", "release"]);
  assert.equal(release.code, 2); assert.equal(release.calls.length, 0, "a release tier request starts nothing");
  assert.match(release.text, /^rightkit-gate: --rule-tier release is not supported by the door: /);
  const badTier = scripted(["--to", "check", "--rule-tier", "bad"]);
  assert.equal(badTier.code, 2); assert.equal(badTier.calls.length, 0);
  assert.match(badTier.text, /^rightkit-gate: --rule-tier must be compile or release, not "bad"$/);
  for (const flag of ["--no-broker", "--all-units-exception", "--worktree"]) assert.equal(runGoDoor(["--to", "check", flag, "x"], io(g.spawn)), 2, flag);
  assert.equal(g.calls.length, 0);
});

const WIN_LOCAL = "C:\\Users\\x\\AppData\\Local";
const WIN_GATE = `${WIN_LOCAL}\\RustRight\\bin\\gate.exe`;
const MAC_GATE = "/Users/x/Library/RustRight/bin/gate";
// The door as a host with real locating sees it: no managedGate injection, the spawn stub counting every call it gets.
function realDoor(env, { platform = "darwin", exists = () => true, version = versionOf(GATE_COMMIT), reply = checked } = {}) {
  const calls = [];
  const lines = [];
  const spawn = (cmd, args) => { calls.push([cmd, ...args]); return args[0] === "version" ? version : { status: 0, stdout: JSON.stringify(reply), stderr: "" }; };
  const code = runGoDoor(["--to", "check"], { cwd: REPO, env, platform, homedir: () => "/Users/x", exists, readFile: () => GATE_BYTES, spawn, out: (l) => lines.push(l), err: (l) => lines.push(l) });
  return { code, calls, text: lines.join("\n"), versions: calls.filter((c) => c[1] === "version"), runs: calls.filter((c) => c[1] === "run" || c[1] === "ci") };
}

test("RK-01: the managed gate is the RustRight folder's own: Windows %LOCALAPPDATA%, macOS ~/Library; PATH is never searched", () => {
  assert.deepEqual(locateManagedGate({ env: { LOCALAPPDATA: WIN_LOCAL }, platform: "win32", exists: (p) => p === WIN_GATE }), { gate: WIN_GATE });
  assert.deepEqual(locateManagedGate({ env: {}, platform: "darwin", exists: (p) => p === MAC_GATE, homedir: () => "/Users/x" }), { gate: MAC_GATE });
  // A gate on PATH only is not installed.
  for (const [platform, name] of [["win32", "gate.exe"], ["darwin", "gate"]]) {
    const onPath = [path.join("/a", name), path.join("/b", name)];
    const found = locateManagedGate({ env: { PATH: ["/a", "/b"].join(path.delimiter), Path: ["/a", "/b"].join(path.delimiter), LOCALAPPDATA: WIN_LOCAL }, platform, exists: (p) => onPath.includes(p), homedir: () => "/Users/x" });
    assert.equal(found.gate, undefined, platform);
    assert.match(found.problem, /^the RustRight gate is not installed on this host \(looked for /, platform);
    assert.match(found.problem, /PATH is not searched/);
  }
  // The folder is named in the refusal, so a host that keeps the gate elsewhere sees where the door looked.
  assert.ok(locateManagedGate({ env: { LOCALAPPDATA: WIN_LOCAL }, platform: "win32", exists: () => false }).problem.includes(WIN_GATE));
  // Any other host has no managed folder and looks at nothing.
  const linux = locateManagedGate({ env: { PATH: "/usr/bin" }, platform: "linux", exists: () => { throw new Error("looked"); } });
  assert.match(linux.problem, /^the RustRight gate is not installed on this host \(linux has no managed gate folder/);
});

test("RK-01: RK_GATE is refused on a local host, and is honoured on hosted CI only for the gate built under RUNNER_TEMP/gate-bin", () => {
  assert.match(locateManagedGate({ env: { RK_GATE: MAC_GATE }, platform: "darwin", exists: () => true, homedir: () => "/Users/x" }).problem, /^RK_GATE is not honoured on a managed host/);
  const hosted = (over) => ({ GITHUB_ACTIONS: "true", GATE_HOME: path.resolve("/runner/home"), RUNNER_TEMP: path.resolve("/runner/tmp"), RK_GATE: path.join(path.resolve("/runner/tmp"), "gate-bin", "gate"), ...over });
  assert.deepEqual(locateManagedGate({ env: hosted(), platform: process.platform, exists: () => true }), { gate: hosted().RK_GATE });
  // Hosted without GATE_HOME, or GITHUB_ACTIONS not the word true, is not hosted CI.
  for (const over of [{ GATE_HOME: undefined }, { GATE_HOME: "" }, { GITHUB_ACTIONS: "1" }, { GITHUB_ACTIONS: undefined }]) {
    assert.match(locateManagedGate({ env: hosted(over), platform: process.platform, exists: () => true }).problem, /^RK_GATE is not honoured on a managed host/, JSON.stringify(over));
  }
  // Outside RUNNER_TEMP/gate-bin: another folder, a folder that only starts like it, a deeper one, or no RUNNER_TEMP.
  const tmp = path.resolve("/runner/tmp");
  for (const over of [{ RK_GATE: path.join(tmp, "other", "gate") }, { RK_GATE: path.join(tmp, "gate-bin2", "gate") }, { RK_GATE: path.join(tmp, "gate-bin", "sub", "gate") }, { RK_GATE: path.resolve("/opt/gate/gate") }, { RUNNER_TEMP: undefined }]) {
    assert.match(locateManagedGate({ env: hosted(over), platform: process.platform, exists: () => true }).problem, /is not under RUNNER_TEMP\/gate-bin/, JSON.stringify(over));
  }
  // A named gate that is not there is not installed, and is not replaced by the folder's.
  const gone = locateManagedGate({ env: hosted(), platform: process.platform, exists: (p) => p !== hosted().RK_GATE });
  assert.equal(gone.gate, undefined);
  assert.match(gone.problem, /does not exist; the RustRight gate is not installed on this host/);
});

test("RK-01: through the door a local RK_GATE, a gate on PATH only and a linux host are 2 with the gate never started", () => {
  const local = realDoor({ RK_GATE: MAC_GATE, PATH: "/Users/x/bin" });
  assert.equal(local.code, 2);
  assert.match(local.text, /^rightkit-gate: RK_GATE is not honoured on a managed host/);
  assert.equal(local.calls.length, 0, "nothing was spawned, not even for its version");
  const onPath = realDoor({ PATH: "/usr/local/bin" }, { exists: (p) => p === "/usr/local/bin/gate" });
  assert.equal(onPath.code, 2);
  assert.match(onPath.text, /the RustRight gate is not installed on this host/);
  assert.equal(onPath.calls.length, 0);
  const linux = realDoor({ PATH: "/usr/bin" }, { platform: "linux" });
  assert.equal(linux.code, 2);
  assert.match(linux.text, /linux has no managed gate folder/);
  assert.equal(linux.calls.length, 0);
  // The managed gate is found, asked its version once, and run.
  const good = realDoor({ PATH: "" }, { exists: (p) => p === MAC_GATE });
  assert.equal(good.code, 0, good.text);
  assert.deepEqual(good.versions, [[MAC_GATE, "version"]]);
  assert.equal(good.runs.length, 1);
  assert.equal(good.runs[0][0], MAC_GATE);
  // Hosted CI: the gate the pipeline built, named by RK_GATE, is run as `gate ci`.
  const tmp = path.resolve("/runner/tmp");
  const built = path.join(tmp, "gate-bin", "gate");
  const hosted = realDoor({ RK_GATE: built, GITHUB_ACTIONS: "true", GATE_HOME: path.resolve("/runner/home"), RUNNER_TEMP: tmp }, { platform: process.platform, reply: { ...checked, final: "pass" } });
  assert.equal(hosted.code, 0, hosted.text);
  assert.equal(hosted.runs[0][0], built);
  assert.equal(hosted.runs[0][1], "ci");
});

test("S4: a gate at the minimum version or later runs, whatever its commit or its bytes", () => {
  const said = (line) => ({ status: 0, stdout: `${line}\n`, stderr: "" });
  for (const version of [versionOf(GATE_COMMIT), versionOf("a".repeat(40)), said(`simple-gate 0.6.0 ${"b".repeat(40)}`), said("simple-gate 0.5.0"), said("simple-gate 1.0.0"), said("simple-gate 0.10.0")]) {
    const door = realDoor({ PATH: "" }, { exists: (p) => p === MAC_GATE, version });
    assert.equal(door.code, 0, `${JSON.stringify(version)}: ${door.text}`);
    assert.equal(door.runs.length, 1);
  }
  // The program's bytes are reported, never compared: another build of an accepted version runs.
  const lines = [];
  const code = runGoDoor(["--to", "check"], { cwd: REPO, env: { PATH: "" }, platform: "darwin", homedir: () => "/Users/x", exists: (p) => p === MAC_GATE, readFile: () => Buffer.from("another build of the gate"),
    spawn: (cmd, args) => (args[0] === "version" ? versionOf(GATE_COMMIT) : { status: 0, stdout: JSON.stringify(checked), stderr: "" }), out: (l) => lines.push(l), err: (l) => lines.push(l) });
  assert.equal(code, 0, lines.join("\n"));
  assert.ok(!lines.join("\n").includes(GATE_SHA256));
});

// The title is the one docs/gate-acceptance's ledger (L9) names; the rule is now the minimum version, not a commit (S4).
test("RK-01: a gate that is not the pinned commit, or does not say, is 2 with gate version the only call", () => {
  assert.equal(MIN_GATE_VERSION, "0.5.0");
  const rows = [
    [{ status: 0, stdout: "simple-gate 0.4.9\n", stderr: "" }, /^rightkit-gate: the installed gate is 0\.4\.9, the door needs 0\.5\.0 or later: upgrade it \(RustRight qualification-gate\/INSTALL\.md\); nothing ran$/],
    [{ status: 0, stdout: `simple-gate 0.4.9 ${GATE_COMMIT}\n`, stderr: "" }, /the installed gate is 0\.4\.9, the door needs 0\.5\.0 or later: upgrade it/],
    [{ status: 0, stdout: `simple-gate 0.5.0 ${GATE_COMMIT} with changes not committed\n`, stderr: "" }, /the installed gate is ".*with changes not committed", the door needs /],
    [{ status: 0, stdout: "simple-gate 0.5.0 unknown (built without its commit: go build in the repository, or -ldflags -X main.commit=<sha>)\n", stderr: "" }, /the installed gate is ".*unknown \(built without its commit/],
    [{ status: 0, stdout: `simple-gate 0.5.0 ${GATE_COMMIT.slice(0, 39)}\n`, stderr: "" }, /the installed gate is ".*", the door needs/],
    [{ status: 0, stdout: `simple-gate 0.5.0 ${GATE_COMMIT.toUpperCase()}\n`, stderr: "" }, /the installed gate is ".*", the door needs/],
    [{ status: 0, stdout: `simple-gate 0.5 ${GATE_COMMIT}\n`, stderr: "" }, /the installed gate is ".*", the door needs/],
    [{ status: 0, stdout: "", stderr: "" }, /the installed gate is "", the door needs/],
    [{ status: 1, stdout: `simple-gate 0.5.0 ${GATE_COMMIT}\n`, stderr: "" }, /version could not be read \(gate version exited 1, /],
    [{ status: 3, stdout: "", stderr: "" }, /version could not be read \(gate version exited 3, /],
    [{ status: null, stdout: "", stderr: "", error: Object.assign(new Error("spawn"), { code: "ENOENT" }) }, /could not be asked its version \(ENOENT\); nothing ran/],
  ];
  for (const [version, message] of rows) {
    const door = realDoor({ PATH: "" }, { exists: (p) => p === MAC_GATE, version });
    assert.equal(door.code, 2, JSON.stringify(version));
    assert.match(door.text, message);
    assert.match(door.text, /nothing ran/);
    assert.deepEqual(door.calls, [[MAC_GATE, "version"]], "only the version was asked, so no `gate run` or `gate ci` call");
    assert.equal(door.runs.length, 0);
  }
});

test("RK-01: the pinned gate is run, and one line says its commit and the sha256 of its program", () => {
  const door = realDoor({ PATH: "" }, { exists: (p) => p === MAC_GATE });
  assert.equal(door.code, 0, door.text);
  assert.ok(door.text.split("\n").includes(`rightkit-gate: the RustRight gate: commit ${GATE_COMMIT}, ${MAC_GATE} sha256 ${GATE_SHA256}`), door.text);
  assert.equal(door.text.split("\n").filter((l) => IDENTITY_LINE.test(l)).length, 1);
  // The file that cannot be read cannot be named, so nothing runs.
  const lines = [];
  const calls = [];
  const code = runGoDoor(["--to", "check"], { cwd: REPO, env: {}, platform: "darwin", homedir: () => "/Users/x", exists: () => true, readFile: () => { throw Object.assign(new Error("denied"), { code: "EACCES" }); }, spawn: (cmd, args) => { calls.push(args[0]); return args[0] === "version" ? versionOf(GATE_COMMIT) : { status: 0, stdout: "{}", stderr: "" }; }, out: (l) => lines.push(l), err: (l) => lines.push(l) });
  assert.equal(code, 2);
  assert.deepEqual(calls, ["version"]);
  assert.match(lines.join("\n"), /cannot be read to be hashed \(EACCES\); nothing ran/);
});

test("RK-01: the door takes only the flags it acts on; every other token is 2 with the gate never asked", () => {
  const rows = [
    ...["--unit", "--units-file", "--changed", "--base", "--receipt-dir", "--receipt-out", "--platform", "--nonce"].flatMap((f) => [[f, "x"], [`${f}=x`]]),
    ["--unit", "cargo:x"], ["--bogus"], ["--bogus", "x"], ["--full-a"], ["--scope", "x"], ["--only", "eol-policy"], ["--class-a"], ["--snapshot", "s"], ["--json=x"], ["--json", "--json"], ["--timeout", "5"], ["--all"],
    ["--receipt-out", "f"], ["x"], ["-x"], ["--"],
    ["--commit"], ["--commit", ""], ["--commit="], ["--commit", "--json"], ["--repo"], ["--workspace"], ["--workspace", "--commit", "abc"],
    ["--commit", "a", "--commit", "b"], ["--commit=a", "--commit", "b"], ["--repo", "/a", "--repo=/b"], ["--to", "check"], ["--rule-tier", "release", "--rule-tier", "release"],
  ];
  for (const row of rows) {
    const g = scripted(["--to", "check", ...row]);
    assert.equal(g.code, 2, row.join(" "));
    assert.equal(g.calls.length, 0, `${row.join(" ")}: nothing is started`);
    assert.match(g.text, /^rightkit-gate: \S+/, row.join(" "));
  }
  const retired = scripted(["--to", "compile", "--unit", "cargo:x"]);
  assert.match(retired.text, /^rightkit-gate: --unit is not supported by the door; pass --workspace <id> \(a root crate is `crate-<name>`, made by the owner step list: splitRootByCrate in packages\/release\/gate\/scan-steps\.mjs; any other id is a workspace of the repository's gate\.json\), or nothing for the whole commit$/);
  assert.match(scripted(["--to", "check", "--full-a"]).text, /^rightkit-gate: --full-a is not supported by the door$/);
  assert.match(scripted(["--to", "check", "stray"]).text, /^rightkit-gate: stray is not supported by the door$/);
  for (const stage of ["compile", "ci"]) {
    const tier = scripted(["--to", stage, "--rule-tier", "release"]);
    assert.equal(tier.code, 2, stage);
    assert.equal(tier.calls.length, 0, `${stage}: nothing is started`);
    assert.match(tier.text, new RegExp(`^rightkit-gate: --rule-tier is not supported by the door with --to ${stage}$`));
  }
  for (const flag of ["--no-broker", "--all-units-exception", "--worktree"]) {
    const refused = scripted(["--to", "check", flag]);
    assert.equal(refused.code, 2, flag);
    assert.match(refused.text, new RegExp(`^rightkit-gate: ${flag} is refused: `));
    assert.equal(refused.calls.length, 0);
  }
  // An unsupported stage is still named as that, whatever else was typed.
  const stage = scripted(["--to", "package", "--platform", "win", "--app-dir", "x"]);
  assert.equal(stage.code, 2);
  assert.match(stage.text, /unsupported stage --to package/);
  // What the door does take, in both spellings: the gate is given the same request.
  const spelled = scripted(["--to=check", "--repo=/other", "--commit=abc", "--rule-tier", "compile"]);
  assert.equal(spelled.code, 0, spelled.text);
  assert.deepEqual(spelled.calls[0], ["/opt/gate/gate", "run", path.resolve("/other"), "--to", "check", "--commit", "abc", "--json", "--timeout", String(DOOR_BUDGET_S)]);
});

test("T75: the entry exports nothing and the old controller is gone; the check and install-hook routes live outside it (RK-02)", async () => {
  const gateFile = await import("../bin/rightkit-gate.mjs");
  assert.deepEqual(Object.keys(gateFile), [], "the entry exports nothing: it routes");
  assert.equal(fs.existsSync(new URL("./legacy-main.mjs", import.meta.url)), false, "gate/legacy-main.mjs is deleted");
  const { checkAnsweredWithoutGate, ruleTierProblem, runCheck } = await import("./check-args.mjs");
  assert.equal(typeof runCheck, "function");
  assert.equal(checkAnsweredWithoutGate(["--list"]), true);
  assert.equal(checkAnsweredWithoutGate(["--rule-tier", "bad"]), true);
  assert.equal(checkAnsweredWithoutGate(["--commit", "HEAD"]), false);
  assert.equal(ruleTierProblem(["--rule-tier", "release"], () => "release"), "rightkit-gate: --rule-tier release is not supported by the door: the gate runs preflight at the compile tier; nothing ran");
  assert.equal(checkAnsweredWithoutGate(["--rule-tier", "release"]), true);
  assert.equal(ruleTierProblem(["--rule-tier", "compile"], () => "compile"), null);
  const door = await import("../door.mjs");
  assert.equal(typeof door.requireDoor, "function", "ScrapeRight imports requireDoor");
  // --config and --app-root say where the app is; they are turned into --repo by the check route and never reach the door, which refuses them.
  const { withoutAppLocation } = await import("./check-args.mjs");
  assert.deepEqual(withoutAppLocation(["--config", "a/b.json", "--commit", "x", "--app-root=/app"]), { rest: ["--commit", "x"], located: true });
  assert.deepEqual(withoutAppLocation(["--commit", "x"]), { rest: ["--commit", "x"], located: false });
});

test("RK-01: every --workspace is forwarded as given and in order, to the gate that validates it; the old crate mapping is gone", () => {
  const compile = scripted(["--to", "compile", "--workspace", "crate-x", "--workspace=app", "--commit", "abc"], { run: [0, compiled] });
  assert.equal(compile.code, 0, compile.text);
  assert.deepEqual(compile.calls[0], ["/opt/gate/gate", "run", REPO, "--to", "build", "--commit", "abc", "--json", "--workspace", "crate-x", "--workspace", "app", "--timeout", String(DOOR_BUDGET_S)]);
  const check = scripted(["--to", "check", "--workspace", "w1"]);
  assert.deepEqual(check.calls[0].slice(8), ["--workspace", "w1", "--timeout", String(DOOR_BUDGET_S)]);
  assert.deepEqual(scripted(["--to", "compile"]).calls[0].slice(8), ["--timeout", String(DOOR_BUDGET_S)], "no workspace is the whole commit");
});

test("RK-01: --to ci with a --workspace is refused, so a request for a workspace is never widened to the whole CI workflow", () => {
  for (const env of [undefined, { RK_GATE: "/g", GITHUB_ACTIONS: "true", GATE_HOME: "/tmp/h" }]) {
    const ci = scripted(["--to", "ci", "--workspace", "crate-x"], { env });
    assert.equal(ci.code, 2);
    assert.equal(ci.calls.length, 0);
    assert.match(ci.text, /--to ci: the CI workflow runs the whole commit; it cannot be limited to a workspace/);
  }
});

test("RK-01: the gate's own error reaches the person: an unknown workspace is said, not only 'error'", () => {
  const unknown = scripted(["--to", "compile", "--workspace", "crate-x"], { run: [2, { status: "error", error: "unknown workspace: crate-x" }] });
  assert.equal(unknown.code, 2);
  assert.match(unknown.text, /^rightkit-gate: --to compile: error: unknown workspace: crate-x$/m);
  const both = scripted(["--to", "check"], { run: [2, { status: "bad-config", error: "no such commit", problems: ["p1", "p2"] }] });
  assert.match(both.text, /--to check: bad-config: no such commit; p1; p2/);
  const reason = scripted(["--to", "check"], { run: [2, { status: "refused", reason: "the programs the steps need are not on this machine" }] });
  assert.match(reason.text, /refused: the programs the steps need are not on this machine/);
});

test("a commit that fails the machine's standard check is the code's failure, whichever gate command answered; other refusals stay refusals", () => {
  // r22 run 49441983529 (macOS): `gate ci` refused the commit "not-admitted: the standard check did not pass" with exit 2,
  // where `gate run` exits 1 for the same answer; the native journey asks exit 1 for a broken standard field.
  const admission = { checks: [{ id: "standard", status: "fail", log: "/h/logs/standard.log", tail: "$ gate-standard\nP1 Cargo.toml: [profile.release] sets strip = \"none\"" }] };
  const notAdmitted = { status: "refused", error: "not-admitted: the standard check did not pass on this commit; nothing the app supplies was run", admission };
  for (const code of [1, 2]) {
    const r = scripted(["--to", "compile"], { run: [code, notAdmitted] });
    assert.equal(r.code, 1, r.text);
    assert.match(r.text, /--to compile: the code failed: standard \(log \/h\/logs\/standard\.log\): not-admitted/);
    assert.match(r.text, /P1 Cargo\.toml/);
  }
  const floor = scripted(["--to", "compile"], { run: [2, { status: "refused", error: "not-admitted: /x/gate-standard is not the program the floor pins (sha256 ab, <nil>)" }] });
  assert.equal(floor.code, 2, floor.text);
  const none = scripted(["--to", "compile"], { run: [2, { status: "refused", error: "not-admitted: the step list carries no standard check pinned by this machine's floor" }] });
  assert.equal(none.code, 2, none.text);
});

test("RK-01: queued jobs are waited for with exactly the time that is left, and one budget covers run and wait", () => {
  const queued = { ...compiled, status: "queued", jobs: [{ job: "j1", workspace: "root", new: true }] };
  const w = scripted(["--to", "compile", "--commit", "abc"], { run: [0, queued], takes: 100 * 1000 });
  assert.equal(w.code, 0, w.text);
  assert.deepEqual(w.calls[0].slice(-2), ["--timeout", String(DOOR_BUDGET_S)]);
  assert.deepEqual(w.waits, [["/opt/gate/gate", "wait", "j1", "--timeout", String(DOOR_BUDGET_S - 100)]], "the wait gets what the run left, not a clock of its own");
  // Whatever the stage, `gate run` is given the budget less what has already passed.
  for (const stage of SWITCHED_STAGES) {
    let tick = 0;
    const g = fakeGate(0, { status: stage === "ci" ? "queued" : "pass" });
    runGoDoor(["--to", stage, "--commit", SHA_A], { ...io(g.spawn), now: () => (tick++ === 0 ? 0 : 5000), sleep: () => {} });
    assert.deepEqual(g.calls[0].slice(-2), ["--timeout", String(DOOR_BUDGET_S - 5)], stage);
  }
  // A run that took the whole budget leaves no wait: nothing is waited for or asked again, and its own job is cancelled.
  const spent = scripted(["--to", "compile"], { run: [0, queued], takes: DOOR_BUDGET_S * 1000 });
  assert.equal(spent.code, 2);
  assert.equal(spent.waits.length, 0);
  assert.equal(spent.runs.length, 1);
  assert.deepEqual(spent.cancels, [["/opt/gate/gate", "cancel", "j1"]]);
  assert.match(spent.text, /budget was used before the wait began/);
  // A job the gate gave this request, a wait with no job, and an empty list.
  const empty = scripted(["--to", "compile"], { run: [0, { ...compiled, status: "queued", jobs: [] }] });
  assert.equal(empty.code, 2);
  assert.deepEqual(empty.calls.map((c) => c[1]), ["run"], "an empty list is 2 with no wait");
});

test("RK-01: a wait that runs out cancels this request's pending new jobs, and only those", () => {
  const queued = { ...compiled, status: "queued", jobs: [{ job: "j1", new: true }, { job: "j2", new: true }, { job: "j3" }] };
  const late = scripted(["--to", "compile"], { run: [0, queued], wait: [4, "still waiting on: j1 j3\n"] });
  assert.equal(late.code, 2);
  assert.deepEqual(late.cancels, [["/opt/gate/gate", "cancel", "j1"]], "j2 finished; j3 is another request's");
  assert.match(late.text, /gate cancel j1: cancelled/);
  assert.equal(late.runs.length, 1);
  // The gate named none: every job this request queued is cancelled, and a finished one answers that it was.
  const unnamed = scripted(["--to", "compile"], { run: [0, queued], wait: [4], cancel: 1 });
  assert.equal(unnamed.code, 2);
  assert.deepEqual(unnamed.cancels.map((c) => c[2]), ["j1", "j2"]);
  // A job that failed is not a timeout: nothing is cancelled.
  const failed = scripted(["--to", "compile"], { run: [0, queued], wait: [1], statuses: { j1: [{ status: "fail" }], j2: [{ status: "pass" }], j3: [{ status: "pass" }] } });
  assert.equal(failed.code, 1);
  assert.equal(failed.cancels.length, 0);
});

test("RK-01: after gate wait exits 1, each job's status decides: fail is 1; cancelled, refused, unknown and unreadable are 2; wait's 0 is the only pass", () => {
  const queued = { ...compiled, status: "queued", jobs: [{ job: "j1", new: true }, { job: "j2", new: true }] };
  const after = (statuses) => scripted(["--to", "compile"], { run: [0, queued], wait: [1], statuses });
  assert.equal(after({ j1: [{ status: "pass" }], j2: [{ status: "fail" }] }).code, 1);
  assert.equal(after({ j1: [{ status: "fail" }], j2: [{ status: "cancelled" }] }).code, 1, "a failed job is the code failing, whatever else happened");
  for (const state of ["cancelled", "refused", "unknown"]) {
    const g = after({ j1: [{ status: "pass" }], j2: [{ status: state }] });
    assert.equal(g.code, 2, state);
    assert.match(g.text, new RegExp(`not a pass: gate wait exited 1; j1 pass, j2 ${state}`));
  }
  assert.equal(after({ j1: [{ state: "fail" }], j2: [{ status: "pass" }] }).code, 1, "a job answered by state is read too");
  const unreadable = after({ j1: [{ status: "pass" }] });
  assert.equal(unreadable.code, 2);
  assert.match(unreadable.text, /j2 unreadable/);
  assert.equal(after({ j1: [{ status: "pass" }], j2: [{ status: "pass" }] }).code, 2, "wait said 1: not a pass, whatever the statuses say");
  assert.equal(after({}).statusReads.length, 2);
  assert.equal(scripted(["--to", "compile"], { run: [0, queued], wait: [0] }).code, 0);
});

test("RK-01: a request another holds is waited for, never asked again, and its jobs are never cancelled", () => {
  const busy = { status: "busy", busy: [{ workspace: "root", job: "j9", state: "running", commit: SHA_A }] };
  const pass = scripted(["--to", "compile", "--commit", SHA_A], { runSeq: [[2, busy], [0, compiled]], wait: [0] });
  assert.equal(pass.code, 0, pass.text);
  assert.equal(pass.runs.length, 2, "held job passed: the gate is asked again for the rest, which the stand-in passes");
  assert.deepEqual(pass.waits, [["/opt/gate/gate", "wait", "j9", "--timeout", String(DOOR_BUDGET_S)]]);
  assert.match(pass.text, /held by another request: job j9 \(workspace root, running, commit a{40}\)/);
  const timeout = scripted(["--to", "compile", "--commit", SHA_A], { run: [2, busy], wait: [4, "still waiting on: j9\n"] });
  assert.equal(timeout.code, 2);
  assert.equal(timeout.cancels.length, 0, "the job is the other request's");
  assert.match(timeout.text, /belong to another request and are not cancelled/);
  const failed = scripted(["--to", "compile", "--commit", SHA_A], { run: [2, busy], wait: [1], statuses: { j9: [{ status: "fail" }] } });
  assert.equal(failed.code, 1);
  // For --to ci the held job's pass starts no CI run for this request, so it is not a pass.
  const ci = scripted(["--to", "ci", "--commit", SHA_A], { run: [2, busy], wait: [0] });
  assert.equal(ci.code, 2);
  assert.equal(ci.waits.length, 1);
  assert.match(ci.text, /started no CI run, so this is not a pass/);
  // busy with no job to wait on is plain 2.
  const none = scripted(["--to", "compile"], { run: [2, { status: "busy", busy: [] }] });
  assert.equal(none.code, 2);
  assert.equal(none.waits.length, 0);
});

test("R3: after the held jobs pass the door asks the gate again, and only the gate's own pass is 0 (two workspaces, one held, one todo)", () => {
  const busy = { status: "busy", busy: [{ workspace: "ws-held", job: "j9", state: "running", commit: SHA_A }] };
  const argv = ["--to", "compile", "--commit", SHA_A];
  // The stand-in gate: the first ask drops ws-todo (busy), the second ask for the same commit and stage passes it.
  const pass = scripted(argv, { runSeq: [[2, busy], [0, compiled]], wait: [0] });
  assert.equal(pass.code, 0, pass.text);
  assert.deepEqual(pass.calls.map((c) => c[1]), ["run", "wait", "run"], "ask, wait for the held job, ask again");
  assert.deepEqual(pass.runs[1].slice(0, 7), pass.runs[0].slice(0, 7), "the same commit and stage");
  // The second ask is not a pass: the door is not 0 however the held job ended.
  const fail = scripted(argv, { runSeq: [[2, busy], [1, { status: "class-a-failed", class_a: { checks: [{ id: "x", status: "fail" }] } }]], wait: [0] });
  assert.equal(fail.code, 1);
  assert.equal(fail.runs.length, 2);
  const refused = scripted(argv, { runSeq: [[2, busy], [2, { status: "bad-config", problems: ["x"] }]], wait: [0] });
  assert.equal(refused.code, 2);
  // The second ask queues the other workspace's job: it is waited for too.
  const queued = scripted(argv, { runSeq: [[2, busy], [0, { ...compiled, status: "queued", jobs: [{ job: "j10", new: true }] }]], wait: [0] });
  assert.equal(queued.code, 0, queued.text);
  assert.deepEqual(queued.waits.map((w) => w[2]), ["j9", "j10"]);
  // The held job fails: the second ask is never made.
  const heldFailed = scripted(argv, { runSeq: [[2, busy], [0, compiled]], wait: [1], statuses: { j9: [{ status: "fail" }] } });
  assert.equal(heldFailed.code, 1);
  assert.equal(heldFailed.runs.length, 1, "no second ask after a held job failed");
  // A gate that keeps answering busy is asked a bounded number of times and is never 0.
  const always = scripted(argv, { runSeq: [[2, busy]], wait: [0] });
  assert.equal(always.code, 2);
  assert.equal(always.runs.length, MAX_ASKS);
  assert.match(always.text, /said busy 5 times; not a pass/);
});

test("RK-01: a compile with no gate installed is 2 with nothing run, and never falls back to the old gate", () => {
  const g = fakeGate(0, { status: "pass" });
  assert.equal(runGoDoor(["--to", "compile", "--workspace", "crate-x"], { ...io(g.spawn, { PATH: "" }), exists: () => false }), 2);
  assert.equal(g.calls.length, 0);
});

// bogusyogi/rightkit#2245. The answers below are the ones the gate sends (rustright qualification-gate at 35e390f:
// service.go finishServiceCI, cli.go cmdCI, dispatch.go DispatchRecord), not ones written to suit the door.
const SHA_B = "b".repeat(40);
const RUN = "01797006195202780000-a1b2c3";
const startRecord = (over = {}) => ({ status: "dispatched", run_id: RUN, workflow_run_id: 7, binding: "refs/rightkit-gate-starts/" + RUN, commit: SHA_A, tree: "c".repeat(40), workflow: "ci.yml", ref: "main", seconds: 1.2, written_at: 1797006195.2, ...over });
const serviceAnswer = (dispatch = startRecord(), over = {}) => ({ status: "pass", to: "ci", class_a: preflight, repo: REPO, commit: SHA_A, jobs: [{ job: "j1" }], job_results: [{ job: "j1", status: "pass" }], ...(dispatch ? { dispatch } : {}), ...over });
const ghRun = (over = {}) => ({ id: 7, event: "workflow_dispatch", path: ".github/workflows/ci.yml", html_url: "https://github.com/o/r/actions/runs/7", head_sha: SHA_A, status: "completed", conclusion: "success", run_attempt: 1, name: `rightkit-shared-ci ${RUN}`, display_title: `rightkit-shared-ci ${RUN}`, ...over });
const QUERY = `repos/o/r/actions/workflows/ci.yml/runs?event=workflow_dispatch&head_sha=${SHA_A}&per_page=100`;

// lists: what each read of the runs returns, the last one repeated; null is a read that fails.
function ciDoor({ gate = [0, serviceAnswer()], gateTakesMs = 0, lists = [[ghRun()]], origin = "https://github.com/o/r.git", argv = ["--to", "ci", "--commit", SHA_A], env } = {}) {
  const calls = [];
  const slept = [];
  const lines = [];
  let clock = 1000;
  let read = 0;
  const spawn = (cmd, args) => {
    calls.push([cmd, ...args]);
    if (cmd === "git") return { status: 0, stdout: `${origin}\n`, stderr: "" };
    if (cmd === "gh") {
      const list = lists[Math.min(read++, lists.length - 1)];
      return list === null ? { status: 1, stdout: "", stderr: "HTTP 502: Bad Gateway" } : { status: 0, stdout: JSON.stringify({ total_count: list.length, workflow_runs: list }), stderr: "" };
    }
    clock += gateTakesMs;
    return { status: gate[0], stdout: JSON.stringify(gate[1]), stderr: "" };
  };
  const code = runGoDoor(argv, { ...io(spawn, env), now: () => clock, sleep: (ms) => { slept.push(ms); clock += ms; }, out: (l) => lines.push(l), err: (l) => lines.push(l) });
  return { code, calls, slept, lines, reads: calls.filter((c) => c[0] === "gh"), text: lines.join("\n") };
}
const onlyReads = (door) => door.calls.every((c) => (c[0] === "gh" && c[1] === "api" && c.length === 3) || c[0] === "git" || c[1] === "run" || c[1] === "ci");

test("ci-only asks once for preflight then CI, without local work or a workspace", () => {
  const argv = ["--to", "ci-only", "--commit", SHA_A];
  const answer = serviceAnswer(startRecord(), { to: "ci-only", status: "dispatched", jobs: [], job_results: [] });
  const green = ciDoor({ argv, gate: [0, answer] });
  assert.equal(green.code, 0, green.text);
  assert.match(green.text, /--to ci-only: pass/);
  assert.deepEqual(green.calls.filter(([cmd]) => cmd === MANAGED), [
    [MANAGED, "run", REPO, "--to", "ci-only", "--commit", SHA_A, "--json", "--timeout", String(DOOR_BUDGET_S)],
  ]);
  assert.equal(ciDoor({ argv, gate: [0, answer], lists: [[ghRun({ conclusion: "failure" })]] }).code, 1);
  const narrow = ciDoor({ argv: [...argv, "--workspace", "app"] });
  assert.equal(narrow.code, 2);
  assert.deepEqual(narrow.calls, []);
  for (const extra of [{ jobs: [{ job: "unexpected" }] }, { go_qa: [{ status: "pass" }] }, { status: "busy" }, { to: "ci" }, { class_a: null }, { class_a: { status: "fail" } }]) {
    const bad = ciDoor({ argv, gate: [0, { ...answer, ...extra }] });
    assert.equal(bad.code, 2, bad.text);
    assert.equal(bad.calls.length, 1);
  }
});

test("a matching title and SHA cannot stand in for the bound workflow run", () => {
  for (const over of [{ id: 8 }, { event: "push" }, { path: ".github/workflows/other.yml" }]) {
    const result = ciDoor({ lists: [[ghRun(over)]] });
    assert.equal(result.code, 2, result.text);
  }
  for (const over of [{ workflow_run_id: undefined }, { binding: "refs/rightkit-gate-starts/wrong" }]) {
    const result = ciDoor({ gate: [0, serviceAnswer(startRecord(over))] });
    assert.equal(result.code, 2, result.text);
    assert.equal(result.reads.length, 0);
  }
});

test("#2245: the gate's answer to --to ci (pass, with the start in dispatch) is a pass only when that run concludes success", () => {
  const running = ghRun({ status: "in_progress", conclusion: null });
  const green = ciDoor({ lists: [[], [running], [ghRun()]] });
  assert.equal(green.code, 0, green.text);
  assert.deepEqual(green.calls[0], ["/opt/gate/gate", "run", REPO, "--to", "ci", "--commit", SHA_A, "--json", "--timeout", String(DOOR_BUDGET_S)]);
  assert.deepEqual(green.reads, [["gh", "api", QUERY], ["gh", "api", QUERY], ["gh", "api", QUERY]], "the run is read until it has concluded");
  assert.deepEqual(green.slept, [CI_POLL_S * 1000, CI_POLL_S * 1000]);
  assert.match(green.text, /concluded success/);

  const red = ciDoor({ lists: [[ghRun({ conclusion: "failure" })]] });
  assert.equal(red.code, 1, "a run that failed is the code failing");
  assert.match(red.text, /CI failed: https:\/\/github\.com\/o\/r\/actions\/runs\/7/);

  const neverDone = ciDoor({ lists: [[running]] });
  assert.equal(neverDone.code, 2, "a run that is only started is never a pass");
  assert.ok(neverDone.reads.length > 1);
});

test("#2245: any other conclusion, a run on another commit, two runs with the id and a run that never appears are 2", () => {
  for (const conclusion of ["cancelled", "timed_out", "skipped", "neutral", "action_required", "stale", null]) {
    assert.equal(ciDoor({ lists: [[ghRun({ conclusion })]] }).code, 2, `conclusion ${conclusion}`);
  }
  const moved = ciDoor({ lists: [[ghRun({ head_sha: SHA_B })]] });
  assert.equal(moved.code, 2);
  assert.match(moved.text, new RegExp(`is on ${SHA_B}, not ${SHA_A}`));
  const twice = ciDoor({ lists: [[ghRun(), ghRun({ id: 8 })]] });
  assert.equal(twice.code, 2);
  assert.match(twice.text, /2 runs carry the request id .* \(7, 8\)/);
  assert.equal(twice.reads.length, 1, "two runs with the id are refused at once, neither is taken");

  // Another request's green run on the same commit is not this request's run, and neither is one whose id only
  // starts with this one.
  const others = [ghRun({ id: 5, name: "rightkit-shared-ci 01797000000000000000-ffffff", display_title: "rightkit-shared-ci 01797000000000000000-ffffff" }), ghRun({ id: 6, name: `rightkit-shared-ci ${RUN}9`, display_title: `rightkit-shared-ci ${RUN}9` }), ghRun({ id: 4, name: "rightkit-shared-ci workflow_dispatch", display_title: "rightkit-shared-ci workflow_dispatch" })];
  const absent = ciDoor({ lists: [others] });
  assert.equal(absent.code, 2);
  assert.match(absent.text, /must put inputs\.request_id in its run-name/);
  const waited = absent.slept.reduce((a, b) => a + b, 0);
  assert.ok(waited >= CI_FIND_S * 1000 && waited < (CI_FIND_S + 2 * CI_POLL_S) * 1000, `stops looking after ${CI_FIND_S} s, waited ${waited / 1000}`);
  assert.ok(onlyReads(absent), "nothing is cancelled or started again");

  // The run name is read from display_title alone: a run that carries the id anywhere else is not the gate's run.
  const elsewhere = ciDoor({ lists: [[ghRun({ display_title: "rightkit-shared-ci workflow_dispatch" })]] });
  assert.equal(elsewhere.code, 2);
  assert.match(elsewhere.text, /must put inputs\.request_id in its run-name/);
});

test("#2259: the run id is found as a whole token of the run name, in RightKit's own form and in the app templates' form", () => {
  for (const title of [`rightkit-shared-ci ${RUN}`, `ci of ${SHA_A} (request ${RUN})`, RUN, `(${RUN})`, `request=${RUN};`, `a\t${RUN}\n`]) {
    assert.equal(runNameCarries(title, RUN), true, JSON.stringify(title));
  }
  // An id that only starts, ends or sits inside another id is another request's.
  for (const title of [`ci (request ${RUN}9)`, `ci (request 0${RUN})`, `ci ${RUN}-b`, `ci x.${RUN}`, `ci ${RUN}_1`, `ci (request ${RUN.slice(0, -1)})`, "ci (request )", "", null, undefined]) {
    assert.equal(runNameCarries(title, RUN), false, JSON.stringify(title));
  }
  assert.equal(runNameCarries(`ci ${RUN}9 (request ${RUN})`, RUN), true, "a later whole token is found past an earlier partial one");
  for (const id of ["", null, undefined, "a b", "(", ".*"]) assert.equal(runNameCarries(`ci ${id} x`, id), false, `an id the gate cannot have made: ${JSON.stringify(id)}`);

  // The door reads an app's run: the templates' run name is `<workflow> of <sha> (request <id>)`.
  const app = ciDoor({ lists: [[ghRun({ name: `ci of ${SHA_A} (request ${RUN})`, display_title: `ci of ${SHA_A} (request ${RUN})` })]] });
  assert.equal(app.code, 0, app.text);
  assert.equal(app.reads.length, 1);
});

test("T2259: RightKit's own ci.yml names its runs so that the door finds the request id", () => {
  // The run-name line of the committed workflow, with the gate's input put in.
  const own = /^run-name: (.+)$/m.exec(fs.readFileSync(new URL("../../../.github/workflows/ci.yml", import.meta.url), "utf8"))?.[1] ?? "";
  assert.match(own, /\$\{\{ inputs\.request_id\b/, "ci.yml puts the request id in its run name");
  assert.equal(runNameCarries(own.replace(/\$\{\{ inputs\.request_id[^}]*\}\}/, RUN), RUN), true, own);
});

test("#2245: a run that was run again on GitHub is 2 whatever it concluded, because the gate started only the first attempt", () => {
  for (const [over, why] of [[{ run_attempt: 2 }, "a second attempt that concluded success"], [{ run_attempt: 2, conclusion: "failure" }, "a second attempt that failed"], [{ run_attempt: 3, status: "in_progress", conclusion: null }, "a third attempt still running"], [{ run_attempt: undefined }, "a run with no attempt number"]]) {
    const again = ciDoor({ lists: [[ghRun(over)]] });
    assert.equal(again.code, 2, why);
    assert.match(again.text, /https:\/\/github\.com\/o\/r\/actions\/runs\/7 is attempt (2|3|unknown): it was run again outside the gate/, why);
    assert.equal(again.reads.length, 1, `${why}: refused at the first read, not waited for`);
    assert.ok(onlyReads(again), "nothing is cancelled or started again");
  }
});

test("a newer gate's `dispatched` with a start record is waited on like the pinned gate's pass; `running` cancels only the request's own jobs", () => {
  const dispatched = ciDoor({ gate: [0, serviceAnswer(startRecord(), { status: "dispatched" })] });
  assert.equal(dispatched.code, ciDoor({}).code, dispatched.text);
  assert.ok(dispatched.reads.length > 0, "the run is read: a start is not a pass");
  const running = ciDoor({ gate: [4, { status: "running", to: "ci", jobs: [{ job: "mine", new: true }, { job: "held" }], running_jobs: [{ id: "held", deadline: "2026-12-12T13:00:00Z" }] }] });
  assert.equal(running.code, 2, running.text);
  assert.match(running.text, /still running: held until 2026-12-12T13:00:00Z/);
  const cancelled = running.calls.filter((c) => c[1] === "cancel").map((c) => c[2]);
  assert.deepEqual(cancelled, ["mine"], "a held running job is not cancelled");
});

test("#2245: a pass with no start record, a start that did not happen, a bare dispatched, a queued answer and a refusal are 2 and read no run", () => {
  const cases = {
    "pass with no dispatch": [0, serviceAnswer(null)],
    "49e68685d's test reply": [0, { status: "dispatched" }],
    "no run id": [0, serviceAnswer(startRecord({ run_id: "" }))],
    "no commit": [0, serviceAnswer(startRecord({ commit: "" }))],
    "no workflow": [0, serviceAnswer(startRecord({ workflow: "" }))],
    "started for another commit than the gate passed": [0, serviceAnswer(startRecord({ commit: SHA_B }))],
    "started for another commit than was asked": [0, serviceAnswer(startRecord({ commit: SHA_B }), { commit: SHA_B })],
    "start outcome unknown": [1, serviceAnswer(startRecord({ status: "pending", reason: "CI dispatch timed out; outcome unknown, reconcile before retrying" }), { status: "pending" })],
    "start refused": [1, serviceAnswer(startRecord({ status: "refused", run_id: "", reason: "commit is not on GitHub yet: push it, then run --to ci again" }), { status: "refused" })],
    "start failed": [1, serviceAnswer(startRecord({ status: "fail", exit_code: 1 }), { status: "fail" })],
    "pass beside a start that failed": [0, serviceAnswer(startRecord({ status: "fail" }))],
    "CI cannot be started (ciRefused)": [1, { status: "refused", final: "refused", to: "ci", repo: REPO, commit: SHA_A, jobs: [], error: "the CI workflow ci.yml cannot be started by the gate: it lacks the input expected_tree" }],
    "a gate that queues and starts no CI": [0, { status: "queued", to: "ci", jobs: [{ job: "j1" }] }],
    "the service stopped waiting for its jobs": [4, { status: "timeout", to: "ci", jobs: [{ job: "j1" }] }],
  };
  for (const [name, gate] of Object.entries(cases)) {
    const door = ciDoor({ gate });
    assert.equal(door.code, 2, `${name}: ${door.text}`);
    assert.equal(door.reads.length, 0, `${name}: no run is read`);
    assert.deepEqual(door.calls.map((c) => c[1]), ["run"], `${name}: the gate is asked once and nothing else is started`);
  }
  assert.match(ciDoor({ gate: cases["start refused"] }).text, /CI was not started \(refused: commit is not on GitHub yet/);
  assert.match(ciDoor({ gate: cases["CI cannot be started (ciRefused)"] }).text, /lacks the input expected_tree/);
  // Asked by name (HEAD), the commit the gate passed is the one the run must be for.
  const byName = ciDoor({ argv: ["--to", "ci"], gate: cases["started for another commit than the gate passed"] });
  assert.equal(byName.code, 2);
  assert.match(byName.text, new RegExp(`CI was started for ${SHA_B}, but the gate passed ${SHA_A}`));
  assert.equal(ciDoor({ argv: ["--to", "ci"] }).code, 0, "asked by name, a start for the commit the gate passed is read");
  const elsewhere = ciDoor({ origin: "https://gitlab.com/o/r.git" });
  assert.equal(elsewhere.code, 2);
  assert.equal(elsewhere.reads.length, 0);
});

test("#2245: Class A or a local job failing under --to ci is 1 and reads no run", () => {
  const classA = ciDoor({ gate: [1, { status: "class-a-failed", to: "ci", class_a: { checks: [{ id: "rustfmt", status: "fail" }] } }] });
  assert.equal(classA.code, 1);
  const job = ciDoor({ gate: [1, { status: "fail", to: "ci", jobs: [{ job: "j1" }], job_results: [{ job: "j1", status: "fail" }] }] });
  assert.equal(job.code, 1);
  assert.equal(classA.reads.length + job.reads.length, 0);
});

test("#2245: the whole of --to ci has one budget under G16's hour; when it runs out the door is 2 and cancels nothing", () => {
  assert.ok(DOOR_BUDGET_S < 60 * 60 && DOOR_BUDGET_S + CI_POLL_S < 60 * 60, "the budget and one last wait stay inside the hour");
  const running = ghRun({ status: "in_progress", conclusion: null });
  const late = ciDoor({ lists: [[running]] });
  assert.equal(late.code, 2);
  assert.equal(late.slept.reduce((a, b) => a + b, 0), DOOR_BUDGET_S * 1000, "it waits the budget and no longer");
  assert.match(late.text, /was not done inside the 55 min budget \(https:\/\/github\.com\/o\/r\/actions\/runs\/7, in_progress\); it was not cancelled, and asking again reads the same run/);
  assert.ok(onlyReads(late), "nothing is cancelled or started again");

  // The gate's own part counts against the same budget.
  const half = ciDoor({ gateTakesMs: (DOOR_BUDGET_S - 60) * 1000, lists: [[running]] });
  assert.equal(half.code, 2);
  assert.equal(half.slept.reduce((a, b) => a + b, 0), 60 * 1000, "one minute was left for the run");
  const spent = ciDoor({ gateTakesMs: DOOR_BUDGET_S * 1000, lists: [[ghRun()]] });
  assert.equal(spent.code, 2, "no time left: the run is not read, even a green one");
  assert.equal(spent.reads.length, 0);
});

test("#2245: a read of the run that fails is tried again, and three in a row are 2", () => {
  const recovered = ciDoor({ lists: [null, null, [ghRun()]] });
  assert.equal(recovered.code, 0, recovered.text);
  const down = ciDoor({ lists: [null] });
  assert.equal(down.code, 2);
  assert.equal(down.reads.length, CI_READ_FAILURES);
  assert.match(down.text, /could not be read 3 times in a row \(gh exited 1: HTTP 502: Bad Gateway\); it was not cancelled/);
});

test("#2245: a start the gate reuses is read the same way, so asking again reads the run that already ran", () => {
  const again = ciDoor({ gate: [0, serviceAnswer(startRecord({ reused: true }))], lists: [[ghRun({ conclusion: "failure" })]] });
  assert.equal(again.code, 1, "the earlier run failed, and asking again does not turn it green");
  assert.equal(again.reads.length, 1);
  assert.match(again.text, /started CI earlier/);
});

test("#2245: hosted CI gives its one answer in final; the door reads the run, and gives gate ci no timeout that would end its jobs", () => {
  const hostedEnv = { RK_GATE: "/g", GITHUB_ACTIONS: "true", GATE_HOME: "/tmp/h" };
  const answer = { status: "queued", final: "pass", to: "ci", class_a: preflight, repo: REPO, commit: SHA_A, jobs: [{ job: "j1" }], results: [{ job: "j1", status: "pass" }], dispatch: startRecord() };
  const green = ciDoor({ gate: [0, answer], env: hostedEnv });
  assert.equal(green.code, 0, green.text);
  assert.deepEqual(green.calls[0], [MANAGED, "ci", REPO, "--to", "ci", "--commit", SHA_A, "--json"]);
  assert.equal(green.reads.length, 1);
  const failed = ciDoor({ gate: [1, { ...answer, final: "fail", dispatch: undefined }], env: hostedEnv });
  assert.equal(failed.code, 1);
  assert.equal(failed.reads.length, 0);
});

// bogusyogi/orthic#36: the door says what the gate's Class A did, so a run's log shows why it took as long as it did.
const ran = (id, seconds, status = "pass") => ({ id, status, seconds, log: `/l/${id}.log` });
const cachedRow = (id) => ({ id, status: "cached" });

test("Preflight summary: counts, the time, and the slowest of the checks that ran, from the reply of either gate", () => {
  // The gate RightKit's own ci.yml pins (9aeb601f): counts without `skipped`.
  const older = { status: "pass", class_a: { status: "pass", seconds: 1423.04, counts: { total: 566, cached: 560, ran: 6, failed: 0 },
    checks: [cachedRow("app-rules"), ran("clippy-rightkit-agent", 611.26), ran("oxlint", 2.04), ran("tsc-packages", 310.5), cachedRow("actionlint"), ran("rustfmt", 0.449), ran("b", 7), ran("a", 7)] } };
  assert.deepEqual(classASummary(older), [
    "rightkit-gate: Preflight: 566 checks: 6 ran, 560 from the gate's cache, 1423.0 s",
    "rightkit-gate: Preflight: slowest 6 of the 6 that ran (938.2 s of check time in all): clippy-rightkit-agent 611.3 s, tsc-packages 310.5 s, a 7.0 s, b 7.0 s, oxlint 2.0 s, rustfmt 0.4 s",
  ]);
  // The gate the templates pin (fbd696b): `skipped`, and its own `slowest` and budget, which the door does not need.
  const newer = { status: "class-a-failed", class_a: { status: "fail", seconds: 17.368, budget_s: 180, within_budget: true, slowest: [{ id: "x", seconds: 99 }],
    counts: { total: 14, cached: 9, ran: 4, failed: 1, skipped: 1 }, checks: [ran("ghsa-audit", 16.375, "fail"), ran("standard", 0.21), cachedRow("fmt-root")] } };
  assert.deepEqual(classASummary(newer), [
    "rightkit-gate: Preflight: 14 checks: 4 ran, 9 from the gate's cache, 1 failed, 1 skipped, 17.4 s",
    "rightkit-gate: Preflight: slowest 2 of the 2 that ran (16.6 s of check time in all): ghsa-audit 16.4 s, standard 0.2 s",
  ]);
  // Everything from the cache: one line, and no list of nothing.
  assert.deepEqual(classASummary({ class_a: { seconds: 2.3, counts: { total: 2, cached: 2, ran: 0, failed: 0 }, checks: [cachedRow("a"), cachedRow("b")] } }),
    ["rightkit-gate: Preflight: 2 checks: 0 ran, 2 from the gate's cache, 2.3 s"]);
});

test("Preflight summary: ten are named at most, and the count and the sum are of all that ran", () => {
  assert.equal(CLASS_A_SLOWEST, 10);
  const checks = Array.from({ length: 14 }, (_, i) => ran(`check-${String(i).padStart(2, "0")}`, i + 1));
  const lines = classASummary({ class_a: { seconds: 120, counts: { total: 14, cached: 0, ran: 14, failed: 0 }, checks } });
  // Nothing from the cache is said, not left out: it is the number a reader of a slow run looks for. No failure and no skip are left out.
  assert.equal(lines[0], "rightkit-gate: Preflight: 14 checks: 14 ran, 0 from the gate's cache, 120.0 s");
  assert.equal(classASummary({ class_a: { counts: { total: 3, cached: 0, ran: 0, failed: 0, skipped: 0 } } })[0], "rightkit-gate: Preflight: 3 checks: 0 ran, 0 from the gate's cache");
  assert.equal(lines[1], "rightkit-gate: Preflight: slowest 10 of the 14 that ran (105.0 s of check time in all): "
    + [13, 12, 11, 10, 9, 8, 7, 6, 5, 4].map((i) => `check-${String(i).padStart(2, "0")} ${i + 1}.0 s`).join(", "));
  assert.equal(classASummary({ class_a: { counts: { total: 14, cached: 0, ran: 14, failed: 0 }, checks } }, { top: 2 })[1],
    "rightkit-gate: Preflight: slowest 2 of the 14 that ran (105.0 s of check time in all): check-13 14.0 s, check-12 13.0 s");
  assert.equal(classASummary({ class_a: { counts: { total: 14, cached: 0, ran: 14, failed: 0 }, checks } }, { top: 0 }).length, 1);
});

test("Preflight summary: a reply without the numbers prints nothing, and nothing in a reply can write a second line", () => {
  for (const reply of [null, undefined, "pass", {}, { status: "pass" }, { class_a: null }, { class_a: {} }, { class_a: { counts: null } }, { class_a: { counts: "566" } },
    { class_a: { counts: { cached: 1, ran: 1 } } }, { class_a: { counts: { total: "566" } } }, { class_a: { counts: { total: -1 } } }, { class_a: { counts: { total: 1.5 } } }]) {
    assert.deepEqual(classASummary(reply), [], JSON.stringify(reply));
  }
  // Counts that are not whole numbers are left out; a time that is not a number is left out; rows without a time are not listed.
  // A check is named by its `id`, which is what every gate sends; a row with only a `name`, or an id that is not text, is not one.
  assert.deepEqual(classASummary({ class_a: { seconds: "12", counts: { total: 3, cached: "2", ran: 1, failed: null, skipped: -4 },
    checks: [ran("ok", 1.25), { id: "no-time", status: "pass" }, { id: "text-time", seconds: "9" }, { id: "negative", seconds: -1 }, { id: "nan", seconds: Number.NaN }, null, "row", { seconds: 5 }, { name: "only-a-name", seconds: 5 }, { id: 7, seconds: 5 }] } }), [
    "rightkit-gate: Preflight: 3 checks: 1 ran",
    "rightkit-gate: Preflight: slowest 1 of the 1 that ran (1.3 s of check time in all): ok 1.3 s",
  ]);
  // A time below zero is no time; a check that ran in no time at all did run; rows that are not a list are no rows.
  assert.deepEqual(classASummary({ class_a: { seconds: -3, counts: { total: 2, cached: 1, ran: 1 }, checks: [ran("instant", 0), cachedRow("c")] } }), [
    "rightkit-gate: Preflight: 2 checks: 1 ran, 1 from the gate's cache",
    "rightkit-gate: Preflight: slowest 1 of the 1 that ran (0.0 s of check time in all): instant 0.0 s",
  ]);
  for (const checks of ["rows", { length: 1, 0: ran("a", 1) }, 7, null]) {
    assert.deepEqual(classASummary({ class_a: { seconds: 1, counts: { total: 1, cached: 0, ran: 1 }, checks } }), ["rightkit-gate: Preflight: 1 checks: 1 ran, 0 from the gate's cache, 1.0 s"]);
  }
  // An id is the repository's own text (gate.json). It is cut to what an id can hold, so it cannot start a line of its own.
  const hostile = classASummary({ class_a: { counts: { total: 1, cached: 0, ran: 1, failed: 0 }, checks: [ran("x\n::error::forged\r\n##[group]y z", 3), ran("n".repeat(300), 1)] } });
  assert.equal(hostile.length, 2);
  for (const line of hostile) assert.ok(!/[\r\n]/.test(line));
  assert.ok(hostile[1].includes("x?::error::forged?????group?y?z 3.0 s"), hostile[1]);
  assert.ok(hostile[1].includes(`, ${"n".repeat(120)} 1.0 s`), "an id is cut at 120 characters");
});

test("door: the summary is printed before the answer, on a pass and on a failure, and changes neither", () => {
  const classA = { status: "pass", seconds: 61.2, counts: { total: 3, cached: 1, ran: 2, failed: 0 }, checks: [cachedRow("a"), ran("b", 60), ran("c", 1)] };
  const told = (status, reply, env) => {
    const lines = [];
    const g = fakeGate(status, reply);
    const code = runGoDoor(["--to", "preflight"], { ...io(g.spawn, env), out: (l) => { if (!IDENTITY_LINE.test(l)) lines.push(`out ${l}`); }, err: (l) => lines.push(`err ${l}`) });
    return { code, lines };
  };
  const summary = ["out rightkit-gate: Preflight: 3 checks: 2 ran, 1 from the gate's cache, 61.2 s", "out rightkit-gate: Preflight: slowest 2 of the 2 that ran (61.0 s of check time in all): b 60.0 s, c 1.0 s"];
  assert.deepEqual(told(0, { ...checked, class_a: classA }), { code: 0, lines: [...summary, "out rightkit-gate: --to preflight: pass (RustRight gate, preflight)"] });
  // Hosted CI, where the door asks `gate ci`: the same lines.
  assert.deepEqual(told(0, { ...checked, final: "pass", class_a: classA }, { RK_GATE: "/g", GITHUB_ACTIONS: "true", GATE_HOME: "/tmp/h" }).lines.slice(0, 2), summary);
  const failed = { ...classA, status: "fail", counts: { total: 3, cached: 1, ran: 2, failed: 1 }, checks: [cachedRow("a"), ran("b", 60, "fail"), ran("c", 1)] };
  assert.deepEqual(told(1, { status: "class-a-failed", class_a: failed }), { code: 1, lines: [
    "out rightkit-gate: Preflight: 3 checks: 2 ran, 1 from the gate's cache, 1 failed, 61.2 s", summary[1],
    "err rightkit-gate: --to preflight: the code failed: b (log /l/b.log)",
  ] });
  // An answer without proof of any checks must never print a pass.
  assert.equal(told(0, { status: "pass", class_a: { checks: [] } }).code, 2);
  assert.equal(told(2, { status: "refused", problems: ["no step list"] }).lines.filter((l) => l.includes("Preflight:")).length, 0);
  // The gate down or out of time: nothing is summarised, because nothing was answered.
  for (const status of [3, 4]) assert.equal(told(status, { class_a: classA }).lines.filter((l) => l.includes("Preflight:")).length, 0);
});

test("the entry sends a door stage to the door, answers --version and --help itself, and anything else is 2 with nothing started (RK-01 PR-3, RK-02)", (t) => {
  const tmp = fs.mkdtempSync(path.join(os.tmpdir(), "rk-entry-routes-"));
  t.after(() => fs.rmSync(tmp, { recursive: true, force: true }));
  const bare = { ...process.env, LOCALAPPDATA: path.join(tmp, "AppData", "Local"), HOME: tmp, USERPROFILE: tmp };
  for (const name of ["RK_GATE", "GATE_HOME", "GITHUB_ACTIONS", "RUNNER_TEMP"]) delete bare[name];
  const entry = (args) => {
    const r = spawnSync(process.execPath, [entryFile, ...args], { cwd: process.cwd(), encoding: "utf8", windowsHide: true, env: bare });
    assert.ifError(r.error);
    return { status: r.status, stdout: r.stdout, stderr: r.stderr };
  };
  // Not a door stage and not a command the entry answers: the old controller's own routes are gone. The message is the entry's, so the
  // door (whose own refusal says the gate is not installed) was not reached.
  for (const args of [[], ["--class-a"], ["--full-a"], ["--all"], ["--pre-push"], ["--worktree"], ["--only", "eol-policy"], ["--unit", "cargo:x"], ["bogus"], ["checks"], ["--list"]]) {
    const r = entry(args);
    assert.equal(r.status, 2, `rightkit-gate ${args.join(" ")}`);
    assert.match(r.stderr, /^rightkit-gate: (no command|"[^"]*") is not a command of the door; nothing ran\nusage: rightkit-gate --to preflight\|compile\|ci\|ci-only /, `rightkit-gate ${args.join(" ")}`);
    assert.equal(r.stdout, "", `rightkit-gate ${args.join(" ")}`);
  }
  // The old gate's subcommands were removed with it: each says so, and nothing runs.
  for (const name of ["stage", "clippy", "candidate-receipt", "snapshot", "env-digest", "live-scans"]) {
    const r = entry([name, "--platform", "win"]);
    assert.equal(r.status, 2, name);
    assert.match(r.stderr, new RegExp(`^rightkit-gate: ${name} was removed with the old gate: .*; nothing ran\\nusage: rightkit-gate --to preflight`), name);
    assert.equal(r.stdout, "", name);
  }
  // A door stage is the door's, whatever else is on the line.
  for (const args of [["--to", "check"], ["--to", "preflight"], ["preflight"], ["--to", "ci-only"], ["--commit", "HEAD", "--to=compile"], ["check"]]) {
    const r = entry(args);
    assert.equal(r.status, 2, args.join(" "));
    assert.match(r.stderr, /the RustRight gate is not installed on this host/, `${args.join(" ")} is the door's`);
  }
  // Stages that are not the door's are refused by the door before it looks for a gate.
  for (const stage of ["package", "tool", "release"]) {
    const r = entry(["--to", stage]);
    assert.equal(r.status, 2, stage);
    assert.match(r.stderr, new RegExp(`^rightkit-gate: unsupported stage --to ${stage}; use --to preflight, --to compile, --to ci, or --to ci-only`), stage);
    assert.doesNotMatch(r.stderr, /not installed/, `${stage} is refused before a gate is looked for`);
  }
  // --version and --help need no gate (install-hook is tested in gate-extraction.test.mjs and scan-steps.test.mjs).
  const version = entry(["--version"]);
  assert.equal(version.status, 0, version.stderr);
  assert.equal(version.stdout.trim(), JSON.parse(fs.readFileSync(new URL("../package.json", import.meta.url), "utf8")).version);
  for (const flag of ["--help", "-h"]) {
    const help = entry([flag]);
    assert.equal(help.status, 0, `${flag}: ${help.stderr}`);
    assert.match(help.stdout, /^usage: rightkit-gate /m, flag);
  }
});

test("#2345 hosted failures after green Class A retain the workspace, reason and bounded step output", () => {
  const lines = jobFailureLines({ final: "fail", class_a: { status: "pass" }, results: [
    { status: "pass", workspace: "other", reason: "unrelated" },
    { status: "interrupted", workspace: "release-package", job: "job1", reason: "the runner did not start", steps: [] },
    { status: "fail", workspace: "root", job: "job2", steps: [
      { name: "build:1", status: "fail", seconds: 3, log: "job.log", tail: Array.from({ length: 15 }, (_, i) => "line " + i).join("\n") },
    ] },
  ], go_qa: [{ status: "timeout", workspace: "qa", name: "test:1", reason: "deadline" }] });
  assert.match(lines[0], /release-package, job job1 interrupted: the runner did not start/);
  assert.match(lines[2], /build:1 fail in 3s .*job.log/);
  assert.equal(lines[3], "rightkit-gate: | line 3");
  assert.equal(lines.at(-2), "rightkit-gate: | line 14");
  assert.match(lines.at(-1), /Go QA qa test:1 timeout: deadline/);
  assert.deepEqual(jobFailureLines(null), []);
});

// Controlled transport tests check serialization and refusal decisions; native testkit journeys
// exercise the real packed entry. These records are not live GitHub evidence.
test("JSON carries the one real door answer for preflight, compiled jobs and completed CI without weakening validation", () => {
  const g = fakeGate(0, { ...checked, jobs: [] }), stdout = [], stderr = [];
  assert.equal(runGoDoor(["--to", "preflight", "--json"], { ...io(g.spawn), out: (line) => stdout.push(line), err: (line) => stderr.push(line) }), 0);
  assert.equal(g.calls.length, 1);
  assert.equal(stdout.length, 1);
  const first = JSON.parse(stdout[0]);
  assert.equal(first.to, "check");
  assert.equal(first.door.stage, "preflight");
  assert.equal(first.door.engine_commit, GATE_COMMIT);
  assert.equal(first.door.engine_sha256, GATE_SHA256);
  assert.equal(first.door.exit_code, 0);
  assert.ok(stderr.some((line) => IDENTITY_LINE.test(line)));
  const compile = scripted(["--to", "compile", "--json"], {
    run: [0, { ...compiled, status: "queued", jobs: [{ job: "j1", new: true }] }],
    statuses: { j1: [{ status: "pass", commit: SHA_A, workspace: "app", steps: [{ name: "build:1", status: "pass" }] }] },
  });
  assert.equal(compile.code, 0, compile.text);
  const built = JSON.parse(compile.lines.find((line) => line.startsWith("{")));
  assert.equal(built.final, "pass");
  assert.equal(built.results[0].steps[0].name, "build:1");
  assert.equal(compile.runs.length, 1);
  for (const stage of ["ci", "ci-only"]) {
    const answer = serviceAnswer(startRecord(), { to: stage, jobs: [], job_results: [] });
    const result = ciDoor({ argv: ["--to", stage, "--commit", SHA_A, "--json"], gate: [0, answer] });
    assert.equal(result.code, 0, result.text);
    const body = JSON.parse(result.lines.find((line) => line.startsWith("{")));
    assert.equal(body.door.stage, stage);
    assert.equal(body.ci.id, 7);
    assert.equal(body.ci.conclusion, "success");
    assert.equal(body.door.exit_code, 0);
  }
  const broken = scripted(["--to", "preflight", "--json"], { run: [0, { ...checked, class_a: { status: "pass", checks: [] } }] });
  assert.equal(broken.code, 2);
  const refused = JSON.parse(broken.lines.find((line) => line.startsWith("{")));
  assert.equal(refused.door.exit_code, 2);
  assert.equal(refused.door.status, "refused");
});
