// A committed file that registers a RightKit hook, or is one of the git hooks `rightkit-gate install-hook` once wrote, fails every app check.
import assert from "node:assert/strict";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import test from "node:test";
import { RULES, rightkitHooksRetired } from "./app-check.mjs";

const repo = (files) => {
  const root = fs.mkdtempSync(path.join(os.tmpdir(), "rk-hooks-retired-"));
  for (const [rel, text] of Object.entries(files)) { fs.mkdirSync(path.dirname(path.join(root, rel)), { recursive: true }); fs.writeFileSync(path.join(root, rel), text); }
  return { root, files: Object.keys(files), done: () => fs.rmSync(root, { recursive: true, force: true }) };
};
const settings = (command) => JSON.stringify({ hooks: { PreToolUse: [{ matcher: "Bash", hooks: [{ type: "command", command }] }] } }, null, 2);

test("the rule is registered in the compile tier, so doctor, preflight, build, package and ship all run it", async () => {
  const { COMPILE_TIER_IDS } = await import("./app-check.mjs");
  assert.ok(RULES.some((r) => r.id === "rightkit-hooks-retired"));
  assert.ok(COMPILE_TIER_IDS.has("rightkit-hooks-retired"));
});

test("an agent config that registers a RightKit hook is named, in every agent's file", () => {
  const r = repo({
    ".claude/settings.json": settings("node -e \"require(require('node:path').join(process.env.CLAUDE_PROJECT_DIR, 'node_modules/@rightkit/release/bin/rightkit-agent-hook.mjs'))\""),
    ".commandcode/settings.json": settings("node /x/packages/build-control-policy/src/commandcode-managed-build-hook.mjs"),
    ".codex/hooks.json": settings("node /x/ownership-write-hook-cli.mjs"),
  });
  try {
    const found = rightkitHooksRetired(r);
    assert.deepEqual(found.map((f) => f.file).sort(), [".claude/settings.json", ".codex/hooks.json", ".commandcode/settings.json"]);
    assert.match(found[0].fix, /rightkit-gate install-hook/);
  } finally { r.done(); }
});

test("a git hook RightKit wrote is named; a foreign hook and another tool's agent hook are not", () => {
  const r = repo({
    ".githooks/pre-push": "#!/bin/sh\n# Mandatory local gate before every push (rightkit-gate install-hook). Never bypass with --no-verify.\nexit 0\n",
    ".githooks/pre-commit": "#!/bin/sh\n# rightkit-ownership-precommit v1: advisory ownership gate installed by `right-release hooks install`.\nexit 0\n",
    ".githooks/commit-msg": "#!/bin/sh\nexec node scripts/verify-public-history.mjs --message \"$1\"\n",
    ".claude/settings.json": settings("node /somewhere/legion-hook.mjs"),
  });
  try { assert.deepEqual(rightkitHooksRetired(r).map((f) => f.file).sort(), [".githooks/pre-commit", ".githooks/pre-push"]); } finally { r.done(); }
});

test("a repository with none is clean", () => {
  const r = repo({ ".claude/settings.json": "{}\n", "src/a.mjs": "export {};\n" });
  try { assert.deepEqual(rightkitHooksRetired(r), []); } finally { r.done(); }
});
