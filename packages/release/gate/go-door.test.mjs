import test from "node:test";
import assert from "node:assert/strict";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import { fileURLToPath } from "node:url";
import { spawnSync } from "node:child_process";
import { createHash } from "node:crypto";
import { runGoDoor, wantsGoGate, parseDoorArgs, locateManagedGate, SWITCHED_STAGES, GO_STAGES, DOOR_BUDGET_S, runNameCarries } from "./go-door.mjs";
import { MIN_GATE_VERSION } from "./gate-pin.mjs";

const REPO = path.resolve("/repo");
const entryFile = fileURLToPath(new URL("../bin/rightkit-gate.mjs", import.meta.url));
const SHA_A = "a".repeat(40);
const RUN = "run-0123abcd";
const MANAGED = "/opt/gate/gate";
const GATE_BYTES = Buffer.from("the managed gate program");
const GATE_SHA256 = createHash("sha256").update(GATE_BYTES).digest("hex");
const managedGate = ({ exists }) => (exists(MANAGED) ? { gate: MANAGED } : { problem: "the RustRight gate is not installed on this host (test stand-in)" });
const preflightReply = { schema: "rustright.preflight/1", commit: SHA_A, status: "pass", checks: [{ id: "standard", status: "pass" }], counts: { pass: 1, fail: 0, total: 1 } };

// A stand-in 0.6.0 gate: `version` answers; every other verb is looked up in `verbs` as [exit, body, stderr].
function door(argv, { verbs = {}, version = `simple-gate ${MIN_GATE_VERSION} ${SHA_A}`, env = { PATH: "" }, clock = 1000, logs = {} } = {}) {
  const calls = [];
  const lines = [];
  const spawn = (cmd, args) => {
    calls.push([cmd, ...args]);
    if (args[0] === "version") return { status: 0, stdout: version + "\n", stderr: "" };
    const [status, body, stderr] = verbs[args[0]] ?? [0, {}];
    return { status, stdout: typeof body === "string" ? body : JSON.stringify(body), stderr: stderr ?? "" };
  };
  const code = runGoDoor(argv, { cwd: REPO, env, spawn, exists: () => true, readFile: (file) => logs[file] ?? GATE_BYTES, managedGate, now: () => clock, out: (l) => lines.push(l), err: (l) => lines.push(l) });
  return { code, calls, lines, text: lines.join("\n"), verb: (name) => calls.filter((c) => c[1] === name) };
}

test("the door's stages map to the four 0.6.0 verbs; package is not a door stage and runs nothing", () => {
  assert.deepEqual([...SWITCHED_STAGES], ["preflight", "compile", "ci", "ci-only"]);
  assert.deepEqual({ ...GO_STAGES }, { preflight: "preflight", compile: "build", ci: "ci", "ci-only": "remote" });
  assert.equal(wantsGoGate(["--to", "check"]), "preflight");
  assert.equal(wantsGoGate(["--to=ci-only"]), "ci-only");
  for (const stage of ["package", "tool", "release", "build"]) {
    const r = door(["--to", stage]);
    assert.equal(r.code, 2);
    assert.match(r.text, new RegExp(`^rightkit-gate: unsupported stage --to ${stage}; use --to preflight, --to compile, --to ci, or --to ci-only`));
    assert.equal(r.calls.length, 0);
  }
});

test("a request that names no workspace says which to name, in the gate's own words (CodeRight, 22 December 2026)", () => {
  const error = "name each workspace with --workspace ID; nothing is checked or built unless named (for all, name all): app, engine";
  const r = door(["--to", "preflight", "--commit", SHA_A], { verbs: { preflight: [2, { status: "refused", error }] } });
  assert.equal(r.code, 2);
  assert.ok(r.text.includes(error), r.text);
});

test("preflight and check call `gate preflight` once, relay exit 0, and print the lines callers read", () => {
  const r = door(["--to", "preflight", "--commit", SHA_A], { verbs: { preflight: [0, preflightReply] } });
  assert.equal(r.code, 0, r.text);
  assert.deepEqual(r.verb("preflight")[0], [MANAGED, "preflight", REPO, "--commit", SHA_A, "--json"]);
  assert.match(r.text, /^rightkit-gate: --to preflight: pass \(RustRight gate, preflight\)$/m);
  assert.match(r.text, /Preflight: 1 checks: 1 pass, 0 failed/);
  assert.ok(r.text.includes(GATE_SHA256));
  const legacy = door(["--to", "check"], { verbs: { preflight: [0, preflightReply] } });
  assert.match(legacy.text, /^rightkit-gate: --to check: pass \(RustRight gate, preflight\)$/m);
  assert.match(legacy.text, /Class A: 1 checks: 1 pass, 0 failed/);
});

test("a failed preflight names every check that did not pass and shows the end of its log (Ward, 27 December 2026)", () => {
  const log = Array.from({ length: 60 }, (_, i) => `line ${i + 1}`).join("\n") + "\nlicence hash differs\n";
  const checks = [{ id: "standard", status: "pass" }, { id: "legal-root", status: "fail", reason: "exit 1", log: "/gate/logs/legal-root.log" }, { id: "types", status: "not-run", reason: "setup-failed" }];
  const r = door(["--to", "preflight", "--commit", SHA_A], { logs: { "/gate/logs/legal-root.log": log }, verbs: { preflight: [1, { ...preflightReply, status: "fail", checks, counts: { pass: 1, fail: 1, total: 3 } }] } });
  assert.equal(r.code, 1);
  assert.match(r.text, /^  FAIL legal-root \(exit 1\)$/m);
  assert.match(r.text, /^       licence hash differs$/m);
  assert.match(r.text, /^  not-run types \(setup-failed\)$/m);
  assert.doesNotMatch(r.text, /FAIL standard|line 20\b/);
});

test("a hosted run that names no workspace names every one the gate lists; a local run still names none (Ward, 27 December 2026)", () => {
  const listed = { ...preflightReply, workspaces: [{ id: "app" }, { id: "engine" }] };
  const hosted = door(["--to", "preflight", "--commit", SHA_A], { env: { PATH: "", GITHUB_ACTIONS: "true", GATE_HOME: "/run/home" }, verbs: { preflight: [0, listed] } });
  assert.equal(hosted.code, 0, hosted.text);
  assert.deepEqual(hosted.verb("preflight"), [[MANAGED, "preflight", REPO, "--commit", SHA_A, "--dry-run"], [MANAGED, "preflight", REPO, "--commit", SHA_A, "--json", "--workspace", "app", "--workspace", "engine"]]);
  const one = door(["--to", "preflight", "--commit", SHA_A, "--workspace", "app"], { env: { PATH: "", GITHUB_ACTIONS: "true", GATE_HOME: "/run/home" }, verbs: { preflight: [0, listed] } });
  assert.deepEqual(one.verb("preflight"), [[MANAGED, "preflight", REPO, "--commit", SHA_A, "--json", "--workspace", "app"]]);
  const local = door(["--to", "preflight", "--commit", SHA_A], { verbs: { preflight: [0, listed] } });
  assert.deepEqual(local.verb("preflight"), [[MANAGED, "preflight", REPO, "--commit", SHA_A, "--json"]]);
});

test("the gate's exit code is relayed: 1 is the code failing, 2 and anything else is a refusal", () => {
  for (const [status, want] of [[1, 1], [2, 2], [3, 2], [4, 2]]) {
    const r = door(["--to", "preflight"], { verbs: { preflight: [status, { status: "fail" }] } });
    assert.equal(r.code, want, `gate exit ${status}`);
    assert.doesNotMatch(r.text, /: pass \(/);
  }
});

test("compile detaches `gate build`, waits for the run id within the budget, and relays wait's exit", () => {
  const verbs = { build: [0, { run_id: RUN, state: "running" }], wait: [0, ""], status: [0, { run_id: RUN, state: "pass", status: "pass", exit_code: 0 }] };
  const r = door(["--to", "compile", "--commit", SHA_A, "--workspace", "w1", "--workspace", "w2"], { verbs });
  assert.equal(r.code, 0, r.text);
  assert.deepEqual(r.verb("build")[0], [MANAGED, "build", REPO, "--commit", SHA_A, "--json", "--workspace", "w1", "--workspace", "w2", "--detach"]);
  assert.deepEqual(r.verb("wait")[0], [MANAGED, "wait", RUN, "--timeout", String(DOOR_BUDGET_S)]);
  assert.match(r.text, /--to compile --workspace w1 --workspace w2: pass \(RustRight gate, build\)/);
  for (const [exit, want] of [[1, 1], [2, 2]]) assert.equal(door(["--to", "compile"], { verbs: { ...verbs, wait: [exit, ""] } }).code, want);
  const slow = door(["--to", "compile"], { verbs: { ...verbs, wait: [4, "", "still waiting on: " + RUN] } });
  assert.equal(slow.code, 2);
  assert.match(slow.text, /not done in the 55 min budget; not a pass/);
});

test("ci and ci-only call `gate ci` and `gate remote`; a workspace is refused only for ci-only", () => {
  const verbs = { ci: [0, { run_id: RUN }], remote: [0, { run_id: RUN }], wait: [0, ""], status: [0, { state: "pass" }] };
  assert.equal(door(["--to", "ci", "--workspace", "w"], { verbs }).verb("ci").length, 1);
  const only = door(["--to", "ci-only", "--commit", SHA_A], { verbs });
  assert.equal(only.code, 0, only.text);
  assert.equal(only.verb("remote")[0][1], "remote");
  const refused = door(["--to", "ci-only", "--workspace", "w"], { verbs });
  assert.equal(refused.code, 2);
  assert.equal(refused.calls.length, 0);
});

test("--detach prints the run id and exits 0 without waiting; --json passes the gate's record through", () => {
  const verbs = { build: [0, { run_id: RUN, state: "running", commit: SHA_A, route: "build" }] };
  const plain = door(["--to", "compile", "--detach"], { verbs });
  assert.equal(plain.code, 0);
  assert.ok(plain.lines.includes(RUN));
  assert.equal(plain.verb("wait").length, 0);
  assert.ok(plain.verb("build")[0].includes("--detach"));
  const json = door(["--to", "compile", "--detach", "--json"], { verbs });
  assert.equal(JSON.parse(json.lines.find((l) => l.startsWith("{"))).run_id, RUN);
});

test("hosted CI calls the verb directly (no detach, no wait) and needs its own GATE_HOME; RK_GATE must sit under RUNNER_TEMP/gate-bin", () => {
  const env = { RK_GATE: "/tmp/rt/gate-bin/gate", RUNNER_TEMP: "/tmp/rt", GITHUB_ACTIONS: "true", GATE_HOME: "/tmp/h" };
  const r = door(["--to", "compile"], { verbs: { build: [0, { status: "pass" }] }, env, });
  assert.equal(r.code, 0, r.text);
  assert.ok(!r.verb("build")[0].includes("--detach"));
  assert.equal(r.verb("wait").length, 0);
  assert.equal(door(["--to", "preflight"], { env: { ...env, GATE_HOME: "" } }).code, 2);
  assert.equal(locateManagedGate({ env: { RK_GATE: "/elsewhere/gate", RUNNER_TEMP: "/tmp/rt", GITHUB_ACTIONS: "true", GATE_HOME: "/h" }, exists: () => true }).problem.includes("RUNNER_TEMP/gate-bin"), true);
  assert.equal(locateManagedGate({ env: { RK_GATE: "/x" }, exists: () => true }).gate, undefined);
});

test("a gate older than 0.6.5 or one that cannot say its version is 2 with nothing else asked", () => {
  // 0.6.5: every crate is its own workspace and RightKit's .gate.toml says doc_tests, which an older gate refuses.
  for (const version of ["simple-gate 0.5.0 " + SHA_A, "simple-gate 0.5.9", "simple-gate 0.6.4 " + SHA_A, "nonsense", ""]) {
    const r = door(["--to", "preflight"], { version });
    assert.equal(r.code, 2, version);
    assert.deepEqual(r.calls.map((c) => c[1]), ["version"]);
  }
  assert.equal(door(["--to", "preflight"], { version: "simple-gate 0.6.5" }).code, 0);
  assert.equal(MIN_GATE_VERSION, "0.6.5");
});

test("the door takes only the flags it acts on; anything else is 2 with nothing started", () => {
  for (const argv of [["--to", "preflight", "--bogus"], ["--to", "preflight", "--unit", "x"], ["--to", "preflight", "--worktree"], ["--to", "compile", "--rule-tier", "compile"], ["--to", "preflight", "--rule-tier", "release"], ["--to", "preflight", "--commit"], ["--to", "preflight", "--json", "--json"]]) {
    const r = door(argv);
    assert.equal(r.code, 2, argv.join(" "));
    assert.equal(r.calls.length, 0, argv.join(" "));
  }
  assert.deepEqual(parseDoorArgs(["--to", "ci", "--detach", "--workspace=a"]).workspaces, ["a"]);
  assert.equal(door(["--to", "preflight", "--rule-tier", "compile"], { verbs: { preflight: [0, preflightReply] } }).code, 0);
});

test("a stage with no gate installed is 2 and runs nothing", () => {
  const lines = [];
  const code = runGoDoor(["--to", "compile"], { cwd: REPO, env: {}, exists: () => false, managedGate, spawn: () => assert.fail("spawned"), out: (l) => lines.push(l), err: (l) => lines.push(l) });
  assert.equal(code, 2);
  assert.match(lines.join("\n"), /not installed/);
});

test("--json prints one door record with the gate's reply, identity and exit; refusals are told in door_errors", () => {
  const ok = door(["--to", "preflight", "--json"], { verbs: { preflight: [0, preflightReply] } });
  const body = JSON.parse(ok.lines.filter((l) => l.startsWith("{")).at(-1));
  assert.equal(body.counts.total, 1);
  assert.equal(body.door.stage, "preflight");
  assert.equal(body.door.engine_sha256, GATE_SHA256);
  assert.equal(body.door.exit_code, 0);
  const bad = door(["--to", "preflight", "--json"], { verbs: { preflight: [2, { error: "refused" }] } });
  const refused = JSON.parse(bad.lines.filter((l) => l.startsWith("{")).at(-1));
  assert.equal(refused.door.status, "refused");
  assert.ok(refused.door_errors.length > 0);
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
  // --version and --help need no gate.
  const version = entry(["--version"]);
  assert.equal(version.status, 0, version.stderr);
  assert.equal(version.stdout.trim(), JSON.parse(fs.readFileSync(new URL("../package.json", import.meta.url), "utf8")).version);
  for (const flag of ["--help", "-h"]) {
    const help = entry([flag]);
    assert.equal(help.status, 0, `${flag}: ${help.stderr}`);
    assert.match(help.stdout, /^usage: rightkit-gate /m, flag);
  }
});

test("a run id is found as a whole token of a run name, in RightKit's own form and in the app templates' form", () => {
  for (const title of [`rightkit-shared-ci ${RUN}`, `ci of ${SHA_A} (request ${RUN})`, RUN, `(${RUN})`, `a\t${RUN}\n`]) assert.equal(runNameCarries(title, RUN), true, JSON.stringify(title));
  for (const title of [`ci (request ${RUN}9)`, `ci (request 0${RUN})`, `ci ${RUN}-b`, "", null, undefined]) assert.equal(runNameCarries(title, RUN), false, JSON.stringify(title));
  for (const id of ["", null, undefined, "a b", "(", ".*"]) assert.equal(runNameCarries(`ci ${id} x`, id), false);
});

test("RightKit's own ci.yml names its runs so that a request id is found", () => {
  const own = /^run-name: (.+)$/m.exec(fs.readFileSync(new URL("../../../.github/workflows/ci.yml", import.meta.url), "utf8"))?.[1] ?? "";
  assert.match(own, /\$\{\{ inputs\.request_id\b/);
  assert.equal(runNameCarries(own.replace(/\$\{\{ inputs\.request_id[^}]*\}\}/, RUN), RUN), true, own);
});
