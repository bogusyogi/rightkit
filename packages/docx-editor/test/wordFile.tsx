// A Word file with the given body, and the editor as DocxPane mounts it.
import { act, fireEvent, render } from "@testing-library/react";
import type { Comment } from "@eigenpal/docx-editor-core/types/content";
import JSZip from "jszip";
import { createRef, useState } from "react";
import type { DocxEditorRef, DocxHostToolbarContext } from "../src/documents/docx/eigenpalReact";
import { DocxEditor } from "../src/upstream/eigenpal-docx-editor-react/hostToolbar";

// jsdom loads no style sheets; without an answer the engine waits 5 s for each file's fonts.
new MutationObserver((changes) => {
  for (const { addedNodes } of changes)
    for (const node of addedNodes) if (node instanceof HTMLLinkElement) node.dispatchEvent(new Event("load"));
}).observe(document.head, { childList: true });

const W = "http://schemas.openxmlformats.org/wordprocessingml/2006/main";
const W14 = "http://schemas.microsoft.com/office/word/2010/wordml";
const REL = "http://schemas.openxmlformats.org/officeDocument/2006/relationships";
const TYPE = "application/vnd.openxmlformats-officedocument.wordprocessingml";
const NS = `xmlns:w="${W}" xmlns:w14="${W14}" xmlns:r="${REL}"`;
const XML = '<?xml version="1.0" encoding="UTF-8" standalone="yes"?>';

export const para = (id: string, inner: string) =>
  `<w:p w14:paraId="${id}" w14:textId="77777777">${inner}</w:p>`;
export const run = (text: string) => `<w:r><w:t xml:space="preserve">${text}</w:t></w:r>`;

export interface WordParts {
  body: string;
  header?: string;
  comments?: { id: number; text: string }[];
}

export async function wordFile({ body, header, comments = [] }: WordParts): Promise<ArrayBuffer> {
  const zip = new JSZip();
  const rels: string[] = [];
  const types: string[] = [];
  const part = (name: string, kind: string, xml: string) => {
    zip.file(`word/${name}.xml`, XML + xml);
    rels.push(`<Relationship Id="r-${name}" Type="${REL}/${kind}" Target="${name}.xml"/>`);
    types.push(`<Override PartName="/word/${name}.xml" ContentType="${TYPE}.${kind}+xml"/>`);
  };
  if (header !== undefined) part("header1", "header", `<w:hdr ${NS}>${para("0A000001", run(header))}</w:hdr>`);
  if (comments.length)
    part(
      "comments",
      "comments",
      `<w:comments ${NS}>${comments
        .map((c) => `<w:comment w:id="${c.id}" w:author="Ann" w:date="2026-01-01T00:00:00Z">${para(`0C00000${c.id}`, run(c.text))}</w:comment>`)
        .join("")}</w:comments>`,
    );
  const headerRef = header === undefined ? "" : '<w:headerReference w:type="default" r:id="r-header1"/>';
  zip.file(
    "word/document.xml",
    `${XML}<w:document ${NS}><w:body>${body}<w:sectPr>${headerRef}<w:pgSz w:w="12240" w:h="15840"/><w:pgMar w:top="1440" w:right="1440" w:bottom="1440" w:left="1440" w:header="720" w:footer="720" w:gutter="0"/></w:sectPr></w:body></w:document>`,
  );
  zip.file("word/_rels/document.xml.rels", `${XML}<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">${rels.join("")}</Relationships>`);
  zip.file("_rels/.rels", `${XML}<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="rId1" Type="${REL}/officeDocument" Target="word/document.xml"/></Relationships>`);
  zip.file("[Content_Types].xml", `${XML}<Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types"><Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/><Default Extension="xml" ContentType="application/xml"/><Override PartName="/word/document.xml" ContentType="${TYPE}.document.main+xml"/>${types.join("")}</Types>`);
  return zip.generateAsync({ type: "arraybuffer" });
}

export async function readPart(saved: ArrayBuffer, name: string): Promise<string> {
  return (await (await JSZip.loadAsync(saved)).file(name)?.async("text")) ?? "";
}

/** All headers of a saved file. */
export async function readHeaders(saved: ArrayBuffer): Promise<string> {
  const zip = await JSZip.loadAsync(saved);
  return (await Promise.all(zip.file(/^word\/header\d+\.xml$/).map((f) => f.async("text")))).join("");
}

export const pause = (ms: number) => act(() => new Promise<void>((done) => setTimeout(done, ms)));

/** Text put in at the cursor the way a paste does it: jsdom cannot type into an editable element. */
async function paste(into: HTMLElement, text: string) {
  const event = Object.assign(new Event("paste", { bubbles: true, cancelable: true }), {
    clipboardData: { files: [], items: [], getData: (type: string) => (type === "text/plain" ? text : "") },
  });
  await act(async () => { into.dispatchEvent(event); });
}

export async function press(on: Element, key: string, shiftKey = false) {
  fireEvent.keyDown(on, { key, ctrlKey: true, shiftKey });
  await pause(20);
}

export async function openWord(buffer: ArrayBuffer, { reading = false } = {}) {
  const ref = createRef<DocxEditorRef>();
  const comments: { current: Comment[]; set: (list: Comment[]) => void } = { current: [], set: () => {} };
  let changes = 0;
  let toolbar: DocxHostToolbarContext;
  let setReading: (on: boolean) => void;
  function Pane() {
    const [viewing, setViewing] = useState(reading);
    setReading = setViewing;
    const [list, setList] = useState<Comment[]>([]);
    comments.current = list;
    comments.set = setList;
    return (
      <DocxEditor ref={ref} documentBuffer={buffer} mode={viewing ? "viewing" : "editing"} comments={list} onCommentsChange={setList} onChange={() => (changes += 1)} renderToolbar={(context) => { toolbar = context; return null; }} />
    );
  }
  const { container } = render(<Pane />);
  const view = () => ref.current!.getEditorRef()!.getView()!;
  for (let i = 0; i < 100 && !ref.current?.getEditorRef()?.getView(); i += 1) await pause(20);
  await pause(100);
  const headerEditor = () => container.querySelector<HTMLElement>(".hf-editor-pm .ProseMirror")!;
  return {
    container,
    headerEditor,
    openHeader: async (part: "header" | "footer" = "header") => {
      fireEvent.click(container.querySelector(`.layout-page-${part}`)!, { detail: 2 });
      await pause(50);
    },
    pageSetup: async () => { act(() => toolbar.pageSetup()); await pause(200); },
    /** Clicks the page itself, which closes the header. */
    clickBody: async () => {
      fireEvent.mouseDown(container.querySelector(".layout-page-content")!, { button: 0 });
      await pause(50);
    },
    typeInHeader: (text: string) => paste(headerEditor(), text),
    read: async (on: boolean) => { act(() => setReading(on)); await pause(50); },
    openLink: async () => { act(() => toolbar.format("insertLink")); await pause(200); },
    comments,
    view,
    ref,
    changes: () => changes,
    type: (text: string, at = 1) => act(() => view().dispatch(view().state.tr.insertText(text, at))),
    save: async () => {
      let saved: ArrayBuffer | null = null;
      await act(async () => { saved = await ref.current!.save(); });
      return saved!;
    },
  };
}
