import { afterEach, test } from "node:test";
import assert from "node:assert/strict";
import { installHoverGuard } from "../dist/hover.js";

// Stand-ins with captured listeners: only the guard's own on/off rules are checked.
function fixture() {
  const attrs = new Map();
  const root = { setAttribute: (n, v) => void attrs.set(n, v), removeAttribute: (n) => void attrs.delete(n) };
  const listening = () => {
    const listeners = new Map();
    return {
      listeners,
      addEventListener: (t, l) => void listeners.set(t, l),
      removeEventListener: (t, l) => void (listeners.get(t) === l && listeners.delete(t)),
    };
  };
  const win = listening();
  const doc = { ...listening(), documentElement: root, visibilityState: "visible" };
  globalThis.window = win;
  globalThis.document = doc;
  return {
    attrs,
    doc,
    win,
    install: () => installHoverGuard(root),
    winEvent: (t, e = {}) => win.listeners.get(t)?.(e),
    docEvent: (t, e = {}) => doc.listeners.get(t)?.(e),
  };
}

afterEach(() => {
  delete globalThis.window;
  delete globalThis.document;
});

test("hover is suppressed until trusted movement; synthetic movement is ignored", () => {
  const f = fixture();
  f.install();
  assert.equal(f.attrs.get("data-rk-pointer"), "off");
  f.winEvent("pointermove", { isTrusted: false });
  assert.equal(f.attrs.get("data-rk-pointer"), "off");
  f.winEvent("pointermove", { isTrusted: true });
  assert.equal(f.attrs.get("data-rk-pointer"), "on");
});

test("blur, leaving the window and hiding rearm suppression", () => {
  const f = fixture();
  f.install();
  f.winEvent("pointermove", { isTrusted: true });
  f.winEvent("blur");
  assert.equal(f.attrs.get("data-rk-pointer"), "off");
  f.winEvent("pointermove", { isTrusted: true });
  f.docEvent("pointerout", { relatedTarget: {} });
  assert.equal(f.attrs.get("data-rk-pointer"), "on");
  f.docEvent("pointerout", { relatedTarget: null });
  assert.equal(f.attrs.get("data-rk-pointer"), "off");
  f.winEvent("pointermove", { isTrusted: true });
  f.doc.visibilityState = "hidden";
  f.docEvent("visibilitychange");
  assert.equal(f.attrs.get("data-rk-pointer"), "off");
});

test("detach removes the attribute and every listener", () => {
  const f = fixture();
  f.install()();
  assert.equal(f.attrs.has("data-rk-pointer"), false);
  assert.equal(f.win.listeners.size, 0);
  assert.equal(f.doc.listeners.size, 0);
});
