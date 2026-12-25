import assert from "node:assert/strict";
import { test } from "node:test";
import { JSDOM } from "jsdom";

const page = new JSDOM("<!doctype html><body><main></main></body>");
Object.assign(globalThis, { window: page.window, document: page.window.document, IS_REACT_ACT_ENVIRONMENT: true });

const { act, createElement } = await import("react");
const { createRoot } = await import("react-dom/client");
const { useRecentDashboard } = await import("../../src/home/dashboard");
const { createSharedRecent } = await import("../../src/home/recent");

test("the week's words come from the store, not from the recent rows alone", async () => {
  const recent = [{ text: "one two", atMs: Date.now() }];
  const store = createSharedRecent({ fetch: async () => recent, subscribe: async () => () => {} });
  const read = (row: (typeof recent)[number]) => row;
  const wordsSince = async () => 5_000;
  let dashboard!: ReturnType<typeof useRecentDashboard<(typeof recent)[number]>>;
  function Host() {
    dashboard = useRecentDashboard(store, { read, readyKey: "home", wordsSince });
    return null;
  }
  const root = createRoot(page.window.document.querySelector("main")!);
  await act(async () => root.render(createElement(Host)));
  assert.equal(dashboard.wordsThisWeek, 5_000);
  assert.equal(dashboard.timeSaved, "2h 5m");
  await act(async () => root.unmount());
});
