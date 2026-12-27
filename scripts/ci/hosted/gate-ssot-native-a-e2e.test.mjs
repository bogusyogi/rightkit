// L40: the real right-release command inside a gate stage's snapshot. The commands the gate's compile stage runs
// there (assemble-app, create-mac-updater among them) must not be refused as "cannot run from the snapshot"; a
// checked command that is not written for a snapshot still is, with that exact code.
import assert from "node:assert/strict";
import { execFileSync, spawnSync } from "node:child_process";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import test from "node:test";
import { fileURLToPath } from "node:url";
import { startRun } from "../../../packages/release/gate-stages.mjs";

const cli = fileURLToPath(new URL("../../../packages/release/cli/right-release.mjs", import.meta.url));

function splitFixture(t) {
  const dir = fs.realpathSync(fs.mkdtempSync(path.join(os.tmpdir(), "rk-ssot-")));
  t.after(() => fs.rmSync(dir, { recursive: true, force: true }));
  const checkout = path.join(dir, "app");
  const snapshot = path.join(dir, "snapshot");
  fs.mkdirSync(checkout);
  fs.mkdirSync(snapshot);
  const base = { PATH: process.env.PATH, HOME: dir, GIT_CONFIG_NOSYSTEM: "1", GIT_CONFIG_GLOBAL: process.platform === "win32" ? "NUL" : os.devNull };
  const git = (...args) => execFileSync("git", args, { cwd: checkout, env: base, encoding: "utf8" }).trim();
  git("init", "-q");
  fs.writeFileSync(path.join(checkout, "app.txt"), "app\n");
  git("add", ".");
  git("-c", "user.name=Gate", "-c", "user.email=gate@example.invalid", "commit", "-qm", "app");
  const commit = git("rev-parse", "HEAD");
  const tree = git("rev-parse", "HEAD^{tree}");
  // a live door run of this very process, as the door writes it for a compile stage
  const run = startRun({ commonDir: path.join(checkout, ".git"), commit, tree, stage: "compile",
    source: { checkout, snapshot, commit, tree, appDir: "." } });
  const env = { ...base, ...run.env };
  const rr = (...args) => spawnSync(process.execPath, [cli, ...args], { cwd: snapshot, env, encoding: "utf8", timeout: 60000 });
  return { rr, commit, run };
}

test("L40 assemble-app and create-mac-updater run from a snapshot stage while an unsplit command is refused", (t) => {
  const { rr, commit } = splitFixture(t);
  const unsupported = /RK_SOURCE_SPLIT_UNSUPPORTED: right-release (\S+) cannot run from the snapshot of ([0-9a-f]{12}) yet/;
  // defect arm: the two upload commands are refused as host uploads, before the snapshot question is asked
  for (const [command, why] of [["publish-update", /use ship --no-upload, then upload --release <sealed-id>/], ["github", /host uploads are retired/]]) {
    const r = rr(command);
    assert.equal(r.status, 2, `${command}: ${r.stderr}`);
    assert.match(r.stderr, why, command);
    assert.equal(r.stdout, "");
  }
  // defect arm: checked commands that are not written for a snapshot are refused, before anything starts, by that code
  for (const command of ["sign-windows"]) {
    const r = rr(command);
    assert.equal(r.status, 2, `${command}: ${r.stderr}`);
    const said = unsupported.exec(r.stderr);
    assert.ok(said, `${command}: ${r.stderr}`);
    assert.equal(said[1], command);
    assert.equal(said[2], commit.slice(0, 12));
    assert.equal(r.stdout, "");
  }
  // good control, the same door run and snapshot: the commands the compile stage runs are not refused for that reason
  for (const command of ["assemble-app", "create-mac-updater", "web-build", "test"]) {
    const r = rr(command);
    assert.doesNotMatch(r.stderr, /RK_SOURCE_SPLIT_UNSUPPORTED/, `${command} was refused as unsupported in a snapshot stage: ${r.stderr}`);
    t.diagnostic(`${command} -> exit ${r.status}: ${r.stderr.split("\n")[0].slice(0, 160)}`);
    assert.match(r.stderr, new RegExp(`right-release ${command}: the app check found problems`), `${command} did not reach the app check: ${r.stderr}`);
    assert.doesNotMatch(r.stderr, /RK_SOURCE_SPLIT:/, `${command}: the fixture's door run was not accepted: ${r.stderr}`);
  }
});
