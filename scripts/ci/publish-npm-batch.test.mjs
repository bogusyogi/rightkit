import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import test, { after } from "node:test";
import { main, orderPackages, passedNpmChecks, readNpmAt, REPOSITORY, WORKFLOW } from "./publish-npm-batch.mjs";

const made = [];
after(() => { for (const dir of made) fs.rmSync(dir, { recursive: true, force: true }); });

const T0 = Date.parse("2026-12-26T10:00:00Z");

function git(cwd, args) {
  const result = spawnSync("git", args, { cwd, encoding: "utf8", maxBuffer: 64 * 1024 * 1024 });
  if (result.status !== 0) throw new Error(`git ${args.join(" ")}: ${result.stderr}`);
  return result.stdout.trim();
}

/** Writes files into the repository and commits them; returns the new commit. */
function commit(dir, files, message = "change") {
  for (const [file, text] of Object.entries(files)) {
    fs.mkdirSync(path.dirname(path.join(dir, file)), { recursive: true });
    fs.writeFileSync(path.join(dir, file), text);
  }
  git(dir, ["add", "-A"]);
  git(dir, ["-c", "user.name=test", "-c", "user.email=test@example.invalid", "-c", "commit.gpgsign=false", "commit", "-q", "-m", message]);
  return git(dir, ["rev-parse", "HEAD"]);
}

/** A new repository with one commit holding packages: name -> package.json fields (version 1.0.0 unless given). Returns { root, sha }. */
function repoWith(packages) {
  const root = fs.mkdtempSync(path.join(os.tmpdir(), "publish-npm-batch-"));
  made.push(root);
  git(root, ["init", "-q", "-b", "main"]);
  const files = {};
  for (const [name, fields] of Object.entries(packages)) files[`packages/${name}/package.json`] = JSON.stringify({ name, version: "1.0.0", ...fields });
  return { root, sha: commit(root, files, "base") };
}

/**
 * Passed check runs of a commit, one run per package and system, as publish-npm-owner's check gives them: spec maps a package name to its
 * systems. The ids count up from 200 in the order given.
 */
function checkRuns(sha, spec) {
  const runs = [];
  let id = 200;
  for (const [name, systems] of Object.entries(spec)) {
    for (const system of systems) {
      const job = system === "linux" ? `check (packages/${name})` : `check (packages/${name}, ${system})`;
      runs.push({ databaseId: id, displayTitle: `publish-npm-owner check @ ${sha}: packages/${name}`, createdAt: "2026-12-26T09:00:00Z", status: "completed", conclusion: "success", jobs: [{ name: job, conclusion: "success" }] });
      id += 1;
    }
  }
  return runs;
}

/** Every named package has a passed check on linux. */
const linuxChecks = (sha, names) => checkRuns(sha, Object.fromEntries(names.map((name) => [name, ["linux"]])));

/**
 * A stand-in for gh only. conclusions maps a package directory to the conclusion its publication ends with (default success). Each started
 * publication is listed with its title and creation time. checks are the listed check runs, with their jobs. decoys are extra listed runs;
 * duplicate adds a second run with our title after the start.
 */
function fakeGh({ conclusions = {}, decoys = [], duplicate = false, checks = [] } = {}) {
  const runs = [];
  const started = [];
  const startArgs = [];
  const viewed = [];
  let violations = 0;
  let listsBeforeStart = 0;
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
      if (startArgs.length === 0) listsBeforeStart += 1;
      const listed = runs.map((run) => ({ databaseId: run.id, displayTitle: run.title, createdAt: run.createdAt, status: run.ended ? "completed" : "in_progress", conclusion: run.ended ? run.conclusion : null }));
      const extra = duplicate && runs.length ? [{ ...listed[listed.length - 1], databaseId: 999 }] : [];
      const checkList = checks.map(({ jobs, ...run }) => run);
      return JSON.stringify([...decoys, ...listed, ...extra, ...checkList]);
    }
    if (args[0] === "run" && args[1] === "view") {
      const id = Number(args[2]);
      if (args.includes("jobs")) return JSON.stringify({ jobs: checks.find((run) => run.databaseId === id)?.jobs ?? [] });
      viewed.push(id);
      const run = runs.find((item) => item.id === id);
      run.ended = true;
      return JSON.stringify({ status: "completed", conclusion: run.conclusion });
    }
    throw new Error(`unexpected gh call: ${args.join(" ")}`);
  };
  return { gh, started, startArgs, viewed, violations: () => violations, listsBeforeStart: () => listsBeforeStart };
}

/** gh that fails with an error on each call that the predicate picks, up to `times` times, then answers as `inner` does. */
function failing(inner, predicate, times) {
  let left = times;
  return (args) => {
    if (predicate(args) && left > 0) { left -= 1; throw new Error("HTTP 502 from GitHub"); }
    return inner(args);
  };
}

function run(root, args, { gh, fake, out = [], err = [], pollLimit } = {}) {
  return main(args, {
    root,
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
  const { root, sha } = repoWith(CHAIN);
  assert.deepEqual(orderPackages(readNpmAt(root, sha), ["e", "d", "c", "b", "a"]), ["a", "b", "c", "d", "e"]);
});

test("the manifests are read at the commit: an uncommitted change in the working tree is neither ordered nor listed", async () => {
  const { root, sha } = repoWith({ a: {}, b: { dependencies: { a: "1.0.0" } } });
  // The working tree says a needs b, which would be a cycle; and it has a package c that the commit does not have.
  fs.writeFileSync(path.join(root, "packages/a/package.json"), JSON.stringify({ name: "a", version: "1.0.0", dependencies: { b: "1.0.0" } }));
  fs.mkdirSync(path.join(root, "packages/c"), { recursive: true });
  fs.writeFileSync(path.join(root, "packages/c/package.json"), JSON.stringify({ name: "c", version: "1.0.0" }));
  const fake = fakeGh({ checks: linuxChecks(sha, ["a", "b", "c"]) });
  assert.equal(await run(root, [sha, "a", "b"], { fake }), 0);
  assert.deepEqual(fake.started, ["packages/a", "packages/b"]);
  const err = [];
  assert.equal(await run(root, [sha, "c"], { fake, err }), 1);
  assert.match(err.join(""), /not a package of this workspace at/);
  assert.deepEqual(fake.started, ["packages/a", "packages/b"], "c is not started");
});

test("a commit with no packages folder, or a name that is not a commit, is refused with exit 1 and nothing is started", async () => {
  const { root, sha } = repoWith({ a: {} });
  const fake = fakeGh({ checks: linuxChecks(sha, ["a"]) });
  const err = [];
  assert.equal(await run(root, ["b".repeat(40), "a"], { fake, err }), 1);
  assert.equal(await run(root, [sha, "nope"], { fake, err }), 1);
  assert.match(err.join(""), /not a package of this workspace at/);
  assert.deepEqual(fake.started, []);
});

test("a cycle among the requested packages is refused with exit 1, and nothing is started", async () => {
  const { root, sha } = repoWith({ a: { dependencies: { b: "1.0.0" } }, b: { dependencies: { a: "1.0.0" } } });
  const fake = fakeGh({ checks: linuxChecks(sha, ["a", "b"]) });
  const err = [];
  assert.equal(await run(root, [sha, "a", "b"], { fake, err }), 1);
  assert.match(err.join(""), /cycle among the packages/);
  assert.deepEqual(fake.started, []);
});

test("the checks are read once, by title, and each package is handed only the ids of its own checks, one per system", async () => {
  const { root, sha } = repoWith({ a: {}, c: { os: ["win32"] } });
  const fake = fakeGh({ checks: checkRuns(sha, { a: ["linux"], c: ["linux", "macos", "windows"] }) });
  const out = [];
  assert.equal(await run(root, [sha, "a", "c"], { fake, out }), 0);
  assert.equal(fake.listsBeforeStart(), 1, "one read of the checks before the first start");
  assert.deepEqual(fake.started, ["packages/a", "packages/c"]);
  assert.ok(fake.startArgs[0].includes("proof_runs=200"), fake.startArgs[0].join(" "));
  assert.ok(fake.startArgs[1].includes("proof_runs=201 202 203"), fake.startArgs[1].join(" "));
  assert.match(out.join(""), /publish c with proof_runs 201 202 203/);
});

test("a package without a passed check on one of its systems is held before anything starts, and named with the systems it lacks", async () => {
  const { root, sha } = repoWith({ a: {}, c: { os: ["win32"] } });
  const fake = fakeGh({ checks: checkRuns(sha, { a: ["linux"], c: ["linux"] }) });
  const out = [];
  assert.equal(await run(root, [sha, "a", "c"], { fake, out }), 1);
  assert.match(out.join(""), /held before start c: no passed check on macos, windows/);
  assert.deepEqual(fake.started, ["packages/a"], "a goes on; c is never started");
});

test("a package that needs a package held before start is held too, and the rest goes on", async () => {
  const { root, sha } = repoWith({ a: { os: ["win32"] }, b: { dependencies: { a: "1.0.0" } }, e: {} });
  const fake = fakeGh({ checks: checkRuns(sha, { a: ["linux"], b: ["linux"], e: ["linux"] }) });
  const out = [];
  assert.equal(await run(root, [sha, "a", "b", "e"], { fake, out }), 1);
  assert.match(out.join(""), /held before start a: no passed check on macos, windows/);
  assert.match(out.join(""), /held before start b: needs a, which is held/);
  assert.deepEqual(fake.started, ["packages/e"]);
  assert.match(out.join(""), /published: e/);
});

test("every start is from main: no --ref is passed, and a --ref argument is refused with exit 2", async () => {
  const { root, sha } = repoWith({ a: {} });
  const fake = fakeGh({ checks: linuxChecks(sha, ["a"]) });
  assert.equal(await run(root, [sha, "a"], { fake }), 0);
  assert.equal(fake.startArgs[0].includes("--ref"), false, fake.startArgs[0].join(" "));
  const err = [];
  assert.equal(await run(root, ["--ref", "main", sha, "a"], { fake, err }), 2);
  assert.equal(fake.started.length, 1);
});

test("--dry-run prints the order, what would publish with which ids, and starts nothing", async () => {
  const { root, sha } = repoWith({ a: {}, b: {} });
  const fake = fakeGh({ checks: linuxChecks(sha, ["a", "b"]) });
  const out = [];
  assert.equal(await run(root, ["--dry-run", sha, "a", "b"], { fake, out }), 0);
  assert.deepEqual(fake.started, []);
  assert.match(out.join(""), /would publish a with proof_runs 200/);
  assert.match(out.join(""), /would publish b with proof_runs 201/);
  assert.match(out.join(""), /dry run: starts nothing/);
});

test("the passed checks read are the newest completed run that passed for each package and system; a run still going or for another package is not read", async () => {
  const { root, sha } = repoWith({ a: {} });
  const checks = [
    { databaseId: 300, displayTitle: `publish-npm-owner check @ ${sha}: packages/a`, createdAt: "2026-12-26T11:00:00Z", status: "in_progress", conclusion: null },
    { databaseId: 200, displayTitle: `publish-npm-owner check @ ${sha}: packages/a`, createdAt: "2026-12-26T09:00:00Z", status: "completed", conclusion: "success", jobs: [{ name: "check (packages/a)", conclusion: "success" }] },
    { databaseId: 201, displayTitle: `publish-npm-owner check @ ${sha}: packages/ab`, createdAt: "2026-12-26T12:00:00Z", status: "completed", conclusion: "success", jobs: [{ name: "check (packages/ab)", conclusion: "success" }] },
  ];
  const gh = (args) => (args[1] === "list" ? JSON.stringify(checks.map(({ jobs, ...run }) => run)) : JSON.stringify({ jobs: checks.find((run) => run.databaseId === Number(args[2])).jobs ?? [] }));
  const passed = passedNpmChecks(sha, ["packages/a"], gh);
  assert.deepEqual([...passed], [["packages/a|linux", 200]]);
});

test("a cancelled publication holds the package and what needs it, and the rest goes on", async () => {
  const { root, sha } = repoWith(CHAIN);
  const fake = fakeGh({ conclusions: { "packages/a": "cancelled" }, checks: linuxChecks(sha, Object.keys(CHAIN)) });
  const out = [];
  assert.equal(await run(root, [sha, "a", "b", "c", "d", "e"], { fake, out }), 1);
  assert.deepEqual(fake.started, ["packages/a", "packages/e"], "b, c and d are held before they start; e goes on");
  const text = out.join("");
  assert.match(text, /held a: run 100 ended cancelled/);
  assert.match(text, /held b: needs a, which is held/);
  assert.match(text, /held c: needs b, which is held/);
  assert.match(text, /held d: needs a, which is held/);
  assert.match(text, /published: e/);
  assert.equal(fake.violations(), 0);
});

test("one run is open at a time: each package waits for its run to end before the next starts", async () => {
  const { root, sha } = repoWith(CHAIN);
  const fake = fakeGh({ checks: linuxChecks(sha, Object.keys(CHAIN)) });
  assert.equal(await run(root, [sha, "a", "b", "c", "d", "e"], { fake }), 0);
  assert.deepEqual(fake.started, ["packages/a", "packages/b", "packages/c", "packages/d", "packages/e"], "the workflow takes packages/<name>");
  assert.equal(fake.violations(), 0);
  assert.equal(new Set(fake.viewed).size, 5, "each started run is then waited on");
});

test("the run started is the one with this exact title created after the start: an old or other run is never taken", async () => {
  const { root, sha } = repoWith({ a: {} });
  const old = { databaseId: 7, displayTitle: `publish-npm-owner publish @ ${sha}: packages/a`, createdAt: new Date(T0 - 3600_000).toISOString(), status: "completed", conclusion: "failure" };
  const other = { databaseId: 8, displayTitle: `publish-npm-owner publish @ ${"b".repeat(40)}: packages/b`, createdAt: new Date(T0 + 2000).toISOString(), status: "in_progress", conclusion: null };
  const fake = fakeGh({ decoys: [old, other], checks: linuxChecks(sha, ["a"]) });
  assert.equal(await run(root, [sha, "a"], { fake }), 0);
  assert.deepEqual(fake.viewed, [100], "only the started run is waited on; the decoys are never read");
});

test("a run for a package whose name starts with this one is not this run: the title must match exactly", async () => {
  const { root, sha } = repoWith({ a: {} });
  const longer = { databaseId: 8, displayTitle: `publish-npm-owner publish @ ${sha}: packages/ab`, createdAt: new Date(T0 + 2000).toISOString(), status: "in_progress", conclusion: null };
  const fake = fakeGh({ decoys: [longer], checks: linuxChecks(sha, ["a"]) });
  assert.equal(await run(root, [sha, "a"], { fake }), 0);
  assert.deepEqual(fake.viewed, [100]);
});

test("two runs that match the started title are refused: the package is held, and nothing else is started", async () => {
  const { root, sha } = repoWith({ a: {}, b: {} });
  const fake = fakeGh({ duplicate: true, checks: linuxChecks(sha, ["a", "b"]) });
  const out = [];
  const err = [];
  assert.equal(await run(root, [sha, "a", "b"], { fake, out, err }), 1);
  assert.equal(fake.started.length, 1, "the package is held, and b is not started");
  assert.match(out.join(""), /held a: 2 runs are titled/);
  assert.match(out.join(""), /held b: not started: a could not be followed/);
  assert.equal(err.join(""), "", "the reason is printed with the held package, not on the error stream");
});

test("a title that never appears within the checks is held: the package is named, and nothing else is started", async () => {
  const { root, sha } = repoWith({ a: {}, b: {} });
  const fake = fakeGh({ checks: linuxChecks(sha, ["a", "b"]) });
  const gh = (args) => (args[0] === "run" && args[1] === "list" && args.includes("100") ? "[]" : fake.gh(args));
  const out = [];
  assert.equal(await run(root, [sha, "a", "b"], { gh, out }), 1);
  assert.deepEqual(fake.started, ["packages/a"]);
  assert.match(out.join(""), /held a: no run titled .* appeared within 20 checks/);
  assert.match(out.join(""), /held b: not started: a could not be followed/);
});

test("a gh failure while waiting is asked again once: one failure is absorbed and the batch goes on", async () => {
  const { root, sha } = repoWith({ a: {}, b: {} });
  const fake = fakeGh({ checks: linuxChecks(sha, ["a", "b"]) });
  const gh = failing(fake.gh, (args) => args[1] === "list" && args.includes("100"), 1);
  assert.equal(await run(root, [sha, "a", "b"], { gh }), 0);
  assert.deepEqual(fake.started, ["packages/a", "packages/b"]);
});

test("a second gh failure on the same wait stops the batch: the package is held, and no later package is started", async () => {
  const { root, sha } = repoWith({ a: {}, b: {} });
  const fake = fakeGh({ checks: linuxChecks(sha, ["a", "b"]) });
  const gh = failing(fake.gh, (args) => args[1] === "view" && !args.includes("jobs"), 2);
  const out = [];
  assert.equal(await run(root, [sha, "a", "b"], { gh, out }), 1);
  assert.deepEqual(fake.started, ["packages/a"], "b is never started after a's run cannot be followed");
  assert.match(out.join(""), /held a: gh failed twice on run view/);
  assert.match(out.join(""), /held b: not started: a could not be followed/);
});

test("a run that never ends within the poll limit stops the batch: it is held and nothing else is started", async () => {
  const { root, sha } = repoWith({ a: {}, b: {} });
  const fake = fakeGh({ checks: linuxChecks(sha, ["a", "b"]) });
  const gh = (args) => (args[0] === "run" && args[1] === "view" && !args.includes("jobs") ? JSON.stringify({ status: "in_progress", conclusion: null }) : fake.gh(args));
  const out = [];
  assert.equal(await run(root, [sha, "a", "b"], { gh, out, pollLimit: 3 }), 1);
  assert.deepEqual(fake.started, ["packages/a"]);
  assert.match(out.join(""), /held a: run 100 is still in_progress after 3 checks/);
});

test("readNpmAt: a folder listing that git cannot read is a refusal that names git, not an empty set of packages", () => {
  const { root, sha } = repoWith({ a: {} });
  const tree = git(root, ["rev-parse", `${sha}:packages`]);
  fs.rmSync(path.join(root, ".git", "objects", tree.slice(0, 2), tree.slice(2)));
  assert.throws(() => readNpmAt(root, sha), /git ls-tree .* packages\/ failed/);
});

test("readNpmAt: a package.json with no name is no package: it is not listed", () => {
  const { root, sha } = repoWith({ a: {} });
  const next = commit(root, { "packages/nameless/package.json": '{"version":"1.0.0"}\n' });
  assert.deepEqual([...readNpmAt(root, next).keys()], ["a"]);
});

test("readNpmAt: each package's name, version, folder, private flag and dependencies are read as written; a package with no version has an empty one", () => {
  const { root, sha } = repoWith({
    a: { version: "2.1.0", private: true, dependencies: { z: "1.0.0" }, optionalDependencies: { y: "^3" } },
    b: { version: undefined },
  });
  const units = readNpmAt(root, sha);
  assert.deepEqual(units.get("a"), {
    name: "a", version: "2.1.0", dir: "packages/a", private: true,
    deps: [{ name: "z", spec: "1.0.0", kind: "dependencies" }, { name: "y", spec: "^3", kind: "optionalDependencies" }],
  });
  assert.deepEqual(units.get("b"), { name: "b", version: "", dir: "packages/b", private: false, deps: [] });
});

test("passedNpmChecks: with no package to read it asks GitHub nothing", () => {
  const gh = () => { throw new Error("gh was called"); };
  assert.equal(passedNpmChecks("c".repeat(40), [], gh).size, 0);
});

test("passedNpmChecks: a run still going is not read, even where one of its jobs has passed", () => {
  const { sha } = repoWith({ a: {} });
  const checks = [
    { databaseId: 300, displayTitle: `publish-npm-owner check @ ${sha}: packages/a`, createdAt: "2026-12-26T11:00:00Z", status: "in_progress", conclusion: null, jobs: [{ name: "check (packages/a)", conclusion: "success" }] },
    { databaseId: 200, displayTitle: `publish-npm-owner check @ ${sha}: packages/a`, createdAt: "2026-12-26T09:00:00Z", status: "completed", conclusion: "success", jobs: [{ name: "check (packages/a)", conclusion: "success" }] },
  ];
  const gh = (args) => (args[1] === "list" ? JSON.stringify(checks.map(({ jobs, ...run }) => run)) : JSON.stringify({ jobs: checks.find((run) => run.databaseId === Number(args[2])).jobs }));
  assert.deepEqual([...passedNpmChecks(sha, ["packages/a"], gh)], [["packages/a|linux", 200]]);
});

test("passedNpmChecks: a job that did not pass, or that is not a package check, is no pass", () => {
  const { sha } = repoWith({ a: {} });
  const checks = [
    { databaseId: 300, displayTitle: `publish-npm-owner check @ ${sha}: packages/a`, createdAt: "2026-12-26T11:00:00Z", status: "completed", conclusion: "failure", jobs: [{ name: "check (packages/a)", conclusion: "failure" }, { name: "publish", conclusion: "success" }] },
  ];
  const gh = (args) => (args[1] === "list" ? JSON.stringify(checks.map(({ jobs, ...run }) => run)) : JSON.stringify({ jobs: checks[0].jobs }));
  assert.equal(passedNpmChecks(sha, ["packages/a"], gh).size, 0);
});

test("a gh failure while waiting is followed by a pause of one poll before the second try", async () => {
  const { root, sha } = repoWith({ a: {} });
  const fake = fakeGh({ checks: linuxChecks(sha, ["a"]) });
  const pauses = [];
  const gh = failing(fake.gh, (args) => args[1] === "list" && args.includes("100"), 1);
  assert.equal(await main([sha, "a"], { root, gh, now: () => T0, sleep: async (ms) => { pauses.push(ms); }, pollMs: 7, pollLimit: 5, out: () => {}, err: () => {} }), 0);
  assert.ok(pauses.includes(7), `pauses: ${pauses}`);
});

test("the publication start carries exactly its inputs: the workflow, the package, the commit, check_only false, and the proof run ids", async () => {
  const { root, sha } = repoWith({ a: {} });
  const fake = fakeGh({ checks: linuxChecks(sha, ["a"]) });
  assert.equal(await run(root, [sha, "a"], { fake }), 0);
  assert.deepEqual(fake.startArgs[0], ["workflow", "run", WORKFLOW, "-R", REPOSITORY, "-f", "package=packages/a", "-f", `commit=${sha}`, "-f", "check_only=false", "-f", "proof_runs=200"]);
});

test("a title that never appears is looked for FIND_LIMIT times, one check after another, and then held with the pauses between", async () => {
  const { root, sha } = repoWith({ a: {} });
  const fake = fakeGh({ checks: linuxChecks(sha, ["a"]) });
  const lists = [];
  const pauses = [];
  const gh = (args) => {
    if (args[0] === "run" && args[1] === "list" && args.includes("100")) { lists.push(args); return "[]"; }
    return fake.gh(args);
  };
  const out = [];
  assert.equal(await main([sha, "a"], { root, gh, now: () => T0, sleep: async (ms) => { pauses.push(ms); }, pollMs: 7, pollLimit: 5, out: (text) => out.push(text), err: () => {} }), 1);
  assert.equal(lists.length, 20, "twenty looks, FIND_LIMIT");
  assert.equal(pauses.length, 19, "a pause between each two looks");
  assert.match(out.join(""), /held a: no run titled .* appeared within 20 checks/);
});

test("a run still going is looked at pollLimit times with a pause between looks, then held", async () => {
  const { root, sha } = repoWith({ a: {} });
  const fake = fakeGh({ checks: linuxChecks(sha, ["a"]) });
  const views = [];
  const pauses = [];
  const gh = (args) => {
    if (args[0] === "run" && args[1] === "view" && !args.includes("jobs")) {
      views.push(args);
      return JSON.stringify({ status: "in_progress", conclusion: null });
    }
    return fake.gh(args);
  };
  assert.equal(await main([sha, "a"], { root, gh, now: () => T0, sleep: async (ms) => { pauses.push(ms); }, pollMs: 7, pollLimit: 3, out: () => {}, err: () => {} }), 1);
  assert.equal(views.length, 3, "three looks, the poll limit");
  assert.deepEqual(pauses, [7, 7], "a pause after each look that found it still going");
});

test("the command: a commit that is not a full sha with names, or no package at all, is usage with exit 2, each on its own", async () => {
  const { root, sha } = repoWith({ a: {} });
  const err = [];
  assert.equal(await run(root, ["nothex", "@rightkit/a"], { err, fake: fakeGh() }), 2);
  assert.equal(await run(root, [sha], { err, fake: fakeGh() }), 2);
  assert.equal(err.length, 2);
});

test("--dry-run names the order in one line: the packages, dependencies first", async () => {
  const { root, sha } = repoWith({ a: {}, b: {} });
  const out = [];
  assert.equal(await run(root, ["--dry-run", sha, "b", "a"], { fake: fakeGh({ checks: linuxChecks(sha, ["a", "b"]) }), out }), 0);
  assert.match(out.join(""), /^order: a b$/m);
});
