import { test } from "node:test";
import assert from "node:assert/strict";
import { attachFocusTrap } from "./focus.js";

function fakeDocument() {
  const keydowns: { fn: (e: any) => void; capture: boolean }[] = [];
  return {
    activeElement: null as any,
    keydowns,
    addEventListener(type: string, fn: (e: any) => void, capture?: boolean) {
      if (type === "keydown") keydowns.push({ fn, capture: capture === true });
    },
    removeEventListener(type: string, fn: (e: any) => void) {
      const i = keydowns.findIndex((h) => h.fn === fn);
      if (type === "keydown" && i >= 0) keydowns.splice(i, 1);
    },
  };
}

function setup(items: { name: string; rects: number }[], doc = fakeDocument()) {
  const nodes: any[] = items.map((i) => ({
    name: i.name,
    focus() {
      doc.activeElement = this;
    },
    hasAttribute: () => false,
    getClientRects: () => Array.from({ length: i.rects }, () => ({})),
  }));
  const elListeners = new Map<string, (e: any) => void>();
  const el: any = {
    ownerDocument: doc,
    isConnected: true,
    querySelectorAll: () => nodes,
    contains: (n: unknown) => nodes.includes(n) || n === el,
    addEventListener: (t: string, fn: (e: any) => void) => void elListeners.set(t, fn),
    removeEventListener: (t: string) => void elListeners.delete(t),
    focus() {
      doc.activeElement = el;
    },
  };
  const attach = (over: Record<string, unknown> = {}) =>
    attachFocusTrap(el, {
      autoFocus: true, trap: true, restore: true, restoreTiming: "sync", restoreWhen: "inactive", captureOpener: "render",
      fromOutside: "both", skipHidden: true, emptyList: "prevent", focusFallback: "container",
      opener: { current: null }, isActive: () => true, ...over,
    } as any);
  const at = (): any => doc.activeElement;
  return { doc, nodes, attach, at, elListeners };
}

/** Press Tab on every document listener; true when one prevented the native move. */
function tab(doc: ReturnType<typeof fakeDocument>) {
  let prevented = false;
  for (const { fn } of [...doc.keydowns]) fn({ key: "Tab", shiftKey: false, preventDefault: () => (prevented = true) });
  return prevented;
}

test("the default scope listens on the container; document scope captures on the document and detaches", () => {
  const plain = setup([{ name: "a", rects: 1 }]);
  plain.attach();
  assert.equal(plain.elListeners.has("keydown"), true);
  assert.equal(plain.doc.keydowns.length, 0);
  const wide = setup([{ name: "a", rects: 1 }]);
  const detach = wide.attach({ scope: "document" });
  assert.equal(wide.elListeners.has("keydown"), false);
  assert.equal(wide.doc.keydowns[0].capture, true);
  detach();
  assert.equal(wide.doc.keydowns.length, 0);
});

test("with document scope, Tab wraps while focus sits on a backdrop", () => {
  const t = setup([{ name: "a", rects: 1 }, { name: "b", rects: 1 }]);
  t.attach({ scope: "document" });
  t.doc.activeElement = { backdrop: true };
  assert.equal(tab(t.doc), true);
  assert.equal(t.at().name, "a");
});

test("skipUnrendered drops controls with no layout box; without it they still count", () => {
  const t = setup([{ name: "gone", rects: 0 }, { name: "a", rects: 1 }, { name: "b", rects: 1 }, { name: "hidden", rects: 0 }]);
  t.attach({ skipUnrendered: true });
  assert.equal(t.at().name, "a");
  t.nodes[2].focus();
  t.elListeners.get("keydown")?.({ key: "Tab", shiftKey: false, preventDefault: () => undefined });
  assert.equal(t.at().name, "a");
  const plain = setup([{ name: "gone", rects: 0 }, { name: "a", rects: 1 }]);
  plain.attach();
  assert.equal(plain.at().name, "gone");
});

test("only the topmost document trap handles Tab, and the lower one resumes after it detaches", () => {
  const doc = fakeDocument();
  const lower = setup([{ name: "l1", rects: 1 }, { name: "l2", rects: 1 }], doc);
  const upper = setup([{ name: "u1", rects: 1 }, { name: "u2", rects: 1 }], doc);
  const detachLower = lower.attach({ scope: "document" });
  const detachUpper = upper.attach({ scope: "document" });
  // Focus on the upper dialog's first control: the lower trap would treat it as outside and redirect.
  upper.nodes[0].focus();
  tab(doc);
  assert.ok(doc.activeElement === upper.nodes[0]);
  detachUpper();
  lower.nodes[1].focus();
  assert.equal(tab(doc), true);
  assert.ok(doc.activeElement === lower.nodes[0]);
  detachLower();
});
