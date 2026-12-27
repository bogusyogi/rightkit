// L55: the real snapshot functions, with a helper process writing inside and outside the selected snapshot.
import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import test from "node:test";

test("L55 a helper's write into the selected snapshot is reported against that snapshot and its commit, and a write elsewhere is not", async t => {
  const { syncSnapshot, verifySnapshot } = await import("../../../packages/release/snapshot.mjs");
  const dir = fs.realpathSync(fs.mkdtempSync(path.join(os.tmpdir(), "rk-ssot-")));
  t.after(() => fs.rmSync(dir, { recursive: true, force: true }));
  const checkout = path.join(dir, "app");
  fs.mkdirSync(checkout);
  const env = { PATH: process.env.PATH, HOME: dir, GIT_CONFIG_NOSYSTEM: "1", GIT_CONFIG_GLOBAL: process.platform === "win32" ? "NUL" : os.devNull };
  const git = (...args) => spawnSync("git", args, { cwd: checkout, env, encoding: "utf8" });
  assert.equal(git("init", "-q").status, 0);
  fs.writeFileSync(path.join(checkout, "app.json"), '{"app":"x"}\n');
  assert.equal(git("add", ".").status, 0);
  assert.equal(git("-c", "user.name=T", "-c", "user.email=t@example.invalid", "commit", "-qm", "input").status, 0);
  const spec = { checkout, root: path.join(dir, "snapshots"), managedRoot: null };
  const snapshot = syncSnapshot(spec);
  const outside = path.join(dir, "unrelated.json");
  fs.writeFileSync(outside, "{}\n");
  // A real helper process, as a separate program, appends to a file.
  const helper = file => {
    const r = spawnSync(process.execPath, ["-e", 'require("node:fs").appendFileSync(process.argv[1], "writer=" + process.pid)', file], { env, encoding: "utf8" });
    assert.equal(r.status, 0, r.stderr);
  };
  helper(outside);
  assert.equal(verifySnapshot(spec).tree, snapshot.tree, "a write outside the snapshot is not a snapshot failure");
  helper(path.join(snapshot.path, "app.json"));
  assert.throws(() => verifySnapshot(spec), e => e.code === "mismatch" && e.message.includes(snapshot.path) && e.message.includes(snapshot.commit) && e.message.includes(snapshot.tree));
  assert.equal(fs.readFileSync(path.join(checkout, "app.json"), "utf8"), '{"app":"x"}\n', "the source checkout was not touched");
});
