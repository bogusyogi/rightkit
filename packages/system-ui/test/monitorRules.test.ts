import { expect, it } from "vitest";
import { canApprovePairing, deviceActions, linkUsable } from "../src/devicesPage.js";
import { currentCpu, currentNetwork, fanReadings, processActions, swapReading, temperaturesByName } from "../src/monitorModel.js";

const device = { id: "a", name: "a", platform: "windows", fingerprint: null, revoked: false, linkUp: null, revision: 1, grants: ["reversible"], expiresAtMs: null, admit: true };

it("offers no action on a revoked device and no approval before the code is typed", () => {
  expect(deviceActions(device)).toEqual({ admitted: true, mayAdmit: true, access: "allow" });
  expect(deviceActions({ ...device, platform: "ios", grants: [] })).toEqual({ admitted: true, mayAdmit: false, access: "deny" });
  expect(deviceActions({ ...device, revoked: true })).toBeNull();
  expect(linkUsable(device)).toBe(true);
  expect(linkUsable({ linkUp: false })).toBe(false);
  expect(canApprovePairing({ stage: "code" })).toBe(false);
  expect(canApprovePairing({ stage: "confirm" })).toBe(true);
});

it("lists fans by their best reading and temperatures by name", () => {
  const system = { fans: [{ name: "a", rpm: 900, percent: 10 }, { name: "b", percent: 40 }, { name: "c" }], temperatures: [{ name: "gpu", celsius: 1 }, { name: "cpu", celsius: 2 }] };
  expect(fanReadings(system)).toEqual([{ name: "a", unit: "rpm", value: 900 }, { name: "b", unit: "percent", value: 40 }]);
  expect(temperaturesByName(system).map((r) => r.name)).toEqual(["cpu", "gpu"]);
  expect(fanReadings(null)).toEqual([]);
});

it("tells missing swap from unreported swap", () => {
  const status = (total: number | null) => ({ swap_total_bytes: { value: total }, swap_used_bytes: { value: 1 } }) as never;
  expect(swapReading(status(null))).toEqual({ kind: "unknown" });
  expect(swapReading(status(0))).toEqual({ kind: "none" });
  expect(swapReading(status(8))).toEqual({ kind: "used", used: 1, total: 8 });
});

it("prefers the latest sample and names the interface only for the host's reading", () => {
  const reported = { down: 1, up: 2, kind: "wifi" };
  expect(currentNetwork({ netDown: 5, netUp: 6 }, reported)).toEqual({ down: 5, up: { rate: 6, kind: null } });
  expect(currentNetwork(null, reported)).toEqual({ down: 1, up: { rate: 2, kind: "wifi" } });
  expect(currentNetwork(undefined, null)).toEqual({ down: null, up: null });
  expect(currentCpu(null, { cpu: 3 })).toBe(3);
  expect(currentCpu(null, undefined)).toBeNull();
  expect(processActions({ executable: null, can_act: true } as never, false)).toEqual({ canReveal: false, canEnd: true });
  expect(processActions({ executable: "x", can_act: true } as never, true)).toEqual({ canReveal: true, canEnd: false });
});
