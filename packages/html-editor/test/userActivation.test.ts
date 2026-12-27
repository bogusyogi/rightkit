import { afterEach, beforeEach, expect, test, vi } from "vitest";
import { ACTIVATION_WAIT_MS, userJustActed } from "../src/documents/html/userActivation.js";

beforeEach(() => void vi.useFakeTimers());
afterEach(() => void vi.useRealTimers());

test("a click the window already knows of counts at once", async () => {
  await expect(userJustActed({ isActive: true })).resolves.toBe(true);
});

test("a click the window learns of after the frame's message still counts", async () => {
  const activation = { isActive: false };
  const acted = userJustActed(activation);
  setTimeout(() => (activation.isActive = true), 40);
  await vi.advanceTimersByTimeAsync(60);
  await expect(acted).resolves.toBe(true);
});

test("a message with no click is refused", async () => {
  const acted = userJustActed({ isActive: false });
  await vi.advanceTimersByTimeAsync(ACTIVATION_WAIT_MS + 20);
  await expect(acted).resolves.toBe(false);
});
