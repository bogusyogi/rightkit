import { test, beforeEach, after } from "node:test";
import assert from "node:assert/strict";
import { useConnectionProfilesStore } from "../dist/state/connectionProfiles.js";

const config = { url: "http://127.0.0.1:5057", token: "test" };
const row = (overrides = {}) => ({
  id: "local",
  name: "This device",
  protocol: "openai_compatible",
  normalizedBaseUrl: "http://127.0.0.1:11434",
  authKind: "none",
  authHeaderName: null,
  publicHeaders: {},
  manualModelIds: [],
  trustPrivateNetwork: false,
  credentialConfigured: false,
  credentialRevision: 0,
  ...overrides,
});
const group = (overrides = {}) => ({
  authority: "direct",
  connectionId: "local",
  name: "This device",
  protocol: "openai_compatible",
  state: "ready",
  models: [{ id: "local-model", selectable: true }],
  ...overrides,
});

const realFetch = globalThis.fetch;
let calls;
let connections;
let catalog;
beforeEach(() => {
  useConnectionProfilesStore.getState().reset();
  calls = [];
  connections = [row()];
  catalog = () => [group()];
  globalThis.fetch = async (url, init = {}) => {
    const path = new URL(url).pathname;
    const method = init.method ?? "GET";
    const body = init.body ? JSON.parse(init.body) : undefined;
    calls.push({ method, path, body });
    let answer = {};
    if (path.endsWith("/inference/connections")) answer = { connections };
    else if (path.endsWith("/inference/catalog")) answer = { groups: await catalog() };
    else if (path.endsWith("/probe")) answer = { authority: "direct", connectionId: "local", state: "ready", models: group().models };
    else if (path.endsWith("/secret")) answer = { credentialConfigured: true, credentialRevision: 1 };
    else if (method === "POST") answer = row({ id: "spark" });
    return new Response(JSON.stringify(answer), { headers: { "content-type": "application/json" } });
  };
});
after(() => {
  globalThis.fetch = realFetch;
});

const store = () => useConnectionProfilesStore.getState();

test("local and remote provider profiles stay distinct", async () => {
  connections = [row(), row({ id: "homelab", normalizedBaseUrl: "https://homelab.example/v1" })];
  catalog = () => [group(), group({ connectionId: "homelab" }), group({ connectionId: "cloud", name: "Cloud", models: [] })];
  await store().load(config);
  assert.deepEqual(store().profiles.map((p) => p.kind), ["local", "remote", "remote"]);
});

test("selecting a profile takes its first selectable model, bound to its authority", async () => {
  await store().load(config);
  const selection = store().selectProfile("direct:local");
  assert.deepEqual(selection, {
    schemaVersion: 1,
    authority: "direct",
    connectionId: "local",
    protocol: "openai_compatible",
    modelId: "local-model",
    routePolicyId: null,
  });
  assert.deepEqual(store().activeSelection, selection);
});

test("a stale catalog response does not replace a newer load", async () => {
  let release;
  const slow = new Promise((resolve) => (release = resolve));
  let first = true;
  catalog = () => {
    if (!first) return [group({ connectionId: "new", name: "New" })];
    first = false;
    return slow;
  };
  const oldLoad = store().load(config);
  await store().load(config);
  release([group()]);
  await oldLoad;
  assert.ok(store().profiles.some((p) => p.connectionId === "new"));
});

test("a new connection secret goes only to the daemon's secret route", async () => {
  const ok = await store().save(
    config,
    { name: "Spark", normalizedBaseUrl: "https://spark.example", protocol: "openai_compatible", authKind: "bearer" },
    "secret-value",
  );
  assert.equal(ok, true);
  const carrying = calls.filter((c) => JSON.stringify(c.body ?? {}).includes("secret-value"));
  assert.equal(carrying.length, 1);
  assert.match(carrying[0].path, /\/inference\/connections\/direct\/spark\/secret$/);
  assert.equal(calls.some((c) => c.method === "PUT" && c.path.endsWith("/direct/spark")), false);
  assert.equal(JSON.stringify(store().profiles).includes("secret-value"), false);
});

test("probing replaces the catalog group and keeps the profile", async () => {
  await store().load(config);
  assert.equal(await store().probe(config, "direct:local"), true);
  assert.equal(store().profiles[0].models.length, 1);
  assert.ok(calls.some((c) => c.path.endsWith("/inference/connections/direct/local/probe")));
});

test("removing deletes a known direct profile and refuses an unknown one", async () => {
  await store().load(config);
  assert.equal(await store().remove(config, "direct:local"), true);
  assert.ok(calls.some((c) => c.method === "DELETE" && c.path.endsWith("/inference/connections/direct/local")));
  const deletes = calls.filter((c) => c.method === "DELETE").length;
  assert.equal(await store().remove(config, "missing"), false);
  assert.equal(calls.filter((c) => c.method === "DELETE").length, deletes);
});
