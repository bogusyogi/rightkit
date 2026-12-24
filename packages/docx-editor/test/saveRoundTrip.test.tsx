// Each case edits a real Word file in the mounted editor, saves it and reads the saved file again.
import { act, cleanup, fireEvent, screen } from "@testing-library/react";
import { afterEach, describe, expect, it } from "vitest";
import { openWord, para, pause, press, readHeaders, readPart, run, wordFile } from "./wordFile";

afterEach(cleanup);

const DOC = "word/document.xml";
const COMMENTS = "word/comments.xml";
const two = para("0B000001", run("First")) + para("0B000002", run("Second"));
const range = (id: number, inner: string) =>
  `<w:commentRangeStart w:id="${id}"/>${inner}<w:commentRangeEnd w:id="${id}"/><w:r><w:commentReference w:id="${id}"/></w:r>`;

describe("a saved file holds", () => {
  it("what the save before it held, when nothing was typed since", async () => {
    const word = await openWord(await wordFile({ body: two }));
    await word.type("Early ");
    await word.save();
    expect(await readPart(await word.save(), DOC)).toContain("Early First");
  });

  it("the letters typed while the save before it was being written", async () => {
    const word = await openWord(await wordFile({ body: two }));
    await word.type("Early ");
    const { size } = word.view().state.doc.content;
    await act(async () => {
      const saving = word.ref.current!.save();
      word.view().dispatch(word.view().state.tr.insertText(" late", size - 1));
      await saving;
    });
    const saved = await readPart(await word.save(), DOC);
    expect(saved).toContain("Early First");
    expect(saved).toContain("late");
  });

  it("the edits of the save before it, after one more letter", async () => {
    const word = await openWord(await wordFile({ body: two }));
    await word.type("Early ");
    await word.save();
    const { size } = word.view().state.doc.content;
    await word.type(" late", size - 1);
    const saved = await readPart(await word.save(), DOC);
    expect(saved).toContain("Early First");
    expect(saved).toContain("late");
  });

  it("no header once it was removed", async () => {
    const word = await openWord(await wordFile({ body: two, header: "Head" }));
    await word.openHeader();
    fireEvent.click(screen.getByText(/^Options/));
    fireEvent.click(screen.getByText(/^Remove/));
    await pause(50);
    expect(await readPart(await word.save(), DOC)).not.toContain("headerReference");
  });

  it("the text of a header that is still open, and the host is told of it", async () => {
    const word = await openWord(await wordFile({ body: two, header: "Head" }));
    await word.openHeader();
    await word.typeInHeader("New ");
    expect(word.changes()).toBeGreaterThan(0);
    expect(await readHeaders(await word.save())).toContain("New ");
  });

  it("both of two comments on the same words, after a letter elsewhere", async () => {
    const body = para("0B000001", range(1, range(2, run("First")))) + para("0B000002", run("Second"));
    const word = await openWord(
      await wordFile({ body, comments: [{ id: 1, text: "outer note" }, { id: 2, text: "inner note" }] }),
    );
    await word.type(" more", word.view().state.doc.content.size - 1);
    await pause(500);
    const saved = await readPart(await word.save(), COMMENTS);
    expect(saved).toContain("outer note");
    expect(saved).toContain("inner note");
  });

  it("a comment made after a save, in a file that had none", async () => {
    const word = await openWord(await wordFile({ body: two }));
    const comment = (paraId: string, text: string) =>
      act(async () => { expect(word.ref.current!.addComment({ paraId, text, author: "Ann" })).not.toBeNull(); });
    await comment("0B000001", "one");
    await word.save();
    await comment("0B000002", "two");
    await pause(500);
    const saved = await readPart(await word.save(), COMMENTS);
    expect(saved).toContain("one");
    expect(saved).toContain("two");
  });

  it("a removed header again after undo, also when the file was saved without it", async () => {
    const word = await openWord(await wordFile({ body: two, header: "Head" }));
    await word.openHeader();
    fireEvent.click(screen.getByText(/^Options/));
    fireEvent.click(screen.getByText(/^Remove/));
    await pause(50);
    await word.save();
    await press(word.view().dom, "z");
    const saved = await word.save();
    expect(await readPart(saved, DOC)).toContain("headerReference");
    expect(await readHeaders(saved)).toContain("Head");
  });

  it("the page margins set in the dialog, and the old ones after undo", async () => {
    const word = await openWord(await wordFile({ body: two }));
    await word.pageSetup();
    const left = screen.getByRole("dialog").querySelectorAll<HTMLInputElement>('input[type="number"]')[2];
    fireEvent.change(left, { target: { value: "2" } });
    fireEvent.click(screen.getByText("Apply"));
    await pause(50);
    expect(await readPart(await word.save(), DOC)).toContain('w:left="2880"');
    await press(word.view().dom, "z");
    expect(await readPart(await word.save(), DOC)).toContain('w:left="1440"');
  });

  it("what was typed in a header before and after a save with the header open", async () => {
    const word = await openWord(await wordFile({ body: two, header: "Head" }));
    await word.openHeader();
    await word.typeInHeader("One ");
    await word.save();
    await word.typeInHeader("Two ");
    await word.clickBody();
    expect(await readHeaders(await word.save())).toContain("Two One Head");
  });

  it("both of two comments on the same words, in their place, after an edit of that paragraph", async () => {
    const body = para("0B000001", range(1, range(2, run("First")))) + para("0B000002", run("Second"));
    const word = await openWord(
      await wordFile({ body, comments: [{ id: 1, text: "outer note" }, { id: 2, text: "inner note" }] }),
    );
    await word.type("X");
    const saved = await readPart(await word.save(), DOC);
    expect(saved).toContain('commentRangeStart w:id="1"');
    expect(saved).toContain('commentRangeStart w:id="2"');
  });
});

describe("comments", () => {
  const withOne = async () =>
    openWord(await wordFile({ body: para("0B000001", range(1, run("First"))) + para("0B000002", run("Second")), comments: [{ id: 1, text: "note" }] }));

  it("tell the host of a reply and of a resolved thread", async () => {
    const word = await withOne();
    const before = word.changes();
    await act(async () => { word.ref.current!.replyToComment(1, "answer", "Ann"); });
    expect(word.changes()).toBe(before + 1);
    await act(async () => { word.ref.current!.resolveComment(1); });
    expect(word.changes()).toBe(before + 2);
    expect(await readPart(await word.save(), COMMENTS)).toContain("answer");
  });

  it("leave with their text and come back with it on undo", async () => {
    const word = await withOne();
    await act(async () => { word.view().dispatch(word.view().state.tr.delete(1, 6)); });
    await pause(400);
    expect(word.comments.current).toHaveLength(0);
    await press(word.view().dom, "z");
    await pause(400);
    expect(word.comments.current.map((c) => c.id)).toEqual([1]);
    expect(await readPart(await word.save(), COMMENTS)).toContain("note");
  });
});
