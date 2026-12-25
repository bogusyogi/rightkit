import assert from "node:assert/strict";
import { mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import path from "node:path";
import test from "node:test";
import { main, validate } from "./schema-check.mjs";

const schema = {
  type: "object",
  required: ["kind", "rows"],
  additionalProperties: false,
  properties: {
    kind: { enum: ["a", "b"] },
    reason: { type: "string", minLength: 2 },
    rows: { type: "array", minItems: 1, items: { $ref: "#/definitions/row" } },
  },
  allOf: [{ if: { properties: { kind: { const: "b" } } }, then: { required: ["reason"] }, else: { not: { required: ["reason"] } } }],
  definitions: { row: { type: "object", properties: { id: { type: "integer" }, rev: { type: "string", pattern: "^[0-9a-f]+$" } } } },
};

test("a conforming instance has no problems", () => {
  assert.deepEqual(validate({ kind: "b", reason: "why", rows: [{ id: 1, rev: "ab" }] }, schema), []);
});

test("each supported keyword reports its path", () => {
  const problems = validate({ kind: "a", reason: "x", extra: 1, rows: [{ id: 1.5, rev: "no!" }] }, schema).join("\n");
  for (const expected of [/unknown property "extra"/, /\$\.reason: shorter than minLength 2/, /\$\.rows\[0\]\.id: expected type/, /\$\.rows\[0\]\.rev: .*does not match/, /forbidden 'not'/]) {
    assert.match(problems, expected);
  }
  assert.match(validate({ kind: "b", rows: [] }, schema).join("\n"), /fewer than 1 items[\s\S]*missing required property "reason"/);
  assert.throws(() => validate({}, { $ref: "other.json#/x" }), /unsupported \$ref/);
});

test("the command exits 0, 1 or 2", (t) => {
  const dir = mkdtempSync(path.join(tmpdir(), "rk-schema-check-"));
  t.after(() => rmSync(dir, { recursive: true, force: true }));
  const file = (name, value) => {
    writeFileSync(path.join(dir, name), JSON.stringify(value));
    return path.join(dir, name);
  };
  const quiet = { log: () => {}, error: () => {} };
  const s = file("s.json", { type: "object" });
  assert.equal(main([s, file("ok.json", {})], quiet), 0);
  assert.equal(main([s, file("bad.json", [])], quiet), 1);
  assert.equal(main([s], quiet), 2);
});
