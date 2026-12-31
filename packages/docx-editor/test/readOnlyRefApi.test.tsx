// In read mode the ref methods report that nothing was changed, and record no comment.
import { act, cleanup } from "@testing-library/react";
import { afterEach, describe, expect, it } from "vitest";
import { openWord, para, run, wordFile } from "./wordFile";

afterEach(cleanup);

describe("read mode", () => {
  it("refuses the ref methods that change the document", async () => {
    const word = await openWord(await wordFile({ body: para("0B000001", run("First")) }), { reading: true });
    const ref = word.ref.current!;
    await act(async () => {
      expect(ref.addComment({ paraId: "0B000001", text: "Note", author: "Ann" })).toBeNull();
      expect(ref.proposeChange({ paraId: "0B000001", search: "First", replaceWith: "Second", author: "Ann" })).toBe(false);
      expect(ref.applyFormatting({ paraId: "0B000001", marks: { bold: true } })).toBe(false);
    });
    expect(word.view().state.doc.textContent).toBe("First");
    expect(word.comments.current).toHaveLength(0);
  });
});
