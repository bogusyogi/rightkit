// Suggesting mode carries over to a document loaded after the mode was chosen.
import { act, cleanup, render } from "@testing-library/react";
import { createRef } from "react";
import { afterEach, describe, expect, it } from "vitest";
import type { DocxEditorRef } from "../src/documents/docx/eigenpalReact";
import { DocxEditor } from "../src/upstream/eigenpal-docx-editor-react/hostToolbar";
import { para, pause, run, wordFile } from "./wordFile";

afterEach(cleanup);

type Mode = "editing" | "suggesting";

describe("suggesting mode", () => {
  it("marks typing in a document loaded after suggesting was switched on", async () => {
    const first = await wordFile({ body: para("0B000001", run("First")) });
    const second = await wordFile({ body: para("0B000001", run("Second")) });
    const ref = createRef<DocxEditorRef>();
    const pane = (mode: Mode) => (
      <DocxEditor ref={ref} documentBuffer={first} mode={mode} renderToolbar={() => null} />
    );
    const { rerender } = render(pane("editing"));
    for (let i = 0; i < 100 && !ref.current?.getEditorRef()?.getView(); i += 1) await pause(20);
    rerender(pane("suggesting"));
    await pause(50);
    await act(async () => { await ref.current!.loadDocumentBuffer(second); });
    await pause(300);
    const view = ref.current!.getEditorRef()!.getView()!;
    await act(async () => {
      view.someProp("handleTextInput", (f: (...args: unknown[]) => boolean) => f(view, 1, 1, "X"));
    });
    let tracked = false;
    view.state.doc.descendants((node) => {
      if (node.isText && node.text?.includes("X") && node.marks.some((m) => m.type.name === "insertion")) tracked = true;
    });
    expect(tracked).toBe(true);
  });
});
