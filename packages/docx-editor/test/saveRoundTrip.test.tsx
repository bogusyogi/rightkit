// Each case edits a real Word file in the mounted editor, saves it and reads the saved file again.
import { act, cleanup, fireEvent, render, screen, within } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";
import JSZip from "jszip";
import { DocxCommentsPanel } from "../src/documents/docx/DocxCommentsPanel";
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

  it("page margins set with the cursor in an earlier section, on that section only", async () => {
    const sect =
      '<w:pPr><w:sectPr><w:pgSz w:w="12240" w:h="15840"/><w:pgMar w:top="1440" w:right="1440" w:bottom="1440" w:left="720"/></w:sectPr></w:pPr>';
    const body = para("0B000001", sect + run("First")) + para("0B000002", run("Second"));
    const word = await openWord(await wordFile({ body }));
    await word.pageSetup();
    const left = screen.getByRole("dialog").querySelectorAll<HTMLInputElement>('input[type="number"]')[2];
    expect(left.value).toBe("0.5");
    fireEvent.change(left, { target: { value: "2" } });
    const focus = vi.spyOn(word.view(), "focus");
    fireEvent.click(screen.getByText("Apply"));
    await pause(50);
    // Undo works from the keyboard: the editor has the focus back.
    expect(focus).toHaveBeenCalled();
    const saved = await readPart(await word.save(), DOC);
    expect(saved).toContain('w:left="2880"');
    expect(saved).toContain('w:left="1440"');
    expect(saved).not.toContain('w:left="720"');
  });

  it("what was typed in a header before and after a save with the header open", async () => {
    const word = await openWord(await wordFile({ body: two, header: "Head" }));
    await word.openHeader();
    await word.typeInHeader("One ");
    await word.save();
    await word.typeInHeader("Two ");
    await word.clickBody();
    expect(await readHeaders(await word.save())).toContain("One Two Head");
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

describe("a header", () => {
  const withHeader = async () => openWord(await wordFile({ body: two, header: "Head" }));
  const remove = async () => {
    fireEvent.click(screen.getByText(/^Options/));
    fireEvent.click(screen.getByText(/^Remove/));
    await pause(50);
  };

  it("keeps its own undo after a save", async () => {
    const word = await withHeader();
    await word.openHeader();
    await word.typeInHeader("One ");
    await word.save();
    await press(word.headerEditor(), "z");
    expect(word.headerEditor().textContent).toBe("Head");
  });

  it("keeps what was typed when the footer is opened next", async () => {
    const word = await withHeader();
    await word.openHeader();
    await word.typeInHeader("One ");
    await word.openHeader("footer");
    await word.clickBody();
    expect(await readHeaders(await word.save())).toContain("One Head");
  });

  it("comes back with what was typed in it when its removal is undone", async () => {
    const word = await withHeader();
    await word.openHeader();
    await word.typeInHeader("One ");
    await remove();
    await press(word.view().dom, "z");
    expect(await readHeaders(await word.save())).toContain("One Head");
  });

  it("made again after a removal is the one a reader finds", async () => {
    const word = await openWord(await wordFile({ body: two }));
    for (const text of ["Old", "New"]) {
      await word.openHeader();
      await word.typeInHeader(text);
      await word.clickBody();
      await word.save();
      if (text === "Old") {
        await word.openHeader();
        await remove();
      }
    }
    const saved = await word.save();
    const id = /headerReference[^>]*r:id="([^"]+)"/.exec(await readPart(saved, DOC))![1];
    const rel = (await readPart(saved, "word/_rels/document.xml.rels")).match(/<Relationship [^>]*>/g)!.filter((r) => r.includes(`Id="${id}"`));
    expect(rel).toHaveLength(1);
    expect(await readPart(saved, `word/${/Target="([^"]+)"/.exec(rel[0])![1]}`)).toContain("New");
  });

  it("made again after its making was undone gets a part of its own", async () => {
    const word = await openWord(await wordFile({ body: two }));
    await word.openHeader();
    await word.typeInHeader("Old");
    await word.clickBody();
    await word.save();
    await press(word.view().dom, "z");
    await press(word.view().dom, "z");
    await word.openHeader();
    await word.typeInHeader("New");
    await word.clickBody();
    const saved = await word.save();
    const id = /headerReference[^>]*r:id="([^"]+)"/.exec(await readPart(saved, DOC))![1];
    const rels = (await readPart(saved, "word/_rels/document.xml.rels")).match(/<Relationship [^>]*>/g)!.filter((r) => r.includes(`Id="${id}"`));
    expect(rels).toHaveLength(1);
    expect(await readPart(saved, `word/${/Target="([^"]+)"/.exec(rels[0])![1]}`)).toContain("New");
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

  it("have one place each after a reply was saved, opened and saved again", async () => {
    const first = await withOne();
    await act(async () => { first.ref.current!.replyToComment(1, "answer", "Ann"); });
    const buffer = await first.save();
    cleanup();
    const word = await openWord(buffer);
    await word.type("X");
    const doc = await readPart(await word.save(), DOC);
    const starts = doc.match(/commentRangeStart w:id="\d+"/g)!;
    expect(starts).toHaveLength(2);
    expect(new Set(starts).size).toBe(2);
  });

  it("are gone from the file when the last one is deleted", async () => {
    const word = await withOne();
    await act(async () => { word.view().dispatch(word.view().state.tr.delete(1, 6)); });
    await pause(400);
    expect(await readPart(await word.save(), COMMENTS)).not.toContain("note");
  });

  it("keep the older one when a new one is put on the same words", async () => {
    const word = await withOne();
    await act(async () => { word.ref.current!.addComment({ paraId: "0B000001", search: "First", text: "second note", author: "Ann" }); });
    await pause(400);
    await press(word.view().dom, "z");
    await pause(400);
    await press(word.view().dom, "z", true);
    await pause(400);
    const saved = await word.save();
    expect(await readPart(saved, COMMENTS)).toContain(">note<");
    expect(await readPart(saved, COMMENTS)).toContain("second note");
    expect((await readPart(saved, DOC)).match(/commentRangeStart/g)).toHaveLength(2);
  });

  it("in a part of the file the editor does not read are left alone", async () => {
    const zip = await JSZip.loadAsync(await wordFile({ body: two }));
    zip.file("word/comments2.xml", '<w:comments xmlns:w="x"><w:comment>unseen</w:comment></w:comments>');
    const word = await openWord(await zip.generateAsync({ type: "arraybuffer" }));
    await word.type("X");
    expect(await readPart(await word.save(), "word/comments2.xml")).toContain("unseen");
  });

  it("without a mark can be deleted in the rail, and a deleted thread comes back on undo", async () => {
    const body = para("0B000001", range(1, range(2, run("First")))) + para("0B000002", run("Second"));
    const word = await openWord(await wordFile({ body, comments: [{ id: 1, text: "outer note" }, { id: 2, text: "inner note" }] }));
    const rail = () =>
      render(
        <DocxCommentsPanel view={word.view()} editorRef={word.ref} editable comments={word.comments.current} onCommentsChange={word.comments.set} onEdited={() => {}} reviewName="" onReviewNameChange={() => {}} />,
      );
    for (const left of [1, 0]) {
      const { container, unmount } = rail();
      const last = within(container).getAllByRole("button", { name: /^Delete comment/ }).at(-1)!;
      await act(async () => { fireEvent.click(last); });
      unmount();
      expect(word.comments.current).toHaveLength(left);
    }
    await press(word.view().dom, "z");
    await pause(400);
    expect(word.comments.current).toHaveLength(1);
  });

  it("tell the host of a reply typed in the page's own list", async () => {
    const word = await withOne();
    const before = word.changes();
    // The cursor is in the comment, so its card is open.
    const box = () => within(word.container).getByPlaceholderText(/reply/i);
    fireEvent.click(box());
    const input = box();
    fireEvent.change(input, { target: { value: "typed" } });
    fireEvent.keyDown(input, { key: "Enter" });
    await pause(50);
    expect(word.comments.current.map((c) => c.parentId)).toContain(1);
    expect(word.changes()).toBe(before + 1);
  });
});
