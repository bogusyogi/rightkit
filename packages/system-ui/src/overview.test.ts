import { test } from "node:test";
import assert from "node:assert/strict";
import { fullestDrive, latestNetworkRate, measuredDrives, splitUnit, swapIsBusy, usageRows, worstByLevel } from "./overview.js";

const drive = (name: string, total: number | null, available: number | null, extra: object = {}) =>
  ({ name, total_bytes: total, available_bytes: available, disk_image: false, kind: "local", ...extra }) as never;

test("disk images, network volumes and unknown sizes are not measured", () => {
  const all = [
    drive("a", 100, 50),
    drive("b", 100, 10),
    drive("image", 100, 0, { disk_image: true }),
    drive("share", 100, 0, { kind: "network" }),
    drive("unknown", null, 0),
  ];
  assert.equal(measuredDrives(all).length, 2);
  assert.equal((fullestDrive(measuredDrives(all)) as unknown as { name: string }).name, "b");
  assert.equal(fullestDrive([]), null);
});

test("the first item at the highest level wins", () => {
  const items = [
    { id: 1, level: "ok" as const },
    { id: 2, level: "warn" as const },
    { id: 3, level: "bad" as const },
    { id: 4, level: "bad" as const },
  ];
  assert.equal(worstByLevel(items)?.id, 3);
  assert.equal(worstByLevel(items.slice(0, 1)), null);
});

test("usage rows prefer the five-hour and weekly windows", () => {
  const words = { fiveHour: "5h", weekly: "week" };
  const limits = [
    { label: "x", usedFraction: 0.1 },
    { label: "w", usedFraction: 0.2, seconds: 7 * 86_400 },
    { label: "f", usedFraction: 0.3, seconds: 5 * 3600 },
  ];
  assert.deepEqual(usageRows(limits, words), [
    { label: "5h", fraction: 0.3 },
    { label: "week", fraction: 0.2 },
  ]);
  assert.deepEqual(usageRows(limits.slice(0, 1), words), [{ label: "x", fraction: 0.1 }]);
});

test("network, swap and unit helpers", () => {
  assert.deepEqual(latestNetworkRate([{ netDown: 1, netUp: 2 }, { netDown: null, netUp: 3 }]), { down: 1, up: 2 });
  assert.equal(latestNetworkRate([]), null);
  assert.equal(swapIsBusy(50, 100), true);
  assert.equal(swapIsBusy(49, 100), false);
  assert.equal(swapIsBusy(null, 100), false);
  assert.deepEqual(splitUnit("1.2 GB"), ["1.2", "GB"]);
  assert.deepEqual(splitUnit("—"), ["—", ""]);
});
