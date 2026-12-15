import test from "node:test";
import assert from "node:assert/strict";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import { execFileSync } from "node:child_process";
import { planRepoSync, preserveAppGate } from "./app-sync.mjs";

const generated = () => ({ version: 1, checks: [{ id: "standard", standard: true }, { id: "fmt-root", kind: "cargo", dir: ".", reads: ["src"], cmd: "cargo fmt --all -- --check" }], workspaces: [{ id: "root", kind: "cargo", dir: ".", reads: ["src"], b: ["cargo clippy --locked --release"], build: ["cargo build --locked --release"], tests: ["cargo test --locked --release"] }] });

test("app sync preserves app checks, setup, tests, packaging, environment, outputs and separate Node workspaces", () => {
  const custom = { id: "fmt-app-policy", kind: "node", cmd: "node policy.mjs", reads: ["policy.mjs"] };
  const setup = { cmd: "node generate-assets.mjs", reads: ["assets"], outputs: ["generated"] };
  const node = { id: "frontend", kind: "node", dir: "web", reads: ["web"], b: [], tests: ["node --test frontend.test.mjs"] };
  const existing = { ...generated(), fingerprints: ["node --version"], env: ["APP_VARIANT"], setup: [setup], ci: { workflow: "app.yml", ref: "main" } };
  existing.checks.push(custom);
  existing.workspaces[0].reads.push("legal"); existing.workspaces[0].setup = [setup];
  existing.workspaces[0].tests.push("node product-contract.mjs"); existing.workspaces[0].package = ["node package.mjs"];
  existing.workspaces.push(node);
  const problems = [], actual = preserveAppGate(existing, generated(), { problems });
  assert.deepEqual(problems, []);
  assert.deepEqual(actual.checks.at(-1), custom); assert.deepEqual(actual.setup, [setup]);
  assert.deepEqual(actual.workspaces.at(-1), node); assert.deepEqual(actual.env, ["APP_VARIANT"]);
  assert.deepEqual(actual.fingerprints, ["node --version"]); assert.deepEqual(actual.ci, existing.ci);
  assert.ok(actual.workspaces[0].reads.includes("legal"));
  assert.deepEqual(actual.workspaces[0].setup, [setup]);
  assert.ok(actual.workspaces[0].tests.includes("node product-contract.mjs"));
  assert.deepEqual(actual.workspaces[0].package, ["node package.mjs"]);
  assert.deepEqual(preserveAppGate(actual, generated(), { problems: [] }), actual, "second regeneration is stable");
});

test("app sync does not silently replace a conflicting custom native plan or a generated-id check", () => {
  const existing = generated(); existing.workspaces[0].build = ["cargo build --features app-required --locked --release"];
  existing.checks[1].cmd = "node custom-format.mjs";
  const problems = [];
  preserveAppGate(existing, generated(), { problems });
  assert.equal(problems.length, 2); assert.ok(problems.some((row) => /check fmt-root conflicts/.test(row.message)));
  assert.ok(problems.some((row) => /workspace root.build/.test(row.message)));
});

test("app sync preserves a custom setup builder with the same declared outputs", () => {
  const next = generated(), existing = generated();
  next.workspaces[0].setup = [{ cmd: "pnpm exec vite build", reads: ["web"], outputs: ["dist"] }];
  existing.workspaces[0].setup = [{ cmd: "node app-builder.mjs", reads: ["web", "app-builder.mjs"], outputs: ["dist"] }];
  const problems = [], actual = preserveAppGate(existing, next, { problems });
  assert.deepEqual(problems, []); assert.deepEqual(actual.workspaces[0].setup, existing.workspaces[0].setup);
});

test("app sync keeps app-owned reads, outputs and metadata on a matching generated command", () => {
  const next = generated(), existing = generated();
  next.workspaces[0].build = [{ cmd: "cargo build --locked --release", reads: ["src"], outputs: ["generated-app"] }];
  existing.workspaces[0].build = [{ cmd: "cargo build --locked --release", reads: ["app-contract.json"], outputs: ["app-sidecar"], timeout_s: 73 }];
  const problems = [], actual = preserveAppGate(existing, next, { problems });
  assert.deepEqual(problems, []);
  assert.deepEqual(actual.workspaces[0].build, [{ cmd: "cargo build --locked --release", reads: ["src", "app-contract.json"], outputs: ["generated-app", "app-sidecar"], timeout_s: 73 }]);
});

test("app sync refuses malformed existing declarations without throwing or offering a replacement", (t) => {
  for (const malformed of [{ checks: {} }, { workspaces: {} }, { env: "APP" }, { workspaces: [{ id: "root", reads: {} }] }, { workspaces: [{ id: "root", systems: "windows" }] }, { workspaces: [{ id: "root", build: [{ cmd: "node build.mjs", outputs: "dist" }] }] }]) {
    const problems = []; preserveAppGate(malformed, generated(), { problems }); assert.equal(problems.length, 1);
  }
  const root = fs.mkdtempSync(path.join(os.tmpdir(), "rk-preserve-app-"));
  t.after(() => fs.rmSync(root, { recursive: true, force: true }));
  fs.writeFileSync(path.join(root, "gate.json"), "{broken\n");
  execFileSync("git", ["init", "-q", "-b", "main"], { cwd: root });
  execFileSync("git", ["add", "gate.json"], { cwd: root });
  const plan = planRepoSync(root);
  assert.ok(plan.blockers.some((row) => row.rule === "GATE-preserve-declaration"));
  assert.ok(!plan.actions.some((row) => row.file === "gate.json"));
  assert.equal(fs.readFileSync(path.join(root, "gate.json"), "utf8"), "{broken\n");
});
