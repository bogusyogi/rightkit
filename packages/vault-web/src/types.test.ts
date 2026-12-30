// The guards that keep storage ciphertext-only. Each accepts exactly the fields of its record and refuses a plaintext
// field added to it, so a record that carries a title, a user name or a secret never passes.
import { test } from "node:test";
import assert from "node:assert/strict";
import {
  isEnvelope,
  isId,
  isPendingOp,
  isStoredCollection,
  isStoredRevision,
  isSyncCursor,
  isVaultMeta,
  VAULT_FORMAT,
} from "./types.js";

const envelope = { n: "00ff", c: "abcd" };
const meta = {
  format: VAULT_FORMAT,
  vaultId: "vault_1",
  kdf: { memoryKib: 65536, iterations: 2, lanes: 1 },
  saltHex: "0011",
  suite: 1,
  file: "AAAA",
  deviceId: "dev_1",
};
const collection = { id: "col_1", epoch: 1, key: envelope, oldKeys: [], name: envelope };
const revision = {
  revisionId: "rev_1",
  itemId: "item_1",
  collectionId: "col_1",
  epoch: 1,
  tombstone: false,
  parents: [],
  bytes: new Uint8Array([1, 2, 3]),
};
const op = { opId: "op_1", revisionId: "rev_1", attempts: 0, createdAt: 1000 };

test("valid records pass their guards", () => {
  assert.equal(isVaultMeta(meta), true);
  assert.equal(isStoredCollection(collection), true);
  assert.equal(isStoredRevision(revision), true);
  assert.equal(isPendingOp(op), true);
  assert.equal(isSyncCursor({ scope: "pull", cursor: "c1" }), true);
});

test("a plaintext field added to a header is refused", () => {
  assert.equal(isVaultMeta({ ...meta, username: "someone" }), false);
  assert.equal(isVaultMeta({ ...meta, password: "x" }), false);
});

test("a collection name must be a sealed envelope, not text", () => {
  assert.equal(isStoredCollection({ ...collection, name: "Personal" }), false);
  assert.equal(isStoredCollection({ ...collection, title: "Personal" }), false);
});

test("a revision row refuses a plaintext field or bytes that are not a byte array", () => {
  assert.equal(isStoredRevision({ ...revision, title: "Bank login" }), false);
  assert.equal(isStoredRevision({ ...revision, bytes: "AAEC" }), false);
  assert.equal(isStoredRevision({ ...revision, parents: ["not an id"] }), false);
});

test("a queue entry refuses a plaintext field", () => {
  assert.equal(isPendingOp({ ...op, title: "Bank login" }), false);
  assert.equal(isPendingOp({ ...op, revisionId: "rev 1" }), false);
});

test("an envelope is hex in exactly two fields", () => {
  assert.equal(isEnvelope(envelope), true);
  assert.equal(isEnvelope({ n: "zz", c: "00" }), false);
  assert.equal(isEnvelope({ n: "00", c: "00", p: "plain" }), false);
});

test("an id is bounded and uses only the core's characters", () => {
  assert.equal(isId("rev_1.a:b-c"), true);
  assert.equal(isId(""), false);
  assert.equal(isId("a@b"), false);
  assert.equal(isId("x".repeat(129)), false);
});
