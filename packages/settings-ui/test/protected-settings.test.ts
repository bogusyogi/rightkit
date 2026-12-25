import { expect, it, vi } from "vitest";
import { hasErrorCode } from "../src/errors.js";
import { createProtectedSettings, type ProtectedSettingsHost } from "../src/host-settings.js";
import { recoverOwnerPin } from "../src/owner-pin-logic.js";

const words = { signCancelled: "cancelled", signUnavailable: "unavailable", signNotAccepted: "refused", platformOnly: "platform only", notSavedMessage: () => "not saved" };
const signed = async () => ({ status: "signed", sig: "{\"r\":1}" });
const issued = { kind: "settings", challenge: "c", action: "a", client: "k" };

function setup(change: Partial<ProtectedSettingsHost> = {}) {
  const host = {
    isProtected: (key: string) => key === "locked",
    label: () => "Label",
    signer: () => signed,
    challenge: vi.fn(async () => issued),
    write: vi.fn(async () => undefined),
    writeSigned: vi.fn(async () => undefined),
    send: vi.fn(async () => ({ status: "committed" })),
    ownerKeys: async () => ({ ownerCheck: { enrolled: true } }),
    ...change,
  };
  const settings = createProtectedSettings(host);
  const show = vi.fn();
  settings.onAsk(show);
  return { host, settings, show };
}

it("writes a signed setting, and plainly when no signature is needed or none can be asked for", async () => {
  const { host, settings, show } = setup();
  await settings.write(words, "locked", true);
  expect(host.writeSigned).toHaveBeenCalledWith("locked", true, { challenge: "c", sig: { r: 1 } });
  expect(show).toHaveBeenLastCalledWith(null);
  for (const challenge of [async () => ({ needed: false }), async () => Promise.reject(new Error("old host"))]) {
    const plain = setup({ challenge });
    await plain.settings.write(words, "locked", true);
    expect(plain.host.write).toHaveBeenCalledWith("locked", true, null);
  }
});

it("asks for the PIN with the reason the check gave", async () => {
  const cases: [Partial<ProtectedSettingsHost>, string][] = [
    [{ signer: () => async () => ({ reason: "cancelled" }) }, "cancelled"],
    [{ signer: () => async () => Promise.reject(new Error("gone")) }, "unavailable"],
    [{ challenge: async () => ({ kind: "other" }) }, "unavailable"],
    [{ writeSigned: async () => Promise.reject("pin_not_set: none") }, "refused"],
  ];
  for (const [change, problem] of cases) {
    const { settings, show } = setup(change);
    await settings.set(words, "locked", 1);
    expect(show).toHaveBeenLastCalledWith({ key: "locked", value: 1, problem });
  }
});

it("offers no PIN when only the platform's check is allowed", async () => {
  const { settings } = setup({ signer: () => async () => ({ reason: "cancelled" }) });
  settings.setMode("hello");
  await expect(settings.set(words, "locked", 1)).rejects.toThrow("platform only");
  settings.setMode("unknown");
  expect(settings.mode()).toBe("both");
});

it("asks for the PIN at once in PIN mode, and says why a PIN was refused", async () => {
  const { host, settings, show } = setup({ signer: () => null, write: vi.fn(async () => Promise.reject("pin_wrong: Try again")) });
  settings.setMode("pin");
  await settings.set(words, "locked", 1);
  expect(host.write).not.toHaveBeenCalled();
  expect(show).toHaveBeenLastCalledWith({ key: "locked", value: 1, problem: null });
  await settings.set(words, "locked", 1, "123");
  expect(show).toHaveBeenLastCalledWith({ key: "locked", value: 1, problem: "Try again" });
});

it("fails when an open setting was not saved", async () => {
  const { settings } = setup({ send: async () => ({ status: "pending" }) });
  await expect(settings.write(words, "open", 1)).rejects.toThrow("not saved");
});

it("replaces a lost PIN only with a signature", async () => {
  const reset = vi.fn(async () => undefined);
  const texts = { couldNotStart: "start", cancelled: "cancelled", unavailable: "unavailable" };
  await recoverOwnerPin({ challenge: async () => issued, sign: signed, reset }, "1", texts);
  expect(reset).toHaveBeenCalledWith("1", { challenge: "c", sig: { r: 1 } });
  await expect(recoverOwnerPin({ challenge: async () => ({}), sign: signed, reset }, "1", texts)).rejects.toThrow("start");
  await expect(recoverOwnerPin({ challenge: async () => issued, sign: async () => ({ reason: "cancelled" }), reset }, "1", texts)).rejects.toThrow("cancelled");
  expect(hasErrorCode(new Error("pin_lost: x"), "pin_lost")).toBe(true);
  expect(hasErrorCode("pin_lost_x: y", "pin_lost")).toBe(false);
});

it("offers an approval card the PIN field and the platform's check by the stored mode", async () => {
  const { settings } = setup();
  expect(settings.needsOwner.pinOnly()).toBe(false);
  settings.setMode("pin");
  expect(settings.needsOwner.pinOnly()).toBe(true);
  expect(await settings.needsOwner.pinOffered()).toBe(true);
  settings.setMode("hello");
  expect(settings.needsOwner.pinOnly()).toBe(false);
  expect(await settings.needsOwner.pinOffered()).toBe(false);
});
