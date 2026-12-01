import assert from "node:assert/strict";
import { execFileSync } from "node:child_process";
import path from "node:path";
import test from "node:test";
import { fileURLToPath } from "node:url";
import { readCommittedBatch } from "./bin/rightkit-gate.mjs";
import { defaultSpawn } from "./deterministic-scans.mjs";

const root = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "..", "..");
const git = (...a) => execFileSync("git", a, { cwd: root, encoding: "utf8", maxBuffer: 1 << 28 });

test("one batched git read returns every manifest of a commit, byte for byte (rightkit#1973)", () => {
  const commit = git("rev-parse", "HEAD").trim();
  const files = git("ls-tree", "-r", "--name-only", commit).split("\n").filter((f) => /(?:^|\/)(?:Cargo\.toml|package\.json)$/.test(f));
  const batch = readCommittedBatch({ spawn: defaultSpawn, root, commit, files });
  assert.equal(batch.size, files.length);
  for (const f of [files[0], files[Math.floor(files.length / 2)], files[files.length - 1]]) assert.equal(batch.get(f), git("show", `${commit}:${f}`));
});

test("a file the commit does not have is left out, and the rest still come back", () => {
  const commit = git("rev-parse", "HEAD").trim();
  const batch = readCommittedBatch({ spawn: defaultSpawn, root, commit, files: ["Cargo.toml", "no/such/Cargo.toml", "package.json"] });
  assert.deepEqual([...batch.keys()], ["Cargo.toml", "package.json"]);
});

test("a spawn that cannot run git returns nothing, so the caller reads file by file", () => {
  assert.equal(readCommittedBatch({ spawn: () => ({ status: 1, stdout: "", stderr: "x" }), root, commit: "0".repeat(40), files: ["Cargo.toml"] }).size, 0);
});
