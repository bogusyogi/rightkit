// GB-01: the broker-mode cargo wrapper (cargo-target-shim.mjs) decides what it sends and what it refuses.
import "./test-support/broker-guard.mjs";
import assert from "node:assert/strict";
import test from "node:test";
import { decideCargoInvocation } from "./cargo-target-shim.mjs";

test("[GB-01] the broker-mode wrapper refuses tree, pkgid and verify-project unless locked, and expands an alias before it decides", () => {
  const map = { mode: "broker", shim: "/gate/bin/cargo", workspaces: { "/snap": "/checkout" }, broker: { snapshot: { path: "/nonexistent-snapshot" }, checkout: null } };
  const decide = (args) => decideCargoInvocation({ args, cwd: "/snap", env: {}, map, locate: () => "/snap/Cargo.toml", realpath: (p) => p, exists: () => true });
  // Locked, they pass: the shape table that refused them went with 22b32a621, and non-compiling cargo runs direct (d3959f3c3).
  for (const sub of ["tree", "pkgid", "verify-project"]) {
    assert.equal(decide([sub]).refuse?.code, "RK_CARGO_UNBOUND_COMMAND", `${sub} may write a Cargo.lock`);
    assert.deepEqual(decide([sub, "--locked"]).exec?.args, [sub, "--locked"]);
  }
  assert.equal(decide(["b", "--locked"]).exec?.args.join(" "), "build --locked", "the alias is expanded before it is classified and sent");
});
