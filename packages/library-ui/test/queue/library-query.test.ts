import assert from "node:assert/strict";
import { afterEach, test } from "node:test";
import { JSDOM } from "jsdom";

const page = new JSDOM("<!doctype html><body><main></main></body>");
Object.assign(globalThis, { window: page.window, document: page.window.document, IS_REACT_ACT_ENVIRONMENT: true });

const { act, createElement, useState } = await import("react");
const { createRoot } = await import("react-dom/client");
const { useLibraryQuery } = await import("../../src/list/useLibraryQuery");

let close = () => {};
afterEach(() => close());

async function mount(useHook: () => void) {
  const root = createRoot(page.window.document.querySelector("main")!);
  close = () => act(() => root.unmount());
  await act(async () => root.render(createElement(function Host() {
    useHook();
    return null;
  })));
}
const wait = (ms = 0) => act(async () => void (await new Promise((done) => setTimeout(done, ms))));

/** A list of 120 rows whose source can report a change, and can hold one read back. */
async function openList() {
  const all = Array.from({ length: 120 }, (_, index) => ({ id: String(index) }));
  let changed = () => {};
  let held: Promise<void> | null = null;
  const source = {
    query: async ({ offset, limit }: { offset: number; limit: number }) => {
      const answer = { rows: all.slice(offset, offset + limit), total: all.length, hasMore: offset + limit < all.length };
      if (offset > 0 && held) {
        const gate = held;
        held = null;
        await gate;
      }
      return answer;
    },
    subscribe: async (onChange: () => void) => {
      changed = onChange;
      return () => {};
    },
  };
  const filter = {};
  const setError = () => {};
  let list!: ReturnType<typeof useLibraryQuery>;
  await mount(() => {
    list = useLibraryQuery({ source: source as never, filter: filter as never, exhaustive: false, setError });
  });
  await wait(400);
  return {
    list: () => list,
    arrive: () => void all.unshift({ id: "new" }),
    refresh: async () => {
      await act(async () => changed());
      await wait();
    },
    hold: () => {
      let release = () => {};
      held = new Promise<void>((done) => (release = done));
      return release;
    },
  };
}

test("Load more comes back after the list refreshed while it was reading", async () => {
  const { list, refresh, hold } = await openList();
  const release = hold();
  await act(async () => void list().loadMore());
  await refresh();
  await act(async () => release());
  await wait();
  assert.equal(list().loadingMore, false);
});

test("a refresh keeps the rows that were loaded", async () => {
  const { list, refresh } = await openList();
  await act(async () => void list().loadMore());
  await wait();
  assert.equal(list().rows.length, 100);
  await refresh();
  assert.equal(list().rows.length, 100);
  assert.equal(list().hasMore, true);
});

test("a row that moved to the next page is listed once", async () => {
  const { list, arrive } = await openList();
  arrive();
  await act(async () => void list().loadMore());
  await wait();
  const ids = list().rows.map((row) => row.id);
  assert.equal(new Set(ids).size, ids.length);
});

/** Two tabs of different rows; a read of a tab can be held back or made to fail. */
async function openTabs() {
  const tabs: Record<string, string[]> = { kept: ["k1", "k2"], cancelled: ["c1"], none: [] };
  let answer: () => Promise<void> = async () => {};
  let reads = 0;
  const source = {
    query: async ({ variant, search }: { variant: string; search: string }) => {
      reads += 1;
      await answer();
      const rows = tabs[variant].filter((id) => id.includes(search)).map((id) => ({ id }));
      return { rows, total: rows.length, hasMore: false };
    },
  };
  const setError = () => {};
  let list!: ReturnType<typeof useLibraryQuery>;
  let show!: (filter: { variant: string; search: string }) => void;
  await mount(() => {
    const [filter, setFilter] = useState({ variant: "kept", search: "" });
    show = setFilter;
    list = useLibraryQuery({ source: source as never, filter: filter as never, exhaustive: false, setError });
  });
  await wait(250);
  return {
    seen: () => [list.loaded, list.total, ...list.rows.map((row) => row.id)],
    show: (variant: string, search = "") => act(async () => show({ variant, search })),
    answerWith: (next: () => Promise<void>) => void (answer = next),
    reads: () => reads,
  };
}

test("a tab never shows the rows of the tab before it", async () => {
  const { seen, show, answerWith } = await openTabs();
  assert.deepEqual(seen(), [true, 2, "k1", "k2"]);
  let release = () => {};
  answerWith(() => new Promise<void>((done) => (release = done)));
  await show("cancelled");
  assert.deepEqual(seen(), [false, 0]);
  await wait(250);
  assert.deepEqual(seen(), [false, 0]);
  await act(async () => release());
  await wait();
  assert.deepEqual(seen(), [true, 1, "c1"]);
  answerWith(async () => {});
  await show("none");
  assert.deepEqual(seen(), [false, 0]);
  await wait(250);
  assert.deepEqual(seen(), [true, 0]);
});

test("a change of tab reads the new tab once", async () => {
  const { show, reads } = await openTabs();
  const before = reads();
  await show("cancelled");
  await wait(250);
  await wait(250);
  assert.equal(reads() - before, 1);
});

test("a tab that cannot be read ends its loading with no rows", async () => {
  const { seen, show, answerWith } = await openTabs();
  answerWith(async () => Promise.reject(new Error("locked")));
  await show("cancelled");
  await wait(250);
  assert.deepEqual(seen(), [true, 0]);
});

test("a search keeps its tab's rows until the found ones come", async () => {
  const { seen, show } = await openTabs();
  await show("kept", "k2");
  assert.deepEqual(seen(), [true, 2, "k1", "k2"]);
  await wait(250);
  assert.deepEqual(seen(), [true, 1, "k2"]);
});
