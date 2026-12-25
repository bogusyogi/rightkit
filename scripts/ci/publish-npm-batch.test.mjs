import assert from "node:assert/strict";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import test, { after } from "node:test";
import { main, orderPackages, REF, REPOSITORY, WORKFLOW } from "./publish-npm-batch.mjs";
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
 * A stand-in for gh only. conclusions maps a package to the conclusion its run ends with (default success). Each started run is
 * listed with its title and creation time. decoys are extra listed runs; duplicate adds a second run with our title after the start.
 */
function fakeGh({ conclusions = {}, decoys = [], duplicate = false } = {}) {
  const runs = [];
  const started = [];
  const viewed = [];
  let violations = 0;
  let next = 100;
  const gh = (args) => {
    if (args[0] === "workflow") {
      if (runs.some((run) => !run.ended)) violations += 1;
      const pkg = args.find((arg) => arg.startsWith("package=")).slice("package=".length);
      const commit = args.find((arg) => arg.startsWith("commit=")).slice("commit=".length);
      const run = { id: next, pkg, title: `publish-npm-owner publish @ ${commit}: ${pkg}`, createdAt: new Date(T0 + 1000).toISOString(), conclusion: conclusions[pkg] ?? "success", ended: false };
      next += 1;
      runs.push(run);
      started.push(pkg);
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
  return { gh, started, viewed, violations: () => violations, calls: runs };
}

function run(root, args, { fake, live = {}, out = [], err = [] } = {}) {
  return main(args, {
    root,
    fetchImpl: registry(live),
    gh: fake.gh,
    now: () => T0,
    sleep: async () => {},
    pollMs: 0,
    pollLimit: 5,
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

test("--dry-run prints the order and starts nothing", async () => {
  const root = workspace(CHAIN);
  const fake = fakeGh();
  const out = [];
  assert.equal(await run(root, ["--dry-run", COMMIT, "a", "b", "c", "d", "e"], { fake, out }), 0);
  assert.deepEqual(fake.started, []);
  assert.match(out.join(""), /order: a b c d e/);
  assert.match(out.join(""), /dry run: starts nothing/);
});

test("one run is open at a time: each package waits for its run to end before the next starts", async () => {
  const root = workspace(CHAIN);
  const fake = fakeGh();
  assert.equal(await run(root, [COMMIT, "a", "b", "c", "d", "e"], { fake }), 0);
  assert.deepEqual(fake.started, ["packages/a", "packages/b", "packages/c", "packages/d", "packages/e"], "the workflow takes packages/<name>");
  assert.equal(fake.violations(), 0);
  assert.equal(new Set(fake.viewed).size, 5, "each started run is then waited on");
});

test("a cancelled run holds the package and what needs it, and the rest goes on", async () => {
  const root = workspace(CHAIN);
  const fake = fakeGh({ conclusions: { "packages/a": "cancelled" } });
  const out = [];
  assert.equal(await run(root, [COMMIT, "a", "b", "c", "d", "e"], { fake, out }), 1);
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
  assert.equal(await run(root, [COMMIT, "x", "y"], { fake, live: { x: ["1.0.0"] }, out }), 0);
  assert.deepEqual(fake.started, ["packages/y"]);
  assert.match(out.join(""), /skipped x@1\.0\.0: already live/);
});

test("the run started is the one with this title created after the start: an old or other run is never taken", async () => {
  const root = workspace({ a: {} });
  const old = { databaseId: 7, displayTitle: `publish-npm-owner publish @ ${COMMIT}: packages/a`, createdAt: new Date(T0 - 3600_000).toISOString(), status: "completed", conclusion: "failure" };
  const other = { databaseId: 8, displayTitle: "publish-npm-owner publish @ bbbb: packages/b", createdAt: new Date(T0 + 2000).toISOString(), status: "in_progress", conclusion: null };
  const fake = fakeGh({ decoys: [old, other] });
  assert.equal(await run(root, [COMMIT, "a"], { fake }), 0);
  assert.deepEqual(fake.viewed, [100], "only the started run is waited on; the decoys are never read");
});

test("two runs that match the started title are refused: nothing else is started", async () => {
  const root = workspace({ a: {}, b: {} });
  const fake = fakeGh({ duplicate: true });
  const err = [];
  assert.equal(await run(root, [COMMIT, "a", "b"], { fake, err }), 1);
  assert.equal(fake.started.length, 1);
  assert.match(err.join(""), /2 runs match/);
});

test("the arguments are checked: a bad commit or no package is refused with exit 2", async () => {
  const root = workspace({ a: {} });
  const fake = fakeGh();
  assert.equal(await run(root, ["nothex", "a"], { fake, err: [] }), 2);
  assert.equal(await run(root, [COMMIT], { fake, err: [] }), 2);
  assert.deepEqual(fake.started, []);
  assert.equal(WORKFLOW, "publish-npm-owner.yml");
  assert.equal(REPOSITORY, "bogusyogi/rightkit");
  assert.equal(REF, "watchdog/publish-scripts");
});
