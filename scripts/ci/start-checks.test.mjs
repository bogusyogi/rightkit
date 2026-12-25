import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import test, { after } from "node:test";
import { main, neededFirst, npmNeededFirst, openCrates, openPackages, RUN_LIMIT } from "./start-checks.mjs";
import { readWorkspace } from "./publish-batch.mjs";
import { readNpmAt } from "./publish-npm-batch.mjs";

const made = [];
after(() => { for (const dir of made) fs.rmSync(dir, { recursive: true, force: true }); });

function git(cwd, args) {
  const result = spawnSync("git", args, { cwd, encoding: "utf8", maxBuffer: 64 * 1024 * 1024 });
  if (result.status !== 0) throw new Error(`git ${args.join(" ")}: ${result.stderr}`);
  return result.stdout.trim();
}

/** Writes files into the repository and commits them on the current branch; returns the new commit. */
function commit(dir, files, message = "change") {
  for (const [file, text] of Object.entries(files)) {
    fs.mkdirSync(path.dirname(path.join(dir, file)), { recursive: true });
    fs.writeFileSync(path.join(dir, file), text);
  }
  git(dir, ["add", "-A"]);
  git(dir, ["-c", "user.name=test", "-c", "user.email=test@example.invalid", "-c", "commit.gpgsign=false", "commit", "-q", "-m", message]);
  return git(dir, ["rev-parse", "HEAD"]);
}

function repo(files) {
  const dir = fs.mkdtempSync(path.join(os.tmpdir(), "start-checks-"));
  made.push(dir);
  git(dir, ["init", "-q", "-b", "main"]);
  return { dir, sha: commit(dir, files, "base") };
}

const base = {
  "Cargo.toml": '[workspace]\nmembers = ["crates/*"]\n',
  "ci/gate.config.json": "{}\n",
  "ci/known-red.json": "{}\n",
  "scripts/ci/check.mjs": "export const a = 1;\n",
  ".github/workflows/publish-crate-owner.yml": "name: crate\n",
  ".github/workflows/publish-npm-owner.yml": "name: npm\n",
};

const dep = (name, req = "0.2.0") => `${name} = { version = "${req}", path = "../${name}" }\n`;

function crateFiles(name, { version = "0.2.0", deps = "", packageExtra = "" } = {}) {
  return {
    [`crates/${name}/Cargo.toml`]: `[package]\nname = "${name}"\nversion = "${version}"\nedition = "2021"\n${packageExtra}\n[dependencies]\n${deps}`,
    [`crates/${name}/src/lib.rs`]: "pub fn value() -> u32 { 1 }\n",
  };
}

/** A registry answer per package or crate name: live maps a name to the versions it lists; any other name is not published. */
function registry(live) {
  return async (url) => {
    const name = decodeURIComponent(url.split("/").pop());
    if (!live[name]) return { status: 404, ok: false, text: async () => "" };
    if (url.includes("registry.npmjs.org")) {
      const versions = Object.fromEntries(live[name].map((version) => [version, {}]));
      return { status: 200, ok: true, text: async () => JSON.stringify({ versions }) };
    }
    return { status: 200, ok: true, text: async () => live[name].map((vers) => JSON.stringify({ name, vers, yanked: false, cksum: "0".repeat(64) })).join("\n") + "\n" };
  };
}

const crateOf = (dryRunLine) => dryRunLine.match(/crates=(.*?) -f commit=/)[1].split(" ");

/** Collects out and err text, and a fake gh that records each call and answers with a run url. */
function capture(extra = {}) {
  const io = { out: "", err: "", calls: [] };
  return {
    io,
    options: {
      out: (text) => { io.out += text; },
      err: (text) => { io.err += text; },
      exec: (file, args) => { io.calls.push([file, args]); return "https://example.invalid/run/1\n"; },
      ...extra,
    },
  };
}

test("the open crates start most needed first, ties by name: the crate that the most others need comes first", async () => {
  const { dir, sha } = repo({
    ...base,
    ...crateFiles("a"),
    ...crateFiles("b", { deps: dep("a") }),
    ...crateFiles("c", { deps: dep("a") + dep("b") }),
    ...crateFiles("d"),
  });
  const workspace = readWorkspace(dir, sha);
  assert.deepEqual(neededFirst(workspace, ["d", "c", "b", "a"]), ["a", "b", "c", "d"]);
  const { io, options } = capture();
  assert.equal(await main(["--dry-run", "linux", sha, "2"], { ...options, root: dir, fetchImpl: registry({}) }), 0);
  const [summary, line] = io.out.trim().split("\n");
  assert.equal(summary, "linux: 4 crates in 1 run(s)");
  assert.deepEqual(crateOf(line), ["a", "b", "c", "d"]);
});

test("a run takes at most 250 crates: 251 names are split into a run of 250 and a run of 1, in order", async () => {
  const names = Array.from({ length: RUN_LIMIT + 1 }, (_, i) => `k${String(i).padStart(3, "0")}`);
  const files = { ...base };
  for (const name of names) Object.assign(files, crateFiles(name));
  const { dir, sha } = repo(files);
  const { io, options } = capture();
  assert.equal(await main(["--dry-run", "linux", sha, "4", ...names], { ...options, root: dir }), 0);
  const lines = io.out.trim().split("\n");
  assert.equal(lines[0], `linux: ${names.length} crates in 2 run(s)`);
  assert.deepEqual(lines.slice(1).map((line) => crateOf(line).length), [RUN_LIMIT, 1]);
  assert.deepEqual(lines.slice(1).flatMap(crateOf), names);
});

test("--dry-run prints each command and starts none; without it each command is started with gh and its answer printed", async () => {
  const { dir, sha } = repo({ ...base, ...crateFiles("a") });
  const dry = capture();
  assert.equal(await main(["--dry-run", "linux", sha, "2", "a"], { ...dry.options, root: dir }), 0);
  assert.equal(dry.io.calls.length, 0, "a dry run starts nothing");
  assert.match(dry.io.out, /^gh workflow run publish-crate-owner\.yml /m);
  const real = capture();
  assert.equal(await main(["linux", sha, "2", "a"], { ...real.options, root: dir }), 0);
  assert.equal(real.io.calls.length, 1);
  assert.equal(real.io.calls[0][0], "gh");
  assert.ok(real.io.calls[0][1].includes("crates=a"));
  assert.ok(real.io.calls[0][1].includes("check_only=true"));
  assert.ok(real.io.calls[0][1].includes("system=linux"));
  assert.match(real.io.out, /https:\/\/example\.invalid\/run\/1/);
});

test("the open crates are the publishable crates whose version the registry does not list as live", async () => {
  const { dir, sha } = repo({
    ...base,
    ...crateFiles("live", { version: "1.0.0" }),
    ...crateFiles("open", { version: "0.1.0" }),
    ...crateFiles("private", { packageExtra: "publish = false\n" }),
  });
  const workspace = readWorkspace(dir, sha);
  assert.deepEqual(await openCrates(workspace, "http://registry.invalid", registry({ live: ["1.0.0"], open: [] })), ["open"]);
});

test("a crate is started only on the systems it is checked on: a crate with Windows code is not started on macos", async () => {
  const { dir } = repo({ ...base, ...crateFiles("lin") });
  const files = { ...crateFiles("win"), "crates/win/src/lib.rs": "#[cfg(windows)]\nfn a() {}\n" };
  const commitWin = commit(dir, files);
  const { io, options } = capture();
  assert.equal(await main(["--dry-run", "macos", commitWin, "2", "lin", "win"], { ...options, root: dir }), 0);
  assert.match(io.out, /^macos: 1 crates in 1 run\(s\)/);
  assert.match(io.out, /crates=win -f/);
  io.out = "";
  assert.equal(await main(["--dry-run", "linux", commitWin, "2", "lin", "win"], { ...options, root: dir }), 0);
  assert.match(io.out, /^linux: 2 crates in 1 run\(s\)/);
});

test("a system that is not one of the three, and a width of 0, are refused with exit 2 and nothing is started", async () => {
  const { dir, sha } = repo({ ...base, ...crateFiles("a") });
  const { io, options } = capture();
  assert.equal(await main(["beos", sha, "2", "a"], { ...options, root: dir }), 2);
  assert.equal(await main(["linux", sha, "0", "a"], { ...options, root: dir }), 2);
  assert.equal(io.calls.length, 0);
});

test("the branch of each run is main unless --ref names another, and a branch name that starts with a dash is refused", async () => {
  const { dir, sha } = repo({ ...base, ...crateFiles("a") });
  git(dir, ["branch", "claude/x"]);
  const first = capture();
  assert.equal(await main(["--dry-run", "linux", sha, "2", "a"], { ...first.options, root: dir }), 0);
  assert.match(first.io.out, / --ref main /);
  const second = capture();
  assert.equal(await main(["--dry-run", "--ref", "claude/x", "linux", sha, "2", "a"], { ...second.options, root: dir }), 0);
  assert.match(second.io.out, / --ref claude\/x /);
  const third = capture();
  assert.equal(await main(["--dry-run", "--ref", "--x", "linux", sha, "2", "a"], { ...third.options, root: dir }), 2);
});

test("an unknown name is refused with exit 1, and a missing width with exit 2", async () => {
  const { dir, sha } = repo({ ...base, ...crateFiles("a") });
  const { options } = capture();
  assert.equal(await main(["--dry-run", "linux", sha, "2", "nope"], { ...options, root: dir }), 1);
  assert.equal(await main(["linux", sha], { ...options, root: dir }), 2);
});

test("a branch that does not exist is refused by name, and nothing is started", async () => {
  const { dir, sha } = repo({ ...base, ...crateFiles("a") });
  const { io, options } = capture();
  assert.equal(await main(["linux", sha, "2", "a"], { ...options, root: dir }), 0, "main exists: the default branch starts");
  assert.equal(await main(["--ref", "no/such", "linux", sha, "2", "a"], { ...options, root: dir }), 1);
  assert.match(io.err, /no branch named no\/such/);
});

test("a check started from a branch whose scripts/ci differs is named before it starts, is refused, and starts with --not-a-proof", async () => {
  const { dir, sha } = repo({ ...base, ...crateFiles("a") });
  git(dir, ["checkout", "-q", "-b", "cand"]);
  commit(dir, { "scripts/ci/check.mjs": "export const a = 2;\n" });
  git(dir, ["checkout", "-q", "main"]);

  const dry = capture();
  assert.equal(await main(["--dry-run", "--ref", "cand", "linux", sha, "2", "a"], { ...dry.options, root: dir }), 0);
  assert.match(dry.io.out, /these checks will not count as proof: scripts\/ci\/check\.mjs differs/);
  assert.equal(dry.io.calls.length, 0);

  const refused = capture();
  assert.equal(await main(["--ref", "cand", "linux", sha, "2", "a"], { ...refused.options, root: dir }), 1);
  assert.match(refused.io.out, /these checks will not count as proof: scripts\/ci\/check\.mjs differs/);
  assert.match(refused.io.err, /pass --not-a-proof/);
  assert.equal(refused.io.calls.length, 0, "nothing is started");

  const forced = capture();
  assert.equal(await main(["--ref", "cand", "--not-a-proof", "linux", sha, "2", "a"], { ...forced.options, root: dir }), 0);
  assert.equal(forced.io.calls.length, 1, "the check is started with --not-a-proof");
});

test("an npm check started from a branch whose publish-npm-owner workflow differs is named and refused; from the commit's own branch it starts", async () => {
  const files = { ...base, ...crateFiles("a"), "packages/n/package.json": '{"name":"@rightkit/n","version":"1.0.0"}\n' };
  const { dir, sha } = repo(files);
  git(dir, ["checkout", "-q", "-b", "cand"]);
  commit(dir, { ".github/workflows/publish-npm-owner.yml": "name: changed\n" });
  git(dir, ["checkout", "-q", "main"]);

  const refused = capture();
  assert.equal(await main(["--ref", "cand", "npm", sha, "@rightkit/n"], { ...refused.options, root: dir, fetchImpl: registry({}) }), 1);
  assert.match(refused.io.out, /these checks will not count as proof: \.github\/workflows\/publish-npm-owner\.yml differs/);
  assert.equal(refused.io.calls.length, 0);

  const own = capture();
  assert.equal(await main(["npm", sha, "@rightkit/n"], { ...own.options, root: dir, fetchImpl: registry({}) }), 0);
  assert.equal(own.io.calls.length, 1);
});

test("npm mode: without names every public @rightkit package whose version is not live is started, on each system npmSystemsFor names, dependencies first", async () => {
  const files = {
    ...base,
    "packages/a/package.json": '{"name":"@rightkit/a","version":"1.0.0"}\n',
    "packages/b/package.json": '{"name":"@rightkit/b","version":"2.0.0","dependencies":{"@rightkit/a":"1.0.0"}}\n',
    "packages/c/package.json": '{"name":"@rightkit/c","version":"3.0.0","os":["win32"]}\n',
    "packages/p/package.json": '{"name":"@rightkit/p","version":"1.0.0","private":true}\n',
    "packages/o/package.json": '{"name":"other","version":"1.0.0"}\n',
  };
  const { dir, sha } = repo(files);
  const { io, options } = capture();
  const fetchImpl = registry({ "@rightkit/a": ["1.0.0"] });
  assert.equal(await main(["--dry-run", "npm", sha], { ...options, root: dir, fetchImpl }), 0);
  const lines = io.out.trim().split("\n");
  assert.equal(lines[0], "npm: 4 runs for 2 packages");
  const started = lines.slice(1).map((line) => [line.match(/-f package=(\S+)/)[1], line.match(/-f system=(\S+)/)[1]]);
  assert.deepEqual(started, [["packages/b", "linux"], ["packages/c", "linux"], ["packages/c", "macos"], ["packages/c", "windows"]]);
  // Every command line (not the summary) carries the workflow, the commit, the package, its system and check_only=true.
  for (const line of lines.slice(1)) {
    assert.match(line, /^gh workflow run publish-npm-owner\.yml /, line);
    assert.ok(line.includes(`-f commit=${sha}`), line);
    assert.ok(line.includes("-f check_only=true"), line);
    assert.match(line, /-f package=packages\/[a-z]+/, line);
    assert.match(line, /-f system=(linux|macos|windows)/, line);
  }
});

test("npm mode: the packages named are started; a name that is not a package of this commit is refused", async () => {
  const files = { ...base, "packages/a/package.json": '{"name":"@rightkit/a","version":"1.0.0"}\n' };
  const { dir, sha } = repo(files);
  const { io, options } = capture();
  assert.equal(await main(["npm", sha, "@rightkit/nope"], { ...options, root: dir, fetchImpl: registry({}) }), 1);
  assert.match(io.err, /not a package of this workspace at/);
  assert.equal(io.calls.length, 0);
  assert.equal(await main(["npm", sha, "@rightkit/a"], { ...options, root: dir, fetchImpl: registry({}) }), 0);
  assert.equal(io.calls.length, 1);
});

test("the open packages are the public @rightkit packages the registry does not list at their version", async () => {
  const { dir, sha } = repo({
    ...base,
    "packages/a/package.json": '{"name":"@rightkit/a","version":"1.0.0"}\n',
    "packages/b/package.json": '{"name":"@rightkit/b","version":"2.0.0"}\n',
  });
  const units = readNpmAt(dir, sha);
  assert.deepEqual(await openPackages(units, registry({ "@rightkit/a": ["1.0.0"] })), ["@rightkit/b"]);
  assert.deepEqual(npmNeededFirst(units, ["@rightkit/b", "@rightkit/a"]), ["@rightkit/a", "@rightkit/b"]);
});

test("--runs lists the newest passed run per crate and system, and the npm run too, and names what still lacks a passed check", async () => {
  const files = {
    ...base,
    ...crateFiles("a"),
    ...crateFiles("b"),
    "crates/b/src/lib.rs": "#[cfg(windows)]\nfn a() {}\n",
    "packages/n/package.json": '{"name":"@rightkit/n","version":"1.0.0"}\n',
  };
  const { dir, sha } = repo(files);
  const other = "b".repeat(40);
  const crateRuns = [
    { databaseId: 1, displayTitle: `publish-crate-owner check @ ${sha}: a b`, createdAt: "2026-12-26T12:00:00Z", status: "completed", conclusion: "failure" },
    { databaseId: 2, displayTitle: `publish-crate-owner check @ ${sha}: b`, createdAt: "2026-12-26T11:00:00Z", status: "completed", conclusion: "failure" },
    { databaseId: 3, displayTitle: `publish-crate-owner check @ ${other}: a`, createdAt: "2026-12-26T13:00:00Z", status: "completed", conclusion: "success" },
  ];
  const npmRuns = [{ databaseId: 4, displayTitle: `publish-npm-owner check @ ${sha}: packages/n`, createdAt: "2026-12-26T10:00:00Z", status: "completed", conclusion: "success" }];
  const jobsByRun = {
    1: [{ name: "check (a)", conclusion: "success" }, { name: "check (b, macos)", conclusion: "failure" }, { name: "check (b, windows)", conclusion: "success" }],
    2: [{ name: "check (b, macos)", conclusion: "success" }],
    4: [{ name: "check (packages/n)", conclusion: "success" }],
  };
  const exec = (file, args) => {
    if (args[1] === "list") return JSON.stringify(args.includes("publish-npm-owner.yml") ? npmRuns : crateRuns);
    return JSON.stringify({ jobs: jobsByRun[args[2]] });
  };
  const { io, options } = capture({ exec });
  assert.equal(await main(["--runs", sha], { ...options, root: dir }), 0);
  assert.match(io.out, /^runs: 1 2 4$/m);
  assert.match(io.out, /^missing: crate:b \(linux\)$/m);
  assert.equal(io.calls.length, 0, "--runs starts nothing");
});

test("--runs without a commit is refused as usage, exit 2", async () => {
  const { dir } = repo({ ...base, ...crateFiles("a") });
  const { io, options } = capture();
  assert.equal(await main(["--runs"], { ...options, root: dir }), 2);
  assert.match(io.err, /usage: start-checks\.mjs/);
});
