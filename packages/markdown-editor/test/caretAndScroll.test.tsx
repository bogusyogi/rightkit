// @vitest-environment jsdom
import { act, cleanup, render, waitFor } from "@testing-library/react";
import type { EditorView } from "prosemirror-view";
import { TextSelection } from "prosemirror-state";
import { afterEach, beforeAll, expect, it, vi } from "vitest";

const PATH = "/notes/long.md";
const TEXT = Array.from({ length: 200 }, (_, row) => `Row ${row} of the document.`).join("\n\n");

beforeAll(() => {
  // jsdom has no layout: give the editor the browser objects it looks for.
  class Observer {
    observe() {}
    unobserve() {}
    disconnect() {}
  }
  vi.stubGlobal("ResizeObserver", Observer);
  vi.stubGlobal("IntersectionObserver", Observer);
  // Node's own `localStorage` hides the page's.
  vi.stubGlobal("localStorage", (globalThis as unknown as { jsdom: { window: Window } }).jsdom.window.localStorage);
  Range.prototype.getClientRects = () => [] as unknown as DOMRectList;
  Range.prototype.getBoundingClientRect = () => new DOMRect();
});

afterEach(cleanup);

/** Loads the editor's modules afresh, as a new app process does; only the page's storage is kept. */
async function launch() {
  vi.resetModules();
  const { MarkdownCoreProvider, useMarkdownCoreContext } = await import("../src/documents/markdown/MarkdownCoreProvider");
  const { MarkdownEditor } = await import("../src/documents/markdown/MarkdownEditor");
  let view: EditorView | null = null;
  function Editor() {
    return (
      <MarkdownEditor
        core={useMarkdownCoreContext()}
        text={TEXT}
        onChange={() => {}}
        documentPath={PATH}
        onEditorReady={(next: EditorView | null) => {
          if (next) view = next;
        }}
      />
    );
  }
  const shown = render(
    <div data-document-scroll="">
      <MarkdownCoreProvider documentId={PATH} initialText={TEXT} onChange={() => {}}>
        <Editor />
      </MarkdownCoreProvider>
    </div>,
  );
  await waitFor(() => expect(view).not.toBeNull());
  const scroller = shown.container.querySelector<HTMLElement>("[data-document-scroll]");
  if (!view || !scroller) throw new Error("the editor did not mount");
  return { view: view as EditorView, scroller, close: shown.unmount };
}

it("puts the caret and the scroll offset back after a relaunch", async () => {
  const first = await launch();
  let at = 0;
  first.view.state.doc.descendants((node, pos) => {
    if (node.isText && node.text?.startsWith("Row 120 ")) at = pos + 7;
  });
  expect(at).toBeGreaterThan(1000);
  act(() => first.view.dispatch(first.view.state.tr.setSelection(TextSelection.create(first.view.state.doc, at))));
  first.scroller.scrollTop = 2345;
  // The process ends without closing the tab: only `pagehide` runs.
  window.dispatchEvent(new Event("pagehide"));
  const kept = JSON.stringify({ ...localStorage });
  first.close();
  localStorage.clear();
  for (const [key, value] of Object.entries(JSON.parse(kept) as Record<string, string>)) localStorage.setItem(key, value);
  const second = await launch();
  expect(second.view.state.selection.head).toBe(at);
  expect(second.view.state.selection.$head.parent.textContent).toBe("Row 120 of the document.");
  await waitFor(() => expect(second.scroller.scrollTop).toBe(2345));
});
