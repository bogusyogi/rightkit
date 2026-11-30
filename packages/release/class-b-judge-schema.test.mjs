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
  // 2026-11-30: gate-seam verdict write timing only (identical derived verdict not rewritten); a stored pass means the same on both routes, schema unchanged.
  seam: { schema: "seam/1", digest: "ffa2a9a25305960f7f9c33a47186a0d003b9c1f3bb7c6547a2a5d869592d9330" },
  direct: { schema: "direct/1", digest: "0b2c817427676273d08552bacfc8673f1f8f4be95b2b5f98871d790ff92ae880" },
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
