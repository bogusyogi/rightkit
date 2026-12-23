import { describe, it, mock } from "node:test";
import assert from "node:assert/strict";
import { attachDismiss } from "./dismiss.js";

function fakeTarget() {
  const handlers: { type: string; fn: (e: any) => void; capture: boolean }[] = [];
  return {
    handlers,
    activeElement: null as any,
    addEventListener: (type: string, fn: any, capture: any = false) => void handlers.push({ type, fn, capture: !!capture }),
    removeEventListener: (type: string, fn: any, capture: any = false) => {
      const i = handlers.findIndex((h) => h.type === type && h.fn === fn && h.capture === !!capture);
      if (i >= 0) handlers.splice(i, 1);
    },
    emit(type: string, ev: Record<string, unknown> = {}) {
      const seen = { prevented: false, stopped: false };
      const e = { preventDefault: () => (seen.prevented = true), stopPropagation: () => (seen.stopped = true), ...ev };
      for (const h of [...handlers]) if (h.type === type) h.fn(e);
      return seen;
    },
    count: () => handlers.length,
  };
}

const IN = { in: true };
const OUT = { out: true };
const BACKDROP = { backdrop: true };

function setup(over: Record<string, unknown> = {}) {
  const win = fakeTarget();
  const doc = fakeTarget();
  const reasons: string[] = [];
  const detach = attachDismiss(
    {
      onDismiss: (reason) => void reasons.push(reason),
      escape: true,
      escapeTarget: null,
      preventDefault: true,
      stopPropagation: true,
      imeGuard: true,
      outside: false,
      outsideContextMenu: false,
      isOutside: (t: unknown) => t === OUT || t === BACKDROP,
      onWindowBlur: false,
      onResize: false,
      onScroll: false,
      ...over,
    },
    { win, doc },
  );
  return { win, doc, reasons, detach };
}

describe("attachDismiss Escape", () => {
  it("dismisses on a window capture-phase Escape and consumes it by default", () => {
    const t = setup();
    assert.equal(t.win.handlers[0].capture, true);
    assert.deepEqual(t.win.emit("keydown", { key: "Escape" }), { prevented: true, stopped: true });
    assert.deepEqual(t.reasons, ["escape"]);
  });

  it("can leave the event untouched, or only stop it", () => {
    assert.deepEqual(setup({ preventDefault: false, stopPropagation: false }).win.emit("keydown", { key: "Escape" }), { prevented: false, stopped: false });
    assert.deepEqual(setup({ preventDefault: false }).win.emit("keydown", { key: "Escape" }), { prevented: false, stopped: true });
  });

  it("ignores other keys and, with the IME guard, a composing Escape", () => {
    const t = setup();
    t.win.emit("keydown", { key: "Enter" });
    t.win.emit("keydown", { key: "Escape", isComposing: true });
    t.win.emit("keydown", { key: "Escape", keyCode: 229 });
    assert.equal(t.reasons.length, 0);
    const off = setup({ imeGuard: false });
    off.win.emit("keydown", { key: "Escape", isComposing: true });
    assert.equal(off.reasons.length, 1);
  });

  it("listens on a given element in the bubble phase instead of the window; escape false listens nowhere", () => {
    const el = fakeTarget();
    const t = setup({ escapeTarget: el });
    assert.equal(t.win.count(), 0);
    assert.equal(el.handlers[0].capture, false);
    el.emit("keydown", { key: "Escape" });
    assert.deepEqual(t.reasons, ["escape"]);
    const none = setup({ escape: false });
    assert.equal(none.win.count() + none.doc.count(), 0);
  });
});

describe("attachDismiss outside press", () => {
  it("mousedown: a press outside dismisses once, a press inside does not", () => {
    const t = setup({ outside: "mousedown" });
    t.doc.emit("mousedown", { target: IN });
    assert.equal(t.reasons.length, 0);
    t.doc.emit("mousedown", { target: OUT });
    t.doc.emit("click", { target: OUT });
    assert.deepEqual(t.reasons, ["outside"]);
  });

  it("click: needs press and release outside; a drag from or to the inside does not dismiss", () => {
    const t = setup({ outside: "click" });
    const gesture = (down: unknown, up: unknown) => {
      t.doc.emit("mousedown", { target: down });
      t.doc.emit("mouseup", { target: up });
      t.doc.emit("click", { target: OUT });
    };
    gesture(OUT, OUT);
    assert.equal(t.reasons.length, 1);
    gesture(IN, OUT);
    gesture(OUT, IN);
    // A click with no recorded press (the click that opened the layer) never dismisses.
    t.doc.emit("click", { target: OUT });
    assert.equal(t.reasons.length, 1);
  });

  it("click-target: any click whose target is outside dismisses", () => {
    const t = setup({ outside: "click-target" });
    t.doc.emit("mousedown", { target: IN });
    t.doc.emit("mouseup", { target: OUT });
    t.doc.emit("click", { target: BACKDROP });
    t.doc.emit("click", { target: IN });
    assert.equal(t.reasons.length, 1);
  });

  it("an outside context menu is suppressed and dismisses; an inside one is left alone", () => {
    const t = setup({ outsideContextMenu: true });
    assert.equal(t.doc.emit("contextmenu", { target: IN }).prevented, false);
    assert.equal(t.doc.emit("contextmenu", { target: BACKDROP }).prevented, true);
    assert.equal(t.reasons.length, 1);
  });
});

describe("attachDismiss window flags and cleanup", () => {
  it("blur, resize and scroll are off by default", () => {
    const t = setup();
    t.win.emit("blur");
    t.win.emit("resize");
    t.win.emit("scroll", { target: OUT });
    assert.equal(t.reasons.length, 0);
  });

  it("each flag dismisses with its own reason; scroll inside the panel is ignored", () => {
    const t = setup({ onWindowBlur: true, onResize: true, onScroll: true, isInsideScroll: (x: unknown) => x === IN });
    t.win.emit("blur");
    t.win.emit("resize");
    t.win.emit("scroll", { target: IN });
    t.win.emit("scroll", { target: OUT });
    assert.deepEqual(t.reasons, ["blur", "resize", "scroll"]);
  });

  it("removes every listener on detach, and a second detach is harmless", () => {
    const t = setup({ outside: "click", outsideContextMenu: true, onWindowBlur: true, onResize: true, onScroll: true });
    assert.ok(t.win.count() + t.doc.count() > 4);
    t.detach();
    t.detach();
    assert.equal(t.win.count() + t.doc.count(), 0);
  });
});

describe("focus-out dismiss", () => {
  const withTimers = (run: () => void) => {
    mock.timers.enable({ apis: ["setTimeout"] });
    try {
      run();
    } finally {
      mock.timers.reset();
    }
  };
  const focus = () => setup({ escape: false, onFocusOut: true });

  it("dismisses when focus leaves the panel, not when it stays, goes to nothing or started outside", () => {
    const t = focus();
    t.doc.emit("focusout", { target: IN, relatedTarget: IN });
    t.doc.emit("focusout", { target: IN, relatedTarget: null });
    t.doc.emit("focusout", { target: OUT, relatedTarget: OUT });
    assert.equal(t.reasons.length, 0);
    t.doc.emit("focusout", { target: IN, relatedTarget: OUT });
    assert.deepEqual(t.reasons, ["focus"]);
  });

  it("a Tab dismisses once focus has settled outside, and is never prevented", () => {
    withTimers(() => {
      const t = focus();
      assert.equal(t.doc.emit("keydown", { key: "Tab", target: IN }).prevented, false);
      assert.equal(t.reasons.length, 0);
      t.doc.activeElement = OUT;
      mock.timers.tick(1);
      assert.deepEqual(t.reasons, ["focus"]);
    });
  });

  it("a Tab followed by focusout dismisses once", () => {
    withTimers(() => {
      const t = focus();
      t.doc.emit("keydown", { key: "Tab", target: IN });
      t.doc.emit("focusout", { target: IN, relatedTarget: OUT });
      t.doc.activeElement = OUT;
      mock.timers.tick(1);
      assert.equal(t.reasons.length, 1);
    });
  });

  it("detach cancels a pending Tab dismissal, and a Tab outside the panel never dismisses", () => {
    withTimers(() => {
      const t = focus();
      t.doc.emit("keydown", { key: "Tab", target: IN });
      t.detach();
      t.doc.activeElement = OUT;
      mock.timers.tick(1);
      const outside = focus();
      outside.doc.emit("keydown", { key: "Tab", target: OUT });
      outside.doc.activeElement = OUT;
      mock.timers.tick(1);
      assert.equal(t.reasons.length + outside.reasons.length, 0);
    });
  });

  it("attaches no focus listener by default", () => {
    const t = setup({ escape: false, outside: "mousedown" });
    assert.equal(t.doc.handlers.some((h) => h.type === "focusout" || h.type === "keydown"), false);
  });
});
