import assert from "node:assert/strict";
import { test } from "node:test";
import { fromWorkspace, meets } from "./check-pack.mjs";

const crate = (name, ...dependencies) => ({ id: name, name, version: "1.1.0", dependencies });
const path = (name, req = "^1.1.0") => ({ name, req, path: `/w/crates/${name}` });
const workspace = (...packages) => ({ packages, workspace_members: packages.map((p) => p.id) });
const live = (versions) => async (name) => versions[name] ?? [];
const names = ({ missing, patched }) => [missing.map((p) => p.name), patched.map((p) => p.name)];

test("a sibling a published version satisfies comes from the registry, with everything below it", async () => {
  const metadata = workspace(crate("rightkit-a", path("rightkit-b", "^1.0.0")), crate("rightkit-b", path("rightkit-c")), crate("rightkit-c"));
  assert.deepEqual(names(await fromWorkspace(metadata, "rightkit-a", live({ "rightkit-b": ["1.0.3"] }))), [[], []]);
});

test("a sibling nothing published satisfies is packaged, and all it reaches by path is taken with it", async () => {
  const metadata = workspace(
    crate("rightkit-a", path("rightkit-b"), { name: "serde", req: "^1" }),
    crate("rightkit-b", path("rightkit-c"), path("rightkit-d")),
    crate("rightkit-c", path("rightkit-a")),
    crate("rightkit-d"),
  );
  const published = live({ "rightkit-b": ["1.0.0"], "rightkit-c": ["1.1.0"] });
  assert.deepEqual(names(await fromWorkspace(metadata, "rightkit-a", published)), [["rightkit-b", "rightkit-d"], ["rightkit-b", "rightkit-d", "rightkit-c"]]);
});

test("a path dev-dependency without a version is not in the package", async () => {
  const metadata = workspace(crate("rightkit-a", path("rightkit-b", "*")), crate("rightkit-b"));
  assert.deepEqual(names(await fromWorkspace(metadata, "rightkit-a", live({}))), [[], []]);
});

test("a crate or sibling outside the root workspace is named, not skipped", async () => {
  await assert.rejects(fromWorkspace(workspace(crate("rightkit-a", path("rightkit-mesh-ffi"))), "rightkit-a", live({})), /rightkit-mesh-ffi, which is outside/);
  await assert.rejects(fromWorkspace(workspace(), "rightkit-mesh-ffi", live({})), /not a member/);
});

test("a requirement is met as cargo reads it", () => {
  for (const [version, requirement, met] of [
    ["0.2.1", "^0.2.1", true], ["0.2.9", "^0.2.1", true], ["0.2.0", "^0.2.1", false], ["0.3.0", "^0.2.1", false],
    ["1.4.0", "^1.2.3", true], ["2.0.0", "^1.2.3", false], ["1.2.2", "^1.2.3", false],
    ["0.0.3", "^0.0.3", true], ["0.0.4", "^0.0.3", false], ["0.5.9", "^0.5", true], ["1.9.0", "^1", true],
    ["1.2.3", "=1.2.3", true], ["1.2.4", "=1.2.3", false],
    ["1.1.0", ">=1, <2", true], ["1.5.0", ">=1, <2", false],
  ]) assert.equal(meets(version, requirement, "1.1.0"), met, `${version} ${requirement}`);
});
