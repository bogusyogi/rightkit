import assert from "node:assert/strict";
import test from "node:test";
import { installStateBytes } from "./dependency-identity.mjs";

const state = (virtualStoreDir, stamp) => Buffer.from(JSON.stringify({
  lastValidatedTimestamp: stamp,
  projects: { "D:\snap": { name: "app" } },
  settings: { nodeLinker: "isolated", virtualStoreDir },
  validation: { recordedAtNs: stamp, files: { "D:\snap\pnpm-lock.yaml": { mtimeNs: stamp, ctimeNs: stamp, size: 10, digest: "abc" } }, lockfile: "abc" },
}));

test("the store check's temporary virtual store path does not change the install state (rightkit#1973)", () => {
  const a = installStateBytes(".pnpm-workspace-state-v1.json", state("D:\scratch\rightkit-store-check-Fc5QDd\.pnpm", 1));
  const b = installStateBytes(".pnpm-workspace-state-v1.json", state("D:\scratch\rightkit-store-check-9zKq1x\.pnpm", 2));
  assert.equal(String(a), String(b));
});

test("a changed setting other than the virtual store path still changes the install state", () => {
  const a = JSON.parse(String(state("x", 1))); const b = JSON.parse(String(state("x", 1))); b.settings.nodeLinker = "hoisted";
  assert.notEqual(String(installStateBytes(".pnpm-workspace-state-v1.json", Buffer.from(JSON.stringify(a)))), String(installStateBytes(".pnpm-workspace-state-v1.json", Buffer.from(JSON.stringify(b)))));
});

test("a changed lockfile digest still changes the install state", () => {
  const a = JSON.parse(String(state("x", 1))); const b = JSON.parse(String(state("x", 1))); b.validation.lockfile = "def";
  assert.notEqual(String(installStateBytes(".pnpm-workspace-state-v1.json", Buffer.from(JSON.stringify(a)))), String(installStateBytes(".pnpm-workspace-state-v1.json", Buffer.from(JSON.stringify(b)))));
});
