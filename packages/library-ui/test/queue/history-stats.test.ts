import assert from "node:assert/strict";
import { test } from "node:test";
import { JSDOM } from "jsdom";

const page = new JSDOM("<!doctype html><body><main></main></body>");
Object.assign(globalThis, { window: page.window, document: page.window.document, IS_REACT_ACT_ENVIRONMENT: true });

const { act, createElement } = await import("react");
const { createRoot } = await import("react-dom/client");
const { useHistoryStats } = await import("../../src/history/history-controller");

test("a term count the host already knows wins over the one read", async () => {
  const client = { query: async () => ({ items: [], has_more: false }), terms: async () => ["a", "b"], isCancelled: () => false };
  let terms: number | null = null;
  function Host({ known }: { known?: number | null }) {
    terms = useHistoryStats(client, true, 0, known).terms;
    return null;
  }
  const root = createRoot(page.window.document.querySelector("main")!);
  const shown = async (known?: number | null) => {
    await act(async () => root.render(createElement(Host, { known })));
    return terms;
  };
  assert.equal(await shown(), 2);
  assert.equal(await shown(7), 7);
  assert.equal(await shown(0), 0);
  assert.equal(await shown(null), 2);
  await act(async () => root.unmount());
});

test("the reading is the same object until a figure changes", async () => {
  const client = { query: async () => ({ items: [], total: 0, has_more: false }), terms: async () => ["a"], isCancelled: () => false };
  let stats: unknown;
  function Host({ known }: { known?: number; tick: number }) {
    stats = useHistoryStats(client, true, 0, known);
    return null;
  }
  const root = createRoot(page.window.document.querySelector("main")!);
  const shown = async (tick: number, known?: number) => {
    await act(async () => root.render(createElement(Host, { known, tick })));
    return stats;
  };
  const first = await shown(0);
  assert.equal(await shown(1), first);
  const counted = await shown(2, 7);
  assert.notEqual(counted, first);
  assert.equal(await shown(3, 7), counted);
  await act(async () => root.unmount());
});
