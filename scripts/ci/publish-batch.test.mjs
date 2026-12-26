import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import fs from "node:fs";
import http from "node:http";
import os from "node:os";
import path from "node:path";
import test, { after } from "node:test";
import { apiClient } from "./owner-upload.mjs";
import { compareVersions, knownRed, liveNow, MAX_CRATES, main, NEW_NAME_RULE, newestSatisfying, parseManifest, planBatches } from "./publish-batch.mjs";
import { crateIndexPath } from "./publish.mjs";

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

/** A new repository in the temp folder with one commit of `files`. */
function repo(files) {
  const dir = fs.mkdtempSync(path.join(os.tmpdir(), "publish-batch-"));
  made.push(dir);
  git(dir, ["init", "-q", "-b", "main"]);
  return { dir, sha: commit(dir, files, "base") };
}

const base = {
  "Cargo.toml": '[workspace]\nmembers = ["crates/*"]\n',
  "ci/gate.config.json": "{}\n",
  "ci/known-red.json": "{}\n",
};

/** A dependency line on a workspace crate by path, with its version requirement. */
const dep = (name, req) => `${name} = { version = "${req}", path = "../${name}" }\n`;

function crateFiles(name, { version = "0.2.0", deps = "", extra = "" } = {}) {
  return {
    [`crates/${name}/Cargo.toml`]: `[package]\nname = "${name}"\nversion = "${version}"\nedition = "2021"\n\n[dependencies]\n${deps}${extra}`,
    [`crates/${name}/src/lib.rs`]: "pub fn value() -> u32 { 1 }\n",
  };
}

/** A small crates.io sparse index on localhost: rows maps a crate name to its versions. */
async function registry(rows, fn) {
  const server = http.createServer((request, response) => {
    const name = Object.keys(rows).find((candidate) => request.url === `/${crateIndexPath(candidate)}`);
    if (!name) { response.writeHead(404).end(); return; }
    if (rows[name].status) { response.writeHead(rows[name].status).end(); return; }
    response.end(rows[name].map((row) => JSON.stringify({ name, vers: row.vers, yanked: row.yanked ?? false, cksum: "0".repeat(64) })).join("\n") + "\n");
  });
  await new Promise((resolve) => server.listen(0, "127.0.0.1", resolve));
  try { return await fn(`http://127.0.0.1:${server.address().port}`); } finally { server.close(); }
}

const NO_REGISTRY = "http://127.0.0.1:9";

test("a crate listed in ci/known-red.json is refused under any system, and the system and the entry are named", async () => {
  const known = { linux: { "rust:c": "red" }, macos: { "rust:a": "red" }, windows: { "rust:b": "red" } };
  const { dir, sha } = repo({ ...base, ...crateFiles("a"), ...crateFiles("b"), ...crateFiles("c"), "ci/known-red.json": JSON.stringify(known) + "\n" });
  await assert.rejects(planBatches({ root: dir, commit: sha, names: ["a"], indexBase: NO_REGISTRY }), (error) => /known-red/.test(error.message) && /macos/.test(error.message) && /rust:a/.test(error.message));
  await assert.rejects(planBatches({ root: dir, commit: sha, names: ["b"], indexBase: NO_REGISTRY }), (error) => /windows/.test(error.message));
  await assert.rejects(planBatches({ root: dir, commit: sha, names: ["c"], indexBase: NO_REGISTRY }), (error) => /linux/.test(error.message));
});

test("a version that is live with other source than the packed one is left to the uploader, so the batch does not refuse it", async () => {
  const { dir, sha } = repo({ ...base, ...crateFiles("a") });
  await registry({ a: [{ vers: "0.2.0" }] }, async (indexBase) => {
    assert.deepEqual(await planBatches({ root: dir, commit: sha, names: ["a"], indexBase }), { batches: [["a"]] });
  });
});

test("two crates where one needs the other, directly, through others, or as a dev dependency, are split: the needed one goes in the first batch", async () => {
  const { dir, sha } = repo({
    ...base,
    ...crateFiles("b"),
    ...crateFiles("a", { deps: dep("b", "0.2.0") }),
    ...crateFiles("n", { deps: dep("b", "0.2.0") }),
    ...crateFiles("p", { deps: dep("n", "0.2.0") }),
    ...crateFiles("d", { extra: `\n[dev-dependencies]\n${dep("b", "0.2.0")}` }),
    ...crateFiles("c"),
    ...crateFiles("x", { deps: dep("y", "0.2.0") }),
    ...crateFiles("y", { deps: dep("z", "0.2.0") }),
    ...crateFiles("z"),
  });
  assert.deepEqual(await planBatches({ root: dir, commit: sha, names: ["a", "b"], indexBase: NO_REGISTRY }), { batches: [["b"], ["a"]] });
  assert.deepEqual(await planBatches({ root: dir, commit: sha, names: ["d", "b"], indexBase: NO_REGISTRY }), { batches: [["b"], ["d"]] });
  assert.deepEqual(await planBatches({ root: dir, commit: sha, names: ["x", "z", "c", "y"], indexBase: NO_REGISTRY }), { batches: [["c", "z"], ["y"], ["x"]] });
  await registry({ n: [{ vers: "0.2.0" }] }, async (indexBase) => {
    assert.deepEqual(await planBatches({ root: dir, commit: sha, names: ["p", "b", "c"], indexBase }), { batches: [["b", "c"], ["p"]] });
  });
});

test("a cycle among the requested crates is refused and names them", async () => {
  const { dir, sha } = repo({ ...base, ...crateFiles("a", { deps: dep("b", "0.2.0") }), ...crateFiles("b", { deps: dep("a", "0.2.0") }) });
  await assert.rejects(planBatches({ root: dir, commit: sha, names: ["a", "b"], indexBase: NO_REGISTRY }), (error) => /cycle/.test(error.message) && /a/.test(error.message) && /b/.test(error.message));
});

test("a crate whose workspace need is not live in the version it asks for is refused, and a live one is accepted", async () => {
  const { dir, sha } = repo({ ...base, ...crateFiles("b", { version: "0.3.0" }), ...crateFiles("a", { deps: dep("b", "0.3.0") }) });
  await registry({ b: [{ vers: "0.2.0" }] }, async (indexBase) => {
    await assert.rejects(planBatches({ root: dir, commit: sha, names: ["a"], indexBase }), (error) => /a needs b 0\.3\.0/.test(error.message));
  });
  await registry({ b: [{ vers: "0.2.0" }, { vers: "0.3.1", yanked: true }] }, async (indexBase) => {
    await assert.rejects(planBatches({ root: dir, commit: sha, names: ["a"], indexBase }), (error) => /a needs b 0\.3\.0/.test(error.message));
  });
  await registry({ b: [{ vers: "0.2.0" }, { vers: "0.3.1" }] }, async (indexBase) => {
    assert.deepEqual(await planBatches({ root: dir, commit: sha, names: ["a"], indexBase }), { batches: [["a"]] });
  });
});

test("a requested need whose version in this commit does not satisfy the requirement is refused, and a name that is no crate is named", async () => {
  const { dir, sha } = repo({ ...base, ...crateFiles("b", { version: "0.3.0" }), ...crateFiles("a", { deps: dep("b", "0.2.0") }) });
  await assert.rejects(planBatches({ root: dir, commit: sha, names: ["a", "b"], indexBase: NO_REGISTRY }), (error) => /a needs b 0\.2\.0/.test(error.message));
  await assert.rejects(planBatches({ root: dir, commit: sha, names: ["nope"], indexBase: NO_REGISTRY }), (error) => /nope/.test(error.message));
});

test("more than 256 crates is refused, and exactly 256 are accepted", async () => {
  await assert.rejects(planBatches({ root: os.tmpdir(), commit: "HEAD", names: Array.from({ length: MAX_CRATES + 1 }, (_, i) => `k${i}`), indexBase: NO_REGISTRY }), /256/);
  const names = Array.from({ length: MAX_CRATES }, (_, i) => `k${String(i).padStart(3, "0")}`);
  const files = { ...base };
  for (const name of names) Object.assign(files, crateFiles(name));
  const { dir, sha } = repo(files);
  const result = await planBatches({ root: dir, commit: sha, names, indexBase: NO_REGISTRY });
  assert.deepEqual(result, { batches: [names] });
});

test("the command prints the batches as JSON, first batch first, exits 0, and a refusal exits 1 naming the crate", async () => {
  const { dir, sha } = repo({ ...base, ...crateFiles("b"), ...crateFiles("a", { deps: dep("b", "0.2.0") }) });
  let out = "";
  let err = "";
  const io = { root: dir, rate: false, indexBase: NO_REGISTRY, out: (text) => { out += text; }, err: (text) => { err += text; } };
  assert.equal(await main([sha, "a", "b"], io), 0);
  assert.deepEqual(JSON.parse(out), { batches: [["b"], ["a"]] });
  out = "";
  assert.equal(await main([sha, "nope"], io), 1);
  assert.match(err, /nope/);
  assert.equal(out, "");
  assert.equal(await main([], io), 2);
});

test("--without-red holds the known-red crates and every requested crate that needs one, and names the reason of each", async () => {
  const known = { macos: { "rust:c": "red" } };
  const { dir, sha } = repo({
    ...base,
    ...crateFiles("a", { deps: dep("b", "0.2.0") }),
    ...crateFiles("b"),
    ...crateFiles("c"),
    ...crateFiles("d", { deps: dep("c", "0.2.0") }),
    ...crateFiles("e", { deps: dep("d", "0.2.0") }),
    ...crateFiles("f"),
    "ci/known-red.json": JSON.stringify(known) + "\n",
  });
  assert.deepEqual(await planBatches({ root: dir, commit: sha, names: ["a", "b", "c", "d", "e", "f"], indexBase: NO_REGISTRY, withoutRed: true }), {
    batches: [["b", "f"], ["a"]],
    held: [
      { crate: "c", reason: "listed in ci/known-red.json under macos (rust:c)" },
      { crate: "d", reason: "needs c, which is held" },
      { crate: "e", reason: "needs d, which is held" },
    ],
  });
  assert.deepEqual(await planBatches({ root: dir, commit: sha, names: ["a", "b", "f"], indexBase: NO_REGISTRY, withoutRed: true }), { batches: [["b", "f"], ["a"]], held: [] });
});

test("--max cuts each batch into pieces of that size, in order, and keeps the batches in dependency order", async () => {
  const names = ["p1", "p2", "p3", "p4", "p5"];
  const files = { ...base, ...crateFiles("a", { deps: dep("b", "0.2.0") }), ...crateFiles("b") };
  for (const name of names) Object.assign(files, crateFiles(name));
  const { dir, sha } = repo(files);
  assert.deepEqual(await planBatches({ root: dir, commit: sha, names: [...names, "a", "b"], indexBase: NO_REGISTRY, max: 2 }), {
    batches: [["b", "p1"], ["p2", "p3"], ["p4", "p5"], ["a"]],
  });
});

test("the command takes --without-red and --max <n>, and refuses a size that is not a whole number of at least 1", async () => {
  const { dir, sha } = repo({ ...base, ...crateFiles("p1"), ...crateFiles("p2") });
  let out = "";
  let err = "";
  const io = { root: dir, rate: false, indexBase: NO_REGISTRY, out: (text) => { out += text; }, err: (text) => { err += text; } };
  assert.equal(await main([sha, "--without-red", "--max", "1", "p1", "p2"], io), 0);
  assert.deepEqual(JSON.parse(out), { batches: [["p1"], ["p2"]], held: [] });
  assert.equal(await main([sha, "--max", "0", "p1"], io), 2);
  assert.equal(await main([sha, "--max", "x", "p1"], io), 2);
  assert.equal(await main([sha, "--max"], io), 2);
  assert.match(err, /usage/);
});

const SHARED = '[workspace]\nmembers = ["crates/*"]\n\n[workspace.dependencies]\nb = { version = "0.2.0", path = "crates/b" }\n';

test("a git command that fails is refused and named, not read as an empty answer", async () => {
  const { dir, sha } = repo({ ...base, ...crateFiles("a") });
  const tree = git(dir, ["rev-parse", `${sha}:crates`]);
  fs.rmSync(path.join(dir, ".git", "objects", tree.slice(0, 2), tree.slice(2)));
  await assert.rejects(planBatches({ root: dir, commit: sha, names: ["a"], indexBase: NO_REGISTRY }), (error) => /git ls-tree failed/.test(error.message));
});

test("a commit name of the wrong form is refused as a name, and a commit that is not in this checkout is refused as such", async () => {
  const { dir, sha } = repo({ ...base, ...crateFiles("a") });
  await assert.rejects(planBatches({ root: dir, commit: "--x", names: ["a"], indexBase: NO_REGISTRY }), /not a commit name/);
  await assert.rejects(planBatches({ root: dir, commit: "no-such-branch", names: ["a"], indexBase: NO_REGISTRY }), /not a commit of this checkout/);
  assert.ok(sha);
});

test("parseManifest keeps a # inside quotes, drops a comment, and skips lines that are not keys", async () => {
  const { parseManifest } = await import("./publish-batch.mjs");
  const manifest = parseManifest('[package]\nname = "a#b" # note\nversion = "0.1.0"\ninclude = [\n  "src/**",\n]\n');
  assert.equal(manifest.name, "a#b");
  assert.equal(manifest.version, "0.1.0");
});

test("a dependency that inherits its path and its version from [workspace.dependencies] is a need, in the table and the subtable form", async () => {
  const { dir, sha } = repo({
    ...base,
    "Cargo.toml": SHARED,
    ...crateFiles("b"),
    ...crateFiles("a", { deps: "b = { workspace = true }\n" }),
    ...crateFiles("c", { extra: "\n[dependencies.b]\nworkspace = true\n" }),
  });
  assert.deepEqual(await planBatches({ root: dir, commit: sha, names: ["a", "b"], indexBase: NO_REGISTRY }), { batches: [["b"], ["a"]] });
  assert.deepEqual(await planBatches({ root: dir, commit: sha, names: ["c", "b"], indexBase: NO_REGISTRY }), { batches: [["b"], ["c"]] });
});

test("an optional dependency with a version and no path is not a need, even when the workspace declares that name", async () => {
  const { dir, sha } = repo({
    ...base,
    "Cargo.toml": SHARED,
    ...crateFiles("b"),
    ...crateFiles("a", { extra: '\n[dependencies.b]\nversion = "0.2.0"\noptional = true\n' }),
  });
  assert.deepEqual(await planBatches({ root: dir, commit: sha, names: ["a", "b"], indexBase: NO_REGISTRY }), { batches: [["a", "b"]] });
});

test("a subtable dependency is read by its own path and version", async () => {
  const { dir, sha } = repo({ ...base, ...crateFiles("b"), ...crateFiles("a", { extra: '\n[dependencies.b]\nversion = "0.2.0"\npath = "../b"\n' }) });
  assert.deepEqual(await planBatches({ root: dir, commit: sha, names: ["a", "b"], indexBase: NO_REGISTRY }), { batches: [["b"], ["a"]] });
});

test("a path dependency outside the crates folder is not a workspace need", async () => {
  const { dir, sha } = repo({ ...base, ...crateFiles("a", { deps: 'v = { version = "0.1.0", path = "../../vendor/v" }\n' }) });
  assert.deepEqual(await planBatches({ root: dir, commit: sha, names: ["a"], indexBase: NO_REGISTRY }), { batches: [["a"]] });
});

test("a normal path dependency with no version is refused as path only, and a dev one with no version is not", async () => {
  const { dir, sha } = repo({
    ...base,
    ...crateFiles("b"),
    ...crateFiles("a", { deps: 'b = { path = "../b" }\n' }),
    ...crateFiles("d", { extra: '\n[dev-dependencies]\nb = { path = "../b" }\n' }),
  });
  await assert.rejects(planBatches({ root: dir, commit: sha, names: ["a"], indexBase: NO_REGISTRY }), (error) => /a needs b by path only/.test(error.message));
  assert.deepEqual(await planBatches({ root: dir, commit: sha, names: ["d"], indexBase: NO_REGISTRY }), { batches: [["d"]] });
});

test("a commit without ci/known-red.json is read as a commit with no known failures", async () => {
  const { dir, sha } = repo({ "Cargo.toml": '[workspace]\nmembers = ["crates/*"]\n', "ci/gate.config.json": "{}\n", ...crateFiles("a") });
  assert.deepEqual(await planBatches({ root: dir, commit: sha, names: ["a"], indexBase: NO_REGISTRY }), { batches: [["a"]] });
});

test("a registry that lists no such crate says that no live version satisfies the need", async () => {
  const { dir, sha } = repo({ ...base, ...crateFiles("b"), ...crateFiles("a", { deps: dep("b", "0.2.0") }) });
  await registry({}, async (indexBase) => {
    await assert.rejects(planBatches({ root: dir, commit: sha, names: ["a"], indexBase }), (error) => /no live version of b satisfies it/.test(error.message));
  });
});

test("a registry that refuses a read is named with its status, and the plan does not go on", async () => {
  const { dir, sha } = repo({ ...base, ...crateFiles("b"), ...crateFiles("a", { deps: dep("b", "0.2.0") }) });
  await registry({ b: { status: 500 } }, async (indexBase) => {
    await assert.rejects(planBatches({ root: dir, commit: sha, names: ["a"], indexBase }), (error) => /index read failed for b: HTTP 500/.test(error.message));
  });
});

test("a version requirement the plan cannot read is not satisfied by any version", async () => {
  const { dir, sha } = repo({ ...base, ...crateFiles("b"), ...crateFiles("a", { deps: 'b = { version = "~>1", path = "../b" }\n' }) });
  await registry({ b: [{ vers: "1.0.0" }] }, async (indexBase) => {
    await assert.rejects(planBatches({ root: dir, commit: sha, names: ["a"], indexBase }), (error) => /a needs b ~>1, and no live version/.test(error.message));
  });
});

test("a cycle among crates that are not requested does not stop the plan", async () => {
  const { dir, sha } = repo({
    ...base,
    ...crateFiles("a", { deps: dep("y", "0.2.0") }),
    ...crateFiles("y", { deps: dep("z", "0.2.0") }),
    ...crateFiles("z", { deps: dep("y", "0.2.0") }),
  });
  await registry({ y: [{ vers: "0.2.0" }] }, async (indexBase) => {
    assert.deepEqual(await planBatches({ root: dir, commit: sha, names: ["a"], indexBase }), { batches: [["a"]] });
  });
});

test("no crate named is refused, and a crate name of the wrong form is refused with that name", async () => {
  const { dir, sha } = repo({ ...base, ...crateFiles("a") });
  await assert.rejects(planBatches({ root: dir, commit: sha, names: [], indexBase: NO_REGISTRY }), /no crate named/);
  await assert.rejects(planBatches({ root: dir, commit: sha, names: ["../x"], indexBase: NO_REGISTRY }), (error) => /not a crate name: "\.\.\/x"/.test(error.message));
});

test("--max must be a whole number of at least 1, and anything else is refused", async () => {
  const { dir, sha } = repo({ ...base, ...crateFiles("a") });
  for (const max of [0, 1.5]) {
    await assert.rejects(planBatches({ root: dir, commit: sha, names: ["a"], indexBase: NO_REGISTRY, max }), (error) => /--max must be a whole number of at least 1/.test(error.message));
  }
});

test("a comment after a table header is dropped at any position in the line", async () => {
  const { parseManifest } = await import("./publish-batch.mjs");
  for (const gap of [" ", "  ", "   "]) {
    const manifest = parseManifest(`[package]\nname = "a"\nversion = "0.1.0"\n\n[dependencies]${gap}# the crate needs b\nb = { path = "../b" }\n`);
    assert.deepEqual(manifest.deps.map((dep) => dep.key), ["b"], JSON.stringify(gap));
  }
});

test("a string dependency is neither a path nor inherited, even when the workspace declares its name", async () => {
  const { dir, sha } = repo({
    ...base,
    "Cargo.toml": SHARED,
    ...crateFiles("b"),
    ...crateFiles("a", { deps: 'b = "0.2.0"\n' }),
  });
  assert.deepEqual(await planBatches({ root: dir, commit: sha, names: ["a", "b"], indexBase: NO_REGISTRY }), { batches: [["a", "b"]] });
});

test("a crates folder with no Cargo.toml in a directory is read as no crate there", async () => {
  const { dir, sha } = repo({ ...base, "crates/notes/README.md": "not a crate\n", ...crateFiles("a") });
  assert.deepEqual(await planBatches({ root: dir, commit: sha, names: ["a"], indexBase: NO_REGISTRY }), { batches: [["a"]] });
});

test("a crate needed by a held crate is held even when it is listed after the crates that need it", async () => {
  const { dir, sha } = repo({
    ...base,
    ...crateFiles("c"),
    ...crateFiles("d", { deps: dep("c", "0.2.0") }),
    ...crateFiles("e", { deps: dep("d", "0.2.0") }),
    "ci/known-red.json": JSON.stringify({ macos: { "rust:c": "red" } }) + "\n",
  });
  assert.deepEqual(await planBatches({ root: dir, commit: sha, names: ["e", "d", "c"], indexBase: NO_REGISTRY, withoutRed: true }), {
    batches: [],
    held: [
      { crate: "e", reason: "needs d, which is held" },
      { crate: "d", reason: "needs c, which is held" },
      { crate: "c", reason: "listed in ci/known-red.json under macos (rust:c)" },
    ],
  });
});

test("new crate names: five are one batch that waits for nothing, six are two batches and the second waits 10 minutes, and max cannot raise the five", async () => {
  const names = ["n1", "n2", "n3", "n4", "n5", "n6"];
  const files = { ...base };
  for (const name of names) Object.assign(files, crateFiles(name));
  const { dir, sha } = repo(files);
  await registry({}, async (indexBase) => {
    const plan = (list, extra = {}) => planBatches({ root: dir, commit: sha, names: list, indexBase, rate: true, ...extra });
    assert.deepEqual(await plan(names.slice(0, 5)), { batches: [names.slice(0, 5)], waits: [0], rule: NEW_NAME_RULE });
    assert.deepEqual(await plan(names), { batches: [names.slice(0, 5), ["n6"]], waits: [0, 10], rule: NEW_NAME_RULE });
    assert.deepEqual(await plan(names, { max: 9 }), { batches: [names.slice(0, 5), ["n6"]], waits: [0, 10], rule: NEW_NAME_RULE });
    assert.deepEqual(await plan(names, { max: 2 }), { batches: [["n1", "n2"], ["n3", "n4"], ["n5", "n6"]], waits: [0, 0, 10], rule: NEW_NAME_RULE });
  });
});

test("twelve new crate names are refused: the third batch would wait 70 minutes, past the job's 60", async () => {
  const names = Array.from({ length: 12 }, (_, i) => `m${i + 1}`);
  const files = { ...base };
  for (const name of names) Object.assign(files, crateFiles(name));
  const { dir, sha } = repo(files);
  await registry({}, async (indexBase) => {
    await assert.rejects(planBatches({ root: dir, commit: sha, names, indexBase, rate: true }), (error) => /batch 3 of the new crate names would wait 70 minutes/.test(error.message));
  });
});

test("names the registry already lists are not new: six of them are one batch with no wait", async () => {
  const names = ["k1", "k2", "k3", "k4", "k5", "k6"];
  const files = { ...base };
  for (const name of names) Object.assign(files, crateFiles(name));
  const { dir, sha } = repo(files);
  const rows = Object.fromEntries(names.map((name) => [name, [{ vers: "0.2.0" }]]));
  await registry(rows, async (indexBase) => {
    assert.deepEqual(await planBatches({ root: dir, commit: sha, names, indexBase, rate: true }), { batches: [names], waits: [0], rule: NEW_NAME_RULE });
  });
});

test("knownRed finds a crate by its name and an npm package by its directory, and finds nothing for other names or when the file is missing", async () => {
  const { dir, sha } = repo({ ...base, "ci/known-red.json": JSON.stringify({ linux: { "rust:c": "x" }, macos: { "packages/p": "y" } }) + "\n" });
  assert.deepEqual(knownRed(dir, sha, "c"), { system: "linux", key: "rust:c" });
  assert.deepEqual(knownRed(dir, sha, "p", { dir: "packages/p" }), { system: "macos", key: "packages/p" });
  assert.equal(knownRed(dir, sha, "p"), null, "a package is found by its directory, not by its bare name alone");
  assert.equal(knownRed(dir, sha, "other"), null);
  const bare = repo({ "Cargo.toml": "[workspace]\n" });
  assert.equal(knownRed(bare.dir, bare.sha, "c"), null, "a commit without ci/known-red.json has no known failures");
});

test("the command with a commit and no crate is refused as usage, exit 2", async () => {
  const { dir, sha } = repo({ ...base, ...crateFiles("a") });
  const io = { root: dir, rate: false, indexBase: NO_REGISTRY, out: () => {}, err: () => {} };
  assert.equal(await main([sha], io), 2);
});

// One run (--one-run): a publication is one batch. Only a crate that needs another crate of the run which is not live yet, and more than
// five new names, are refused.
test("one run: twelve open names (listed, this version not yet) are one batch", async () => {
  const names = Array.from({ length: 12 }, (_, i) => `o${String(i + 1).padStart(2, "0")}`);
  const files = { ...base };
  for (const name of names) Object.assign(files, crateFiles(name));
  const { dir, sha } = repo(files);
  const rows = Object.fromEntries(names.map((name) => [name, [{ vers: "0.1.0" }]]));
  await registry(rows, async (indexBase) => {
    assert.deepEqual(await planBatches({ root: dir, commit: sha, names, indexBase, oneRun: true }), { batches: [[...names].sort()] });
  });
});

test("one run: five live names and seven open names are one batch", async () => {
  const live = ["l1", "l2", "l3", "l4", "l5"];
  const open = ["p1", "p2", "p3", "p4", "p5", "p6", "p7"];
  const files = { ...base };
  for (const name of [...live, ...open]) Object.assign(files, crateFiles(name));
  const { dir, sha } = repo(files);
  const rows = { ...Object.fromEntries(live.map((name) => [name, [{ vers: "0.2.0" }]])), ...Object.fromEntries(open.map((name) => [name, [{ vers: "0.1.0" }]])) };
  await registry(rows, async (indexBase) => {
    assert.deepEqual(await planBatches({ root: dir, commit: sha, names: [...live, ...open], indexBase, oneRun: true }), { batches: [[...live, ...open].sort()] });
  });
});

test("one run: two live names and three new names are one batch", async () => {
  const live = ["q1", "q2"];
  const fresh = ["r1", "r2", "r3"];
  const files = { ...base };
  for (const name of [...live, ...fresh]) Object.assign(files, crateFiles(name));
  const { dir, sha } = repo(files);
  const rows = Object.fromEntries(live.map((name) => [name, [{ vers: "0.2.0" }]]));
  await registry(rows, async (indexBase) => {
    assert.deepEqual(await planBatches({ root: dir, commit: sha, names: [...live, ...fresh], indexBase, oneRun: true }), { batches: [[...live, ...fresh].sort()] });
  });
});

test("one run: six new names are refused, naming the limit of five", async () => {
  const names = ["s1", "s2", "s3", "s4", "s5", "s6"];
  const files = { ...base };
  for (const name of names) Object.assign(files, crateFiles(name));
  const { dir, sha } = repo(files);
  await registry({}, async (indexBase) => {
    await assert.rejects(planBatches({ root: dir, commit: sha, names, indexBase, oneRun: true }), (error) => /6 new crate names/.test(error.message) && /at most 5/.test(error.message));
  });
});

test("one run: two crates that need each other are refused, and both are named with their pair", async () => {
  const { dir, sha } = repo({
    ...base,
    ...crateFiles("t1", { deps: dep("t2", "0.2.0") }),
    ...crateFiles("t2", { deps: dep("t1", "0.2.0") }),
  });
  await registry({}, async (indexBase) => {
    await assert.rejects(planBatches({ root: dir, commit: sha, names: ["t1", "t2"], indexBase, oneRun: true }), (error) =>
      /t1 needs t2, which is not live yet/.test(error.message) && /t2 needs t1, which is not live yet/.test(error.message));
  });
});

test("one run: a crate that needs a new crate of the same run is refused, and a need on a live crate of the run is not", async () => {
  const { dir, sha } = repo({
    ...base,
    ...crateFiles("u1", { deps: dep("u2", "0.2.0") }),
    ...crateFiles("u2"),
    ...crateFiles("u3", { deps: dep("u4", "0.2.0") }),
    ...crateFiles("u4"),
  });
  await registry({ u4: [{ vers: "0.2.0" }] }, async (indexBase) => {
    await assert.rejects(planBatches({ root: dir, commit: sha, names: ["u1", "u2"], indexBase, oneRun: true }), (error) => /u1 needs u2, which is not live yet/.test(error.message));
    assert.deepEqual(await planBatches({ root: dir, commit: sha, names: ["u3", "u4"], indexBase, oneRun: true }), { batches: [["u3", "u4"]] });
  });
});

test("a package publishes unless its own publish key is false: no key, publish = true, or another key that is false does not stop it", () => {
  const head = '[package]\nname = "a"\nversion = "0.1.0"\n';
  assert.equal(parseManifest(head).publish, true, "no publish key");
  assert.equal(parseManifest(`${head}publish = true\n`).publish, true, "publish = true");
  assert.equal(parseManifest(`${head}autobins = false\n`).publish, true, "another key that is false");
  assert.equal(parseManifest(`${head}publish = false\n`).publish, false, "publish = false");
});

test("--one-run reaches the plan: six new names are refused with the flag, and are two batches without it", async () => {
  const names = Array.from({ length: 6 }, (_, i) => `n${i + 1}`);
  const files = { ...base };
  for (const name of names) Object.assign(files, crateFiles(name));
  const { dir, sha } = repo(files);
  await registry({}, async (indexBase) => {
    const refused = [];
    assert.equal(await main(["--one-run", sha, ...names], { root: dir, indexBase, fetchImpl: apiOffline(), out: () => {}, err: (text) => refused.push(text) }), 1);
    assert.match(refused.join(""), /6 new crate names/, "the flag makes the run one batch, which takes five new names");
    const printed = [];
    assert.equal(await main([sha, ...names], { root: dir, indexBase, fetchImpl: apiOffline(), out: (text) => printed.push(text), err: () => {} }), 0);
    const answer = JSON.parse(printed.join(""));
    assert.equal(answer.batches.length, 2, "without the flag, five names wait for nothing and the sixth waits");
    assert.deepEqual(answer.waits, [0, 10], "the command reads the registry's rule by default, so it says when each batch may start");
    assert.equal(answer.rule, NEW_NAME_RULE);
  });
});

// A stand-in for the registry's index (a CDN copy) and its version API, in memory. index[name] is what the index lists once fresh;
// indexStale[name] = n makes its first n reads list nothing (Infinity: it is never fresh). api[name] is what the API lists, as
// [{ num, yanked }]; a name it does not hold is a 404; apiDown answers every API call with 500. It counts the reads and records the
// User-Agent of each API call.
const INDEX = "https://index.crates.io";
const API = "https://crates.io/api/v1/crates/";
function standIn({ index = {}, indexStale = {}, api = {}, apiDown = false } = {}) {
  const reads = { index: {}, api: 0 };
  const agents = [];
  const fetchImpl = async (url, init = {}) => {
    const text = String(url);
    if (text.startsWith(API)) {
      reads.api += 1;
      agents.push(init.headers?.["user-agent"]);
      if (apiDown) return new Response("oops", { status: 500 });
      const name = text.slice(API.length);
      if (!(name in api)) return new Response("{}", { status: 404 });
      return new Response(JSON.stringify({ crate: { name }, versions: api[name] }), { status: 200 });
    }
    const name = [...new Set([...Object.keys(index), ...Object.keys(indexStale)])].find((candidate) => text === `${INDEX}/${crateIndexPath(candidate)}`);
    if (name === undefined) return new Response("", { status: 404 });
    reads.index[name] = (reads.index[name] ?? 0) + 1;
    const stale = reads.index[name] <= (indexStale[name] ?? 0);
    const rows = stale ? [] : (index[name] ?? []);
    return new Response(rows.map((row) => `${JSON.stringify({ name, vers: row.vers, yanked: row.yanked ?? false, cksum: "0".repeat(64) })}\n`).join(""), { status: 200 });
  };
  return { fetchImpl, reads, agents };
}

/** A clock for the tests: sleep advances it and records the pause; nothing is really waited. */
function clock() {
  let t = 0;
  const sleeps = [];
  return { sleeps, now: () => t, sleep: async (ms) => { sleeps.push(ms); t += ms; } };
}

/** The fetch of a command under test: the registry's API answers 500 (no network is used), and the local index answers as it does. */
function apiOffline() {
  const down = standIn({ apiDown: true }).fetchImpl;
  return (url, init) => (String(url).startsWith(API) ? down(url, init) : fetch(url, init));
}

/** The API client of a test: its own pauses are kept apart from the waits under test. */
const quietApi = (s) => apiClient({ fetchImpl: s.fetchImpl, wait: async () => {}, now: () => 0 });

const DEP_B = dep("b", "^1");

test("a need the API lists as live is accepted by the plan while the index does not list it yet", async () => {
  const { dir, sha } = repo({ ...base, ...crateFiles("a", { deps: DEP_B }), ...crateFiles("b", { version: "1.0.0" }) });
  const s = standIn({ api: { b: [{ num: "1.0.0", yanked: false }] }, index: { b: [] } });
  assert.deepEqual(await planBatches({ root: dir, commit: sha, names: ["a"], indexBase: INDEX, fetchImpl: s.fetchImpl, api: quietApi(s) }), { batches: [["a"]] });
  assert.ok(s.reads.api >= 1, "the API is asked for the need");
});

test("the plan refuses a need no live version satisfies, from the API, and reads no index for it", async () => {
  const { dir, sha } = repo({ ...base, ...crateFiles("a", { deps: DEP_B }), ...crateFiles("b", { version: "1.0.0" }) });
  const notHeld = standIn({ api: {}, index: { b: [{ vers: "1.0.0" }] } });
  await assert.rejects(planBatches({ root: dir, commit: sha, names: ["a"], indexBase: INDEX, fetchImpl: notHeld.fetchImpl, api: quietApi(notHeld) }), (error) => /a needs b \^1, and no live version of b satisfies it/.test(error.message));
  assert.equal(notHeld.reads.index.b, undefined, "a name the API holds no version of is not read from the index");
  const old = standIn({ api: { b: [{ num: "0.9.0", yanked: false }] } });
  await assert.rejects(planBatches({ root: dir, commit: sha, names: ["a"], indexBase: INDEX, fetchImpl: old.fetchImpl, api: quietApi(old) }), (error) => /no live version of b satisfies it/.test(error.message));
});

test("the index answers where the API gives none: a 500 from the API is accepted when the index lists the need, refused when it does not", async () => {
  const { dir, sha } = repo({ ...base, ...crateFiles("a", { deps: DEP_B }), ...crateFiles("b", { version: "1.0.0" }) });
  const listed = standIn({ apiDown: true, index: { b: [{ vers: "1.0.0" }] } });
  assert.deepEqual(await planBatches({ root: dir, commit: sha, names: ["a"], indexBase: INDEX, fetchImpl: listed.fetchImpl, api: quietApi(listed) }), { batches: [["a"]] });
  assert.ok(listed.reads.index.b >= 1, "the index answered");
  const unlisted = standIn({ apiDown: true, index: { b: [] } });
  await assert.rejects(planBatches({ root: dir, commit: sha, names: ["a"], indexBase: INDEX, fetchImpl: unlisted.fetchImpl, api: quietApi(unlisted) }), (error) => /no live version of b satisfies it/.test(error.message));
});

test("the API is asked at most once a second, with the User-Agent of the owner upload", async () => {
  const { dir, sha } = repo({ ...base, ...crateFiles("a", { deps: DEP_B + dep("c", "^1") + dep("d", "^1") }), ...crateFiles("b", { version: "1.0.0" }), ...crateFiles("c", { version: "1.0.0" }), ...crateFiles("d", { version: "1.0.0" }) });
  const live = [{ num: "1.0.0", yanked: false }];
  const s = standIn({ api: { b: live, c: live, d: live } });
  const waits = [];
  const api = apiClient({ fetchImpl: s.fetchImpl, wait: async (ms) => { waits.push(ms); }, now: () => 0 });
  assert.deepEqual(await planBatches({ root: dir, commit: sha, names: ["a"], indexBase: INDEX, fetchImpl: s.fetchImpl, api }), { batches: [["a"]] });
  assert.equal(s.reads.api, 3, "one API read per need");
  assert.deepEqual(waits, [1000, 1000], "a second between two requests");
  assert.ok(s.agents.every((agent) => agent === "rightkit-owner-approval"), "the User-Agent is the owner upload's");
});

/** The command with --one-run against a stand-in: its exit code and what it printed or refused. Nothing is really waited for. */
async function oneRun({ dir, sha, s, t, lines = [], names = ["a"] }) {
  const out = [];
  const err = [];
  const code = await main(["--one-run", sha, ...names], { root: dir, indexBase: INDEX, fetchImpl: s.fetchImpl, api: quietApi(s), sleep: t.sleep, now: t.now, log: (line) => lines.push(line), out: (text) => out.push(text), err: (text) => err.push(text) });
  return { code, out: out.join(""), err: err.join("") };
}

test("the one run waits for the index before it packages: a stale index is waited for, every 15 s, said once; then the run goes on", async () => {
  const { dir, sha } = repo({ ...base, ...crateFiles("a", { deps: DEP_B }), ...crateFiles("b", { version: "1.0.0" }) });
  const s = standIn({ api: { b: [{ num: "1.0.0", yanked: false }] }, index: { b: [{ vers: "1.0.0" }] }, indexStale: { b: 3 } });
  const t = clock();
  const lines = [];
  const answer = await oneRun({ dir, sha, s, t, lines });
  assert.equal(answer.code, 0, answer.err);
  assert.deepEqual(JSON.parse(answer.out).batches, [["a"]]);
  assert.deepEqual(t.sleeps, [15_000, 15_000, 15_000], "one check, then three stale answers: waited 45 s");
  assert.equal(lines.length, 1, "said once");
  assert.match(lines[0], /a waits for the index Cargo reads to list b 1\.0\.0/);
  assert.equal(s.reads.index.b, 4, "the index was read four times: three stale, then fresh");
});

test("the one run ends with the text to start the same line again when the index never lists the need: 10 minutes, nothing published", async () => {
  const { dir, sha } = repo({ ...base, ...crateFiles("a", { deps: DEP_B }), ...crateFiles("b", { version: "1.0.0" }) });
  const s = standIn({ api: { b: [{ num: "1.0.0", yanked: false }] }, indexStale: { b: Infinity } });
  const t = clock();
  const lines = [];
  const answer = await oneRun({ dir, sha, s, t, lines });
  assert.equal(answer.code, 1);
  assert.match(answer.err, /a: after 10 minutes the index Cargo reads does not list b 1\.0\.0/);
  assert.match(answer.err, /Start the same publication line again/);
  assert.equal(answer.out, "", "no plan is printed");
  assert.equal(t.sleeps.length, 40, "asked every 15 s for 10 minutes");
  assert.equal(t.sleeps.every((ms) => ms === 15_000), true);
  assert.equal(lines.length, 1, "said once");
});

test("the one run waits once for all the needs of the batch, side by side", async () => {
  const { dir, sha } = repo({ ...base, ...crateFiles("a", { deps: DEP_B + dep("c", "^1") }), ...crateFiles("b", { version: "1.0.0" }), ...crateFiles("c", { version: "1.5.0" }) });
  const s = standIn({ api: { b: [{ num: "1.0.0", yanked: false }], c: [{ num: "1.5.0", yanked: false }] }, indexStale: { b: 2, c: 2 }, index: { b: [{ vers: "1.0.0" }], c: [{ vers: "1.5.0" }] } });
  const t = clock();
  const lines = [];
  const answer = await oneRun({ dir, sha, s, t, lines });
  assert.equal(answer.code, 0, answer.err);
  assert.equal(lines.length, 1, "one line for both needs");
  assert.match(lines[0], /list b 1\.0\.0, c 1\.5\.0/);
  assert.deepEqual(t.sleeps, [15_000, 15_000], "both are listed after two stale answers, so one wait, not one each");
});

test("a need that is really not live is refused at once in the one run, with no pause and no index read for it", async () => {
  const { dir, sha } = repo({ ...base, ...crateFiles("a", { deps: DEP_B }), ...crateFiles("b", { version: "1.0.0" }) });
  for (const api of [{}, { b: [{ num: "0.9.0", yanked: false }] }, { b: [{ num: "1.0.0", yanked: true }] }]) {
    const s = standIn({ api, index: { b: [{ vers: "1.0.0" }] } });
    const t = clock();
    const answer = await oneRun({ dir, sha, s, t });
    assert.equal(answer.code, 1);
    assert.match(answer.err, /a needs b \^1, and no live version of b satisfies it/);
    assert.deepEqual(t.sleeps, [], "no pause");
    assert.equal(s.reads.index.b, undefined, "the index is not asked");
  }
});

test("a need the API lists and the index already lists: the one run goes on with no pause", async () => {
  const { dir, sha } = repo({ ...base, ...crateFiles("a", { deps: DEP_B }), ...crateFiles("b", { version: "1.0.0" }) });
  const s = standIn({ apiDown: true, index: { b: [{ vers: "1.0.0" }] } });
  const t = clock();
  const answer = await oneRun({ dir, sha, s, t });
  assert.equal(answer.code, 0, answer.err);
  assert.deepEqual(t.sleeps, []);
});

test("without --one-run nothing waits: a plan with a stale index answers at once", async () => {
  const { dir, sha } = repo({ ...base, ...crateFiles("a", { deps: DEP_B }), ...crateFiles("b", { version: "1.0.0" }) });
  const s = standIn({ api: { b: [{ num: "1.0.0", yanked: false }] }, index: { b: [{ vers: "1.0.0" }] }, indexStale: { b: Infinity } });
  const t = clock();
  const out = [];
  const code = await main([sha, "a"], { root: dir, indexBase: INDEX, fetchImpl: s.fetchImpl, api: quietApi(s), sleep: t.sleep, now: t.now, log: () => assert.fail("nothing to say"), out: (text) => out.push(text), err: () => {} });
  assert.equal(code, 0);
  assert.deepEqual(JSON.parse(out.join("")).batches, [["a"]]);
  assert.deepEqual(t.sleeps, []);
});

test("the versions order is semver: numbers first, a pre-release before its release, the newest satisfying the need", () => {
  assert.equal(compareVersions("1.10.0", "1.9.0") > 0, true);
  assert.equal(compareVersions("1.0.0-rc.1", "1.0.0") < 0, true);
  assert.equal(compareVersions("1.2.3", "1.2.3"), 0);
  assert.equal(newestSatisfying(["1.9.0", "1.10.0", "2.0.0", "1.2.0"], "^1"), "1.10.0");
  assert.equal(newestSatisfying(["2.0.0"], "^1"), null);
});

test("liveNow reads the API's live versions; a 404 from the API is its answer, no versions, and the index is not asked", async () => {
  const s = standIn({ api: { p: [{ num: "1.0.0", yanked: false }, { num: "1.1.0", yanked: true }] }, index: { q: [{ vers: "2.0.0" }] } });
  assert.deepEqual(await liveNow({ name: "p", api: quietApi(s), indexBase: INDEX, fetchImpl: s.fetchImpl }), ["1.0.0"]);
  assert.deepEqual(await liveNow({ name: "q", api: quietApi(s), indexBase: INDEX, fetchImpl: s.fetchImpl }), []);
  assert.equal(s.reads.index.q, undefined, "the index is asked only where the API gives no answer");
});
