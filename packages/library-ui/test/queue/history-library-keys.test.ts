import assert from "node:assert/strict";
import { afterEach, test } from "node:test";
import { JSDOM } from "jsdom";
import type { HistoryRow } from "../../src/queue/contract";

const page = new JSDOM("<!doctype html><body><main></main></body>");
Object.assign(globalThis, { window: page.window, document: page.window.document, IS_REACT_ACT_ENVIRONMENT: true });

const { act, createElement } = await import("react");
const { createRoot } = await import("react-dom/client");
const { useHistoryLibrary } = await import("../../src/queue/hooks/useHistoryLibrary");

const rows = ["a", "b", "c"].map((id) => ({ id, title: id }) as unknown as HistoryRow);

let close = () => {};
afterEach(() => close());

/** The library with every row on screen, and the ids its host was asked to delete. */
async function openLibrary() {
  const deleted: string[] = [];
  let library!: ReturnType<typeof useHistoryLibrary>;
  const invoke = async (command: string, args?: Record<string, unknown>) => {
    if (command === "delete_transcript") deleted.push(String(args?.id));
    return (command === "get_history_page" ? { rows, next_cursor: null, total: rows.length } : null) as never;
  };
  const labels = { deleteFailed: String, deleteSelected: "Delete", untitledFileName: "untitled" };
  const pickFolder = async () => null;
  function Host() {
    library = useHistoryLibrary({ invoke, pickFolder, pageSize: 50, labels });
    return null;
  }
  const root = createRoot(page.window.document.querySelector("main")!);
  close = () => act(() => root.unmount());
  await act(async () => root.render(createElement(Host)));
  await act(async () => void (await new Promise((done) => setTimeout(done, 400))));
  const press = (key: string, repeat = false) =>
    act(async () => {
      page.window.dispatchEvent(new page.window.KeyboardEvent("keydown", { key, repeat, bubbles: true, cancelable: true }));
    });
  return { deleted, press, library: () => library };
}

for (const key of ["Delete", "Backspace"]) {
  test(`holding ${key} asks once and deletes nothing`, async () => {
    const { deleted, press, library } = await openLibrary();
    assert.equal(library().rows.length, 3);
    await act(async () => {
      library().toggleSelect("a");
      library().toggleSelect("b");
    });
    await press(key);
    for (let i = 0; i < 5; i++) await press(key, true);
    assert.deepEqual(deleted, []);
    assert.equal(library().confirmBulkDelete, true);

    await press(key);
    assert.deepEqual(deleted, ["a", "b"]);
  });
}

test("a key held since before the rows were selected does not ask either", async () => {
  const { deleted, press, library } = await openLibrary();
  await act(async () => library().toggleSelect("a"));
  await press("Delete", true);
  await press("Delete", true);
  assert.equal(library().confirmBulkDelete, false);
  assert.deepEqual(deleted, []);
});

test("the total goes down when records are deleted", async () => {
  const { press, library } = await openLibrary();
  await act(async () => {
    library().toggleSelect("a");
    library().toggleSelect("b");
  });
  await press("Delete");
  await press("Delete");
  assert.equal(library().total, 1);
});
