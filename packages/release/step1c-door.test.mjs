// Step 1C door behaviors owned by bin/rightkit-gate.mjs: L16 main-only (NN-26), NN-32 breakdown, concrete sidecar target,
// child-env stage markers (never process.env), per-snapshot staging lock wrapper.
import assert from "node:assert/strict";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import test from "node:test";
import { concreteHostTarget, failureBreakdownLines, FAILURE_BREAKDOWN_FIELDS, l16Refusal, snapshotAppRootOf, stageWebBuildOnce } from "./bin/rightkit-gate.mjs";
import { mainOnlyProblem } from "./step1c.mjs";

const git = (table) => (cmd, args) => {
  const key = args.join(" ");
  if (!(key in table)) return { status: 1, stdout: "", stderr: `unexpected git ${key}` };
  const v = table[key];
  return v === null ? { status: 1, stdout: "", stderr: "fatal" } : { status: 0, stdout: `${v}\n`, stderr: "" };
};
const refusal = (table, args = ["--to", "check"], env = {}, extra = {}) => l16Refusal({ o: { spawn: git(table), env, ...extra }, args, cwd: "." });

test("L16: a main checkout passes and a feature branch is refused", () => {
  assert.equal(refusal({ "rev-parse --abbrev-ref HEAD": "main" }), null);
  assert.match(refusal({ "rev-parse --abbrev-ref HEAD": "feature/x" }), /L16/);
});

test("L16: a claude/* cloud branch is carved out (GC-A17) but a lookalike is not", () => {
  assert.equal(mainOnlyProblem({ branch: "claude/fix-gate" }), null);
  assert.equal(refusal({ "rev-parse --abbrev-ref HEAD": "claude/fix-gate" }), null);
  assert.match(mainOnlyProblem({ branch: "claudeish/x" }), /L16/);
  assert.match(mainOnlyProblem({ branch: "claude/" }), /L16/);
});

test("L16: detached HEAD is judged by whether HEAD is the tip of main, and only --commit from a main checkout passes", () => {
  const sha = "a".repeat(40);
  const detachedAtMain = { "rev-parse --abbrev-ref HEAD": "HEAD", "rev-parse --verify -q HEAD": sha, "rev-parse --verify -q refs/heads/main": sha };
  assert.equal(refusal(detachedAtMain, ["--to", "check", "--commit", sha]), null);
  assert.match(refusal(detachedAtMain, ["--to", "check"]), /detached/);
  const detachedElsewhere = { ...detachedAtMain, "rev-parse --verify -q refs/heads/main": "b".repeat(40) };
  assert.match(refusal(detachedElsewhere, ["--to", "check", "--commit", sha]), /L16/);
});

test("L16: GitHub Actions detached HEAD on refs/heads/main passes", () => {
  const table = { "rev-parse --abbrev-ref HEAD": "HEAD", "rev-parse --verify -q HEAD": "a".repeat(40), "rev-parse --verify -q refs/heads/main": null };
  assert.equal(refusal(table, ["--to", "check"], { GITHUB_ACTIONS: "true", GITHUB_REF: "refs/heads/main" }), null);
});

test("L16: a git failure refuses instead of being swallowed", () => {
  assert.match(refusal({ "rev-parse --abbrev-ref HEAD": null }), /cannot read the checkout branch/);
});

test("L16: nested door runs were judged by the outer run", () => {
  assert.equal(refusal({ "rev-parse --abbrev-ref HEAD": "feature/x" }, ["--to", "check"], { RK_GATE_RUN: "run-1" }), null);
  assert.equal(refusal({ "rev-parse --abbrev-ref HEAD": "feature/x" }, ["--to", "check"], {}, { doorSnapshot: { path: "x" } }), null);
});

test("NN-32: a post-Class-A failure emits all six fields and STOP", () => {
  const lines = failureBreakdownLines({ stage: "compile", to: "package", commit: "c".repeat(40), platform: "win" });
  assert.equal(FAILURE_BREAKDOWN_FIELDS.length, 6);
  for (const [i, field] of FAILURE_BREAKDOWN_FIELDS.entries()) assert.ok(lines.some((l) => l.startsWith(`BREAKDOWN ${i + 1}/6 ${field}:`)), field);
  assert.match(lines.at(-1), /^STOP: .*Adrian says go/);
});

test("AA18: \"host\" is never a staged key; it is the concrete host triple", () => {
  assert.equal(concreteHostTarget({ platform: "win32", arch: "x64" }), "x86_64-pc-windows-msvc");
  assert.equal(concreteHostTarget({ platform: "darwin", arch: "arm64" }), "aarch64-apple-darwin");
  assert.notEqual(concreteHostTarget({ platform: "win32", arch: "x64" }), "host");
});

test("AA18: web-build marks its outputs through the door snapshot's child env and never mutates process.env", async () => {
  const dir = fs.mkdtempSync(path.join(os.tmpdir(), "rk-door-web-"));
  try {
    const snap = path.join(dir, "snap");
    fs.mkdirSync(path.join(snap, ".rustright"), { recursive: true });
    fs.mkdirSync(path.join(snap, "dist"), { recursive: true });
    fs.writeFileSync(path.join(snap, "dist", "index.html"), "<html></html>");
    fs.writeFileSync(path.join(snap, ".rustright", "compile-inputs.json"), JSON.stringify({ inputs: ["dist/index.html"] }));
    const before = process.env.RK_GATE_WEB_BUILT;
    const ds = { path: snap };
    const o = { env: { ...process.env }, out: () => {}, err: () => {}, exists: fs.existsSync };
    assert.equal(await stageWebBuildOnce({ o, ds, root: dir, appDir: ".", cli: "unused", commonDir: dir, commit: "0".repeat(40), tree: "1".repeat(40), stage: "compile" }), true);
    assert.equal(ds.stagedEnv.RK_GATE_WEB_BUILT, snapshotAppRootOf(snap, "."));
    assert.equal(process.env.RK_GATE_WEB_BUILT, before, "global process.env is untouched");
    assert.equal(o.env.RK_GATE_WEB_BUILT, before, "the gate's env object is untouched");
    // a second call (ds.webBuilt already true) keeps the marker
    delete ds.stagedEnv.RK_GATE_WEB_BUILT;
    assert.equal(await stageWebBuildOnce({ o, ds, root: dir, appDir: ".", cli: "unused", commonDir: dir, commit: "0".repeat(40), tree: "1".repeat(40), stage: "package" }), true);
    assert.equal(ds.stagedEnv.RK_GATE_WEB_BUILT, snapshotAppRootOf(snap, "."), "package re-marks when web-build already ran");
  } finally { fs.rmSync(dir, { recursive: true, force: true }); }
});

test("L16: hosted pull-request and claude/* refs are judged as the hosted checkout, a stray ref is not", () => {
  assert.equal(mainOnlyProblem({ branch: null, env: { GITHUB_ACTIONS: "true", GITHUB_REF: "refs/pull/123/merge" } }), null);
  assert.equal(mainOnlyProblem({ branch: null, env: { GITHUB_ACTIONS: "true", GITHUB_REF: "refs/heads/claude/fix" } }), null);
  assert.match(mainOnlyProblem({ branch: null, env: { GITHUB_ACTIONS: "true", GITHUB_REF: "refs/heads/feature" } }), /L16/);
  assert.match(mainOnlyProblem({ branch: null, env: { GITHUB_REF: "refs/pull/123/merge" } }), /L16/, "a pull ref off GitHub Actions is not carved out");
});
