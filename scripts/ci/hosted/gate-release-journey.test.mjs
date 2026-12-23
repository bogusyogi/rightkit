// Linux producer. Use the CLI, the generated command and a real required
// test with no output artifact. No network, signing, publishing or installs.
import assert from "node:assert/strict";
import { execFileSync, spawnSync } from "node:child_process";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import test from "node:test";
import { fileURLToPath } from "node:url";

const root = fileURLToPath(new URL("../../../", import.meta.url));
const release = path.join(root, "packages/release");
const cli = path.join(release, "cli/right-release.mjs");

test("generate a real test command, break only the test and prove repair", t => {
  const cwd = fs.mkdtempSync(path.join(os.tmpdir(), "rk-step-"));
  t.after(() => fs.rmSync(cwd, { recursive: true, force: true }));
  const env = { HOME: cwd, PATH: process.env.PATH, CI: "true", npm_config_offline: "true",
    GIT_CONFIG_NOSYSTEM: "1", GIT_CONFIG_GLOBAL: os.devNull };
  const git = (...args) => execFileSync("git", args, { cwd, env, encoding: "utf8" }).trim();
  const write = (name, body) => fs.writeFileSync(path.join(cwd, name), body);
  git("init", "-q");
  write("package.json", JSON.stringify({ name: "probe", version: "1.0.0", scripts: { test: "node --test probe.test.mjs" } }));
  write("probe.test.mjs", [
    'import test from "node:test";',
    'import assert from "node:assert/strict";',
    'import fs from "node:fs";',
    'test("required", () => {',
    '  const value = fs.readFileSync("mode.txt", "utf8");',
    '  console.log("observed=" + value);',
    '  assert.equal(value, "pass", "required test rejected");',
    '});',
  ].join("\n"));
  for (const mode of ["pass", "fail", "pass"]) {
    write("mode.txt", mode);
    git("add", "mode.txt", "package.json", "probe.test.mjs");
    git("-c", "user.name=Acceptance", "-c", "user.email=gate@example.invalid", "commit", "-qm", mode);
    const raw = execFileSync(process.execPath, [cli, "steps", "--host", "linux"], { cwd, env, encoding: "utf8" });
    const { workspaces } = JSON.parse(raw);
    const [workspace] = workspaces;
    assert.equal(workspaces.length, 1);
    assert.equal(workspace.dir, ".");
    const commands = [...workspace.b, ...workspace.build, ...workspace.tests].map(s => s.cmd ?? s);
    assert.deepEqual(commands, ["pnpm_config_verify_deps_before_run=false pnpm --dir . run test"]);
    const result = spawnSync("sh", ["-c", commands[0]], { cwd, env, encoding: "utf8", timeout: 30000 });
    assert.ifError(result.error);
    const log = result.stdout + result.stderr;
    assert.equal(result.status, mode === "pass" ? 0 : 1, log);
    assert.ok(log.includes("observed=" + mode), log);
    if (mode === "fail") assert.match(log, /required test rejected/);
    assert.equal(git("status", "--porcelain"), "");
  }
});

test("desktop upload refuses the wrong tier and direct host publishing stays closed", t => {
  const cwd = fs.mkdtempSync(path.join(os.tmpdir(), "rk-admit-"));
  t.after(() => fs.rmSync(cwd, { recursive: true, force: true }));
  const refuse = (file, args, code, reason) => {
    const r = spawnSync(process.execPath, [file, ...args], {
      cwd, env: { HOME: cwd, PATH: cwd }, encoding: "utf8", timeout: 10000,
    });
    assert.ifError(r.error);
    assert.equal(r.status, code, r.stderr);
    assert.match(r.stderr, reason);
  };
  for (const platform of ["mac", "win"]) {
    const upload = path.join(release, "upload-release.mjs");
    const args = ["--dry-run", "--platform", platform];
    for (const tier of [[], ["--tier", "beta"]]) {
      refuse(upload, [...args, "--release", "probe", ...tier], 1, /tier is required \(patch\|update\)/);
    }
    for (const tier of ["patch", "update"]) refuse(upload, [...args, "--tier", tier], 1, /--release <sealed-id> is required/);
  }
  for (const args of [["npm", "--publish"], ["npm", "--local"], ["cargo"]]) {
    refuse(cli, ["publish", ...args], 2, /host uploads are retired/);
  }
  assert.deepEqual(fs.readdirSync(cwd), []);
});
