import assert from "node:assert/strict";
import childProcess, { spawnSync } from "node:child_process";
import fs from "node:fs";
import { syncBuiltinESMExports } from "node:module";
import os from "node:os";
import path from "node:path";
import test, { after } from "node:test";
import { allowance, main } from "./publish-crate-batch.mjs";

const made = [];
after(() => { for (const dir of made) fs.rmSync(dir, { recursive: true, force: true }); });
const git = (cwd, ...args) => {
  const result = spawnSync("git", ["-c", "user.name=t", "-c", "user.email=t@example.invalid", "-c", "commit.gpgsign=false", ...args], { cwd, encoding: "utf8", windowsHide: true });
  assert.equal(result.status, 0, result.stderr);
  return result.stdout.trim();
};

/** A workspace of `crates` (name -> the crates it needs), a registry and a gh whose publishing runs end with what `result` says. */
function world(crates, { live = {}, unchecked = [], result = () => "success", active = () => [] } = {}) {
  const dir = fs.mkdtempSync(path.join(os.tmpdir(), "crate-batch-"));
  made.push(dir);
  const write = (file, text) => { fs.mkdirSync(path.dirname(path.join(dir, file)), { recursive: true }); fs.writeFileSync(path.join(dir, file), text); };
  write("Cargo.toml", '[workspace]\nmembers = ["crates/*"]\n');
  write("ci/gate.config.json", "{}\n");
  for (const [name, needs] of Object.entries(crates)) {
    write(`crates/${name}/Cargo.toml`, `[package]\nname = "${name}"\nversion = "0.2.0"\nedition = "2021"\n[dependencies]\n${needs.map((need) => `${need} = { version = "0.2.0", path = "../${need}" }\n`).join("")}`);
    write(`crates/${name}/src/lib.rs`, "pub fn value() {}\n");
  }
  git(dir, "init", "-q", "-b", "main");
  git(dir, "add", "-A");
  git(dir, "commit", "-q", "-m", "base");
  const sha = git(dir, "rev-parse", "HEAD");
  const versions = Object.fromEntries(Object.keys(crates).map((name) => [name, live[name] ?? ["0.1.0"]]));
  const started = [];
  let clock = 0;
  const exec = (file, args) => {
    if (args[0] === "workflow") {
      const field = (key) => args.find((arg) => arg.startsWith(`${key}=`)).slice(key.length + 1);
      started.push({ at: clock, crates: field("crates").split(" "), proof: field("proof_runs"), fresh: field("new_names") === "true", ref: args[args.indexOf("--ref") + 1] });
      return `https://github.com/bogusyogi/rightkit/actions/runs/${100 + started.length}\n`;
    }
    if (args[1] === "list") return JSON.stringify(args.includes("publish-npm-owner.yml") ? [] : [...active(started), { databaseId: 7, displayTitle: `publish-crate-owner check @ ${sha}: x`, createdAt: "2026-12-26T00:00:00Z", headSha: sha, status: "completed" }]);
    if (args[2] === "7") return JSON.stringify({ jobs: Object.keys(crates).filter((name) => !unchecked.includes(name)).map((name) => ({ name: `check (${name})`, conclusion: "success" })) });
    const run = started[Number(args[2]) - 101];
    const conclusion = result(run);
    if (conclusion === "success") for (const name of run.crates) versions[name] = [...versions[name], "0.2.0"];
    return JSON.stringify({ status: "completed", conclusion });
  };
  const fetchImpl = async (url) => {
    const list = versions[url.split("/").pop()];
    return list?.length ? { ok: true, status: 200, text: async () => list.map((vers) => JSON.stringify({ vers, yanked: false })).join("\n") } : { ok: false, status: 404, text: async () => "" };
  };
  let text = "";
  const io = { root: dir, exec, fetchImpl, now: () => clock, sleep: async (ms) => { clock += ms; }, out: (part) => { text += part; }, err: (part) => { text += part; } };
  return { dir, sha, started, run: (...args) => main([...args], io), text: () => text };
}

test("crates that need nothing unpublished go out in one run, and the ones they unblock in the next", async () => {
  const w = world({ a: [], b: [], c: ["a", "b"], d: ["c"], e: [] });
  assert.equal(await w.run(w.sha), 0, w.text());
  assert.deepEqual(w.started.map((run) => run.crates), [["a", "b", "e"], ["c"], ["d"]]);
  assert.ok(w.started.every((run) => run.proof === "7" && run.ref === "main" && !run.fresh));
});

test("new names go in runs of their own, five at once and then one every ten minutes", async () => {
  const names = ["n1", "n2", "n3", "n4", "n5", "n6", "n7"];
  const w = world(Object.fromEntries([...names, "u"].map((name) => [name, []])), { live: Object.fromEntries(names.map((name) => [name, []])) });
  assert.equal(await w.run(w.sha), 0, w.text());
  assert.deepEqual(w.started.map((run) => [run.crates.join(" "), run.fresh]), [["u", false], ["n1 n2 n3 n4 n5", true], ["n6", true], ["n7", true]]);
  assert.deepEqual(w.started.slice(2).map((run) => run.at / 60_000), [10, 20]);
});

test("a crate without a passed check and the crates that need it are held and named; the rest is published", async () => {
  const w = world({ a: [], b: ["a"], c: [] }, { unchecked: ["a"] });
  assert.equal(await w.run(w.sha), 1);
  assert.deepEqual(w.started.map((run) => run.crates), [["c"]]);
  assert.match(w.text(), /held: a: no passed check on linux/);
  assert.match(w.text(), /held: b: waits for a/);
});

test("a crate whose run failed is not started again, and what does not need it goes on", async () => {
  const w = world({ a: [], b: ["a"], n: [], m: ["n"] }, { live: { n: [] }, result: (run) => (run.crates.includes("a") ? "failure" : "success") });
  assert.equal(await w.run(w.sha), 1);
  assert.deepEqual(w.started.map((run) => run.crates), [["a"], ["n"], ["m"]]);
  assert.match(w.text(), /held: a: not live after run 101 \(failure\)/);
});

test("a dry run names the same runs and starts none; a live crate is left out; a bad name or option is refused", async () => {
  const w = world({ a: [], b: ["a"], c: [] }, { live: { c: ["0.2.0"] } });
  assert.equal(await w.run("--dry-run", w.sha), 0, w.text());
  assert.equal(w.started.length, 0);
  assert.match(w.text(), /run 1, updates \(1\): a\nrun 2, updates \(1\): b\n/);
  assert.equal(await w.run(w.sha, "nope"), 1);
  assert.equal(await w.run("--publish-all", w.sha), 2);
  assert.equal(w.started.length, 0);
});

test("the allowance is the burst, then what the minutes since give back, never more than the burst", () => {
  const limit = { burst: 5, every: 10 };
  const minute = 60_000;
  assert.equal(allowance(limit, [], 0), 5);
  assert.equal(allowance(limit, [{ at: 0, count: 5 }], 9 * minute), 0);
  assert.equal(allowance(limit, [{ at: 0, count: 5 }], 25 * minute), 2);
  assert.equal(allowance(limit, [{ at: 0, count: 5 }, { at: 20 * minute, count: 2 }], 30 * minute), 1);
  assert.equal(allowance(limit, [{ at: 0, count: 1 }], 900 * minute), 5);
});

const publishing = (id, status) => ({ databaseId: id, displayTitle: "publish-crate-owner publish @ x: a", createdAt: "2026-12-26T00:00:00Z", headSha: "x", status });

test("nothing starts beside a publishing run the command did not start: queued or running, at the start or between two runs", async () => {
  for (const status of ["queued", "in_progress", "waiting", "pending"]) {
    const w = world({ a: [] }, { active: () => [publishing(55, status)] });
    assert.equal(await w.run(w.sha), 1);
    assert.equal(w.started.length, 0, status);
    assert.match(w.text(), /publishing run 55 has not ended/);
  }
  const later = world({ a: [], b: ["a"] }, { active: (started) => (started.length ? [publishing(56, "queued")] : []) });
  assert.equal(await later.run(later.sha), 1);
  assert.deepEqual(later.started.map((run) => run.crates), [["a"]]);
});

test("its own running run, a check and an ended publishing run do not stop it; a dry run only says so", async () => {
  const names = ["n", "u"];
  const own = world(Object.fromEntries(names.map((name) => [name, []])), { live: { n: [] }, active: (started) => [publishing(54, "completed"), { ...publishing(53, "in_progress"), displayTitle: "publish-crate-owner check @ x: a" }, ...started.map((_, i) => publishing(101 + i, "in_progress"))] });
  assert.equal(await own.run(own.sha), 0, own.text());
  assert.deepEqual(own.started.map((run) => run.crates), [["u"], ["n"]]);
  const dry = world({ a: [] }, { active: () => [publishing(55, "queued")] });
  assert.equal(await dry.run("--dry-run", dry.sha), 0, dry.text());
  assert.match(dry.text(), /note: publishing run 55 has not ended/);
});

test("a checkout whose crates or gate settings are not the commit's is refused before anything starts, a dry run too", async () => {
  const cases = {
    "crates/a/src/lib.rs": "#[cfg(windows)]\npub fn value() {}\n",
    "crates/a/src/new.rs": "",
    "ci/gate.config.json": '{"rust":{"a":{"platforms":["linux"]}}}\n',
  };
  for (const [file, text] of Object.entries(cases)) for (const committed of [false, true]) {
    const w = world({ a: [] });
    fs.writeFileSync(path.join(w.dir, file), text);
    if (committed) { git(w.dir, "add", "-A"); git(w.dir, "commit", "-qm", "later"); }
    for (const args of [[w.sha], ["--dry-run", w.sha]]) assert.equal(await w.run(...args), 1, file);
    assert.ok(w.text().includes(`(${file})`), w.text());
    assert.equal(w.started.length, 0);
  }
  const elsewhere = world({ a: [] });
  fs.writeFileSync(path.join(elsewhere.dir, "README.md"), "x");
  assert.equal(await elsewhere.run(elsewhere.sha), 0, elsewhere.text());
});

test("every program the command starts, in the scripts it imports too, is started hidden", async (t) => {
  const w = world({ a: [], b: ["a"] });
  const calls = [];
  for (const name of ["spawn", "spawnSync", "execFile", "execFileSync", "exec", "execSync"]) {
    const real = childProcess[name];
    t.mock.method(childProcess, name, (...args) => {
      calls.push({ command: args.flat().filter((arg) => typeof arg === "string").join(" "), hidden: args.some((arg) => arg?.windowsHide === true) });
      return real(...args);
    });
  }
  syncBuiltinESMExports();
  try { assert.equal(await w.run(w.sha), 0, w.text()); } finally { t.mock.restoreAll(); syncBuiltinESMExports(); }
  for (const wanted of ["rev-parse", "ls-tree", " show ", "--no-renames"]) assert.ok(calls.some((call) => call.command.includes(wanted)), `no ${wanted} among ${calls.length} calls`);
  assert.deepEqual(calls.filter((call) => !call.hidden), []);
});
