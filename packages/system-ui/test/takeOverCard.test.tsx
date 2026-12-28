import { describe, expect, test } from "vitest";
import { takeOverCardState, type TakeOverView } from "../src/views/TakeOverCard.tsx";

const view = (over: Partial<TakeOverView>): TakeOverView => ({
  target: { device: "device-a", session: "s1" },
  offer: "open_desktop",
  phase: "offered",
  expires: 700,
  ...over,
});

describe("take-over card", () => {
  test("says Take Over only for a confirmed pause, and nothing once expired or gone", () => {
    expect(takeOverCardState(view({ offer: "take_over" }), 100).action).toBe("take_over");
    expect(takeOverCardState(view({}), 100).action).toBe("open_desktop");
    expect(takeOverCardState(view({ offer: "take_over" }), 700)).toEqual({ action: null, status: "expired" });
    expect(takeOverCardState(view({ offer: "device_gone" }), 100)).toEqual({ action: null, status: "device_gone" });
  });

  test("a held hand-off keeps Resume past expiry, and a used card offers nothing", () => {
    expect(takeOverCardState(view({ phase: "paused", offer: "device_gone" }), 900)).toEqual({ action: "resume", status: "device_gone" });
    expect(takeOverCardState(view({ phase: "reread" }), 100)).toEqual({ action: null, status: "reread" });
  });
});
