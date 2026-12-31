// @vitest-environment jsdom
import { afterEach, describe, expect, it, vi } from "vitest";
import { blockedFor, trackLastPress, watchBlocked } from "../src/app/interactionTiming.js";

afterEach(() => {
  vi.useRealTimers();
  vi.unstubAllGlobals();
});

/** jsdom stamps events with the date; browsers use performance.now's clock. */
function press(type: string): number {
  const event = new Event(type);
  const at = performance.now();
  Object.defineProperty(event, "timeStamp", { value: at });
  window.dispatchEvent(event);
  return at;
}

describe("trackLastPress", () => {
  it("gives the last press once, and not one from long before", () => {
    const tracked = trackLastPress();
    const at = press("pointerdown");
    expect(tracked.take()).toBe(at);
    expect(tracked.take()).toBeNull();

    press("keydown");
    expect(tracked.take(performance.now() + 11_000)).toBeNull();

    tracked.stop();
    press("keydown");
    expect(tracked.take()).toBeNull();
  });
});

describe("watchBlocked", () => {
  it("counts only the late part, from half a second up, and not a sleeping computer", () => {
    expect(blockedFor(1_400, 1_000)).toBeNull();
    expect(blockedFor(3_000, 1_000)).toBe(2_000);
    expect(blockedFor(3_600_000, 1_000)).toBeNull();
  });

  it("reports a late timer where the browser does not list long tasks", () => {
    vi.stubGlobal("PerformanceObserver", undefined);
    vi.useFakeTimers({ toFake: ["setInterval", "clearInterval", "performance"] });
    const seen: number[] = [];
    const stop = watchBlocked((ms) => seen.push(ms));
    vi.advanceTimersByTime(1_000);
    const clock = vi.spyOn(performance, "now").mockReturnValue(performance.now() + 4_000);
    vi.advanceTimersByTime(1_000);
    expect(seen).toEqual([3_000]);
    clock.mockRestore();
    stop();
  });
});
