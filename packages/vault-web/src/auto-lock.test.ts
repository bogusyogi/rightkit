// The loader carries events to the guard and locks on its word. The rule is tested in Rust (`lock.rs`); the guard here
// stands in for it.
import { test } from "node:test";
import assert from "node:assert/strict";
import { startAutoLock } from "./auto-lock.js";

test("events reach the guard and only its answer locks", () => {
  const seen: string[] = [];
  const locked: string[] = [];
  const window = Object.assign(new EventTarget(), { setInterval: () => 1, clearInterval: () => {} });
  const document = Object.assign(new EventTarget(), { hidden: false });
  const before = { window: globalThis.window, document: globalThis.document, channel: globalThis.BroadcastChannel };
  Object.assign(globalThis, { window, document, BroadcastChannel: undefined });
  try {
    const auto = startAutoLock({
      guard: {
        event: (event) => { seen.push(event); return event === "page_hidden" ? "page_hidden" : event === "tick" ? "idle" : undefined; },
        phase: () => "unlocked",
        isUnlocked: () => true,
        lockSeq: () => 0,
        sessionEvent: () => "locked",
      },
      channel: "test",
      idleReason: "idle",
      isUnlocked: () => true,
      lockHere: (reason) => { locked.push(reason); },
    });
    auto.keysHeld();
    window.dispatchEvent(new Event("keydown"));
    window.dispatchEvent(new Event("pagehide"));
    document.dispatchEvent(new Event("visibilitychange"));
    auto.dispose();
    assert.deepEqual(seen, ["keys_held", "activity", "page_hidden", "tick"]);
    assert.deepEqual(locked, ["", "idle"]);
  } finally {
    Object.assign(globalThis, { window: before.window, document: before.document, BroadcastChannel: before.channel });
  }
});
