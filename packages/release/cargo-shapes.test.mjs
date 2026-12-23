// GB-01: the broker-mode cargo wrapper (cargo-target-shim.mjs) decides what it sends and what it refuses.
import "./test-support/broker-guard.mjs";
import assert from "node:assert/strict";
import test from "node:test";
import { decideCargoInvocation } from "./cargo-target-shim.mjs";
test("[GB-01] the broker-mode wrapper refuses tree, pkgid and verify-project even locked (RustRight has no non-writing policy for them), and expands an alias before it decides", () => {
  const map = { mode: "broker", shim: "/gate/bin/cargo", workspaces: { "/snap": "/checkout" }, broker: { snapshot: { path: "/nonexistent-snapshot" }, checkout: null } };
  const decide = (args) => decideCargoInvocation({ args, cwd: "/snap", env: {}, map, locate: () => "/snap/Cargo.toml", realpath: (p) => p, exists: () => true });
  for (const args of [["tree", "--locked"], ["pkgid", "--locked"], ["verify-project", "--locked"]]) assert.equal(decide(args).refuse?.code, "RK_CARGO_BROKER_READ_ONLY_SHAPE", args.join(" "));
  assert.equal(decide(["b", "--locked"]).exec?.args.join(" "), "build --locked", "the alias is expanded before it is classified and sent");
});
