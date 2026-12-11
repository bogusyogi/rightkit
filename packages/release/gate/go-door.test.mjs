import test from "node:test";
import assert from "node:assert/strict";
import fs from "node:fs";
import path from "node:path";
import { runGoDoor, wantsGoGate, locateGate, SWITCHED_STAGES, UNIT_SWITCHED_STAGES, UNIT_WAIT_S, DOOR_BUDGET_S, CI_FIND_S, CI_POLL_S, CI_READ_FAILURES, runNameCarries } from "./go-door.mjs";

const REPO = path.resolve("/repo");

const quiet = () => {};
const fakeGate = (status, reply) => {
  const calls = [];
  const spawn = (cmd, args) => { calls.push([cmd, ...args]); return { status, stdout: reply === undefined ? "" : JSON.stringify(reply), stderr: "" }; };
  return { spawn, calls };
};
const io = (spawn, env = { RK_GATE: "/opt/gate/gate", PATH: "" }) => ({ cwd: REPO, env, spawn, exists: () => true, out: quiet, err: quiet });

test("G17: check, compile and ci are the door's stages and all go to the Go gate; package is not a door stage", () => {
  assert.deepEqual([...SWITCHED_STAGES], ["check", "compile", "ci"]);
  for (const stage of SWITCHED_STAGES) {
    assert.equal(wantsGoGate(["--to", stage]), stage);
    assert.equal(wantsGoGate([`--to=${stage}`]), stage);
  }
  assert.equal(wantsGoGate(["--to", "package"]), null);
  assert.equal(wantsGoGate(["check", "--commit", "abc"]), null);
  const g = fakeGate(0, { status: "pass" });
  assert.equal(runGoDoor(["--to", "package"], io(g.spawn)), 2);
  assert.equal(g.calls.length, 0, "a stage the door does not offer runs nothing, not the old gate");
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

test("door: no gate on the host is 2 with nothing run, and refused flags are refused", () => {
  const g = fakeGate(0, { status: "pass" });
  assert.equal(runGoDoor(["--to", "check"], { ...io(g.spawn, { PATH: "" }), exists: () => false }), 2);
  for (const flag of ["--no-broker", "--all-units-exception", "--worktree"]) assert.equal(runGoDoor(["--to", "check", flag, "x"], io(g.spawn)), 2, flag);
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

// orthic#36 proposal 77: a compile that names one crate goes to that crate's workspace in the RustRight gate.
test("77: --to compile --unit cargo:<name> names that crate's workspace; nothing else is mapped, and a unit-less compile goes to the Go gate whole", () => {
  assert.deepEqual([...UNIT_SWITCHED_STAGES], ["compile"]);
  const sent = (argv) => { const g = fakeGate(0, { status: "pass" }); assert.equal(runGoDoor(argv, io(g.spawn)), 0, argv.join(" ")); return g.calls[0].slice(8); };
  assert.deepEqual(sent(["--to", "compile", "--unit", "cargo:rightkit-repo-graph"]), ["--workspace", "crate-rightkit-repo-graph"]);
  assert.deepEqual(sent(["--to=compile", "--unit=cargo:x"]), ["--workspace", "crate-x"]);
  assert.deepEqual(sent(["--to", "compile"]), [], "a compile that names no crate is the whole repository, in the Go gate");
  assert.deepEqual(sent(["--to", "compile", "--unit", "npm:@rightkit/ci"]), [], "only a cargo unit has a workspace");
  assert.deepEqual(sent(["--to", "check", "--unit", "cargo:x"]), [], "Class A is the whole commit");
  assert.deepEqual(sent(["--to", "compile", "--unit", "cargo:x", "--workspace", "app"]), ["--workspace", "app"], "a workspace that is named wins");
  assert.equal(wantsGoGate(["--to", "package", "--unit", "cargo:x"]), null);
});

test("77: the door maps --unit cargo:x to gate run --to build --workspace crate-x, then waits for the queued jobs", () => {
  const calls = [];
  const spawn = (cmd, args) => {
    calls.push([cmd, ...args]);
    if (args[0] === "run") return { status: 0, stdout: JSON.stringify({ status: "queued", jobs: [{ job: "j1", workspace: "crate-x", new: true }] }), stderr: "" };
    return { status: 0, stdout: "pass: job j1\n", stderr: "" };
  };
  assert.equal(runGoDoor(["--to", "compile", "--unit", "cargo:x", "--commit", "abc"], io(spawn)), 0);
  assert.deepEqual(calls[0], ["/opt/gate/gate", "run", REPO, "--to", "build", "--commit", "abc", "--json", "--workspace", "crate-x"]);
  assert.deepEqual(calls[1], ["/opt/gate/gate", "wait", "j1", "--timeout", String(UNIT_WAIT_S)]);
  assert.ok(UNIT_WAIT_S <= 50 * 60, "the wait stops inside G16's hour");
});

test("77: a failed job is 1, a wait that runs out is 2 and cancels nothing, a queued answer with no job is 2", () => {
  const door = (waitStatus, runReply = { status: "queued", jobs: [{ job: "j1" }] }) => {
    const calls = [];
    const spawn = (cmd, args) => { calls.push(args[0]); return args[0] === "run" ? { status: 0, stdout: JSON.stringify(runReply), stderr: "" } : { status: waitStatus, stdout: "", stderr: "" }; };
    return { code: runGoDoor(["--to", "compile", "--unit", "cargo:x"], io(spawn)), calls };
  };
  assert.equal(door(1).code, 1);
  const late = door(4);
  assert.equal(late.code, 2);
  assert.ok(!late.calls.includes("cancel"));
  const empty = door(0, { status: "queued", jobs: [] });
  assert.equal(empty.code, 2);
  assert.deepEqual(empty.calls, ["run"]);
});

test("77: a unit compile with no gate installed is 2 with nothing run, and never falls back to the old gate", () => {
  const g = fakeGate(0, { status: "pass" });
  assert.equal(runGoDoor(["--to", "compile", "--unit", "cargo:x"], { ...io(g.spawn, { PATH: "" }), exists: () => false }), 2);
  assert.equal(g.calls.length, 0);
});

// bogusyogi/rightkit#2245. The answers below are the ones the gate sends (rustright qualification-gate at 35e390f:
// service.go finishServiceCI, cli.go cmdCI, dispatch.go DispatchRecord), not ones written to suit the door.
const SHA_A = "a".repeat(40);
const SHA_B = "b".repeat(40);
const RUN = "01797006195202780000-a1b2c3";
const startRecord = (over = {}) => ({ status: "dispatched", run_id: RUN, commit: SHA_A, tree: "c".repeat(40), workflow: "ci.yml", ref: "main", seconds: 1.2, written_at: 1797006195.2, ...over });
const serviceAnswer = (dispatch = startRecord(), over = {}) => ({ status: "pass", to: "ci", repo: REPO, commit: SHA_A, jobs: [{ job: "j1" }], job_results: [{ job: "j1", status: "pass" }], ...(dispatch ? { dispatch } : {}), ...over });
const ghRun = (over = {}) => ({ id: 7, html_url: "https://github.com/o/r/actions/runs/7", head_sha: SHA_A, status: "completed", conclusion: "success", run_attempt: 1, name: `rightkit-shared-ci ${RUN}`, display_title: `rightkit-shared-ci ${RUN}`, ...over });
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
  const answer = { status: "queued", final: "pass", to: "ci", repo: REPO, commit: SHA_A, jobs: [{ job: "j1" }], results: [{ job: "j1", status: "pass" }], dispatch: startRecord() };
  const green = ciDoor({ gate: [0, answer], env: hostedEnv });
  assert.equal(green.code, 0, green.text);
  assert.deepEqual(green.calls[0], ["/g", "ci", REPO, "--to", "ci", "--commit", SHA_A, "--json"]);
  assert.equal(green.reads.length, 1);
  const failed = ciDoor({ gate: [1, { ...answer, final: "fail", dispatch: undefined }], env: hostedEnv });
  assert.equal(failed.code, 1);
  assert.equal(failed.reads.length, 0);
});
