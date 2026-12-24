// One press undoes one thing, in the document that has the focus.
import { act, cleanup, fireEvent, render } from "@testing-library/react";
import { afterEach, describe, expect, it } from "vitest";
import { CellSelection } from "prosemirror-tables";
import { openWord, para, pause, press, readHeaders, readPart, run, wordFile } from "./wordFile";

afterEach(cleanup);

const open = async () => openWord(await wordFile({ body: para("0B000001", run("First")), header: "Head" }));
type Word = Awaited<ReturnType<typeof open>>;
const text = (word: Word) => word.view().state.doc.textContent;

async function writeHeader(word: Word, added: string) {
  await word.openHeader();
  await word.typeInHeader(added);
  await word.clickBody();
  expect(await readHeaders(await word.save())).toContain(added);
}

describe("undo", () => {
  it("leaves the header of the other open document alone", async () => {
    const other = await open();
    await writeHeader(other, "Kept ");
    const word = await open();
    await word.type("X");
    await press(word.view().dom, "z");
    expect(text(word)).toBe("First");
    expect(await readHeaders(await other.save())).toContain("Kept ");
  });

  it("in a header being typed takes back that text only", async () => {
    const other = await open();
    await writeHeader(other, "Kept ");
    const word = await open();
    await word.type("X");
    await word.openHeader();
    await word.typeInHeader("New ");
    await press(word.headerEditor(), "z");
    expect(word.headerEditor().textContent).toBe("Head");
    expect(text(word)).toBe("XFirst");
    expect(await readHeaders(await other.save())).toContain("Kept ");
  });

  it("in another field of the page changes no document", async () => {
    const word = await open();
    await writeHeader(word, "Kept ");
    const { container } = render(<input />);
    await press(container.firstElementChild!, "z");
    expect(await readHeaders(await word.save())).toContain("Kept ");
  });

  it("takes back a finished header edit, and redo brings it back", async () => {
    const word = await open();
    await writeHeader(word, "New ");
    await press(word.view().dom, "z");
    expect(await readHeaders(await word.save())).not.toContain("New ");
    await press(word.view().dom, "y");
    expect(await readHeaders(await word.save())).toContain("New ");
  });

  it("goes back through body and header edits one at a time, in order", async () => {
    const word = await open();
    await word.type("A");
    await writeHeader(word, "New ");
    await word.type("B");
    await press(word.view().dom, "z");
    expect(text(word)).toBe("AFirst");
    expect(await readHeaders(await word.save())).toContain("New ");
    await press(word.view().dom, "z");
    expect(text(word)).toBe("AFirst");
    expect(await readHeaders(await word.save())).not.toContain("New ");
    await press(word.view().dom, "z");
    expect(text(word)).toBe("First");
    await press(word.view().dom, "y");
    await press(word.view().dom, "y");
    expect(text(word)).toBe("AFirst");
    expect(await readHeaders(await word.save())).toContain("New ");
    await press(word.view().dom, "y");
    expect(text(word)).toBe("BAFirst");
  });

  it("does not bring back an older file under a saved edit", async () => {
    const word = await open();
    await word.type("Saved ");
    await word.save();
    await pause(600);
    await writeHeader(word, "New ");
    await press(word.view().dom, "z");
    await word.type("Z", word.view().state.doc.content.size - 1);
    const saved = await word.save();
    expect(await readPart(saved, "word/document.xml")).toContain("Saved First");
  });
});

it("Delete in another field of the page leaves a selected table alone, in the document it deletes it", async () => {
  const cell = (id: string, text: string) => `<w:tc><w:tcPr><w:tcW w:w="2000" w:type="dxa"/></w:tcPr>${para(id, run(text))}</w:tc>`;
  const word = await openWord(
    await wordFile({ body: `<w:tbl><w:tblPr/><w:tblGrid><w:gridCol w:w="2000"/></w:tblGrid><w:tr>${cell("0D000001", "Cell")}</w:tr></w:tbl>${para("0B000001", run("First"))}` }),
  );
  const view = word.view();
  let at = -1;
  view.state.doc.descendants((node, pos) => { if (node.type.name === "tableCell") at = pos; });
  act(() => view.dispatch(view.state.tr.setSelection(CellSelection.create(view.state.doc, at))));
  const { container } = render(<input />);
  fireEvent.keyDown(container.firstElementChild!, { key: "Delete" });
  expect(text(word)).toContain("Cell");
  fireEvent.keyDown(view.dom, { key: "Delete" });
  expect(text(word)).not.toContain("Cell");
});
