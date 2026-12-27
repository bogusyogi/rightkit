import assert from "node:assert/strict";
import fs from "node:fs";
import http from "node:http";
import os from "node:os";
import path from "node:path";
import test from "node:test";
import { gitFile, knownRed, loadFiles, MAX_CRATES, main, NEW_NAME_RULE, parseManifest, planBatches } from "./publish-batch.mjs";
import { crateIndexPath } from "./publish.mjs";
import { commit, git, objectFile, repo } from "./fixture-repo.mjs";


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
  const { dir, sha } = repo({ ...base, ...crateFiles("a"), "docs/only-here.md": "a commit no other test has read\n" });
  const tree = git(dir, ["rev-parse", `${sha}:crates`]);
  fs.rmSync(objectFile(dir, tree));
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
    assert.equal(await main(["--one-run", sha, ...names], { root: dir, indexBase, out: () => {}, err: (text) => refused.push(text) }), 1);
    assert.match(refused.join(""), /6 new crate names/, "the flag makes the run one batch, which takes five new names");
    const printed = [];
    assert.equal(await main([sha, ...names], { root: dir, indexBase, out: (text) => printed.push(text), err: () => {} }), 0);
    const answer = JSON.parse(printed.join(""));
    assert.equal(answer.batches.length, 2, "without the flag, five names wait for nothing and the sixth waits");
    assert.deepEqual(answer.waits, [0, 10], "the command reads the registry's rule by default, so it says when each batch may start");
    assert.equal(answer.rule, NEW_NAME_RULE);
  });
});

test("the files of a commit are read together, exactly as git shows them, and nothing is remembered about a commit that is not there yet", () => {
  const files = { "a.txt": "one\n", "dir/b c.txt": "é\r\nno newline at the end", "empty.txt": "", "header.txt": `${"0".repeat(40)} blob 3\nabc\n` };
  const { dir, sha } = repo(files);
  loadFiles(dir, sha, [...Object.keys(files), "gone.txt", "dir"]);
  // Without its objects git can answer nothing, so these answers are the ones read above.
  fs.renameSync(path.join(dir, ".git", "objects"), path.join(dir, ".git", "away"));
  for (const [file, text] of Object.entries(files)) assert.equal(gitFile(dir, sha, file), text, file);
  assert.equal(gitFile(dir, sha, "gone.txt"), null);
  fs.renameSync(path.join(dir, ".git", "away"), path.join(dir, ".git", "objects"));

  const later = repo({ ...files, "a.txt": "two\n" });
  assert.equal(gitFile(dir, later.sha, "a.txt"), null);
  git(dir, ["fetch", "-q", later.dir, "main"]);
  assert.equal(gitFile(dir, later.sha, "a.txt"), "two\n");
  assert.equal(gitFile(dir, "main", "a.txt"), "one\n");
  commit(dir, { "a.txt": "three\n" });
  assert.equal(gitFile(dir, "main", "a.txt"), "three\n", "a branch moves, so its files are read again");
});
