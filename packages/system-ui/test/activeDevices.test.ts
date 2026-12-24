import { expect, it } from "vitest";
import { activeDevices } from "../src/devicesPage.js";

it("leaves revoked devices out and is empty while the list is unread", () => {
  const devices = [{ id: "a", revoked: false }, { id: "b", revoked: true }] as Parameters<typeof activeDevices>[0];
  expect(activeDevices(devices).map((d) => d.id)).toEqual(["a"]);
  expect(activeDevices(null)).toEqual([]);
});
