// The sync origin rule. Offline.
import { test } from "node:test";
import assert from "node:assert/strict";
import { normalizeSyncOrigin, requireSyncOrigin } from "./origins.js";

test("the sync origin must be a bare https origin, lower-cased", () => {
  assert.equal(normalizeSyncOrigin("  HTTPS://Sync.Example.Test:8443 "), "https://sync.example.test:8443");
  assert.equal(normalizeSyncOrigin("http://sync.example.test"), undefined);
  assert.equal(normalizeSyncOrigin("https://sync.example.test/path"), undefined);
  assert.equal(normalizeSyncOrigin(""), undefined);
  assert.equal(normalizeSyncOrigin(undefined), undefined);
});

test("a build takes no sync origin or a bare https one, and throws the app's sentence on any other", () => {
  assert.equal(requireSyncOrigin(undefined, "bad"), "");
  assert.equal(requireSyncOrigin("  ", "bad"), "");
  assert.equal(requireSyncOrigin("https://Sync.Example.Test", "bad"), "https://sync.example.test");
  assert.throws(() => requireSyncOrigin("http://sync.example.test", "bad"), /^Error: bad$/);
});
