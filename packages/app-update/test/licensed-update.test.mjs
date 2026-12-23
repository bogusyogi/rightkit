import { test } from "node:test";
import assert from "node:assert/strict";
import { createLicensedUpdater, createTextRequestFetch } from "../dist/index.js";

function updater({ licensed = true } = {}) {
  const seen = { refreshed: 0, installed: 0, relaunched: 0 };
  const flow = createLicensedUpdater({
    check: async () => ({
      version: "0.2.0",
      rawJson: { tier: "update" },
      downloadAndInstall: async () => { seen.installed += 1; },
    }),
    loadLicense: async () => ({ licensed }),
    isLicensed: (license) => license.licensed,
    refreshLicense: async () => { seen.refreshed += 1; },
    relaunch: async () => { seen.relaunched += 1; },
    notCheckedMessage: "check first",
  });
  return { flow, seen };
}

test("install without a check is refused with the host's text", async () => {
  const { flow, seen } = updater();
  assert.deepEqual(await flow.install(), { kind: "error", message: "check first" });
  assert.equal(seen.installed, 0);
});

test("a licensed feature update refreshes the licence, installs and relaunches", async () => {
  const { flow, seen } = updater();
  const status = await flow.check();
  assert.equal(status.kind, "available");
  assert.equal(seen.refreshed, 0);
  assert.equal((await flow.install()).kind, "ready");
  assert.deepEqual(seen, { refreshed: 1, installed: 1, relaunched: 1 });
});

test("an unlicensed feature update is not kept for install", async () => {
  const { flow, seen } = updater({ licensed: false });
  const status = await flow.check();
  assert.equal(status.eligible, false);
  assert.equal((await flow.install()).kind, "error");
  assert.deepEqual(seen, { refreshed: 0, installed: 0, relaunched: 0 });
});

test("the text request fetch passes method, url and string body and answers a Response", async () => {
  const calls = [];
  const fetcher = createTextRequestFetch({
    command: "example_request",
    invoke: async (command, args) => {
      calls.push([command, args]);
      return { status: 201, body: '{"ok":true}' };
    },
  });
  const response = await fetcher(new URL("https://example.test/v1/x"), { method: "post", body: "{}" });
  assert.equal(response.status, 201);
  assert.deepEqual(await response.json(), { ok: true });
  assert.deepEqual(calls, [["example_request", { request: { method: "POST", url: "https://example.test/v1/x", body: "{}" } }]]);
});
