// Item 7 row 7.04: the REAL `build-release.mjs --dry-run` as a split child under a live door run (a real run file, a real snapshot of a
// dirty, detached, HEAD-ahead checkout): native on whichever host runs the file. The identity module is release-source-identity.mjs.
import "./test-support/broker-guard.mjs";
import assert from "node:assert/strict";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import test from "node:test";
import { fileURLToPath } from "node:url";
import { spawnSync } from "./background-process.mjs";
import { fixture, git as fixtureGit, managedEnv } from "./test-support/fixture.mjs";
import { NEEDS_MAC_SESSION } from "./test-support/real-host.mjs";

const HERE = path.dirname(fileURLToPath(import.meta.url));

function tmp(t, prefix) {
  const dir = fs.realpathSync(fs.mkdtempSync(path.join(os.tmpdir(), prefix)));
  t.after(() => fs.rmSync(dir, { recursive: true, force: true }));
  return dir;
}

// ---- the real build-release.mjs as a split child ----------------------------------------------------------------------------

/** A fixture app whose checkout is dirty, detached and ahead of C1, a snapshot of C1, and a LIVE door run naming it (this process is its pid). */
function splitFixture(t) {
  const config = fixture({ platform: "mac", macSigning: true, packageCommand: { cmd: "false" } });
  const repo = path.dirname(config);
  const c1 = fixtureGit(repo, "rev-parse", "HEAD"); const tree = fixtureGit(repo, "rev-parse", `${c1}^{tree}`);
  fs.writeFileSync(path.join(repo, "NOTES.md"), "second\n"); fixtureGit(repo, "add", "NOTES.md"); fixtureGit(repo, "commit", "-m", "c2"); // HEAD ahead of C1
  fixtureGit(repo, "checkout", "--detach");
  fs.appendFileSync(path.join(repo, "package.json"), "\n"); // dirty: an input the packaged app reads
  const snap = path.join(tmp(t, "rk-pkg-snap-"), "snapshot"); fs.mkdirSync(snap);
  const archive = path.join(path.dirname(snap), "c1.tar");
  assert.equal(spawnSync("git", ["-C", repo, "archive", "-o", archive, c1]).status, 0);
  assert.equal(spawnSync("tar", ["-xf", path.basename(archive), "-C", snap.replaceAll("\\", "/")], { cwd: path.dirname(archive) }).status, 0);
  const real = fs.realpathSync(repo);
  const nonce = "ab".repeat(16);
  const runsDir = path.join(real, ".git", "rightkit-gate", "runs"); fs.mkdirSync(runsDir, { recursive: true });
  const writeRun = (over = {}) => fs.writeFileSync(path.join(runsDir, `${nonce}.json`), JSON.stringify({ pid: process.pid, commit: c1, tree, stage: "package", source: { checkout: real, snapshot: fs.realpathSync(snap), commit: c1, tree, appDir: ".", ...(over.source ?? {}) }, ...(over.run ?? {}) }));
  writeRun();
  const env = { ...managedEnv(config, { platform: "mac" }), RK_GATE_RUN: nonce, RK_GATE_CHECKOUT: real };
  const buildJs = path.join(HERE, "build-release.mjs");
  const run = (cwd, args, e = env) => spawnSync(process.execPath, [buildJs, ...args, "--platform", "mac", "--dry-run"], { cwd, env: e, encoding: "utf8" });
  return { config, repo: real, snap: fs.realpathSync(snap), c1, tree, env, writeRun, run, name: path.basename(config) };
}

test("[7.04 positive, real] build --dry-run from the snapshot of C1 passes admission with the checkout dirty, detached and ahead; the identity is the selected commit", { skip: NEEDS_MAC_SESSION },async (t) => {
  const fx = splitFixture(t);
  const r = fx.run(fx.snap, ["--config", path.join(fx.snap, fx.name)]);
  assert.equal(r.status, 0, `${r.stdout}\n${r.stderr}`);
  assert.match(r.stdout, new RegExp(`commit: ${fx.c1}`), "the commit is the selected one, not HEAD's");
  assert.match(r.stdout, /\[ok {4}\] dirty-inputs/, "no dirty-checkout condition inside a split");
  assert.match(r.stdout, /admission: \d+ rows, 0 failed/);
});

test("[7.04 negative, real] the same checkout WITHOUT a split is still refused by the clean checks (R1)", { skip: NEEDS_MAC_SESSION },async (t) => {
  const fx = splitFixture(t);
  const env = { ...fx.env }; delete env.RK_GATE_RUN; delete env.RK_GATE_CHECKOUT;
  const r = fx.run(fx.repo, ["--config", fx.config], env);
  assert.notEqual(r.status, 0, `${r.stdout}\n${r.stderr}`);
  assert.match(`${r.stdout}\n${r.stderr}`, /detached HEAD is forbidden|dirty files can change the packaged app|checkout/);
});

test("[7.04 negative, real] an unprovable split is refused and never falls back to the checkout checks (R2): another cwd, an ended run, a forged tree (R3), another checkout; a config in the checkout is refused (R5)", { skip: NEEDS_MAC_SESSION },async (t) => {
  const fx = splitFixture(t);
  const configInSnapshot = ["--config", path.join(fx.snap, fx.name)];
  const refused = (r, re, label) => { assert.notEqual(r.status, 0, `${label}: ${r.stdout}\n${r.stderr}`); assert.match(`${r.stdout}\n${r.stderr}`, re, label); assert.doesNotMatch(`${r.stdout}\n${r.stderr}`, /build dry-run: fixture/, `${label}: nothing was admitted`); };
  // R2: a process in the checkout holding the split env.
  refused(fx.run(fx.repo, configInSnapshot), /RK_SOURCE_SPLIT: this process runs in .*, outside the snapshot/, "cwd outside the snapshot");
  // R5: a config in the checkout, whatever the cwd.
  refused(fx.run(fx.snap, ["--config", fx.config]), /outside the snapshot|RK_SOURCE_SPLIT|RK_SOURCE_IDENTITY/, "config in the checkout");
  // R3: the run file's tree is not the object database's tree for its commit.
  fx.writeRun({ source: { tree: "0".repeat(40) }, run: { tree: "0".repeat(40) } });
  refused(fx.run(fx.snap, configInSnapshot), /R3|tree/, "forged tree");
  // The door run ended.
  fx.writeRun({ run: { pid: 2 ** 22 + 4321 } });
  refused(fx.run(fx.snap, configInSnapshot), /no live door run/, "ended run");
  // Another checkout.
  fx.writeRun({ source: { checkout: os.tmpdir() } });
  refused(fx.run(fx.snap, configInSnapshot), /the door run was made in|RK_SOURCE_SPLIT/, "another checkout");
});
