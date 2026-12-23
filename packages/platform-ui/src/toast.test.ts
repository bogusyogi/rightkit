import { describe, it } from "node:test";
import assert from "node:assert/strict";
import { createToastBus, type ToastEvent } from "./toast.js";

function collect(bus: ReturnType<typeof createToastBus>) {
  const events: ToastEvent[] = [];
  bus.subscribe((event) => void events.push(event));
  const types = () => events.map((e) => e.type).join(" ");
  const pushes = () => events.filter((e) => e.type === "push").length;
  return { events, types, pushes };
}

describe("createToastBus replace-by-key", () => {
  it("dismisses the live toast with the same id, then pushes the new one", () => {
    const bus = createToastBus();
    const seen = collect(bus);
    const first = bus.push("Saving", { id: "save" });
    const second = bus.push("Saved", { id: "save", kind: "success" });
    assert.equal(seen.types(), "push dismiss push");
    assert.deepEqual(seen.events[1], { type: "dismiss", id: first });
    const last = seen.events[2] as any;
    assert.deepEqual([last.toast.id, last.toast.message, last.toast.key], [second, "Saved", "save"]);
  });

  it("leaves toasts with another key or none alone", () => {
    const bus = createToastBus();
    const seen = collect(bus);
    bus.push("A", { id: "a" });
    bus.push("B", { id: "b" });
    bus.push("C");
    assert.equal(seen.types(), "push push push");
  });

  it("forgets a key once dismissed, so the next push with it dismisses nothing", () => {
    const bus = createToastBus();
    const seen = collect(bus);
    bus.dismiss(bus.push("A", { id: "a" }));
    bus.push("A again", { id: "a" });
    assert.equal(seen.types(), "push dismiss push");
  });
});

describe("createToastBus dedupe", () => {
  it("returns the live id for an identical plain toast, until it is dismissed", () => {
    const bus = createToastBus({ dedupe: true });
    const seen = collect(bus);
    const id = bus.push("Copied", "success");
    assert.equal(bus.push("Copied", "success"), id);
    assert.equal(seen.pushes(), 1);
    bus.dismiss(id);
    bus.dismiss(id);
    assert.equal(seen.types(), "push dismiss");
    assert.notEqual(bus.push("Copied", "success"), id);
  });

  it("keeps kinds, messages, actions and keys apart", () => {
    const bus = createToastBus({ dedupe: true });
    const seen = collect(bus);
    bus.push("Copied", "success");
    bus.push("Copied", "error");
    bus.push("Other", "success");
    const action = { label: "Undo", run: () => undefined };
    bus.push("Deleted", { action });
    bus.push("Deleted", { action });
    bus.push("Keyed", { id: "k" });
    bus.push("Keyed", { id: "k" });
    assert.equal(seen.pushes(), 7);
  });

  it("is off by default", () => {
    const bus = createToastBus();
    const seen = collect(bus);
    bus.push("Copied");
    bus.push("Copied");
    assert.equal(seen.pushes(), 2);
  });
});

describe("createToastBus max", () => {
  it("dismisses the oldest live toast when a push exceeds max", () => {
    const bus = createToastBus({ max: 2 });
    const seen = collect(bus);
    const a = bus.push("a");
    bus.push("b");
    bus.push("c");
    assert.equal(seen.types(), "push push dismiss push");
    assert.deepEqual(seen.events[2], { type: "dismiss", id: a });
  });

  it("counts only live toasts, and is unlimited by default", () => {
    const bus = createToastBus({ max: 2 });
    const seen = collect(bus);
    bus.dismiss(bus.push("a"));
    bus.push("b");
    bus.push("c");
    assert.equal(seen.types(), "push dismiss push push");
    const open = createToastBus();
    const all = collect(open);
    for (let i = 0; i < 10; i++) open.push(`t${i}`);
    assert.equal(all.pushes(), 10);
    assert.equal(all.events.length, 10);
  });
});
