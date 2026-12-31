// A document set directly while a file is still parsing is not replaced by that file's late result.
import { act, cleanup, render } from "@testing-library/react";
import { createRef } from "react";
import { parseDocx } from "@eigenpal/docx-editor-core/docx";
import { afterEach, describe, expect, it } from "vitest";
import type { Comment } from "@eigenpal/docx-editor-core/types/content";
import type { DocxEditorRef } from "../src/documents/docx/eigenpalReact";
import { DocxEditor } from "../src/upstream/eigenpal-docx-editor-react/hostToolbar";
import { openWord, para, pause, run, wordFile } from "./wordFile";

afterEach(cleanup);

describe("document loads", () => {
  it("keep the document loaded last when an earlier file finishes parsing after it", async () => {
    const word = await openWord(await wordFile({ body: para("0B000001", run("Base")) }));
    const slow = await wordFile({ body: para("0B000001", run("Slow")) });
    const fresh = await parseDocx(await wordFile({ body: para("0B000001", run("Fresh")) }));
    await act(async () => {
      void word.ref.current!.loadDocumentBuffer(slow);
      word.ref.current!.loadDocument(fresh);
    });
    await pause(500);
    expect(word.view().state.doc.textContent).toBe("Fresh");
  });

  it("leave a comment list the host holds alone, and report the list of a file opened in the editor", async () => {
    const held: Comment[] = [{ id: 7, author: "A", content: [] }];
    const reported: Comment[][] = [];
    const ref = createRef<DocxEditorRef>();
    const buffer = await wordFile({ body: para("0B000001", run("Base")) });
    render(<DocxEditor ref={ref} documentBuffer={buffer} comments={held} onCommentsChange={(list) => reported.push(list)} />);
    for (let i = 0; i < 100 && !ref.current?.getEditorRef()?.getView(); i += 1) await pause(20);
    await pause(100);
    expect(reported).toEqual([]);
    await act(async () => { await ref.current!.loadDocumentBuffer(buffer); });
    await pause(100);
    expect(reported).toEqual([[]]);
  });
});
