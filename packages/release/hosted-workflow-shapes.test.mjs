import "./test-support/real-home-guard.mjs";
import assert from "node:assert/strict";
import { execFileSync, spawnSync } from "node:child_process";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import test from "node:test";

// The managed workflow shapes, asked of the real check through `release.mjs --before-compile` on a made-up checkout.
function preflight(t, manifest, workflows) {
  const root = fs.mkdtempSync(path.join(os.tmpdir(), "rk-workflows-"));
  t.after(() => fs.rmSync(root, { recursive: true, force: true }));
  const files = {
    "package.json": JSON.stringify({ name: "demo", version: "1.0.0" }), "pnpm-lock.yaml": "lockfileVersion: '9.0'\n",
    "right-release.config.json": JSON.stringify({ schema: 1, app: "demo", version: "1.0.0", hostedWorkflows: "right-git-ci-only", buildInputs: { include: ["package.json", "pnpm-lock.yaml"] }, distribution: { provider: "r2-rightapps" }, targets: { mac: {} } }),
    ".rightgit.json": JSON.stringify({ schemaVersion: 1, compile: "github-actions-only", ...manifest }),
  };
  for (const [name, text] of Object.entries(workflows)) files[`.github/workflows/${name}`] = `# Managed by right-git\n${text}`;
  for (const [name, text] of Object.entries(files)) {
    fs.mkdirSync(path.dirname(path.join(root, name)), { recursive: true });
    fs.writeFileSync(path.join(root, name), text);
  }
  const git = (...args) => execFileSync("git", ["-c", "user.name=t", "-c", "user.email=t@example.invalid", ...args], { cwd: root });
  git("init", "-q"); git("add", "-A"); git("commit", "-q", "-m", "app");
  const result = spawnSync(process.execPath, [path.join(import.meta.dirname, "release.mjs"), "--before-compile", "--platform", "mac", "--config", path.join(root, "right-release.config.json")], { cwd: root, encoding: "utf8" });
  const output = `${result.stdout}${result.stderr}`;
  assert.match(output, /preflight found/, "the checks themselves were asked");
  return output;
}

const input = (name, required = true) => `      ${name}:\n        type: string\n        required: ${required}\n`;
const GATE_INPUTS = input("request_id") + input("expected_sha") + input("expected_tree");
const triggered = (job, inputs = GATE_INPUTS) => `name: x\non:\n  workflow_dispatch:\n${inputs && `    inputs:\n${inputs}`}permissions:\n  contents: read\njobs:\n  ${job}:\n    runs-on: macos-15\n    steps:\n      - name: Configure private Swift package access\n        env:\n          RIGHT_GIT_PRIVATE_TOKEN_0: \${{ secrets.PRIVATE_SWIFT_READ }}\n        run: echo\n`;
const swift = { privatePackages: [{ secret: "PRIVATE_SWIFT_READ" }] };

test("ci, qualification and swift-check may hold the private Swift credential when dispatched", (t) => {
  const output = preflight(t, { swift, lanes: ["ci", "qualification", "swift-check"] },
    { "ci.yml": triggered("ci"), "qualification.yml": triggered("qualification"), "swift-check.yml": triggered("swift-check") });
  assert.doesNotMatch(output, /workflow_dispatch trigger|right-git managed|right-git-ci-only/, output);
});

test("a hand start without the gate's required commit and tree may not hold it", (t) => {
  const ask = (inputs) => preflight(t, { swift, lanes: ["ci"] }, { "ci.yml": triggered("ci", inputs) });
  const refused = /without the gate's required inputs expected_sha and expected_tree/;
  assert.doesNotMatch(ask(GATE_INPUTS), refused);
  for (const inputs of ["", input("expected_sha"), input("expected_sha") + input("expected_tree", false), input("expected_sha", false) + input("expected_tree")]) assert.match(ask(inputs), refused, inputs || "no inputs");
  const nested = input("expected_sha", false).replace("type: string", "description: |\n          required: true") + input("expected_tree");
  assert.match(ask(nested), refused, "a description is no requirement");
  const rewritten = (on) => preflight(t, { swift, lanes: ["ci"] }, { "ci.yml": triggered("ci", "").replace("on:\n  workflow_dispatch:\n", on) });
  const underCall = `on:\n  workflow_dispatch:\n  workflow_call:\n    inputs:\n${GATE_INPUTS}`;
  for (const on of [underCall, "on: [push, workflow_dispatch]\n", "on: [push,\n  workflow_dispatch]\n", 'on:\n  "workflow_dispatch":\n']) assert.match(rewritten(on), refused, on);
  assert.doesNotMatch(rewritten("on:\n  push:\n    branches: [main]\n"), refused);
  assert.doesNotMatch(rewritten("on: [push, pull_request]\n"), refused);
});

test("no other workflow may hold it, dispatched or not", (t) => {
  const output = preflight(t, { swift, lanes: ["ci", "package-smoke"] }, { "ci.yml": triggered("ci"), "package-smoke.yml": triggered("package-smoke") });
  assert.match(output, /never rendered into package-smoke\.yml/);
});

test("the sign-existing guard job may carry its two-minute limit, and no other", (t) => {
  const signExisting = (minutes) => `name: x\non:\n  workflow_dispatch:\npermissions:\n  contents: read\n  actions: read\njobs:\n  private-repo-guard:\n    runs-on: ubuntu-24.04\n    timeout-minutes: ${minutes}\n    steps:\n      - name: Refuse private repository\n        if: \${{ github.event.repository.private }}\n        run: exit 1\n  sign-existing:\n    runs-on: macos-15\n`;
  const ask = (minutes) => preflight(t, { signExisting: {}, lanes: ["ci", "sign-existing"] }, { "ci.yml": "name: x\n", "sign-existing.yml": signExisting(minutes) });
  const managed = ask(2);
  assert.match(managed, /not the protected sign-existing shape/);
  assert.doesNotMatch(managed, /not the managed guard/);
  assert.match(ask(360), /not the managed guard/);
});
