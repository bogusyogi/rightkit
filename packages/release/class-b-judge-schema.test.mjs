import assert from "node:assert/strict";
import { createHash } from "node:crypto";
import fs from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";
import test from "node:test";

import { CLASS_B_JUDGE_SCHEMA, classBJudgeFiles } from "./bin/rightkit-gate.mjs";

// The class B key no longer hashes the judge files' bytes (GATE-CONTRACT NN23: a gate upgrade that changes no key-relevant
// code keeps every hit). This test is the reminder that replaces it: when a judge file changes, it fails until the digest
// below is updated. Updating it is the moment to decide: did the edit change what a stored class B pass means on that route?
//   yes -> raise that route's number in CLASS_B_JUDGE_SCHEMA (every app starts that route cold, once), then update the digest;
//   no  -> update the digest only (every app keeps its hits).
// Line endings are normalised so a CRLF checkout gives the same digest.
const RECORDED = {
  seam: { schema: "seam/1", digest: "add84d197bdc2f3e77baa2a6590e0cf017f6ac05a1a0a1be8fd35ac8f8ab5ade" },
  direct: { schema: "direct/1", digest: "78848d44a0fd3b4173a4f9b7648cd4e8d875e379b5027952e3843a4ed43b9a56" },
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
