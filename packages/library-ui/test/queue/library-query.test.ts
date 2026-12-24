import assert from "node:assert/strict";
import { afterEach, test } from "node:test";
import { JSDOM } from "jsdom";

const page = new JSDOM("<!doctype html><body><main></main></body>");
Object.assign(globalThis, { window: page.window, document: page.window.document, IS_REACT_ACT_ENVIRONMENT: true });

const { act, createElement } = await import("react");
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
