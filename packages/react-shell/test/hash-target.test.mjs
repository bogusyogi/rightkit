// The effect behind `useHashTarget`, over a stand-in `window`: effects do not run in a server render.
import { test } from "node:test";
import assert from "node:assert/strict";
import { watchHashTarget } from "../dist/hash-route.js";

function fakeWindow(hash) {
  const window = new EventTarget();
  window.location = { hash };
  window.go = (next) => {
    window.location.hash = next;
    window.dispatchEvent(new Event("hashchange"));
  };
  return window;
}

test("a hash target runs on mount and on each change to its hash, until unmounted", (t) => {
  const before = globalThis.window;
  t.after(() => {
    globalThis.window = before;
  });
  const window = (globalThis.window = fakeWindow("#shortcuts"));
  let runs = 0;
  const unmount = watchHashTarget("#shortcuts", () => runs++);
  assert.equal(runs, 1);
  window.go("#about");
  assert.equal(runs, 1);
  window.go("#shortcuts");
  assert.equal(runs, 2);
  unmount();
  window.go("#about");
  window.go("#shortcuts");
  assert.equal(runs, 2);
});

test("a hash target mounted on another hash waits for its own", (t) => {
  const before = globalThis.window;
  t.after(() => {
    globalThis.window = before;
  });
  const window = (globalThis.window = fakeWindow(""));
  let runs = 0;
  const unmount = watchHashTarget("#shortcuts", () => runs++);
  assert.equal(runs, 0);
  window.go("#shortcuts");
  assert.equal(runs, 1);
  unmount();
});
