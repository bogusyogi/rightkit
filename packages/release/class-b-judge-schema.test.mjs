import assert from "node:assert/strict";
import { createHash } from "node:crypto";
import fs from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";
import test from "node:test";

import { CLASS_B_JUDGE_SCHEMA, classBJudgeFiles } from "./bin/rightkit-gate.mjs";

// 2026-12-02: cargo-target-shim.mjs clears Windows ReadOnly on leftover cargo.exe before copy and still verifies clientSha256.
// 2026-12-03: seam-broker.mjs splits a seam call into prepare and finish so an asynchronous call (GC-A35 submit-ahead) shares
// the synchronous call's verdict naming, contract tag and judging unchanged.
// A stored pass still means the same, so the schema numbers stay.
const RECORDED = {
  seam: { schema: "seam/1", digest: "339293e1dec9d0a10989b237a1a2a3cbdba4cf5047649ee38b38709c913d775d" },
  direct: { schema: "direct/1", digest: "62e564f840e5672f331d3336bb582b1aa65fb85b3d8a2708745efd503523804b" },
};

const here = path.dirname(fileURLToPath(import.meta.url));

function digestOf(files) {
  const h = createHash("sha256");
  for (const file of files) {
    h.update(file); h.update("\0");
    h.update(fs.readFileSync(path.join(here, file), "utf8").replace(/\r\n/g, "\n")); h.update("\0");
  }
  return h.digest("hex");
}

for (const route of Object.keys(RECORDED)) {
  test(`class B ${route} route: a judge file changed only with a recorded decision about the schema number`, () => {
    assert.equal(CLASS_B_JUDGE_SCHEMA[route], RECORDED[route].schema, `CLASS_B_JUDGE_SCHEMA.${route} changed: record it here with the new digest`);
    assert.equal(digestOf(classBJudgeFiles()[route]), RECORDED[route].digest,
      `a ${route} judge file changed (${classBJudgeFiles()[route].join(", ")}). Decide whether a stored pass still means the same: if not, raise CLASS_B_JUDGE_SCHEMA.${route}; then record the new digest here.`);
  });
}

test("every route in the schema has a recorded digest, and the reverse", () => {
  assert.deepEqual(Object.keys(CLASS_B_JUDGE_SCHEMA).sort(), Object.keys(RECORDED).sort());
});
