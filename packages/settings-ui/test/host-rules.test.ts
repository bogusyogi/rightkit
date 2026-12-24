import { expect, it } from "vitest";
import { offersKeyReplace } from "../src/device-key-sync.js";
import { publishedSwitch, publishedText } from "../src/host-settings.js";
import { chatSwitchOffered, trustRowFacts, type TrustDevice, type TrustFactLabels } from "../src/nearby-share-logic.js";

it("offers to replace a key only where this computer lacks it", () => {
  expect(offersKeyReplace(true, { keyEnrolled: false })).toBe(true);
  expect(offersKeyReplace(true, { keyEnrolled: true })).toBe(false);
  expect(offersKeyReplace(true, null)).toBe(false);
  expect(offersKeyReplace(false, { keyEnrolled: false })).toBe(false);
});

it("reads a published switch or text", () => {
  expect(publishedSwitch(undefined, "a")).toEqual({ published: false, on: false });
  expect(publishedSwitch({ a: "true" }, "a")).toEqual({ published: true, on: false });
  expect(publishedSwitch({ a: true }, "a")).toEqual({ published: true, on: true });
  expect(publishedText({ a: "x" }, "a")).toBe("x");
  expect(publishedText({ a: 1 }, "a")).toBeNull();
});

it("leaves the socket fallback out on Windows", () => {
  expect(chatSwitchOffered("chatSocketFallback", "windows")).toBe(false);
  expect(chatSwitchOffered("chatSocketFallback", "mac")).toBe(true);
  expect(chatSwitchOffered("enabled", "windows")).toBe(true);
});

it("notes an allowed unproven device and forgets only an absent one", () => {
  const words = { unnamedDevice: "d", proofNone: "n", notVerifiedNote: "v", nearbyNow: "now" } as unknown as TrustFactLabels;
  const device = { state: "allow", present: true, verified: false, proof: null, refused: 0 } as TrustDevice;
  expect(trustRowFacts(device, words)).toMatchObject({ unverified: true, canForget: false });
  expect(trustRowFacts({ ...device, verified: true }, words).unverified).toBe(false);
});
