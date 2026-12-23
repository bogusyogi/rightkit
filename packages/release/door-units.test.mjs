// Item 7 row 7.06a: a publish unit built from a selected commit reads its local-build grant and its git answers from that
// commit (local-publish.mjs sourceGit, localBuildGrantedAt). The old gate's `--to <stage> --unit` route that the other
// tests here drove was removed with it (98ae420ec).
import assert from "node:assert/strict";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import test from "node:test";
import { spawnSync } from "./background-process.mjs";
import { localBuildGrantedAt, sourceGit } from "./local-publish.mjs";

const git = (cwd, ...args) => spawnSync("git", ["-c", "user.name=t", "-c", "user.email=t@t", "-c", "commit.gpgsign=false", "-c", "core.autocrlf=false", ...args], { cwd, encoding: "utf8" });

/** A repository whose commit c1 grants local builds; HEAD is one commit ahead and the checkout is edited. */
function unitRepo(t) {
  const repo = fs.realpathSync(fs.mkdtempSync(path.join(os.tmpdir(), "rk-unit-source-")));
  t.after(() => fs.rmSync(repo, { recursive: true, force: true }));
  const write = (rel, text) => { const file = path.join(repo, rel); fs.mkdirSync(path.dirname(file), { recursive: true }); fs.writeFileSync(file, text); };
  const ok = (...args) => { const r = git(repo, ...args); assert.equal(r.status, 0, `git ${args.join(" ")}: ${r.stderr}`); return r.stdout.trim(); };
  ok("init", "-q", "-b", "main");
  ok("remote", "add", "origin", "https://github.com/o/rk.git");
  write(".rightkit-local-build.json", JSON.stringify({ allow: "build-test-publish", repository: "o/rk" }));
  write("crates/rightkit-x/Cargo.toml", '[package]\nname = "rightkit-x"\nversion = "1.2.3"\n');
  write("crates/rightkit-x/src/lib.rs", "pub fn committed() {}\n");
  ok("add", "-A"); ok("commit", "-q", "-m", "unit");
  const c1 = ok("rev-parse", "HEAD");
  write("crates/rightkit-x/src/lib.rs", "pub fn later() {}\n");
  ok("commit", "-q", "-am", "later");
  write("crates/rightkit-x/src/lib.rs", "pub fn dirty() {}\n");
  write("crates/rightkit-x/untracked.rs", "");
  return { repo, c1 };
}

test("[7.06a] the grant and the git calls of a unit built from a snapshot are read from the selected commit (sourceGit, localBuildGrantedAt)", (t) => {
  const fx = unitRepo(t);
  const source = { checkout: fx.repo, commit: fx.c1, tree: git(fx.repo, "rev-parse", `${fx.c1}^{tree}`).stdout.trim() };
  assert.equal(localBuildGrantedAt(source), true);
  assert.equal(localBuildGrantedAt({ ...source, commit: "0".repeat(40) }), false, "a commit without the grant file");
  const g = sourceGit(source);
  assert.equal(g(["rev-parse", "HEAD"], "/anywhere"), fx.c1); assert.equal(g(["rev-parse", "HEAD^{tree}"], "/anywhere"), source.tree);
  assert.equal(g(["status", "--porcelain", "--", "crates/rightkit-x"], "/anywhere"), "", "a unit built from a selected commit does not read the checkout's status");
  assert.equal(g(["show", "HEAD:crates/rightkit-x/src/lib.rs"], "/anywhere"), "pub fn committed() {}", "show HEAD:<path> reads the selected commit");
  assert.equal(g(["ls-files", "--error-unmatch", "--", "crates/rightkit-x/Cargo.toml"], "/anywhere"), "crates/rightkit-x/Cargo.toml");
  assert.equal(g(["ls-files", "--error-unmatch", "--", "crates/rightkit-x/untracked.rs"], "/anywhere"), null);
  // A grant that names another repository than the checkout's origin grants nothing.
  git(fx.repo, "remote", "set-url", "origin", "https://github.com/other/repo.git");
  assert.equal(localBuildGrantedAt(source), false);
});
