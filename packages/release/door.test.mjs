import assert from "node:assert/strict";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import test from "node:test";
import { spawnSync } from "./background-process.mjs";
import { doorRefusal } from "./door.mjs";

function repo(t) {
  const dir = fs.realpathSync.native(fs.mkdtempSync(path.join(os.tmpdir(), "rk-door-")));
  t.after(() => fs.rmSync(dir, { recursive: true, force: true }));
  const git = (...a) => { const r = spawnSync("git", a, { cwd: dir, encoding: "utf8" }); assert.equal(r.status, 0, r.stderr); return r.stdout.trim(); };
  git("init", "-q"); git("-c", "user.email=t@example.test", "-c", "user.name=t", "-c", "commit.gpgsign=false", "commit", "-q", "--allow-empty", "-m", "one");
  return { dir, git, head: git("rev-parse", "HEAD") };
}

// Stands in for `gate stored`: it holds exactly one commit.
const holding = (held, asked = []) => (query) => { asked.push(query); return query.commit === held ? { ok: true } : { ok: false, problems: ["nothing stored for this commit"] }; };

test("a build step proceeds when the gate has stored HEAD at the stage it needs", (t) => {
  const r = repo(t);
  const asked = [];
  assert.equal(doorRefusal({ cwd: r.dir, env: {}, command: "scripts/release/mac-payload.mjs", readStored: holding(r.head, asked) }), null);
  assert.deepEqual(asked.map(({ commit, to, requireOutputs, repo: from }) => ({ commit, to, requireOutputs, from })), [{ commit: r.head, to: "preflight", requireOutputs: false, from: r.dir }]);
});

test("a build step is refused for a commit the gate has not stored, or for uncommitted changes to tracked files", (t) => {
  const r = repo(t);
  const readStored = holding("0".repeat(40));
  assert.match(doorRefusal({ cwd: r.dir, env: {}, command: "scripts/release/mac-payload.mjs", readStored }), /scripts\/release\/mac-payload\.mjs needs the gate to have stored commit [0-9a-f]{40} at stage preflight or stronger \(nothing stored for this commit\)/);
  fs.writeFileSync(path.join(r.dir, "tracked.txt"), "one");
  r.git("add", "tracked.txt");
  assert.match(doorRefusal({ cwd: r.dir, env: {}, command: "step", readStored: () => assert.fail("a dirty tree is refused before the gate is asked") }), /step admits only a clean tracked tree/);
});

test("outside a git checkout a build step is refused", (t) => {
  const dir = fs.mkdtempSync(path.join(os.tmpdir(), "rk-door-nogit-"));
  t.after(() => fs.rmSync(dir, { recursive: true, force: true }));
  assert.match(doorRefusal({ cwd: dir, env: {}, command: "step" }), /step runs only in a git checkout/);
});
