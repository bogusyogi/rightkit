import assert from "node:assert/strict";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import test, { after } from "node:test";
import { DEFAULT_REF, main, orderPackages, REPOSITORY, WORKFLOW } from "./publish-npm-batch.mjs";
import { readNpmWorkspace } from "./publish.mjs";

const made = [];
after(() => { for (const dir of made) fs.rmSync(dir, { recursive: true, force: true }); });

const COMMIT = "a".repeat(40);
const T0 = Date.parse("2026-12-26T10:00:00Z");

/** A throwaway workspace: packages maps a package name to its package.json fields (version 1.0.0 unless given). */
function workspace(packages) {
  const root = fs.mkdtempSync(path.join(os.tmpdir(), "publish-npm-batch-"));
  made.push(root);
  for (const [name, fields] of Object.entries(packages)) {
    fs.mkdirSync(path.join(root, "packages", name), { recursive: true });
    fs.writeFileSync(path.join(root, "packages", name, "package.json"), JSON.stringify({ name, version: "1.0.0", ...fields }));
  }
  return root;
}

/** The registry: live maps a package name to the versions it lists; every other name is not published. */
function registry(live = {}) {
  return async (url) => {
    const name = decodeURIComponent(url.split("/").pop());
    if (!live[name]) return { status: 404, ok: false, text: async () => "" };
    const versions = Object.fromEntries(live[name].map((version) => [version, {}]));
    return { status: 200, ok: true, text: async () => JSON.stringify({ versions }) };
  };
}

/**
 * A stand-in for gh only. conclusions maps a package directory to the conclusion its run ends with (default success). Each started run is
 * listed with its title and creation time. decoys are extra listed runs; duplicate adds a second run with our title after the start.
 */
function fakeGh({ conclusions = {}, decoys = [], duplicate = false } = {}) {
  const runs = [];
  const started = [];
  const startArgs = [];
  const viewed = [];
  let violations = 0;
  let next = 100;
  const gh = (args) => {
    if (args[0] === "workflow") {
      if (runs.some((run) => !run.ended)) violations += 1;
      const pkg = args.find((arg) => arg.startsWith("package=")).slice("package=".length);
      const commitArg = args.find((arg) => arg.startsWith("commit=")).slice("commit=".length);
      const run = { id: next, pkg, title: `publish-npm-owner publish @ ${commitArg}: ${pkg}`, createdAt: new Date(T0 + 1000).toISOString(), conclusion: conclusions[pkg] ?? "success", ended: false };
      next += 1;
      runs.push(run);
      started.push(pkg);
      startArgs.push(args);
      return "";
    }
    if (args[0] === "run" && args[1] === "list") {
      const listed = runs.map((run) => ({ databaseId: run.id, displayTitle: run.title, createdAt: run.createdAt, status: run.ended ? "completed" : "in_progress", conclusion: run.ended ? run.conclusion : null }));
      const extra = duplicate && runs.length ? [{ ...listed[listed.length - 1], databaseId: 999 }] : [];
      return JSON.stringify([...decoys, ...listed, ...extra]);
    }
    if (args[0] === "run" && args[1] === "view") {
      const id = Number(args[2]);
      viewed.push(id);
      const run = runs.find((item) => item.id === id);
      run.ended = true;
      return JSON.stringify({ status: "completed", conclusion: run.conclusion });
    }
    throw new Error(`unexpected gh call: ${args.join(" ")}`);
  };
  return { gh, started, startArgs, viewed, violations: () => violations };
}

/** gh that fails with the given number of errors on the call named by its first two words, then answers as `inner` does. */
function failing(inner, key, times) {
  let left = times;
  return (args) => {
    if (`${args[0]} ${args[1]}` === key && left > 0) { left -= 1; throw new Error("HTTP 502 from GitHub"); }
    return inner(args);
  };
}

function run(root, args, { gh, fake, live = {}, out = [], err = [], pollLimit, fetchImpl } = {}) {
  return main(args, {
    root,
    fetchImpl: fetchImpl ?? registry(live),
    gh: gh ?? fake.gh,
    now: () => T0,
    sleep: async () => {},
    pollMs: 0,
    pollLimit: pollLimit ?? 5,
    out: (text) => out.push(text),
    err: (text) => err.push(text),
  });
}

// a has none; b needs a (dependencies); c needs b through optionalDependencies; d needs a through peerDependencies; e stands alone.
const CHAIN = {
  a: {},
  b: { dependencies: { a: "1.0.0" } },
  c: { optionalDependencies: { b: "1.0.0" } },
  d: { peerDependencies: { a: "1.0.0" } },
  e: {},
};

test("the order puts each package after the requested packages it needs, through any kind of dependency", () => {
  const units = readNpmWorkspace(workspace(CHAIN));
  assert.deepEqual(orderPackages(units, ["e", "d", "c", "b", "a"]), ["a", "b", "c", "d", "e"]);
});

test("a cycle among the requested packages is refused with exit 1, and nothing is started", async () => {
  const root = workspace({ a: { dependencies: { b: "1.0.0" } }, b: { dependencies: { a: "1.0.0" } } });
  const fake = fakeGh();
  const err = [];
  assert.equal(await run(root, [COMMIT, "101", "a", "b"], { fake, err }), 1);
  assert.match(err.join(""), /cycle among the packages/);
  assert.deepEqual(fake.started, []);
});

test("a name that is not a package of this workspace is refused with exit 1, and nothing is started", async () => {
  const root = workspace({ a: {} });
  const fake = fakeGh();
  const err = [];
  assert.equal(await run(root, [COMMIT, "101", "nope"], { fake, err }), 1);
  assert.match(err.join(""), /not a package of this workspace: nope/);
  assert.deepEqual(fake.started, []);
});

test("--dry-run prints the order and starts nothing", async () => {
  const root = workspace(CHAIN);
  const fake = fakeGh();
  const out = [];
  assert.equal(await run(root, ["--dry-run", COMMIT, "101", "a", "b", "c", "d", "e"], { fake, out }), 0);
  assert.deepEqual(fake.started, []);
  assert.match(out.join(""), /order: a b c d e/);
  assert.match(out.join(""), /dry run: starts nothing/);
});

test("one run is open at a time: each package waits for its run to end before the next starts", async () => {
  const root = workspace(CHAIN);
  const fake = fakeGh();
  assert.equal(await run(root, [COMMIT, "101", "a", "b", "c", "d", "e"], { fake }), 0);
  assert.deepEqual(fake.started, ["packages/a", "packages/b", "packages/c", "packages/d", "packages/e"], "the workflow takes packages/<name>");
  assert.equal(fake.violations(), 0);
  assert.equal(new Set(fake.viewed).size, 5, "each started run is then waited on");
});

test("every start carries the proof run ids, the commit, the branch and check_only=false", async () => {
  const root = workspace({ a: {} });
  const fake = fakeGh();
  assert.equal(await run(root, ["--ref", "feature/x", COMMIT, "101", "202", "a"], { fake }), 0);
  const args = fake.startArgs[0];
  assert.ok(args.includes("proof_runs=101 202"), args.join(" "));
  assert.ok(args.includes(`commit=${COMMIT}`));
  assert.ok(args.includes("feature/x"));
  assert.ok(args.includes("check_only=false"));
});

test("the branch defaults to main, and a branch name that starts with a dash is refused with exit 2", async () => {
  const root = workspace({ a: {} });
  const fake = fakeGh();
  assert.equal(await run(root, [COMMIT, "101", "a"], { fake }), 0);
  assert.equal(fake.startArgs[0][fake.startArgs[0].indexOf("--ref") + 1], DEFAULT_REF);
  assert.equal(DEFAULT_REF, "main");
  const err = [];
  assert.equal(await run(root, ["--ref", "--x", COMMIT, "101", "a"], { fake, err }), 2);
  assert.equal(fake.started.length, 1);
});

test("the arguments are checked: a bad commit, no check run id, or no package is refused with exit 2", async () => {
  const root = workspace({ a: {} });
  const fake = fakeGh();
  const err = [];
  assert.equal(await run(root, ["nothex", "101", "a"], { fake, err }), 2);
  assert.equal(await run(root, [COMMIT, "a"], { fake, err }), 2, "a run id is required");
  assert.equal(await run(root, [COMMIT, "101"], { fake, err }), 2, "a package is required");
  assert.deepEqual(fake.started, []);
});

test("a cancelled run holds the package and what needs it, and the rest goes on", async () => {
  const root = workspace(CHAIN);
  const fake = fakeGh({ conclusions: { "packages/a": "cancelled" } });
  const out = [];
  assert.equal(await run(root, [COMMIT, "101", "a", "b", "c", "d", "e"], { fake, out }), 1);
  assert.deepEqual(fake.started, ["packages/a", "packages/e"], "b, c and d are held before they start; e goes on");
  const text = out.join("");
  assert.match(text, /held a: run 100 ended cancelled/);
  assert.match(text, /held b: needs a, which is held/);
  assert.match(text, /held c: needs b, which is held/);
  assert.match(text, /held d: needs a, which is held/);
  assert.match(text, /published: e/);
  assert.equal(fake.violations(), 0);
});

test("a live version is skipped and named, and a package that needs it goes on", async () => {
  const root = workspace({ x: {}, y: { dependencies: { x: "1.0.0" } } });
  const fake = fakeGh();
  const out = [];
  assert.equal(await run(root, [COMMIT, "101", "x", "y"], { fake, live: { x: ["1.0.0"] }, out }), 0);
  assert.deepEqual(fake.started, ["packages/y"]);
  assert.match(out.join(""), /skipped x@1\.0\.0: already live/);
});

test("the run started is the one with this exact title created after the start: an old or other run is never taken", async () => {
  const root = workspace({ a: {} });
  const old = { databaseId: 7, displayTitle: `publish-npm-owner publish @ ${COMMIT}: packages/a`, createdAt: new Date(T0 - 3600_000).toISOString(), status: "completed", conclusion: "failure" };
  const other = { databaseId: 8, displayTitle: "publish-npm-owner publish @ bbbb: packages/b", createdAt: new Date(T0 + 2000).toISOString(), status: "in_progress", conclusion: null };
  const fake = fakeGh({ decoys: [old, other] });
  assert.equal(await run(root, [COMMIT, "101", "a"], { fake }), 0);
  assert.deepEqual(fake.viewed, [100], "only the started run is waited on; the decoys are never read");
});

test("a run for a package whose name starts with this one is not this run: the title must match exactly", async () => {
  const root = workspace({ a: {} });
  const longer = { databaseId: 8, displayTitle: `publish-npm-owner publish @ ${COMMIT}: packages/ab`, createdAt: new Date(T0 + 2000).toISOString(), status: "in_progress", conclusion: null };
  const fake = fakeGh({ decoys: [longer] });
  assert.equal(await run(root, [COMMIT, "101", "a"], { fake }), 0);
  assert.deepEqual(fake.viewed, [100]);
});

test("two runs that match the started title are refused: nothing else is started", async () => {
  const root = workspace({ a: {}, b: {} });
  const fake = fakeGh({ duplicate: true });
  const out = [];
  const err = [];
  assert.equal(await run(root, [COMMIT, "101", "a", "b"], { fake, out, err }), 1);
  assert.equal(fake.started.length, 1, "the package is held, and b is not started");
  assert.match(out.join(""), /held a: 2 runs are titled/);
  assert.match(out.join(""), /held b: not started: a could not be followed/);
  assert.equal(err.join(""), "", "the reason is printed with the held package, not on the error stream");
});

test("a title that never appears within the checks is held: the package is named, and nothing else is started", async () => {
  const root = workspace({ a: {}, b: {} });
  const fake = fakeGh();
  const gh = (args) => (args[0] === "run" && args[1] === "list" ? "[]" : fake.gh(args));
  const out = [];
  assert.equal(await run(root, [COMMIT, "101", "a", "b"], { gh, out }), 1);
  assert.deepEqual(fake.started, ["packages/a"]);
  assert.match(out.join(""), /held a: no run titled .* appeared within 20 checks/);
  assert.match(out.join(""), /held b: not started: a could not be followed/);
});

test("a gh failure while waiting is asked again once: one failure is absorbed and the batch goes on", async () => {
  const root = workspace({ a: {}, b: {} });
  const fake = fakeGh();
  const gh = failing(fake.gh, "run list", 1);
  assert.equal(await run(root, [COMMIT, "101", "a", "b"], { gh }), 0);
  assert.deepEqual(fake.started, ["packages/a", "packages/b"]);
});

test("a second gh failure on the same wait stops the batch: the package is held, and no later package is started", async () => {
  const root = workspace({ a: {}, b: {} });
  const fake = fakeGh();
  const gh = failing(fake.gh, "run view", 2);
  const out = [];
  assert.equal(await run(root, [COMMIT, "101", "a", "b"], { gh, out }), 1);
  assert.deepEqual(fake.started, ["packages/a"], "b is never started after a's run cannot be followed");
  assert.match(out.join(""), /held a: gh failed twice on run view/);
  assert.match(out.join(""), /held b: not started: a could not be followed/);
});

test("a run that never ends within the poll limit stops the batch: it is held and nothing else is started", async () => {
  const root = workspace({ a: {}, b: {} });
  const fake = fakeGh();
  const gh = (args) => (args[0] === "run" && args[1] === "view" ? JSON.stringify({ status: "in_progress", conclusion: null }) : fake.gh(args));
  const out = [];
  assert.equal(await run(root, [COMMIT, "101", "a", "b"], { gh, out, pollLimit: 3 }), 1);
  assert.deepEqual(fake.started, ["packages/a"]);
  assert.match(out.join(""), /held a: run 100 is still in_progress after 3 checks/);
});

test("a registry that refuses a read is refused with exit 1, and nothing is started", async () => {
  const root = workspace({ a: {} });
  const fake = fakeGh();
  const err = [];
  const fetchImpl = async () => ({ status: 403, ok: false, text: async () => "" });
  assert.equal(await run(root, [COMMIT, "101", "a"], { fake, err, fetchImpl }), 1);
  assert.deepEqual(fake.started, []);
});
