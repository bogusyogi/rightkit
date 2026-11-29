// One identity package per commit (Adrian's list of 29 Nov, item 9). On the Dell on 30 Nov the gate packed and signed HeardRight's identity package on
// every run of the same commit (43 s, then 29 s), because the snapshot sync removes it and nothing kept it. These are the keep and put-back halves.
import assert from "node:assert/strict";
import { createHash } from "node:crypto";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import test from "node:test";
import { identityStateKey, keepIdentityPackage, restoreIdentityPackage } from "./bin/rightkit-gate.mjs";

const TREE = "a".repeat(40);
const sha = (s) => createHash("sha256").update(s).digest("hex");
const OUT = "app/src-tauri/windows/identity/dist";
function fixture() {
  const root = fs.mkdtempSync(path.join(os.tmpdir(), "rk-identity-"));
  const snapshot = path.join(root, "snapshots", "k1"); const state = path.join(root, "identity-state", "k1", "c.json"); const kept = state.replace(/\.json$/, ".files");
  const files = [[`${OUT}/App.Identity.msix`, "signed package bytes"], [`${OUT}/external-assets/Assets/Logo.png`, "png"]];
  const write = () => { for (const [rel, body] of files) { const f = path.join(snapshot, ...rel.split("/")); fs.mkdirSync(path.dirname(f), { recursive: true }); fs.writeFileSync(f, body); fs.utimesSync(f, new Date("2026-11-29T10:00:00Z"), new Date("2026-11-29T10:00:00Z")); } };
  const wipe = () => fs.rmSync(path.join(snapshot, "app", "src-tauri", "windows"), { recursive: true, force: true });
  const listed = files.map(([rel, body]) => ({ path: rel, sha256: sha(body) }));
  return { root, snapshot, state, kept, files, write, wipe, listed };
}
const key = identityStateKey({ config: "app/right-release.config.mjs", tree: TREE, code: "producer-1", platform: "win32-x64" });

test("the key is the config, the commit's tree, the producer's code and the host; a missing part gives no key", () => {
  const base = { config: "app/right-release.config.mjs", tree: TREE, code: "producer-1", platform: "win32-x64" };
  for (const change of [{ config: "other/right-release.config.mjs" }, { tree: "b".repeat(40) }, { code: "producer-2" }, { platform: "win32-arm64" }]) assert.notEqual(identityStateKey({ ...base, ...change }), key, JSON.stringify(change));
  assert.equal(identityStateKey({ ...base, tree: null }), null); assert.equal(identityStateKey({ ...base, code: null }), null); assert.equal(identityStateKey({ ...base, code: "" }), null);
});

test("a package built for a commit is kept and put back, with its bytes and its dates, when the same commit runs again", () => {
  const f = fixture(); f.write();
  assert.equal(keepIdentityPackage({ stateFile: f.state, keptDir: f.kept, key, snapshot: f.snapshot, out: "src-tauri/windows/identity/dist", packageFile: "App.Identity.msix", files: f.listed }), null);
  f.wipe(); // the next run's snapshot sync removes everything the commit does not hold
  const back = restoreIdentityPackage({ stateFile: f.state, keptDir: f.kept, key, snapshot: f.snapshot });
  assert.deepEqual({ restored: back.restored, skipped: back.skipped, out: back.out, package: back.package }, { restored: true, skipped: null, out: "src-tauri/windows/identity/dist", package: "App.Identity.msix" });
  for (const [rel, body] of f.files) { const p = path.join(f.snapshot, ...rel.split("/")); assert.equal(fs.readFileSync(p, "utf8"), body); assert.equal(fs.statSync(p).mtime.toISOString(), "2026-11-29T10:00:00.000Z", "the date is kept, so Cargo sees an unchanged input"); }
  fs.rmSync(f.root, { recursive: true, force: true });
});

test("nothing is put back for another commit, other producer code, a damaged kept file, or a package already in the snapshot", () => {
  const f = fixture(); f.write();
  keepIdentityPackage({ stateFile: f.state, keptDir: f.kept, key, snapshot: f.snapshot, out: "o", packageFile: "App.Identity.msix", files: f.listed });
  const again = () => restoreIdentityPackage({ stateFile: f.state, keptDir: f.kept, key, snapshot: f.snapshot });
  assert.equal(again(), null, "the package is still in the snapshot: nothing to do, and the producer decides");
  f.wipe();
  const otherTree = identityStateKey({ config: "app/right-release.config.mjs", tree: "b".repeat(40), code: "producer-1", platform: "win32-x64" });
  assert.equal(restoreIdentityPackage({ stateFile: f.state, keptDir: f.kept, key: otherTree, snapshot: f.snapshot }), null, "another commit");
  assert.equal(fs.existsSync(path.join(f.snapshot, "app", "src-tauri", "windows")), false, "and nothing was written for it");
  fs.writeFileSync(path.join(f.kept, ...f.files[1][0].split("/")), "tampered");
  assert.equal(again(), null, "a kept file whose hash is not the recorded one");
  assert.equal(fs.existsSync(path.join(f.snapshot, ...f.files[0][0].split("/"))), false, "none of the package is written when one file is wrong");
  fs.rmSync(f.root, { recursive: true, force: true });
});

test("a state file that names a path outside the snapshot is not followed", () => {
  const f = fixture(); f.write();
  keepIdentityPackage({ stateFile: f.state, keptDir: f.kept, key, snapshot: f.snapshot, out: "o", packageFile: "p.msix", files: f.listed });
  f.wipe();
  const s = JSON.parse(fs.readFileSync(f.state, "utf8")); s.files[0].path = "../outside.msix"; fs.writeFileSync(f.state, JSON.stringify(s));
  assert.equal(restoreIdentityPackage({ stateFile: f.state, keptDir: f.kept, key, snapshot: f.snapshot }), null);
  s.files[0].path = "C:/Windows/x.msix"; fs.writeFileSync(f.state, JSON.stringify(s));
  assert.equal(restoreIdentityPackage({ stateFile: f.state, keptDir: f.kept, key, snapshot: f.snapshot }), null);
  fs.rmSync(f.root, { recursive: true, force: true });
});

test("a build whose files have no hash is not kept, and says so", () => {
  const f = fixture(); f.write();
  const note = keepIdentityPackage({ stateFile: f.state, keptDir: f.kept, key, snapshot: f.snapshot, out: "o", packageFile: "p.msix", files: [{ path: f.listed[0].path, sha256: null }] });
  assert.match(note, /not kept/); assert.equal(fs.existsSync(f.state), false);
  fs.rmSync(f.root, { recursive: true, force: true });
});
