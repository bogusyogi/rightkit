// A document set directly while a file is still parsing is not replaced by that file's late result.
import { act, cleanup } from "@testing-library/react";
import { parseDocx } from "@eigenpal/docx-editor-core/docx";
import { afterEach, describe, expect, it } from "vitest";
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
});
