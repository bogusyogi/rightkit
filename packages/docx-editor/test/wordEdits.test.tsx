// Find and replace, links, dialogs and read mode in an open Word file.
import { act, cleanup, fireEvent, render, screen } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";
import { TextSelection } from "prosemirror-state";
import { SettingsProvider } from "@rightkit/document-core/settings/settings";
import { defaultToastBus } from "@rightkit/platform-ui/headless";
import JSZip from "jszip";
import { DocxPane } from "../src/documents/docx/DocxPane";
import { isLatestDocxExport } from "../src/documents/docx/docxExports";
import { createDocxFindController } from "../src/documents/docx/docxFind";
import { HostDocxToolbar } from "../src/documents/docx/HostDocxToolbar";
import type { DocxHostToolbarContext } from "../src/documents/docx/eigenpalReact";
import { HyperlinkDialog, isValidUrl, normalizeUrl } from "../src/upstream/eigenpal-docx-editor-react/components/dialogs/HyperlinkDialog";
import { ImagePropertiesDialog } from "../src/upstream/eigenpal-docx-editor-react/components/dialogs/ImagePropertiesDialog";
import { PageSetupDialog } from "../src/upstream/eigenpal-docx-editor-react/components/dialogs/PageSetupDialog";
import { SplitCellDialog } from "../src/upstream/eigenpal-docx-editor-react/components/dialogs/SplitCellDialog";
import { HyperlinkPopup } from "../src/upstream/eigenpal-docx-editor-react/components/ui/HyperlinkPopup";
import { openWord, para, pause, press, readHeaders, readPart, run, wordFile } from "./wordFile";

afterEach(cleanup);

const bold = (text: string) => run(text).replace("<w:r>", "<w:r><w:rPr><w:b/></w:rPr>");
const linkTo = (anchor: string, text: string) => `<w:hyperlink w:anchor="${anchor}">${run(text)}</w:hyperlink>`;
const plain = { matchCase: false, wholeWord: false };
type Word = Awaited<ReturnType<typeof openWord>>;
const text = (word: Word) => word.view().state.doc.textContent;
const select = (word: Word, from: number, to = from) =>
  act(() => word.view().dispatch(word.view().state.tr.setSelection(TextSelection.create(word.view().state.doc, from, to))));
/** Each piece of text with the names of its marks. */
const pieces = (word: Word) => {
  const list: string[] = [];
  word.view().state.doc.descendants((node) => {
    if (node.isText) list.push([node.text, ...node.marks.map((m) => m.type.name)].join(" "));
  });
  return list;
};

describe("find and replace", () => {
  const open = async (body: string) => {
    const word = await openWord(await wordFile({ body: para("0B000001", body) }));
    const find = createDocxFindController(word.view(), () => {});
    const does = (step: () => unknown) => act(() => void step());
    return { word, find, does };
  };

  it("replaces the match where it is now, after text was typed before it", async () => {
    const { word, find, does } = await open(run("one foo two foo"));
    does(() => find.find("foo", plain));
    await word.type("ab");
    does(() => find.replace("bar"));
    expect(text(word)).toBe("abone bar two foo");
  });

  it("does not replace another match when the current one was edited away", async () => {
    const { word, find, does } = await open(run("foo and foo"));
    does(() => find.find("foo", plain));
    await word.type("x", 2);
    does(() => find.replace("bar"));
    expect(text(word)).toBe("fxoo and foo");
    does(() => find.replace("bar"));
    expect(text(word)).toBe("fxoo and bar");
  });

  it("counts and steps through what is there after an edit", async () => {
    const { word, find, does } = await open(run("foo and foo"));
    does(() => find.find("foo", plain));
    await word.type("foo ");
    does(() => find.next());
    expect(find.getState()).toEqual({ count: 3, activeIndex: 2 });
  });

  it("says that nothing is left when Replace all finds no match any more", async () => {
    const { word, find, does } = await open(run("foo"));
    does(() => find.find("foo", plain));
    act(() => word.view().dispatch(word.view().state.tr.insertText("bar", 1, 4)));
    does(() => find.replaceAll("x"));
    expect(find.getState()).toEqual({ count: 0, activeIndex: -1 });
  });

  it("keeps the match's own formatting at the edge of a run", async () => {
    const { word, find, does } = await open(run("Hello ") + bold("World") + run("ly good"));
    does(() => find.find("World", plain));
    does(() => find.replace("Earth"));
    expect(pieces(word)).toEqual(["Hello ", "Earth bold", "ly good"]);
    does(() => find.find("ly", plain));
    does(() => find.replaceAll("ish"));
    expect(pieces(word)).toEqual(["Hello ", "Earth bold", "ish good"]);
  });
});

describe("font size", () => {
  it("is sent in points", async () => {
    const format = vi.fn();
    const context = {
      selectionFormatting: {}, disabled: false, canUndo: false, canRedo: false, editingMode: "editing", zoom: 1, format,
    } as unknown as DocxHostToolbarContext;
    render(<HostDocxToolbar context={context} />);
    fireEvent.click(screen.getByTitle("Font size"));
    fireEvent.click(screen.getByText("12"));
    expect(format).toHaveBeenCalledWith({ type: "fontSize", value: 12 });
  });
});

describe("link addresses", () => {
  it.each([
    ["example.com", "https://example.com"],
    ["me@example.com", "mailto:me@example.com"],
    ["me@example.com?subject=Hello", "mailto:me@example.com?subject=Hello"],
    ["HTTP://example.com", "HTTP://example.com"],
    ["MailTo:me@example.com", "MailTo:me@example.com"],
    ["#Chapter", "#Chapter"],
  ])("%s becomes %s", (typed, saved) => {
    expect(isValidUrl(typed)).toBe(true);
    expect(normalizeUrl(typed)).toBe(saved);
  });

  it("refuses what is no web, mail or phone address", () => {
    for (const typed of ["", "#", "javascript:alert(1)", "file:///etc/hosts"]) expect(isValidUrl(typed)).toBe(false);
  });

  const popup = (href: string) => {
    const onEdit = vi.fn();
    const nothing = () => {};
    render(
      <HyperlinkPopup data={{ href, displayText: "Site", position: { top: 0, left: 0 } }} onNavigate={nothing} onCopy={nothing} onEdit={onEdit} onRemove={nothing} onClose={nothing} />,
    );
    fireEvent.click(screen.getByTitle("Edit link"));
    const [label, address] = screen.getAllByRole("textbox");
    return { onEdit, label, address };
  };

  it("are completed by the popup too", () => {
    const { onEdit, address } = popup("https://old.example");
    fireEvent.change(address, { target: { value: "example.com" } });
    fireEvent.keyDown(address, { key: "Enter" });
    expect(onEdit).toHaveBeenCalledWith("Site", "https://example.com");
  });

  it("stay as they are when only the text is edited", () => {
    const { onEdit, label } = popup("file:///shared/plan.docx");
    fireEvent.change(label, { target: { value: "Plan" } });
    fireEvent.keyDown(label, { key: "Enter" });
    expect(onEdit).toHaveBeenCalledWith("Plan", "file:///shared/plan.docx");
  });
});

describe("the link dialog", () => {
  it("changes the link the cursor is in", async () => {
    const word = await openWord(await wordFile({ body: para("0B000001", run("See ") + linkTo("Old", "here") + run(" now")) }));
    select(word, 7);
    await word.openLink();
    const address = await screen.findByLabelText(/url|address/i);
    fireEvent.change(address, { target: { value: "#New" } });
    fireEvent.keyDown(address, { key: "Enter" });
    await pause(50);
    expect(text(word)).toBe("See here now");
    const xml = await readPart(await word.save(), "word/document.xml");
    expect(xml).toContain('w:anchor="New"');
    expect(xml).not.toContain('w:anchor="Old"');
  });

  it("adds a link beside the one the cursor only touches", async () => {
    const word = await openWord(await wordFile({ body: para("0B000001", run("See ") + linkTo("Old", "here") + run(" now")) }));
    select(word, 5);
    await word.openLink();
    const address = await screen.findByLabelText(/url|address/i);
    fireEvent.change(address, { target: { value: "#New" } });
    fireEvent.keyDown(address, { key: "Enter" });
    await pause(50);
    const xml = await readPart(await word.save(), "word/document.xml");
    expect(xml).toContain('w:anchor="New"');
    expect(xml).toContain('w:anchor="Old"');
  });
});

describe("Enter on Cancel", () => {
  const nothing = () => {};
  it.each([
    ["page setup", (apply: () => void) => <PageSetupDialog isOpen onClose={nothing} onApply={apply} />],
    ["image properties", (apply: () => void) => <ImagePropertiesDialog isOpen onClose={nothing} onApply={apply} currentData={{ alt: "a" }} />],
    ["split cell", (apply: () => void) => <SplitCellDialog isOpen onClose={nothing} onApply={apply} initialRows={2} initialCols={2} />],
    ["link", (apply: () => void) => <HyperlinkDialog isOpen onClose={nothing} onSubmit={apply} initialData={{ url: "https://example.com" }} />],
  ])("does not apply the %s dialog", (_, dialog) => {
    const apply = vi.fn();
    const { container } = render(dialog(apply));
    fireEvent.keyDown(screen.getByText("Cancel"), { key: "Enter" });
    expect(apply).not.toHaveBeenCalled();
    fireEvent.keyDown(container.querySelector("input")!, { key: "Enter" });
    expect(apply).toHaveBeenCalledTimes(1);
  });
});

describe("read mode", () => {
  it("refuses every change of the text", async () => {
    const word = await openWord(await wordFile({ body: para("0B000001", run("First")) }), { reading: true });
    await word.type("X");
    expect(text(word)).toBe("First");
    select(word, 2);
    await press(word.view().dom, "k");
    await pause(100);
    expect(screen.queryByRole("dialog")).toBeNull();
    await word.read(false);
    await word.type("X");
    expect(text(word)).toBe("XFirst");
  });

  it("does not lose the header that was being written when it was switched on", async () => {
    const word = await openWord(await wordFile({ body: para("0B000001", run("First")), header: "Head" }));
    await word.openHeader();
    await word.typeInHeader("Kept ");
    await word.read(true);
    expect(document.querySelector(".hf-inline-editor")).toBeNull();
    expect(await readHeaders(await word.save())).toContain("Kept ");
  });
});

describe("a failed export", () => {
  it("is told to the user", async () => {
    const buffer = await wordFile({ body: para("0B000001", run("First")) });
    const base64 = btoa(String.fromCharCode(...new Uint8Array(buffer)));
    let save: (() => Promise<ArrayBuffer | null>) | null = null;
    const nothing = () => {};
    render(
      <SettingsProvider><DocxPane documentPath="/tmp/plan.docx" initialBase64={base64} onSave={nothing} onChange={nothing} registerSave={(fn) => { save = fn; }} /></SettingsProvider>,
    );
    await expect.poll(() => document.querySelector(".ProseMirror")?.textContent, { timeout: 10_000 }).toBe("First");
    const said: unknown[] = [];
    const stop = defaultToastBus.subscribe((event) => said.push(event));
    vi.spyOn(JSZip.prototype, "generateAsync").mockRejectedValue(new Error("disk full"));
    let bytes: ArrayBuffer | null | undefined;
    await act(async () => { bytes = await save!(); });
    stop();
    vi.restoreAllMocks();
    expect(bytes).toBeNull();
    expect(JSON.stringify(said)).toContain("Couldn't save the Word document");
  });
});

describe("a save with the header still open", () => {
  it("marks the bytes as holding every edit", async () => {
    const buffer = await wordFile({ body: para("0B000001", run("First")), header: "Head" });
    const base64 = btoa(String.fromCharCode(...new Uint8Array(buffer)));
    let save: (() => Promise<ArrayBuffer | null>) | null = null;
    const nothing = () => {};
    render(
      <SettingsProvider><DocxPane documentPath="/tmp/header.docx" initialBase64={base64} onSave={nothing} onChange={nothing} registerSave={(fn) => { save = fn; }} /></SettingsProvider>,
    );
    await expect.poll(() => document.querySelector(".layout-page-header"), { timeout: 10_000 }).not.toBeNull();
    fireEvent.click(document.querySelector(".layout-page-header")!, { detail: 2 });
    await pause(50);
    const header = document.querySelector<HTMLElement>(".hf-editor-pm .ProseMirror")!;
    const paste = Object.assign(new Event("paste", { bubbles: true, cancelable: true }), {
      clipboardData: { files: [], items: [], getData: (type: string) => (type === "text/plain" ? "One " : "") },
    });
    await act(async () => { header.dispatchEvent(paste); });
    let bytes: ArrayBuffer | null = null;
    await act(async () => { bytes = await save!(); });
    expect(await readHeaders(bytes!)).toContain("One ");
    expect(isLatestDocxExport("/tmp/header.docx", bytes!)).toBe(true);
  });
});
