// Item 7 decision 2: the stage-output ledger's pure pieces (stage-ledger.mjs, still used by the app check, the Windows
// identity plan and the Tauri Authenticode installer) and the staged sidecar's carried mtime (stage-sidecar.mjs). The old
// gate door that drove the rest of this file was removed (98ae420ec).
import assert from "node:assert/strict";
import { createHash } from "node:crypto";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import test from "node:test";
import { attributionProblems, diffEntries, neutralIgnored, reportedPaths, walkSnapshot } from "./stage-ledger.mjs";
import { stageSidecars } from "./stage-sidecar.mjs";

const sha256 = (b) => createHash("sha256").update(b).digest("hex");
const triple = "x86_64-unknown-linux-gnu";
function tmp(t, prefix) {
  const dir = fs.realpathSync(fs.mkdtempSync(path.join(os.tmpdir(), prefix)));
  t.after(() => fs.rmSync(dir, { recursive: true, force: true }));
  return dir;
}

test("[Q1] the neutral ignore oracle: only the snapshot's own .gitignore applies, never the checkout's info/exclude or a global excludes file (runs natively on the Dell too: the null device there is NUL, the P4 gap)", async (t) => {
  const dir = tmp(t, "rk-oracle-");
  fs.writeFileSync(path.join(dir, ".gitignore"), "built/\n");
  fs.mkdirSync(path.join(dir, "built")); fs.writeFileSync(path.join(dir, "built", "a"), "x"); fs.writeFileSync(path.join(dir, "b.local"), "x"); fs.writeFileSync(path.join(dir, "c"), "x");
  // A hostile global excludes file and an info/exclude in a surrounding repository must not widen it.
  const home = tmp(t, "rk-oracle-home-");
  fs.writeFileSync(path.join(home, "excludes"), "*.local\n");
  fs.writeFileSync(path.join(home, ".gitconfig"), `[core]\n\texcludesFile = ${path.join(home, "excludes").replaceAll("\\", "/")}\n`);
  const env = { ...process.env, HOME: home, USERPROFILE: home, XDG_CONFIG_HOME: home, GIT_DIR: path.join(dir, "nope") };
  const ignored = neutralIgnored({ dir, paths: ["built/a", "b.local", "c"], env });
  assert.deepEqual([...ignored], ["built/a"]);
  assert.deepEqual([...neutralIgnored({ dir, paths: [] })], []);
});

test("[Q1] walkSnapshot and the entry helpers: tracked files are not extras, dependency roots are skipped, hard links and empty directories are refused, attribution is exact", async (t) => {
  const dir = tmp(t, "rk-walk-");
  // No `git init`: a real snapshot has no .git (or only the gate's config-only one, which walkSnapshot allows and snapshot.mjs 5.09b pins); the ignore
  // oracle runs against an empty bare git directory and reads only the snapshot's own .gitignore.
  fs.writeFileSync(path.join(dir, ".gitignore"), "out/\n"); fs.writeFileSync(path.join(dir, "tracked.txt"), "t");
  fs.mkdirSync(path.join(dir, "out")); fs.writeFileSync(path.join(dir, "out", "f"), "1");
  fs.mkdirSync(path.join(dir, "node_modules", "p"), { recursive: true }); fs.writeFileSync(path.join(dir, "node_modules", "p", "i.js"), "x");
  fs.mkdirSync(path.join(dir, "out", "empty"));
  fs.mkdirSync(path.join(dir, "stray"));
  const tracked = new Set([".gitignore", "tracked.txt"]);
  const walked = walkSnapshot({ dir, tracked, dependencyRoots: new Set(["node_modules"]) });
  assert.deepEqual(walked.entries.map((e) => e.path), ["out/f"]);
  // An empty directory the commit's ignore rules ignore (out/empty) is admitted like an ignored file (ea07801bc); any other is refused.
  assert.equal(walked.problems.length, 1, walked.problems.join("\n"));
  assert.match(walked.problems[0], /^stray is an empty directory the commit does not have/);
  if (process.platform !== "win32") {
    fs.rmSync(path.join(dir, "out", "empty"), { recursive: true });
    fs.rmSync(path.join(dir, "stray"), { recursive: true });
    fs.linkSync(path.join(dir, "out", "f"), path.join(dir, "out", "g"));
    assert.match(walkSnapshot({ dir, tracked, dependencyRoots: new Set(["node_modules"]) }).problems.join("\n"), /has 2 hard links/);
  }
  const a = [{ path: "x", type: "file", size: 1, sha256: "1", execBit: false }];
  const b = [{ path: "x", type: "file", size: 1, sha256: "2", execBit: false }, { path: "y", type: "file", size: 1, sha256: "3", execBit: false }];
  assert.deepEqual(diffEntries(a, b), { added: ["y"], changed: ["x"], removed: [] });
  assert.deepEqual(attributionProblems({ before: [], after: b, reported: ["x"], receipt: "y" }), []);
  assert.match(attributionProblems({ before: [], after: b, reported: ["x"], receipt: null })[0], /y was written by the staging step but it did not report it/);
  assert.deepEqual([...reportedPaths({ files: [{ path: "a\\b", notices: [{ path: "c" }] }] })].sort(), ["a/b", "c"]);
});

test("[7.05a/Q1] the warm-cache mtime carry: a staged file carries the mtime of the cache file it came from, so a re-stage after the sync does not bump it", async (t) => {
  const dir = tmp(t, "rk-mtime-");
  const snapshot = path.join(dir, "snapshot"); const checkout = path.join(dir, "checkout");
  fs.mkdirSync(snapshot); fs.mkdirSync(checkout);
  const bytes = Buffer.from("model-bytes");
  const entry = { kind: "remote", name: "r2", url: "https://models.example.com/r2.onnx", sha256: sha256(bytes), dest: "src-tauri/resources/models/r2.onnx" };
  const cached = path.join(checkout, ".right-release", "cache", "remote", sha256(bytes));
  fs.mkdirSync(path.dirname(cached), { recursive: true }); fs.writeFileSync(cached, bytes);
  const old = new Date("2026-01-02T03:04:05Z"); fs.utimesSync(cached, old, old);
  let fetched = 0;
  const deps = { fetch: async () => { fetched += 1; return { ok: true, status: 200, arrayBuffer: async () => bytes }; }, env: {}, log: () => {}, now: () => "2026-10-29T00:00:00.000Z" };
  const stage = () => stageSidecars({ appRoot: snapshot, cacheRoot: checkout, manifest: [entry], target: triple, deps });
  await stage();
  const staged = path.join(snapshot, "src-tauri", "resources", "models", "r2.onnx");
  assert.equal(fs.statSync(staged).mtime.getTime(), old.getTime(), "the staged file carries the cache file's mtime");
  assert.equal(fetched, 0, "served from the checkout's cache (a second run reports fromCache with no fetch)");
  // The next sync removes every ledger entry; re-staging restores the bytes with the same mtime (the app crate stays fresh).
  fs.rmSync(path.join(snapshot, "src-tauri"), { recursive: true, force: true });
  await stage();
  assert.equal(fs.statSync(staged).mtime.getTime(), old.getTime());
  assert.equal(fs.readFileSync(staged).toString(), "model-bytes");
});

test("a staging step may remove only the paths it is handed as removable (its own config's earlier staged files); any other removal refuses (Oracle on 0.6.22)", () => {
  const e = (p) => ({ path: p, type: "file", size: 1, sha256: "a".repeat(64) });
  const before = [e("bin/own-x"), e("bin/other-y")];
  assert.deepEqual(attributionProblems({ before, after: [e("bin/other-y")], reported: [], receipt: null, removable: ["bin/own-x"] }), [], "its own earlier file may go");
  assert.match(attributionProblems({ before, after: [e("bin/own-x")], reported: [], receipt: null, removable: ["bin/own-x"] }).join("\n"), /bin\/other-y was removed by the staging step/, "another config's staged file may not");
});
