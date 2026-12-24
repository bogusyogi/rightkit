// @vitest-environment jsdom
import { act, cleanup, renderHook, waitFor } from "@testing-library/react";
import { afterEach, expect, it, vi } from "vitest";
import { useAlwaysOn } from "../src/alwaysOnState.js";
import { answerChoices, checkedValue, fieldControl, isChecked } from "../src/needsYou.js";
import { phoneModes, usePhonePairing } from "../src/phonePairingPage.js";

afterEach(cleanup);

it("offers a wider scope only where it is allowed, and always a denial", () => {
  expect(answerChoices(true)).toEqual(["once", "conversation", "always", "deny"]);
  expect(answerChoices(false)).toEqual(["once", "deny"]);
});

it("picks the control for each field", () => {
  expect(fieldControl("boolean")).toEqual({ control: "checkbox" });
  expect(fieldControl("choice")).toEqual({ control: "select" });
  expect(fieldControl("text")).toEqual({ control: "textarea" });
  expect(fieldControl("date-time")).toEqual({ control: "input", type: "datetime-local", file: false });
  expect(fieldControl("file")).toEqual({ control: "input", type: "text", file: true });
  expect(isChecked(checkedValue(true))).toBe(true);
  expect(isChecked(checkedValue(false))).toBe(false);
});

it("asks before admin approvals are turned off, and keeps them on a refusal", async () => {
  const set = vi.fn(async () => ({}));
  const access = { enabled: true, defaults: { read: "allow", send: "ask" }, phones: [] } as const;
  const client = { computerName: async () => "c", phoneAccess: async () => access, phoneAsks: async () => ({}), phoneAdminSet: set } as never;
  const { result } = renderHook(() => usePhonePairing({
    pairingOpen: false, client, owner: {} as never, run: async (work) => void (await work()),
    isListenOff: () => false, turnOnListen: async () => ({}), linkBase: "x://y", unnamedComputer: "c",
  }));
  const phone = { deviceId: "p", name: "p", admin: true };
  act(() => result.current.chooseAdmin(phone, false));
  expect(result.current.revoking).toBe("p");
  expect(set).not.toHaveBeenCalled();
  act(() => result.current.keepAdmin("still on"));
  expect(result.current.revoking).toBeNull();
  expect(result.current.adminNote).toBe("still on");
  expect(set).not.toHaveBeenCalled();
  await act(async () => result.current.chooseAdmin(phone, true));
  expect(set).toHaveBeenCalledWith("p", true);
  expect(phoneModes(phone, access.defaults)).toEqual({ read: "allow", send: "ask" });
});

it("takes a server's part only with a PIN typed", async () => {
  const client = { list: async () => ({ devices: [] }), setRole: async () => ({}) };
  const { result } = renderHook(() => useAlwaysOn({ client }));
  await waitFor(() => expect(result.current.devices).not.toBeNull());
  expect(result.current.canStop).toBe(false);
  act(() => result.current.setPin("1234"));
  expect(result.current.canStop).toBe(true);
});
