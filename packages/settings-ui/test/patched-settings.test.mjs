import { test } from "node:test";
import assert from "node:assert/strict";
import { createPatchedSettings } from "../dist/value-store.js";

/** A host that answers when told to, each time with the document as it was when it took the request. */
function slowHost(stored) {
  const waiting = [];
  const ask = (answer) => new Promise((resolve, reject) => waiting.push({ ok: () => resolve(answer), refuse: () => reject(new Error("no")) }));
  const settings = createPatchedSettings({
    load: () => ask({ ...stored }),
    apply: (patch) => {
      Object.assign(stored, patch);
      return ask({ ...stored });
    },
  });
  const settle = async (at, how = "ok") => {
    waiting.splice(at, 1)[0][how]();
    await new Promise((resolve) => setImmediate(resolve));
  };
  const open = async () => {
    void settings.load();
    await settle(0);
  };
  return { settings, settle, open, shown: () => settings.store.get().values, stored };
}

test("a slow reply does not take a newer snippet off the screen, so the next snippet does not delete it", async () => {
  const host = slowHost({ polish: false, snippets: {} });
  await host.open();
  void host.settings.patch("polish", true);
  void host.settings.patch("snippets", { a: "1" });
  await host.settle(1);
  await host.settle(0);
  assert.deepEqual(host.shown(), { polish: true, snippets: { a: "1" } });
  void host.settings.patch("snippets", { ...host.shown().snippets, b: "2" });
  assert.deepEqual(host.stored.snippets, { a: "1", b: "2" });
});

test("a reply to a later request that the host answered from an older document changes no edited key", async () => {
  const replies = [];
  const settings = createPatchedSettings({ load: async () => ({ a: 0, b: 0 }), apply: () => new Promise((resolve) => replies.push(resolve)) });
  await settings.load();
  const first = settings.patch("a", 1);
  const second = settings.patch("b", 1);
  replies[0]({ a: 1, b: 0 });
  await first;
  replies[1]({ a: 0, b: 1 });
  await second;
  assert.deepEqual(settings.store.get().values, { a: 1, b: 1 });
});

test("a value the host changed itself is shown, and an older reply does not bring the old one back", async () => {
  const replies = [];
  const settings = createPatchedSettings({ load: async () => ({ a: 0, b: 0, derived: 0 }), apply: () => new Promise((resolve) => replies.push(resolve)) });
  await settings.load();
  const first = settings.patch("a", 1);
  const second = settings.patch("b", 1);
  replies[1]({ a: 1, b: 1, derived: 2 });
  await second;
  replies[0]({ a: 1, b: 0, derived: 1 });
  await first;
  assert.deepEqual(settings.store.get().values, { a: 1, b: 1, derived: 2 });
});

test("a refusal puts back only the refused key", async () => {
  const host = slowHost({ a: 1, b: 1 });
  await host.open();
  void host.settings.patch("a", 2);
  void host.settings.patch("b", 2);
  await host.settle(1);
  await host.settle(0, "refuse");
  assert.deepEqual(host.settings.store.get(), { values: { a: 1, b: 2 }, error: "no" });
});

test("two edits of one key: the refusal of the first keeps the second, and of the second shows the accepted first", async () => {
  const host = slowHost({ a: 0 });
  await host.open();
  void host.settings.patch("a", 1);
  void host.settings.patch("a", 2);
  await host.settle(0, "refuse");
  assert.equal(host.shown().a, 2);
  await host.settle(0);
  assert.equal(host.shown().a, 2);

  void host.settings.patch("a", 3);
  void host.settings.patch("a", 4);
  await host.settle(1, "refuse");
  assert.equal(host.shown().a, 2);
  await host.settle(0);
  assert.equal(host.shown().a, 3);
});

test("a load that was under way keeps an edit made meanwhile", async () => {
  const host = slowHost({ a: 0, b: 0 });
  await host.open();
  void host.settings.reload();
  void host.settings.patch("a", 1);
  await host.settle(1);
  await host.settle(0);
  assert.deepEqual(host.shown(), { a: 1, b: 0 });
});

test("a refusal before the first load leaves the settings unread", async () => {
  const settings = createPatchedSettings({ load: async () => ({ a: 1 }), apply: async () => Promise.reject(new Error("no")) });
  await settings.patch("a", 2);
  assert.deepEqual(settings.store.get(), { values: null, error: "no" });
});

test("a refusal goes back to what a load read while the edit was waiting", async () => {
  const host = slowHost({ a: 1, b: 1 });
  void host.settings.load();
  void host.settings.patch("a", 2);
  await host.settle(0);
  await host.settle(0, "refuse");
  assert.deepEqual(host.settings.store.get(), { values: { a: 1, b: 1 }, error: "no" });
});

test("a key a load could not replace is read again, and the refusal of another key stays on screen", async () => {
  const host = slowHost({ list: [], b: 0 });
  await host.open();
  void host.settings.patch("list", ["a"]);
  void host.settings.patch("b", 1);
  host.stored.list = ["a", "m"];
  void host.settings.reload();
  await host.settle(2);
  assert.deepEqual(host.shown().list, ["a"]);
  await host.settle(1, "refuse");
  await host.settle(0);
  await host.settle(0);
  await host.settle(0);
  assert.deepEqual(host.shown().list, ["a", "m"]);
  assert.equal(host.settings.store.get().error, "no");
});
