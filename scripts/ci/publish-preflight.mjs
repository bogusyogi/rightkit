#!/usr/bin/env node
// The publish route's own contract (publish.yml's plan job), as one command. publish.yml runs it before every publication and
// ci.yml runs it on every push and pull request, so no merge can leave publishing red without CI showing it first.
import { spawnSync } from "node:child_process";
import { realpathSync } from "node:fs";
import { fileURLToPath } from "node:url";

export const PUBLISH_ROUTE_CHECKS = Object.freeze([
  ["node", ["scripts/ci/workflow-contract.mjs", ".github/workflows/publish.yml"]],
  ["node", ["scripts/ci/reviewed-workflow-contract.mjs"]],
]);
// @rightkit/release publishes from git through this route, so its own suite passes here first. No other job runs it
// (rightkit#2228: five failures stood on main unseen). Not in preflight's G37 list: a test suite is not seconds long.
// Its cargo-metadata tests need the pinned toolchain (rust-toolchain.toml). The publish-route job sets up no Rust, and
// tests that each let rustup auto-install it race and leave cargo missing (run 48733727481), so it is installed once
// first; where it is installed already this is a no-op.
export const PUBLISH_ROUTE_SUITES = Object.freeze([
  ["rustup", ["toolchain", "install"]],
  ["node", ["--test", "packages/release/*.test.mjs", "packages/release/gate/*.test.mjs"]],
  // @rightkit/ci publishes through this route too and renders every app's CI workflows. No job ran its suite on
  // a pull request or a push either (rightkit#2261: two failures stood on main unseen). It needs node and pnpm
  // only (pack-smoke packs the package), and takes about a second.
  ["node", ["--test", "packages/ci/*.test.mjs"]],
  // The route's own scripts: plan, shards, dispatch, main-green, merge-batch. No job ran these tests either; they
  // need node and git only and take about two seconds.
  ["node", ["--test", "scripts/ci/*.test.mjs"]],
]);

if (process.argv[1] && realpathSync(process.argv[1]) === realpathSync(fileURLToPath(import.meta.url))) {
  for (const [command, args] of [...PUBLISH_ROUTE_CHECKS, ...PUBLISH_ROUTE_SUITES]) {
    console.log(`publish-preflight: ${command} ${args.join(" ")}`);
    const result = spawnSync(command, args, { stdio: "inherit" });
    if (result.status !== 0) { console.error(`publish-preflight: failed: ${command} ${args.join(" ")}`); process.exit(result.status ?? 1); }
  }
  console.log("publish-preflight: the publish route's own contract passes");
}
