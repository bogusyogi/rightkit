import { test, after, beforeEach } from "node:test";
import assert from "node:assert/strict";
import {
  entitlementSignature,
  isLicensed,
  isPro,
  licenseClient,
  licenseErrorMessage,
  viewMessage,
} from "../dist/state/license.js";
import { releasePlatform } from "../dist/state/platform.js";

let calls;
let answer;
beforeEach(() => {
  calls = [];
  globalThis.window = {
    __TAURI_INTERNALS__: {
      transformCallback: (callback) => callback,
      invoke: async (command, args) => {
        calls.push([command, args]);
        return answer(command, args);
      },
    },
  };
});
after(() => {
  delete globalThis.window;
});

const view = (overrides = {}) => ({
  mode: "configured",
  status: "active",
  lifecycle: "active",
  tier: "pro",
  features: ["routing", "schedules"],
  kind: "term",
  stage: "final",
  validUntil: 1_900_000_000_000,
  confirmationDueAt: null,
  staleSince: null,
  licenseIdSuffix: "abcd",
  busy: false,
  unresolved: false,
  revisionState: "active",
  message: "none",
  ...overrides,
});

test("the licence is read through the shell's status command", async () => {
  answer = () => view();
  const current = await licenseClient.status();
  assert.deepEqual(calls.map((c) => c[0]), ["rightkit_license_status"]);
  assert.equal(isLicensed(current), true);
  assert.equal(isPro(current), true);
});

test("a typed key is sent once, as the activate argument", async () => {
  answer = () => view();
  await licenseClient.activate("KEY-1234");
  assert.deepEqual(calls, [["rightkit_license_activate", { key: "KEY-1234" }]]);
});

test("only the fixed view fields are kept: a leaked token is dropped", async () => {
  answer = () => ({ ...view(), signedToken: "leaked-token", activationToken: "leaked-activation", deviceId: "leaked-device" });
  const projected = await licenseClient.status();
  assert.equal(JSON.stringify(projected).includes("leaked"), false);
  assert.deepEqual(Object.keys(projected).sort(), Object.keys(view()).sort());
});

test("deactivate and refresh go through the shell commands", async () => {
  answer = () => view({ status: "none", lifecycle: "unlicensed", tier: null, features: [], revisionState: "tombstone" });
  await licenseClient.deactivate();
  answer = () => ({ view: view(), outcome: "refreshed" });
  await licenseClient.refresh();
  assert.deepEqual(calls.map((c) => c[0]), ["rightkit_license_deactivate", "rightkit_license_refresh"]);
});

test("a refused call answers with the message text, never raw detail", async () => {
  answer = () => Promise.reject({ code: "rejected", reason: "deviceLimit", message: "deviceLimit", cause: "trace with a secret" });
  const error = await licenseClient.activate("KEY").catch((caught) => caught);
  assert.equal(licenseErrorMessage(error, "fallback"), "This licence is already active on the maximum number of devices.");
});

test("a raw command rejection is rendered by its code and falls back otherwise", () => {
  assert.equal(
    licenseErrorMessage({ code: "network", message: "networkUnavailable" }, "x"),
    "Could not reach the licence server. Check your connection and try again.",
  );
  assert.equal(licenseErrorMessage(new Error(" boom "), "x"), "Something went wrong.");
  assert.equal(licenseErrorMessage(42, "fallback"), "fallback");
});

test("a view's message and what it unlocks", () => {
  assert.equal(viewMessage(null), "");
  assert.equal(viewMessage(view({ message: "keyNotAccepted" })), "That licence key was not accepted.");
  assert.equal(entitlementSignature(null), "none");
  assert.equal(entitlementSignature(view({ features: ["b", "a"] })), entitlementSignature(view({ features: ["a", "b"] })));
  assert.notEqual(entitlementSignature(view()), entitlementSignature(view({ tier: "plus" })));
});

test("the release platform is only what the shell injected", () => {
  assert.equal(releasePlatform({ __RIGHTKIT_PLATFORM__: "windows" }), "windows");
  assert.equal(releasePlatform({ __RIGHTKIT_PLATFORM__: "darwin" }), "darwin");
  assert.equal(releasePlatform({ __RIGHTKIT_PLATFORM__: "linux" }), null);
  assert.equal(releasePlatform({ __RIGHTKIT_PLATFORM__: "unknown" }), null);
  assert.equal(releasePlatform({}), null);
});

test("the owner's change event delivers fixed views", async () => {
  let deliver;
  globalThis.window.__TAURI_EVENT_PLUGIN_INTERNALS__ = { unregisterListener: () => {} };
  answer = (command, args) => {
    if (command === "plugin:event|listen") {
      assert.equal(args.event, "rightkit://license-changed");
      deliver = args.handler;
      return 1;
    }
    return undefined;
  };
  const seen = [];
  const stop = await licenseClient.onChange((next) => seen.push(next));
  deliver({ payload: { view: view({ features: ["routing"] }) } });
  assert.equal(seen.length, 1);
  assert.deepEqual(seen[0].features, ["routing"]);
  stop();
});
