// SSOT 1.4 item 30 (2026-12-02): the contract's link check, deleted with the whole suite in c77dfdd23 (0.6.25), restored for the text
// as it is now. The gate contract's requirements carry stable ids; every id tagged in the text has exactly one index row and every
// row is tagged in the text; each family's numbers leave no hole; statuses are the ones the contract defines; the dangling references
// the 2026-10-30 audit removed (GB-30) cannot come back.
import assert from "node:assert/strict";
import fs from "node:fs";
import test from "node:test";

const doc = fs.readFileSync(new URL("../../docs/GATE-CONTRACT.md", import.meta.url), "utf8").replace(/\r\n/g, "\n");
const RESOLUTIONS_AT = doc.indexOf("## 11. Contract resolutions");
const body = doc.slice(0, RESOLUTIONS_AT);
const section11 = doc.slice(RESOLUTIONS_AT);
const INDEX_AT = section11.indexOf("### Requirement index");
const indexRows = section11.slice(INDEX_AT).split("\n").filter((l) => /^\| GC-/.test(l)).map((l) => l.split("|").slice(1, -1).map((c) => c.trim()));
const ID = /\[(GC-[ATIQL]\d+[a-z]?)\]/g;

test("[item 30] every requirement tag in the text has exactly one index row and every row is tagged in the text", () => {
  assert.ok(RESOLUTIONS_AT > 0 && INDEX_AT > 0, "the contract has its resolutions and its requirement index");
  const rows = indexRows.map((r) => r[0]);
  assert.equal(new Set(rows).size, rows.length, `duplicate index row: ${rows.filter((id, i) => rows.indexOf(id) !== i)}`);
  const tags = new Set([...body.matchAll(ID)].map((m) => m[1]));
  for (const id of tags) assert.ok(rows.includes(id), `${id} is tagged in the text but has no index row`);
  for (const id of rows) assert.ok(tags.has(id), `${id} has an index row but is not tagged in the text`);
});

test("[item 30] each family's ids leave no hole, and every row has a subject and one defined status", () => {
  for (const family of ["A", "T", "I", "Q", "L"]) {
    const numbers = indexRows.map((r) => r[0]).filter((id) => new RegExp(`^GC-${family}\\d+$`).test(id)).map((id) => Number(id.slice(4))).sort((a, b) => a - b);
    assert.deepEqual(numbers, numbers.map((_, i) => i + 1), `GC-${family} ids run from 1 with no hole`);
  }
  for (const [id, subject, status] of indexRows) {
    assert.ok(subject && subject.length > 3, `${id} has a subject`);
    assert.match(status ?? "", /^(operative|superseded|history|proposed|open)$/, `${id} has one defined status`);
  }
});

test("[item 30] the dangling references the 2026-10-30 audit removed do not come back, and the no-waiting rule is in the contract", () => {
  for (const dangling of ["GR16", "GR32", "E48"]) assert.equal(new RegExp(`\\b${dangling}\\b`).test(body), false, `${dangling} is a dangling reference`);
  assert.equal(/broker contract's D4\b/.test(body), false, "D4 does not exist (the broker's decisions are D1 to D3)");
  assert.match(body, /\[GC-A33\][^\n]*No waiting/, "GC-A33, the no-waiting rule, is defined");
  assert.ok(indexRows.some(([id, , status]) => id === "GC-A33" && status === "operative"), "GC-A33 is an operative index row");
});
