import assert from "node:assert/strict";
import { createHash } from "node:crypto";
import test from "node:test";
import { verifyAppleProfile } from "./apple-profile-renew.mjs";

const NOW = new Date("2026-01-01T00:00:00Z");
const signer = (name) => ({ sha1: createHash("sha1").update(name).digest("hex").toUpperCase() });
const profile = (certificate, expires) => ({
  Name: "Example Direct",
  Platform: ["OSX"],
  TeamIdentifier: ["TEAMID1234"],
  ProvisionsAllDevices: true,
  ExpirationDate: expires,
  Entitlements: { "com.apple.application-identifier": "TEAMID1234.com.example.app" },
  DeveloperCertificates: [Buffer.from(certificate).toString("base64")],
});
const current = profile("old-signer", "2099-01-01T00:00:00Z");

test("a provisioning profile without the selected signer certificate is rejected", () => {
  const renewed = profile("old-signer", "2099-01-01T00:00:00Z");
  assert.throws(() => verifyAppleProfile(renewed, current, signer("new-signer"), NOW), /does not authorize selected Keychain certificate/);
});

test("a provisioning profile with the included unexpired signer certificate is accepted", () => {
  const renewed = profile("matching-signer", "2099-01-01T00:00:00Z");
  assert.doesNotThrow(() => verifyAppleProfile(renewed, current, signer("matching-signer"), NOW));
});

test("an expired provisioning profile is rejected", () => {
  const renewed = profile("matching-signer", "2020-01-01T00:00:00Z");
  assert.throws(() => verifyAppleProfile(renewed, current, signer("matching-signer"), NOW), /expired/);
});
