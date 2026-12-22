import { test } from "node:test";
import assert from "node:assert/strict";
import {
  BoundaryError,
  decodeDelta,
  decodePersisted,
  encodeForCore,
  fromBase64,
  MAX_BASE64_CHARS,
  parseFromCore,
  toBase64,
} from "./envelope-json.js";

test("base64 round-trips every byte value and the empty array", () => {
  const all = Uint8Array.from({ length: 256 }, (_, i) => i);
  assert.deepEqual(fromBase64(toBase64(all)), all);
  assert.equal(toBase64(new Uint8Array()), "");
  assert.deepEqual(fromBase64(""), new Uint8Array());
});

test("base64 decoding refuses text that is not strict base64", () => {
  assert.throws(() => fromBase64("abc!"), BoundaryError);
  assert.throws(() => fromBase64("AAA"), BoundaryError);
  assert.throws(() => fromBase64("AB=C"), BoundaryError);
  assert.throws(() => fromBase64("A".repeat(MAX_BASE64_CHARS + 4)), BoundaryError);
});

test("encodeForCore writes every Uint8Array as base64 and leaves other values alone", () => {
  const text = encodeForCore({ id: "item_1", nested: { bytes: new Uint8Array([0, 1, 2]) }, count: 3 });
  assert.deepEqual(JSON.parse(text), { id: "item_1", nested: { bytes: "AAEC" }, count: 3 });
});

test("decodeDelta decodes revision bytes and nothing else", () => {
  const raw = {
    putCollections: [{ id: "col_1", note: { bytes: "AAEC" } }],
    putRevisions: [{ revisionId: "rev_1", bytes: "AAEC", epoch: 1 }],
    deleteRevisionIds: [],
    enqueue: [],
    dequeue: [],
  };
  const delta = decodeDelta(raw);
  assert.deepEqual([...(delta.putRevisions[0]?.bytes ?? [])], [0, 1, 2]);
  // A key called `bytes` outside a revision row is not an envelope field: it stays the text the core wrote.
  assert.deepEqual(delta.putCollections, raw.putCollections);
});

test("decodeDelta refuses a delta without a revision list, or a row without a byte field", () => {
  assert.throws(() => decodeDelta({ deleteRevisionIds: [] }), BoundaryError);
  assert.throws(() => decodeDelta({ putRevisions: [{ revisionId: "rev_1" }] }), BoundaryError);
  assert.throws(() => decodeDelta({ putRevisions: [{ revisionId: "rev_1", bytes: 7 }] }), BoundaryError);
  assert.throws(() => decodeDelta("not a delta"), BoundaryError);
});

test("decodeDelta refuses malformed base64 in a revision row", () => {
  assert.throws(() => decodeDelta({ putRevisions: [{ revisionId: "rev_1", bytes: "%%%%" }] }), BoundaryError);
});

test("decodePersisted decodes the revision rows of a created vault", () => {
  const made = decodePersisted({ meta: {}, collections: [], revisions: [{ revisionId: "rev_1", bytes: "/w==" }] });
  assert.deepEqual([...(made.revisions[0]?.bytes ?? [])], [255]);
});

test("parseFromCore refuses text that is not JSON", () => {
  assert.throws(() => parseFromCore("{not json"), BoundaryError);
  assert.deepEqual(parseFromCore('{"ok":true}'), { ok: true });
});
