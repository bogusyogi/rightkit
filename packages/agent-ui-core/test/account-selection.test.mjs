import { test, after } from "node:test";
import assert from "node:assert/strict";

const values = new Map();
globalThis.localStorage = {
  getItem: (key) => values.get(key) ?? null,
  setItem: (key, value) => values.set(key, String(value)),
  removeItem: (key) => values.delete(key),
};
const realFetch = globalThis.fetch;
const { useAccountSelectionStore } = await import("../dist/state/accountSelectionStore.js");
after(() => {
  globalThis.fetch = realFetch;
  delete globalThis.localStorage;
});

const config = { url: "http://127.0.0.1:1", token: "t" };
const store = () => useAccountSelectionStore.getState();

test("a chat account is PUT to the daemon before it is cached; a refused choice is not cached", async () => {
  const urls = [];
  globalThis.fetch = async (url) => (urls.push(String(url)), new Response("{}"));
  await store().selectChatAccount(config, "s1", "subscription/claude/a");
  assert.equal(urls[0], "http://127.0.0.1:1/accounts/session/s1");
  assert.equal(store().resolveAccount("s1", null), "subscription/claude/a");
  globalThis.fetch = async () => new Response("{}", { status: 404 });
  await assert.rejects(store().selectChatAccount(config, "s2", "subscription/claude/ghost"));
  assert.equal(store().resolveAccount("s2", null), null);
});

test("the project default is persisted through the daemon", async () => {
  const calls = [];
  globalThis.fetch = async (url, init) => (calls.push([String(url), init]), new Response("{}"));
  await store().selectProjectDefault(config, "/p", "api_key/openai/team");
  assert.equal(calls[0][0], "http://127.0.0.1:1/accounts/project-default");
  assert.deepEqual(JSON.parse(calls[0][1].body), { project: "/p", accountId: "api_key/openai/team" });
  assert.equal(store().resolveAccount(null, "/p"), "api_key/openai/team");
});

test("syncing from the daemon drops a vanished selection", async () => {
  useAccountSelectionStore.setState({ chat: { s1: "subscription/claude/gone" }, project: {} });
  globalThis.fetch = async () =>
    new Response(JSON.stringify({ accountId: "subscription/claude/gone", source: "session", account: null, unavailable: true }));
  await store().syncFromDaemon(config, "s1", null);
  assert.equal(store().resolveAccount("s1", null), null);
});
