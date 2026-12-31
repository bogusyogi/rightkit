// @vitest-environment jsdom
import { closeBrackets } from "@codemirror/autocomplete";
import { history, undo } from "@codemirror/commands";
import { EditorState } from "@codemirror/state";
import { EditorView } from "@codemirror/view";
import { afterEach, describe, expect, it } from "vitest";
import { longLineInputExtension } from "../src/documents/txt/sourceExtensions.js";

let view: EditorView | undefined;
afterEach(() => view?.destroy());

const open = (doc: string, readOnly = false) => {
  view = new EditorView({
    parent: document.body,
    doc,
    selection: { anchor: 3 },
    extensions: [history(), closeBrackets(), longLineInputExtension, EditorState.readOnly.of(readOnly)],
  });
  return view;
};
/** Whether the editor took the input itself, so the browser does not insert it. */
const type = (target: EditorView, data: string, init: InputEventInit = {}) => {
  const event = new InputEvent("beforeinput", { data, inputType: "insertText", bubbles: true, cancelable: true, ...init });
  target.contentDOM.dispatchEvent(event);
  return event.defaultPrevented;
};
const long = `abc${"x".repeat(3000)}`;

describe("typing into a very long line", () => {
  it("is done by the editor, at the caret, and one Undo takes it back", () => {
    const v = open(long);
    expect(type(v, "1")).toBe(true);
    expect(type(v, "2")).toBe(true);
    expect(v.state.doc.sliceString(0, 6)).toBe("abc12x");
    expect(v.state.selection.main.head).toBe(5);
    undo(v);
    expect(v.state.doc.toString()).toBe(long);
  });

  it("replaces the selected text", () => {
    const v = open(long);
    v.dispatch({ selection: { anchor: 0, head: 3 } });
    expect(type(v, "Z")).toBe(true);
    expect(v.state.doc.sliceString(0, 2)).toBe("Zx");
  });

  it("still closes brackets", () => {
    const v = open(`abc ${"x".repeat(3000)}`);
    expect(type(v, "(")).toBe(true);
    expect(v.state.doc.sliceString(0, 6)).toBe("abc() ");
  });

  it("leaves short lines, input methods, corrections and read-only text alone", () => {
    expect(type(open("abc"), "1")).toBe(false);
    view?.destroy();
    expect(type(open(long), "1", { isComposing: true })).toBe(false);
    expect(type(view as EditorView, "1", { inputType: "insertReplacementText" })).toBe(false);
    view?.destroy();
    expect(type(open(long, true), "1")).toBe(false);
    expect(view?.state.doc.toString()).toBe(long);
  });
});
