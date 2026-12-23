// Stand-in container and controls: what is checked is the trap's own wrap and restore rules, not real browser focus.
import { describe, it, mock } from "node:test";
import assert from "node:assert/strict";
import { attachFocusTrap } from "./focus.js";

function setup(names: string[], hidden: string[] = []) {
  const doc: any = { activeElement: null, addEventListener: () => undefined };
  const items: any[] = names.map((name) => ({
    name,
    focus() {
      doc.activeElement = this;
    },
    hasAttribute: (a: string) => a === "hidden" && hidden.includes(name),
  }));
  const listeners = new Map<string, (e: any) => void>();
  const el: any = {
    ownerDocument: doc,
    isConnected: true,
    querySelectorAll: () => items,
    contains: (n: unknown) => items.includes(n) || n === el,
    addEventListener: (t: string, fn: (e: any) => void) => void listeners.set(t, fn),
    removeEventListener: (t: string) => void listeners.delete(t),
    focus() {
      doc.activeElement = el;
    },
  };
  let restored = 0;
  const opener: any = { focus: () => void restored++ };
  const config = {
    autoFocus: true,
    trap: true,
    restore: true,
    restoreTiming: "microtask",
    fromOutside: "both",
    skipHidden: true,
    emptyList: "prevent",
    focusFallback: "container",
    restoreWhen: "inactive",
    captureOpener: "render",
    opener: { current: opener },
    isActive: () => true,
  };
  const attach = (over: Record<string, unknown> = {}) => attachFocusTrap(el, { ...config, ...over } as any);
  /** Press Tab; true when the trap prevented the native move. */
  const tab = (shift = false) => {
    let prevented = false;
    listeners.get("keydown")?.({ key: "Tab", shiftKey: shift, preventDefault: () => (prevented = true) });
    return prevented;
  };
  const at = (): any => doc.activeElement;
  return { doc, el, items, attach, tab, at, listeners, restored: () => restored };
}

describe("attachFocusTrap defaults", () => {
  it("focuses the first control, wraps Tab on the last and Shift+Tab on the first", () => {
    const t = setup(["a", "b", "c"]);
    t.attach();
    assert.equal(t.at().name, "a");
    t.items[2].focus();
    assert.equal(t.tab(), true);
    assert.equal(t.at().name, "a");
    assert.equal(t.tab(true), true);
    assert.equal(t.at().name, "c");
    t.items[1].focus();
    assert.equal(t.tab(), false);
  });

  it("falls back to the container, skips [hidden] controls and swallows Tab on an empty list", () => {
    const t = setup(["h"], ["h"]);
    t.attach();
    assert.ok(t.at() === t.el);
    assert.equal(t.tab(), true);
  });

  it("pulls focus back from outside in both directions", () => {
    const t = setup(["a", "b"]);
    t.attach();
    t.doc.activeElement = { outside: true };
    assert.equal(t.tab(), true);
    assert.equal(t.at().name, "a");
    t.doc.activeElement = { outside: true };
    assert.equal(t.tab(true), true);
    assert.equal(t.at().name, "b");
  });

  it("restores in a microtask, not synchronously", async () => {
    const t = setup(["a"]);
    const detach = t.attach();
    t.el.isConnected = false;
    detach();
    assert.equal(t.restored(), 0);
    await Promise.resolve();
    assert.equal(t.restored(), 1);
  });

  it("restores only on a real close: not for a connected, active container (StrictMode cleanup)", async () => {
    const connected = setup(["a"]);
    connected.attach()();
    await Promise.resolve();
    assert.equal(connected.restored(), 0);
    const inactive = setup(["a"]);
    inactive.attach({ isActive: () => false })();
    await Promise.resolve();
    assert.equal(inactive.restored(), 1);
  });
});

describe("attachFocusTrap options", () => {
  it("autoFocus false leaves focus alone; focusFallback none leaves the container unfocused", () => {
    const quiet = setup(["a"]);
    quiet.attach({ autoFocus: false });
    assert.ok(quiet.at() === null);
    const empty = setup([]);
    empty.attach({ focusFallback: "none" });
    assert.ok(empty.at() === null);
  });

  it("skipHidden false counts [hidden] controls; emptyList pass leaves Tab native", () => {
    const t = setup(["h", "b"], ["h"]);
    t.attach({ skipHidden: false });
    assert.equal(t.at().name, "h");
    const empty = setup([]);
    empty.attach({ emptyList: "pass" });
    assert.equal(empty.tab(), false);
  });

  it("fromOutside backward wraps only Shift+Tab, none wraps neither, and the ends still wrap", () => {
    const back = setup(["a", "b"]);
    back.attach({ fromOutside: "backward" });
    back.doc.activeElement = { outside: true };
    assert.equal(back.tab(), false);
    assert.equal(back.tab(true), true);
    assert.equal(back.at().name, "b");
    assert.equal(back.tab(), true);
    assert.equal(back.at().name, "a");

    const none = setup(["a", "b"]);
    none.attach({ fromOutside: "none" });
    none.doc.activeElement = { outside: true };
    assert.equal(none.tab(), false);
    assert.equal(none.tab(true), false);
    none.items[1].focus();
    assert.equal(none.tab(), true);
  });

  it("trap false listens to no key but still focuses and restores", async () => {
    const t = setup(["a"]);
    const detach = t.attach({ trap: false });
    assert.equal(t.listeners.size, 0);
    assert.equal(t.at().name, "a");
    t.el.isConnected = false;
    detach();
    await Promise.resolve();
    assert.equal(t.restored(), 1);
  });

  it("restore false never refocuses the opener; sync restores inside the cleanup", async () => {
    const off = setup(["a"]);
    off.el.isConnected = false;
    off.attach({ restore: false })();
    await Promise.resolve();
    assert.equal(off.restored(), 0);
    const sync = setup(["a"]);
    sync.el.isConnected = false;
    sync.attach({ restoreTiming: "sync" })();
    assert.equal(sync.restored(), 1);
  });

  it("restoreTiming <ms> restores after the delay", () => {
    mock.timers.enable({ apis: ["setTimeout"] });
    try {
      const t = setup(["a"]);
      t.el.isConnected = false;
      t.attach({ restoreTiming: 50 })();
      mock.timers.tick(49);
      assert.equal(t.restored(), 0);
      mock.timers.tick(1);
      assert.equal(t.restored(), 1);
    } finally {
      mock.timers.reset();
    }
  });
});

describe("attachFocusTrap restoreWhen and effect capture", () => {
  it("restoreWhen always restores on every cleanup; the default skips a StrictMode-style one", () => {
    const always = setup(["a"]);
    always.attach({ restoreTiming: "sync", restoreWhen: "always" })();
    assert.equal(always.restored(), 1);
    const inactive = setup(["a"]);
    inactive.attach({ restoreTiming: "sync" })();
    assert.equal(inactive.restored(), 0);
  });

  it("effect capture survives a cleanup followed by an immediate re-run (StrictMode)", () => {
    const t = setup(["a", "b"]);
    let restored = 0;
    const real = { focus: () => void restored++ };
    t.doc.activeElement = real;
    const ref: { current: any } = { current: null };
    const first = t.attach({ captureOpener: "effect", opener: ref, restoreTiming: "sync" });
    assert.ok(ref.current === real);
    assert.equal(t.at().name, "a");
    first();
    const second = t.attach({ captureOpener: "effect", opener: ref, restoreTiming: "sync" });
    assert.ok(ref.current === real); // not overwritten by the first control
    t.el.isConnected = false;
    second();
    assert.equal(restored, 1);
    assert.ok(ref.current === null);
  });

  it("effect capture ignores a candidate inside the container", () => {
    const t = setup(["a"]);
    t.doc.activeElement = t.items[0];
    const ref: { current: any } = { current: null };
    t.attach({ captureOpener: "effect", opener: ref, autoFocus: false });
    assert.ok(ref.current === null);
  });
});
