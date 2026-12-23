import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import test from "node:test";
import { checkModeFor } from "./app-check.mjs";
import { POLICY_TIERS } from "./command-table.mjs";
import { asksForHelp, classifyCommand } from "./command-policy.mjs";
import { main as swiftPackage } from "./swift-package-command.mjs";

// A repository that compiles only on GitHub Actions: `right-release test` there is refused (125) before anything runs.
function cli(t, ...args) {
  const root = fs.mkdtempSync(path.join(os.tmpdir(), "rk-help-"));
  t.after(() => fs.rmSync(root, { recursive: true, force: true }));
  fs.writeFileSync(path.join(root, ".rightgit.json"), JSON.stringify({ compile: "github-actions-only" }));
  const env = { ...process.env };
  delete env.GITHUB_ACTIONS;
  return spawnSync(process.execPath, [path.join(import.meta.dirname, "cli", "right-release.mjs"), ...args], { cwd: root, env, encoding: "utf8" });
}

test("a help or version word meant for the suite does not lift the execution guard", (t) => {
  for (const word of ["-v", "--version", "-h", "--help"]) {
    const result = cli(t, "test", "--suite", "unit", "--", word);
    assert.equal(result.status, 125, `${word}: ${result.stderr}`);
    assert.match(result.stderr, /GitHub Actions only/);
  }
});

test("right-release's own --help after a command is still answered as help", (t) => {
  assert.notEqual(cli(t, "test", "--help").status, 125);
});

test("a help word given as an option's value does not lift the execution guard", (t) => {
  for (const word of ["-h", "--help"]) {
    const result = cli(t, "test", "--suite", word);
    assert.equal(result.status, 125, `${word}: ${result.stderr}`);
  }
});

test("a help word counts first, after the command or subcommand, or last when it is no option's value", () => {
  for (const argv of [["--help"], ["test", "-h"], ["addon", "build", "--help"], ["qa", "policy", "approve-runner", "--help"], ["upload", "--dry-run", "--help"], ["build", "--platform=mac", "--help"]]) {
    assert.equal(asksForHelp(argv), true, argv.join(" "));
  }
  for (const argv of [["build", "--registry-admission-out", "--help"], ["qualify", "cargo", "--crates", "x", "--out", "-h"], ["addon", "build", "--config", "f", "--output", "--help"], ["build", "--out", "--help", "--platform", "mac"], ["--platform", "--help"]]) {
    assert.equal(asksForHelp(argv), false, argv.join(" "));
  }
});

test("swift-package prints usage on a help word and refuses an unknown flag, before it reads any config", async () => {
  const said = [];
  await swiftPackage(["mac-app", "--config", "missing.json", "--sign", "--notarize", "--help"], { log: (line) => said.push(line) });
  assert.match(said.join(), /^usage: swift-package/);
  await assert.rejects(swiftPackage(["mac-app", "--config", "missing.json", "--sgin"]), { code: "SWIFT_PACKAGE_USAGE" });
});

test("linux-publish presign keeps its required --version; publish stays refused on a host", (t) => {
  // --arch is left out, so presign stops at its own usage line before any credential or request.
  const presign = cli(t, "linux-publish", "presign", "--app", "demo", "--version", "1.0.0");
  assert.match(presign.stderr, /usage: right-release linux-publish presign/);
  const publish = ["linux-publish", "publish", "--app", "demo", "--version", "1.0.0"];
  assert.equal(classifyCommand(publish).tier, POLICY_TIERS.hostRefusedLiveUpload);
  assert.equal(cli(t, ...publish).status, 2);
});

test("qa policy, qa runner and qa audit do not need the app check", () => {
  for (const argv of [["qa", "policy", "approve-runner", "--version", "x"], ["qa", "runner", "enroll", "--version", "x"], ["qa", "audit"]]) {
    assert.equal(checkModeFor(argv), null, argv.join(" "));
  }
  assert.equal(checkModeFor(["qa", "--stage", "installed"]), "commit");
});

test("a help word starts nothing where another script than the command table's is dispatched", (t) => {
  // Without the help answer, publish-cargo ignores -h, passes the execution guard and compiles.
  for (const argv of [["publish", "cargo", "--crate", "x", "--dry-run", "-h"], ["publish", "cargo", "-h", "--crate", "x", "--dry-run"], ["build", "--web", "--help"]]) {
    const result = cli(t, ...argv);
    assert.equal(result.status, 0, `${argv.join(" ")}: ${result.stderr}`);
    assert.match(result.stdout, /right-release/);
  }
});
