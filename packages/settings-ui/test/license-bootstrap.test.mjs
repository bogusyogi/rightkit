import { test } from "node:test";
import assert from "node:assert/strict";
import { LicenseClientError, licenseMessage } from "@rightkit/license";
import { startLicenseBootstrap } from "../dist/hooks.js";

function recorder() {
  const seen = { clients: [], views: [], failures: [] };
  const sink = {
    client: (c) => seen.clients.push(c),
    view: (v) => seen.views.push(v),
    failure: (t) => seen.failures.push(t),
  };
  return { seen, sink };
}

function fakeClient({ first = { mode: "active" }, statusError } = {}) {
  const calls = { subscribed: 0, released: 0 };
  let emit = () => {};
  const client = {
    async status() {
      if (statusError) throw statusError;
      return first;
    },
    async onChange(callback) {
      calls.subscribed += 1;
      emit = callback;
      return () => { calls.released += 1; };
    },
  };
  return { client, calls, emit: (view) => emit(view) };
}

const settle = async () => { for (let i = 0; i < 6; i += 1) await new Promise((r) => setTimeout(r, 0)); };

test("the first view and the client are delivered, then each change, and unmount releases the subscription", async () => {
  const { client, calls, emit } = fakeClient();
  const { seen, sink } = recorder();
  const stop = startLicenseBootstrap(async () => client, sink);
  await settle();
  assert.deepEqual(seen.views, [{ mode: "active" }]);
  assert.equal(seen.clients[0], client);
  assert.equal(calls.subscribed, 1);
  emit({ mode: "disabled" });
  assert.deepEqual(seen.views[1], { mode: "disabled" });
  stop();
  assert.equal(calls.released, 1);
  assert.deepEqual(seen.failures, []);
});

test("a stop before the client resolves delivers nothing and subscribes to nothing", async () => {
  const { client, calls } = fakeClient();
  const { seen, sink } = recorder();
  let resolveClient;
  const pending = new Promise((resolve) => { resolveClient = resolve; });
  const stop = startLicenseBootstrap(() => pending, sink);
  stop();
  resolveClient(client);
  await settle();
  assert.deepEqual(seen.clients, []);
  assert.deepEqual(seen.views, []);
  assert.equal(calls.subscribed, 0);
});

test("a failed first read shows the generic text and no client", async () => {
  const { client } = fakeClient({ statusError: new Error("boom") });
  const { seen, sink } = recorder();
  startLicenseBootstrap(async () => client, sink);
  await settle();
  assert.deepEqual(seen.failures, [licenseMessage("unknown")]);
  assert.deepEqual(seen.clients, []);
});

test("a typed licence error shows its fixed text", async () => {
  const { client } = fakeClient({ statusError: new LicenseClientError("unknown", "unconfigured") });
  const { seen, sink } = recorder();
  startLicenseBootstrap(async () => client, sink);
  await settle();
  assert.deepEqual(seen.failures, [licenseMessage("unconfigured")]);
});

test("a client that cannot be created shows the generic text", async () => {
  const { seen, sink } = recorder();
  startLicenseBootstrap(async () => { throw new Error("no native client"); }, sink);
  await settle();
  assert.deepEqual(seen.failures, [licenseMessage("unknown")]);
  assert.deepEqual(seen.views, []);
});
