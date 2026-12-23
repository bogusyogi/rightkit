import { test } from "node:test";
import assert from "node:assert/strict";
import { accountDeviceState, isDeviceRemoved, formatLastSeen, formatSessionExpiry, proState } from "../dist/react.js";
import { createAppLicense, formatLinkCodeInput } from "../dist/appLicense.js";

const labels = { active: "a", renewing: "r", offlineGrace: "g", removed: "x", revoked: "v", unknown: "u" };

test("pro is unknown while checking", () => {
  assert.equal(proState({ kind: "checking", isPro: true }), null);
  assert.equal(proState({ kind: "trial", isPro: true }), true);
  assert.equal(proState({ kind: "expired", isPro: false }), false);
});

test("device states", () => {
  assert.deepEqual(accountDeviceState("offline_grace", labels), { text: "g", tone: "warn" });
  assert.deepEqual(accountDeviceState("revoked", labels), { text: "v", tone: "danger" });
  assert.deepEqual(accountDeviceState("later", labels), { text: "later", tone: "muted" });
  assert.deepEqual(accountDeviceState("", labels), { text: "u", tone: "muted" });
});

test("dates", () => {
  assert.equal(formatLastSeen(null, "never seen"), "never seen");
  assert.notEqual(formatLastSeen(Date.UTC(2026, 0, 15), "never seen"), "never seen");
  assert.equal(formatSessionExpiry(null), "");
  assert.equal(formatSessionExpiry(0), "");
  assert.match(formatSessionExpiry(Date.UTC(2026, 5, 15) / 1000), /2026/);
});

test("trial length is the host's configuration", () => {
  const options = { invoke: async () => undefined, client: {}, updatedEvent: "x", windowsLinkWording: {} };
  assert.equal(createAppLicense({ ...options, trialDays: 30 }).trialDays, 30);
  assert.equal(createAppLicense(options).trialDays, undefined);
});

test("removed devices and link code input", () => {
  assert.deepEqual(["active", "removed", "revoked"].map(isDeviceRemoved), [false, true, true]);
  assert.equal(formatLinkCodeInput("ab-1 "), "AB-1 ");
});
