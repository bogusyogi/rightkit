import assert from "node:assert/strict";
import test from "node:test";
import { DocumentSecretStore, type HoldKey, HOLD_TTL_MS } from "./pendingSave.js";
import { Secret } from "./secret.js";

const KEY: HoldKey = { tabId: 3, documentId: "DOC-SIGNUP", origin: "https://app.example.com" };
const PASSWORD = Array.from({ length: 24 }, (_, n) => n % 10).join("");

test("hold: a generated secret is held for its document and handed over once on confirm", () => {
  const store = new DocumentSecretStore();
  assert.equal(store.hold(KEY, "generated", "ada", PASSWORD, 1000), true);
  const taken = store.take(KEY, 1001);
  assert.equal(taken?.source, "generated");
  assert.equal(taken?.username, "ada");
  assert.equal(taken?.secret.reveal(), PASSWORD);
  assert.equal(store.take(KEY, 1002), null);
  assert.equal(store.size, 0);
});

test("hold: a captured secret keeps its source", () => {
  const store = new DocumentSecretStore();
  store.hold(KEY, "captured", "ada", PASSWORD, 1000);
  assert.equal(store.take(KEY, 1001)?.source, "captured");
});

test("hold: a changed document, origin or tab reads nothing and drops the hold", () => {
  for (const other of [
    { ...KEY, documentId: "DOC-OTHER" },
    { ...KEY, origin: "https://evil.test" },
  ]) {
    const store = new DocumentSecretStore();
    store.hold(KEY, "generated", "ada", PASSWORD, 1000);
    assert.equal(store.take(other, 1001), null);
    assert.equal(store.size, 0);
  }
  const store = new DocumentSecretStore();
  store.hold(KEY, "generated", "ada", PASSWORD, 1000);
  assert.equal(store.take({ ...KEY, tabId: 4 }, 1001), null);
  assert.equal(store.size, 1);
});

test("hold: expires at the window's end and is dropped on the way", () => {
  const store = new DocumentSecretStore();
  store.hold(KEY, "generated", "ada", PASSWORD, 1000);
  assert.equal(store.take(KEY, 1000 + HOLD_TTL_MS - 1)?.username, "ada");
  store.hold(KEY, "generated", "ada", PASSWORD, 1000);
  assert.equal(store.take(KEY, 1000 + HOLD_TTL_MS), null);
  assert.equal(store.size, 0);
});

test("hold: a clock that went backwards reads nothing", () => {
  const store = new DocumentSecretStore();
  store.hold(KEY, "generated", "ada", PASSWORD, 1000);
  assert.equal(store.take(KEY, 999), null);
});

test("hold: the host's capture limits apply; an empty password is refused", () => {
  const store = new DocumentSecretStore();
  assert.equal(store.hold(KEY, "generated", "ada", "", 1000), false);
  assert.equal(store.hold(KEY, "generated", "ada", "a\0b", 1000), false);
  assert.equal(store.hold(KEY, "generated", "ada\n", PASSWORD, 1000), false);
  assert.equal(store.hold(KEY, "generated", "ada", "x".repeat(1025), 1000), false);
  assert.equal(store.size, 0);
});

test("restore: a failed save hands the secret back for the same document, inside its window", () => {
  const store = new DocumentSecretStore();
  store.hold(KEY, "generated", "ada", PASSWORD, 1000);
  const taken = store.take(KEY, 1100);
  assert.ok(taken);
  assert.equal(store.restore(KEY, taken, 1200), true);
  assert.equal(store.take(KEY, 1201)?.secret.reveal(), PASSWORD);
});

test("restore: refused after the window, for another document, or over a newer hold", () => {
  const store = new DocumentSecretStore();
  store.hold(KEY, "generated", "ada", PASSWORD, 1000);
  const taken = store.take(KEY, 1100);
  assert.ok(taken);
  assert.equal(store.restore(KEY, taken, 1000 + HOLD_TTL_MS), false);

  store.hold(KEY, "generated", "ada", PASSWORD, 2000);
  const again = store.take(KEY, 2100);
  assert.ok(again);
  assert.equal(store.restore({ ...KEY, documentId: "DOC-OTHER" }, again, 2200), false);
  store.hold(KEY, "generated", "bob", PASSWORD, 2150);
  assert.equal(store.restore(KEY, again, 2200), false);
});

test("navigation: a same-document, same-origin step keeps the hold; anything else drops it", () => {
  const store = new DocumentSecretStore();
  store.hold(KEY, "generated", "ada", PASSWORD, 1000);
  assert.equal(store.navigated(3, "DOC-SIGNUP", "https://app.example.com"), false);
  assert.equal(store.navigated(3, "DOC-NEW", "https://app.example.com"), true);
  assert.equal(store.size, 0);
  store.hold(KEY, "generated", "ada", PASSWORD, 1000);
  assert.equal(store.navigated(3, null, null), true);
});

test("expiry and clear name the tabs they touch", () => {
  const store = new DocumentSecretStore();
  store.hold(KEY, "generated", "ada", PASSWORD, 0);
  store.hold({ ...KEY, tabId: 8 }, "generated", "ada", PASSWORD, HOLD_TTL_MS);
  assert.deepEqual(store.expired(HOLD_TTL_MS), [3]);
  assert.deepEqual(store.clear(), [3, 8]);
  assert.equal(store.size, 0);
});

test("secret: never prints, serializes or lists its text as a key", () => {
  const secret = new Secret(PASSWORD);
  assert.equal(String(secret), "[secret]");
  assert.equal(`${secret}`, "[secret]");
  assert.equal(JSON.stringify({ secret }), '{"secret":"[secret]"}');
  assert.deepEqual(Object.keys(secret), []);
  assert.equal(secret.reveal(), PASSWORD);
});
