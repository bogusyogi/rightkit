import { test, after, beforeEach } from "node:test";
import assert from "node:assert/strict";
import {
  getProBridgeStatus,
  notifyProBridgeAfterActivation,
  redeemWindowsLinkCode,
  setProBridgeSyncEnabled,
  suppressProBridgeConsumption,
} from "../dist/state/proBridge.js";

let calls;
let answer;
beforeEach(() => {
  calls = [];
  globalThis.window = {
    __TAURI_INTERNALS__: {
      invoke: async (command, args) => {
        calls.push([command, args ?? {}]);
        return answer();
      },
    },
  };
});
after(() => {
  delete globalThis.window;
});

test("continuity status and the single sync control use the named commands", async () => {
  answer = () => ({ proResolutionStatus: "ok", supported: true });
  assert.equal((await getProBridgeStatus()).proResolutionStatus, "ok");
  await setProBridgeSyncEnabled(true);
  assert.deepEqual(calls, [["pro_bridge_status", {}], ["pro_bridge_set_sync_enabled", { enabled: true }]]);
});

test("a failed sync toggle rejects so the panel can show the reason", async () => {
  answer = () => Promise.reject("keychain unavailable");
  await assert.rejects(setProBridgeSyncEnabled(true), (error) => error === "keychain unavailable");
});

test("suppression and post-activation publish are best effort", async () => {
  answer = () => Promise.reject(new Error("command not found"));
  await suppressProBridgeConsumption(true);
  await notifyProBridgeAfterActivation();
  assert.deepEqual(calls, [["pro_bridge_suppress_consumption", { suppressed: true }], ["pro_bridge_after_activation", {}]]);
});

test("link-code redemption sends only the code and an optional label", async () => {
  const view = { status: "active", tier: "pro", features: ["routing"] };
  answer = () => view;
  assert.equal(await redeemWindowsLinkCode("AB12-CD34"), view);
  await redeemWindowsLinkCode("AB12-CD34", "Office PC");
  assert.deepEqual(calls, [
    ["rightkit_license_link_redeem", { code: "AB12-CD34", deviceLabel: null }],
    ["rightkit_license_link_redeem", { code: "AB12-CD34", deviceLabel: "Office PC" }],
  ]);
});

test("the owner's refusal of a link code reaches the caller unchanged", async () => {
  const refused = { code: "rejected", reason: "keyNotAccepted", message: "keyNotAccepted" };
  answer = () => Promise.reject(refused);
  await assert.rejects(redeemWindowsLinkCode("nope"), (error) => error === refused);
});
