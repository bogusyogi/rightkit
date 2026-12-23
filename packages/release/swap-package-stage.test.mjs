// The swap helper's package stage (stage-commands.mjs, swap-helper-bundle.mjs): what the gate expects the real step to run, in the carried
// form and in the crate's checkout directory.
import assert from "node:assert/strict";
import test from "node:test";
import { expectedStageCommands, ANY_ABSOLUTE_PATH } from "./stage-commands.mjs";
import { SWAP_HELPER_PACKAGE } from "./swap-helper-bundle.mjs";

test("data: the swap helper's build and metadata are expected in the carried form and in the crate's checkout directory; the package stage's expected commands are exactly that", () => {
  const rows = expectedStageCommands({ kind: "npm", unit: SWAP_HELPER_PACKAGE, config: {}, manifest: { scripts: { test: "x" } }, platform: "darwin" }).package;
  const [build, metadata, pack] = rows;
  assert.deepEqual(build.argvs, [["build", "--locked", "--release", "-p", "rightkit-fs", "--features", "fs", "--bin", "rightkit-swap"]]);
  assert.deepEqual(metadata.argvs, [["metadata", "--format-version", "1", "--no-deps"]]);
  assert.deepEqual([build.cwd, metadata.cwd, pack.cwd], ["crates/rightkit-fs", "crates/rightkit-fs", undefined]);
  assert.deepEqual(pack.argvs[0], ["--dir", "packages/release", "pack", "--pack-destination", ANY_ABSOLUTE_PATH], "packed from the snapshot: a relative --dir");
});
