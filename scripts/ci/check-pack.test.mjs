import assert from "node:assert/strict";
import { test } from "node:test";
import { siblings } from "./check-pack.mjs";

const crate = (name, ...dependencies) => ({ id: name, name, version: "1.0.0", dependencies });
const path = (name, req = "^1.0.0") => ({ name, req, path: `/w/crates/${name}` });
const workspace = (...packages) => ({ packages, workspace_members: packages.map((p) => p.id) });

test("a package needs every versioned path dependency, however deep, once", () => {
  const metadata = workspace(
    crate("rightkit-a", path("rightkit-b"), path("rightkit-c"), { name: "serde", req: "^1" }),
    crate("rightkit-b", path("rightkit-c")),
    crate("rightkit-c", path("rightkit-a")),
  );
  assert.deepEqual(siblings(metadata, "rightkit-a").map((p) => p.name), ["rightkit-b", "rightkit-c"]);
});

test("a path dev-dependency without a version is not in the package", () => {
  const metadata = workspace(crate("rightkit-a", path("rightkit-b", "*")), crate("rightkit-b"));
  assert.deepEqual(siblings(metadata, "rightkit-a"), []);
});

test("a crate or sibling outside the root workspace is named, not skipped", () => {
  assert.throws(() => siblings(workspace(crate("rightkit-a", path("rightkit-mesh-ffi"))), "rightkit-a"), /rightkit-mesh-ffi, which is outside/);
  assert.throws(() => siblings(workspace(), "rightkit-mesh-ffi"), /not a member/);
});
