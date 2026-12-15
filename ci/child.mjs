// The only bootstrap in the immutable fixture. All substantive acceptance
// logic is loaded from the exact parent candidate that the fixture pins.
import assert from "node:assert/strict";
import { execFileSync } from "node:child_process";
import fs from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";

const root = fileURLToPath(new URL("../", import.meta.url));
const git = (...args) => execFileSync("git", args, { cwd: root, encoding: "utf8", windowsHide: true }).trim();
const info = JSON.parse(fs.readFileSync(path.join(root, "ci-fixture.json"), "utf8"));
assert.equal(info.schema, "rightkit.gate-live-ci-fixture/1");
assert.equal(info.repository, "bogusyogi/rightkit");
assert.equal(process.env.GITHUB_REPOSITORY, info.repository);
assert.equal(process.env.GITHUB_EVENT_NAME, "workflow_dispatch");
assert.equal(process.env.GITHUB_RUN_ATTEMPT, "1");
assert.equal(git("rev-parse", "HEAD"), process.env.EXPECTED_SHA);
assert.equal(process.env.GITHUB_SHA, process.env.EXPECTED_SHA);
assert.equal(git("rev-parse", "HEAD^{tree}"), process.env.EXPECTED_TREE);
assert.equal(process.env.GITHUB_REF, "refs/heads/" + info.ref);
for (const name of ["rightkit_commit", "rustright_commit"]) {
  assert.match(info[name], /^[0-9a-f]{40}$/);
  fs.appendFileSync(process.env.GITHUB_OUTPUT, `${name}=${info[name]}\n`);
}
