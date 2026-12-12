import test from "node:test";
import assert from "node:assert/strict";
import fs from "node:fs";
import { parseStageSidecarArgs } from "./stage-sidecar-command.mjs";

// GC-A35: the broker holds queued work while the gate does local work in the compile stage.

const read = (file) => fs.readFileSync(new URL(file, import.meta.url), "utf8");
test("GC-A35: stage-sidecar takes --prebuild-only, and prebuild mode returns before any claim or write", () => {
  assert.equal(parseStageSidecarArgs(["--config", "c.mjs", "--prebuild-only", "--json"], "/x").prebuildOnly, true);
  assert.equal(parseStageSidecarArgs(["--config", "c.mjs"], "/x").prebuildOnly, false);
  const src = read("./stage-sidecar.mjs");
  const early = src.indexOf("if (prebuildOnly) {");
  assert.ok(early > 0);
  for (const writer of ["claimNativeOutputs(plan, ctx)", "claimRuntimeNotices(plan, ctx)", "const loaded = await loadMediaCatalogOf", "stageCargoBin(entry, ctx)", "fs.writeFileSync(receiptFile"]) {
    assert.ok(src.indexOf(writer, early) > early, `${writer} comes after the prebuild-only return`);
  }
  assert.match(src.slice(early, early + 1800), /return \{ prebuildOnly: true/);
});
