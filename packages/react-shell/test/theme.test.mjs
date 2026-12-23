import { test } from "node:test";
import assert from "node:assert/strict";
import { applyStoredThemeSync, createThemeStore, resolveTheme, themeBootScript } from "../dist/theme.js";

function memoryStorage(initial = {}) {
  const data = new Map(Object.entries(initial));
  return { data, getItem: (k) => data.get(k) ?? null, setItem: (k, v) => void data.set(k, v), removeItem: (k) => void data.delete(k) };
}

function countingRoot() {
  const attrs = new Map();
  const writes = [];
  return {
    attrs,
    writes,
    setAttribute: (n, v) => {
      writes.push(v);
      attrs.set(n, v);
    },
    removeAttribute: (n) => void attrs.delete(n),
    getAttribute: (n) => attrs.get(n) ?? null,
  };
}

function fakeMedia(matches) {
  const listeners = new Set();
  const media = {
    matches,
    listeners,
    addEventListener: (_type, l) => void listeners.add(l),
    removeEventListener: (_type, l) => void listeners.delete(l),
    set(next) {
      media.matches = next;
      for (const l of [...listeners]) l();
    },
  };
  return media;
}

const blocked = {
  getItem: () => {
    throw new Error("blocked");
  },
  setItem: () => {},
  removeItem: () => {},
};

test("system resolves against the OS preference and explicit choices pass through", () => {
  assert.equal(resolveTheme("system", true), "dark");
  assert.equal(resolveTheme("system", false), "light");
  assert.equal(resolveTheme("light", true), "light");
});

test("a stored dark theme is painted before any store exists, and the later store does not flip it", () => {
  const root = countingRoot();
  const storage = memoryStorage({ t: "dark" });
  assert.equal(applyStoredThemeSync({ storageKey: "t", storage, root, systemMedia: null }), "dark");
  assert.deepEqual(root.writes, ["dark"]);
  const store = createThemeStore({ storageKey: "t", storage, root, systemMedia: null });
  store.apply(store.read());
  assert.deepEqual(root.writes, ["dark"]);
  store.dispose();
});

test("the boot step resolves system, leaves no listener, and never throws", () => {
  const media = fakeMedia(true);
  const root = countingRoot();
  assert.equal(applyStoredThemeSync({ storageKey: "t", storage: memoryStorage({ t: "system" }), root, systemMedia: media }), "dark");
  assert.equal(media.listeners.size, 0);
  assert.equal(applyStoredThemeSync({ storageKey: "t", storage: blocked, root: countingRoot(), systemMedia: null, defaultChoice: "dark" }), "dark");
  const badRoot = {
    setAttribute: () => {
      throw new Error("boom");
    },
    removeAttribute: () => {},
  };
  assert.equal(applyStoredThemeSync({ storageKey: "t", storage: blocked, root: badRoot, systemMedia: null }), null);
});

test("system with alwaysPaintDataTheme false removes data-theme", () => {
  const root = countingRoot();
  root.attrs.set("data-theme", "dark");
  const applied = applyStoredThemeSync({ storageKey: "t", storage: memoryStorage(), root, systemMedia: fakeMedia(true), alwaysPaintDataTheme: false });
  assert.equal(applied, null);
  assert.equal(root.attrs.has("data-theme"), false);
});

function run(script, stored, dark) {
  const root = countingRoot();
  const localStorage = {
    getItem: () => {
      if (stored === "throw") throw new Error("blocked");
      return stored;
    },
  };
  new Function("localStorage", "document", "matchMedia", script)(localStorage, { documentElement: root }, () => ({ matches: dark }));
  return root.attrs.get("data-theme");
}

test("the inline boot script applies the stored choice and survives throwing storage", () => {
  const script = themeBootScript({ storageKey: "t" });
  assert.equal(run(script, "dark", false), "dark");
  assert.equal(run(script, "system", true), "dark");
  assert.equal(run(script, null, false), "light");
  assert.equal(run(script, "throw", true), "dark");
  assert.equal(run(themeBootScript({ storageKey: "t", defaultChoice: "dark" }), "throw", false), "dark");
  assert.equal(run(themeBootScript({ storageKey: "t", qaOverride: "light" }), "dark", true), "light");
});

test("a hostile storage key cannot close the inline script tag", () => {
  const script = themeBootScript({ storageKey: 'a</script>"' });
  assert.equal(script.includes("</script>"), false);
  assert.equal(run(script, "light", false), "light");
});

test("the store paints a resolved value for system unless told not to", () => {
  for (const [alwaysPaintDataTheme, expected] of [[undefined, "dark"], [false, undefined]]) {
    const root = countingRoot();
    const store = createThemeStore({ storageKey: "t", storage: memoryStorage(), root, systemMedia: fakeMedia(true), alwaysPaintDataTheme });
    store.apply(store.read());
    assert.equal(root.attrs.get("data-theme"), expected);
    store.dispose();
  }
});

test("the default choice is read when nothing is stored and saving it clears the key", () => {
  const storage = memoryStorage();
  const store = createThemeStore({ storageKey: "t", storage, root: countingRoot(), systemMedia: null, defaultChoice: "dark" });
  assert.equal(store.read(), "dark");
  store.save("light");
  assert.equal(storage.data.get("t"), "light");
  store.save("dark");
  assert.equal(storage.data.has("t"), false);
  store.dispose();
});

test("OS changes repaint only while the choice is system, and dispose detaches", () => {
  const media = fakeMedia(false);
  const root = countingRoot();
  const store = createThemeStore({ storageKey: "t", storage: memoryStorage(), root, systemMedia: media });
  const seen = [];
  store.subscribe((choice) => seen.push(choice));
  store.apply(store.read());
  assert.equal(root.attrs.get("data-theme"), "light");
  media.set(true);
  assert.equal(root.attrs.get("data-theme"), "dark");
  assert.equal(store.resolved(), "dark");
  assert.deepEqual(seen, ["system"]);
  store.save("light");
  media.set(false);
  media.set(true);
  assert.equal(root.attrs.get("data-theme"), "light");
  store.dispose();
  assert.equal(media.listeners.size, 0);
});

test("darkRemovesAttribute writes data-theme only for light", () => {
  const root = countingRoot();
  const store = createThemeStore({ storageKey: "t", storage: memoryStorage({ t: "dark" }), root, systemMedia: null, darkRemovesAttribute: true });
  store.apply(store.read());
  assert.equal(root.attrs.has("data-theme"), false);
  store.save("light");
  assert.equal(root.attrs.get("data-theme"), "light");
  store.save("dark");
  assert.equal(root.attrs.has("data-theme"), false);
  store.dispose();
});
