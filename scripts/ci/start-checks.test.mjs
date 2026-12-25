import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import test, { after } from "node:test";
import { main, neededFirst, openCrates, RUN_LIMIT } from "./start-checks.mjs";
import { readWorkspace } from "./publish-batch.mjs";

const made = [];
after(() => { for (const dir of made) fs.rmSync(dir, { recursive: true, force: true }); });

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
};

const dep = (name, req = "0.2.0") => `${name} = { version = "${req}", path = "../${name}" }\n`;

function crateFiles(name, { version = "0.2.0", deps = "", packageExtra = "" } = {}) {
  return {
    [`crates/${name}/Cargo.toml`]: `[package]\nname = "${name}"\nversion = "${version}"\nedition = "2021"\n${packageExtra}\n[dependencies]\n${deps}`,
    [`crates/${name}/src/lib.rs`]: "pub fn value() -> u32 { 1 }\n",
  };
}

/** Lets the registry answer as the given versions per crate name; a crate without a list is not on the registry. */
function registry(live) {
  return async (url) => {
    const name = decodeURIComponent(new URL(url).pathname.split("/").pop());
    const lines = (live[name] ?? []).map((vers) => JSON.stringify({ name, vers, yanked: false, cksum: "0".repeat(64) })).join("\n");
    if (!live[name]) return { status: 404, ok: false, text: async () => "" };
    return { status: 200, ok: true, text: async () => `${lines}\n` };
  };
}

const crateOf = (dryRunLine) => dryRunLine.match(/crates=(.*?) -f commit=/)[1].split(" ");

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
  let out = "";
  const code = await main(["--dry-run", "linux", sha, "2"], { root: dir, fetchImpl: registry({}), out: (text) => { out += text; }, err: () => {} });
  assert.equal(code, 0);
  const [summary, line] = out.trim().split("\n");
  assert.equal(summary, "linux: 4 crates in 1 run(s)");
  assert.deepEqual(crateOf(line), ["a", "b", "c", "d"]);
});

test("a run takes at most 250 crates: 251 names are split into a run of 250 and a run of 1, in order", async () => {
  const names = Array.from({ length: RUN_LIMIT + 1 }, (_, i) => `k${String(i).padStart(3, "0")}`);
  const files = { ...base };
  for (const name of names) Object.assign(files, crateFiles(name));
  const { dir, sha } = repo(files);
  let out = "";
  assert.equal(await main(["--dry-run", "linux", sha, "4", ...names], { root: dir, out: (text) => { out += text; }, err: () => {} }), 0);
  const lines = out.trim().split("\n");
  assert.equal(lines[0], `linux: ${names.length} crates in 2 run(s)`);
  assert.deepEqual(lines.slice(1).map((line) => crateOf(line).length), [RUN_LIMIT, 1]);
  assert.deepEqual(lines.slice(1).flatMap(crateOf), names);
});

test("--dry-run prints each command and starts none; without it each command is started with gh and its answer printed", async () => {
  const { dir, sha } = repo({ ...base, ...crateFiles("a") });
  const calls = [];
  const exec = (file, args) => { calls.push([file, args]); return "https://example.invalid/run/1\n"; };
  let out = "";
  assert.equal(await main(["--dry-run", "linux", sha, "2", "a"], { root: dir, exec, out: (text) => { out += text; }, err: () => {} }), 0);
  assert.equal(calls.length, 0, "a dry run starts nothing");
  assert.match(out, /^gh workflow run publish-crate-owner\.yml /m);
  out = "";
  assert.equal(await main(["linux", sha, "2", "a"], { root: dir, exec, out: (text) => { out += text; }, err: () => {} }), 0);
  assert.equal(calls.length, 1);
  assert.equal(calls[0][0], "gh");
  assert.ok(calls[0][1].includes("crates=a"));
  assert.ok(calls[0][1].includes("check_only=true"));
  assert.ok(calls[0][1].includes("system=linux"));
  assert.match(out, /https:\/\/example\.invalid\/run\/1/);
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

test("the branch of each run is main unless --ref names another, and a branch that starts with a dash is refused", async () => {
  const { dir, sha } = repo({ ...base, ...crateFiles("a") });
  let out = "";
  const io = { root: dir, out: (text) => { out += text; }, err: () => {} };
  await main(["--dry-run", "linux", sha, "2", "a"], io);
  assert.match(out, / --ref main /);
  out = "";
  await main(["--dry-run", "--ref", "claude/x", "linux", sha, "2", "a"], io);
  assert.match(out, / --ref claude\/x /);
  assert.equal(await main(["--dry-run", "--ref", "--x", "linux", sha, "2", "a"], { ...io, err: () => {} }), 2);
});

test("a crate is started only on the systems it is checked on: a crate with Windows code is not started on macos", async () => {
  const { dir, sha } = repo({
    ...base,
    ...crateFiles("lin"),
    ...crateFiles("win"),
  });
  fs.writeFileSync(path.join(dir, "crates/win/src/lib.rs"), "#[cfg(windows)]\nfn a() {}\n");
  git(dir, ["add", "-A"]);
  git(dir, ["-c", "user.name=test", "-c", "user.email=test@example.invalid", "-c", "commit.gpgsign=false", "commit", "-q", "-m", "win"]);
  const commitWin = git(dir, ["rev-parse", "HEAD"]);
  let out = "";
  const io = { root: dir, out: (text) => { out += text; }, err: () => {} };
  assert.equal(await main(["--dry-run", "macos", commitWin, "2", "lin", "win"], io), 0);
  assert.match(out, /^macos: 1 crates in 1 run\(s\)/);
  assert.match(out, /crates=win -f/);
  out = "";
  assert.equal(await main(["--dry-run", "linux", commitWin, "2", "lin", "win"], io), 0);
  assert.match(out, /^linux: 2 crates in 1 run\(s\)/);
});

test("a system that is not one of the three, and a width of 0, are refused with exit 2 and nothing is started", async () => {
  const { dir, sha } = repo({ ...base, ...crateFiles("a") });
  const calls = [];
  const io = { root: dir, exec: (...args) => { calls.push(args); return ""; }, out: () => {}, err: () => {} };
  assert.equal(await main(["beos", sha, "2", "a"], io), 2);
  assert.equal(await main(["linux", sha, "0", "a"], io), 2);
  assert.equal(calls.length, 0);
});

test("an unknown name is refused with exit 1, and a missing width with exit 2", async () => {
  const { dir, sha } = repo({ ...base, ...crateFiles("a") });
  const io = { root: dir, out: () => {}, err: () => {} };
  assert.equal(await main(["--dry-run", "linux", sha, "2", "nope"], io), 1);
  assert.equal(await main(["linux", sha], io), 2);
});
