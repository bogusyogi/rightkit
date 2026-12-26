// ArrowDown goes down from where the caret is, however it got there.
import { cleanup, renderHook } from "@testing-library/react";
import { Schema } from "prosemirror-model";
import { EditorState, TextSelection } from "prosemirror-state";
import type { EditorView } from "prosemirror-view";
import { afterEach, beforeAll, describe, expect, it } from "vitest";
import { useVisualLineNavigation } from "../src/upstream/eigenpal-docx-editor-react/hooks/useVisualLineNavigation";

afterEach(cleanup);

beforeAll(() => {
  // jsdom lays nothing out: every caret stands at the left edge.
  Range.prototype.getBoundingClientRect = () => ({ left: 0, right: 0, top: 0, bottom: 0 }) as DOMRect;
});

const schema = new Schema({
  nodes: { doc: { content: "paragraph+" }, paragraph: { content: "text*" }, text: {} },
});
const LINES = 6;
// Paragraph `i` of "abcd" holds the positions 6i + 1 to 6i + 5.
const lineOf = (pos: number) => Math.floor(pos / 6);

function pages(): HTMLDivElement {
  const root = document.createElement("div");
  const lines = Array.from({ length: LINES }, (_, i) => {
    const start = i * 6;
    return `<div class="layout-paragraph" data-pm-start="${start}" data-pm-end="${start + 6}"><div class="layout-line"><span data-pm-start="${start + 1}" data-pm-end="${start + 5}">abcd</span></div></div>`;
  });
  root.innerHTML = `<div class="layout-page-content">${lines.join("")}</div>`;
  return root;
}

function editor() {
  const paragraphs = Array.from({ length: LINES }, () => schema.node("paragraph", null, [schema.text("abcd")]));
  const view = {
    state: EditorState.create({ doc: schema.node("doc", null, paragraphs) }),
    dispatch(tr: Parameters<EditorView["dispatch"]>[0]) {
      view.state = view.state.apply(tr);
    },
  };
  return view;
}

describe("visual line navigation", () => {
  it("goes down from the line a click moved the caret to", () => {
    const root = pages();
    const { result } = renderHook(() => useVisualLineNavigation({ pagesContainerRef: { current: root } }));
    const view = editor();
    const moveTo = (pos: number) =>
      view.dispatch(view.state.tr.setSelection(TextSelection.create(view.state.doc, pos)));
    const down = () =>
      result.current.handlePMKeyDown(view as unknown as EditorView, new KeyboardEvent("keydown", { key: "ArrowDown" }));

    moveTo(3);
    expect(down()).toBe(true);
    expect(lineOf(view.state.selection.head)).toBe(1);

    moveTo(4 * 6 + 3);
    expect(down()).toBe(true);
    expect(lineOf(view.state.selection.head)).toBe(5);
  });
});
