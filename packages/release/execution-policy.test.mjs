import assert from "node:assert/strict";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import test from "node:test";
import { assertReleaseExecutionAllowed, GITHUB_ACTIONS_ONLY_ERROR } from "./execution-policy.mjs";

// A repository whose .rightgit.json says compile is GitHub Actions only, laid out as the gate lays out its copy of a commit.
function scene({ grant = true, origin = null } = {}) {
  const home = fs.realpathSync(fs.mkdtempSync(path.join(os.tmpdir(), "rk-exec-policy-")));
  const root = path.join(home, "builds", "0b2e36677af4b9d2", "src");
  fs.mkdirSync(path.join(root, ".git"), { recursive: true });
  fs.mkdirSync(path.join(root, "app"), { recursive: true });
  fs.writeFileSync(path.join(root, ".git", "config"), origin ? `[remote "origin"]\n\turl = ${origin}\n` : "[core]\n\tbare = false\n");
  fs.writeFileSync(path.join(root, ".rightgit.json"), JSON.stringify({ compile: "github-actions-only" }));
  if (grant) fs.writeFileSync(path.join(root, ".rightkit-local-build.json"), JSON.stringify({ repository: "bogusyogi/rightkit", allow: "build-test-publish" }));
  const step = { GATE_COMMIT: "c".repeat(40), GATE_WORKSPACE: "rke2e", GATE_HOME: home, GATE_LANE: "build" };
  return { home, root, cwd: path.join(root, "app"), step, done: () => fs.rmSync(home, { recursive: true, force: true }) };
}
const refused = (fn) => assert.throws(fn, (error) => error.code === GITHUB_ACTIONS_ONLY_ERROR);

test("a gate step in the gate's own copy of the commit builds when the commit carries the local-build grant", () => {
  const s = scene();
  try { assert.equal(assertReleaseExecutionAllowed({ cwd: s.cwd, environment: s.step, command: "right-release build-app --platform mac" }).root, s.root); } finally { s.done(); }
});

test("the same copy refuses outside a gate step, without the grant, and when the folder is not the gate's", () => {
  const s = scene();
  try {
    refused(() => assertReleaseExecutionAllowed({ cwd: s.cwd, environment: {} }));
    refused(() => assertReleaseExecutionAllowed({ cwd: s.cwd, environment: { ...s.step, GATE_HOME: path.join(s.home, "elsewhere") } }));
    refused(() => assertReleaseExecutionAllowed({ cwd: s.cwd, environment: { ...s.step, GATE_LANE: "" } }));
  } finally { s.done(); }
  const bare = scene({ grant: false });
  try { refused(() => assertReleaseExecutionAllowed({ cwd: bare.cwd, environment: bare.step })); } finally { bare.done(); }
});

test("outside a gate step the grant still needs the checkout's origin to be the repository it names", () => {
  const own = scene({ origin: "https://github.com/bogusyogi/rightkit.git" });
  try { assert.equal(assertReleaseExecutionAllowed({ cwd: own.cwd, environment: {} }).root, own.root); } finally { own.done(); }
  const other = scene({ origin: "https://github.com/someone/else.git" });
  try { refused(() => assertReleaseExecutionAllowed({ cwd: other.cwd, environment: {} })); } finally { other.done(); }
});
