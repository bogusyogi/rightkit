// One command table: every right-release subcommand and every executable entrypoint of this package has an explicit policy tier, and the parse the door uses is
// the parse the CLI runs. Nothing falls open by omission.
import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import fs from "node:fs";
import path from "node:path";
import test from "node:test";
import { fileURLToPath } from "node:url";
import { COMMAND_TABLE, DISPATCH_SCRIPTS, INLINE_COMMANDS, POLICY_TIERS, SCRIPT_TABLE } from "./command-table.mjs";
import { classifyCommand, commandAdmission, conflictingFlags } from "./command-policy.mjs";

const root = path.dirname(fileURLToPath(import.meta.url));
const TIER_VALUES = new Set(Object.values(POLICY_TIERS));
const cliSource = fs.readFileSync(path.join(root, "cli/right-release.mjs"), "utf8");
const pkg = JSON.parse(fs.readFileSync(path.join(root, "package.json"), "utf8"));
const cli = (...args) => spawnSync(process.execPath, [path.join(root, "cli/right-release.mjs"), ...args], { encoding: "utf8", cwd: root, env: { ...process.env, RIGHT_RELEASE_ALLOW: "" } });

const entrypoints = () => {
  const out = [];
  for (const dir of [".", "bin", "gate", "cli"]) for (const name of fs.readdirSync(path.join(root, dir))) {
    if (!name.endsWith(".mjs")) continue;
    const rel = dir === "." ? name : `${dir}/${name}`;
    if (fs.readFileSync(path.join(root, rel), "utf8").startsWith("#!/usr/bin/env node")) out.push(rel);
  }
  return out.sort();
};

test("every command the live CLI can dispatch is in the table with a valid tier", () => {
  const named = new Set([...cliSource.matchAll(/first === "([a-z][a-z0-9-]*)"/g)].map((m) => m[1]));
  for (const name of named) assert.ok(COMMAND_TABLE[name], `the CLI answers "${name}" but the table does not list it`);
  for (const name of DISPATCH_SCRIPTS.keys()) assert.ok(COMMAND_TABLE[name], name);
  for (const [name, [script, tier]] of Object.entries(COMMAND_TABLE)) {
    assert.ok(TIER_VALUES.has(tier), `${name} has tier ${tier}`);
    if (script) assert.ok(fs.existsSync(path.join(root, script)), `${name} names a script that exists (${script})`);
    if (!INLINE_COMMANDS.has(name)) assert.ok(script === null || DISPATCH_SCRIPTS.get(name) === script, `${name} dispatches to its table script`);
  }
  console.log(`commands classified: ${Object.keys(COMMAND_TABLE).length} (${[...TIER_VALUES].map((t) => `${t}=${Object.values(COMMAND_TABLE).filter(([, x]) => x === t).length}`).join(", ")})`);
});

test("every bin and every executable entrypoint in the package is classified, and nothing classified is gone", () => {
  const found = entrypoints();
  for (const bin of Object.values(pkg.bin)) assert.ok(found.includes(bin), `bin ${bin} is an executable entrypoint`);
  for (const file of found) assert.ok(TIER_VALUES.has(SCRIPT_TABLE[file]), `${file} has no explicit policy tier in command-table.mjs`);
  for (const file of Object.keys(SCRIPT_TABLE)) assert.ok(fs.existsSync(path.join(root, file)), `${file} is classified but missing`);
  for (const [name, [script]] of Object.entries(COMMAND_TABLE)) if (script && found.includes(script)) assert.ok(SCRIPT_TABLE[script], `${name}'s script ${script} is classified`);
  console.log(`entrypoints classified: ${found.length} of ${Object.keys(SCRIPT_TABLE).length} table rows; bins: ${Object.keys(pkg.bin).join(", ")}`);
});

test("the live upload paths are refused, whatever the gate holds", () => {
  const stored = { ok: true, reply: { class_a: "pass", tests_status: "pass" } };
  for (const argv of [["upload"], ["upload", "--platform", "mac"], ["publish"], ["publish-update"], ["github"], ["ship", "--platform", "mac"], ["ship", "--platform", "win", "--tier", "patch"]]) {
    const verdict = commandAdmission(argv, { stored });
    assert.equal(verdict.allowed, false, argv.join(" "));
    assert.equal(verdict.tier, POLICY_TIERS.hostRefusedLiveUpload, argv.join(" "));
  }
  assert.equal(classifyCommand(["upload-release.mjs"]).tier, null, "a script name is not a command");
  assert.equal(SCRIPT_TABLE["upload-release.mjs"], POLICY_TIERS.hostRefusedLiveUpload);
});

test("bare ship is refused and ship --no-upload on mac|win is admitted only on a stored passing class A", () => {
  const pass = { ok: true, reply: { class_a: "pass", tests_status: "pass" } };
  const fail = { ok: false, reply: { class_a: "fail", tests_status: "pass" }, problems: ["Class A is fail"] };
  assert.equal(commandAdmission(["ship", "--platform", "mac"], { stored: pass }).allowed, false);
  for (const platform of ["mac", "win"]) {
    assert.equal(commandAdmission(["ship", "--platform", platform, "--no-upload"], { stored: pass }).allowed, true, platform);
    assert.equal(commandAdmission(["ship", "--platform", platform, "--no-upload"], { stored: fail }).allowed, false, `${platform} with no class A`);
    assert.equal(commandAdmission(["ship", "--platform", platform, "--no-upload"], { stored: null }).allowed, false, `${platform} with no gate answer`);
  }
  assert.equal(commandAdmission(["ship", "--platform", "ios", "--no-upload"], { stored: pass }).tier, POLICY_TIERS.gateOnly);
  assert.equal(commandAdmission(["package", "--platform", "mac"], { stored: pass }).allowed, true);
  assert.equal(commandAdmission(["package", "--platform", "ios"], { stored: pass }).allowed, false);
  assert.equal(commandAdmission(["qa", "--stage", "installed"], { stored: pass }).allowed, true);
  assert.equal(commandAdmission(["qa", "--stage", "bundle"], { stored: pass }).allowed, false);
  assert.equal(commandAdmission(["qa"], { stored: pass }).allowed, false);
  assert.equal(commandAdmission(["doctor"], { stored: null }).allowed, true, "read-only commands need no stored build");
  assert.equal(commandAdmission(["build", "--platform", "mac"], { stored: pass }).allowed, false, "gate-only is never a host command");
});

test("a single-value option given twice with two values is refused by the door's parse and by the CLI that runs", () => {
  for (const argv of [["package", "--platform", "mac", "--platform", "ios"], ["qa", "--stage", "installed", "--stage", "bundle"], ["package", "--platform=mac", "--platform", "ios"]]) {
    assert.match(conflictingFlags(argv), /given 2 times with different values/, argv.join(" "));
    assert.equal(commandAdmission(argv, { stored: { ok: true, reply: { class_a: "pass", tests_status: "pass" } } }).allowed, false, argv.join(" "));
    const run = cli(...argv);
    assert.equal(run.status, 2, `${argv.join(" ")}: ${run.stderr}`);
    assert.match(run.stderr, /different values/);
  }
  assert.equal(conflictingFlags(["package", "--platform", "mac", "--platform", "mac"]), null, "the same value twice says one thing");
});

test("the real CLI refuses bare ship before any step starts", () => {
  const run = cli("ship", "--platform", "mac");
  assert.equal(run.status, 2);
  assert.match(run.stderr, /ship without --no-upload: host uploads are retired/);
  assert.doesNotMatch(run.stdout + run.stderr, /\[ship\] doctor: running/);
});
