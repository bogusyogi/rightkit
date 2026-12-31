// A comment ends up on the words it was started on, also when text was typed before them meanwhile.
import { cleanup } from "@testing-library/react";
import { afterEach, describe, expect, it } from "vitest";
import { endPendingComment } from "../src/upstream/eigenpal-docx-editor-react/components/DocxEditor/pendingComment";
import { openWord, para, run, wordFile } from "./wordFile";

afterEach(cleanup);

const PENDING = -1;

async function commentOn(word: string) {
  const { view } = await openWord(await wordFile({ body: para("0D000001", run("one two three")) }));
  let start = -1;
  view().state.doc.descendants((node, pos) => {
    if (node.isText && node.text!.includes(word)) start = pos + node.text!.indexOf(word);
  });
  const { comment } = view().state.schema.marks;
  view().dispatch(view().state.tr.addMark(start, start + word.length, comment.create({ commentId: PENDING })));
  view().dispatch(view().state.tr.insertText("Hello ", start - 4));
  return view;
}

const marked = (view: Awaited<ReturnType<typeof commentOn>>, id: number) => {
  let text = "";
  view().state.doc.descendants((node) => {
    if (node.isText && node.marks.some((m) => m.type.name === "comment" && m.attrs.commentId === id)) text += node.text;
  });
  return text;
};

describe("a comment being written", () => {
  it("goes on its own words after typing before them", async () => {
    const view = await commentOn("two");
    view().dispatch(endPendingComment(view().state, PENDING, 7));
    expect(marked(view, 7)).toBe("two");
    expect(marked(view, PENDING)).toBe("");
  });
  it("leaves no mark when it is cancelled", async () => {
    const view = await commentOn("two");
    view().dispatch(endPendingComment(view().state, PENDING));
    expect(marked(view, PENDING)).toBe("");
  });
});
