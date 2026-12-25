import type { LoadedDocument, ViewMode } from "@rightkit/document-core/documents/types";
import { capabilitiesFor } from "../documents/capabilities.js";
import type { DocxMenuApi } from "@rightkit/docx-editor/documents/docx/menuApi";
import { markdownFormatEvent, type NativeMenuCommand } from "@rightkit/document-core/app/shell/nativeMenu";
import { documentEvent } from "@rightkit/document-core/host";
import { isMac } from "@rightkit/document-core/platform";

/** The document facts the in-window and macOS menus are built from. */
export interface DocumentMenuInput {
  doc: LoadedDocument;
  view: ViewMode;
  onChangeView: (v: ViewMode) => void;
  onEditImageExternal?: () => void;
  docxMenu?: DocxMenuApi | null;
  readOnly?: boolean;
}

/** Which menu set a document shows: the Word editor's (only once its editor is mounted), none (a web
 *  page), or the text menus. */
export function documentMenuKind(
  doc: LoadedDocument,
  docxMenu: DocxMenuApi | null | undefined,
): { kind: "docx"; api: DocxMenuApi } | { kind: "none" } | { kind: "text" } {
  if (doc.format === "docx" && docxMenu) return { kind: "docx", api: docxMenu };
  return doc.format === "web" ? { kind: "none" } : { kind: "text" };
}

/** Commands the in-window menus offer for this document, for the macOS menu bar. Mirrors the
 *  visibility rules of DocxMenus/TextMenus below so both platforms expose the same actions. */
export function documentMenuCommands({
  doc,
  view,
  onChangeView,
  onEditImageExternal,
  docxMenu,
  readOnly = false,
  spellcheck,
  wordWrap,
  toggleSpellcheck,
  toggleWordWrap,
}: {
  doc: LoadedDocument;
  view: ViewMode;
  onChangeView: (v: ViewMode) => void;
  onEditImageExternal?: () => void;
  docxMenu?: DocxMenuApi | null;
  readOnly?: boolean;
  spellcheck: boolean;
  wordWrap: boolean;
  toggleSpellcheck: () => void;
  toggleWordWrap: () => void;
}): NativeMenuCommand[] {
  const menu = documentMenuKind(doc, docxMenu);
  if (menu.kind === "none") return [];
  if (menu.kind === "docx") {
    const { api } = menu;
    const commands: NativeMenuCommand[] = [{ id: "page-setup", run: () => api.pageSetup() }];
    if (readOnly) return commands;
    const fmt = (id: string, action: Parameters<DocxMenuApi["format"]>[0]) => ({
      id,
      run: () => api.format(action),
    });
    return [
      ...commands,
      fmt("bold", "bold"),
      fmt("italic", "italic"),
      fmt("underline", "underline"),
      fmt("strikethrough", "strikethrough"),
      fmt("superscript", "superscript"),
      fmt("subscript", "subscript"),
      fmt("clear-formatting", "clearFormatting"),
      { id: "insert-table", run: () => api.insertTable(3, 3) },
      { id: "insert-image", run: () => api.insertImage() },
      fmt("insert-link", "insertLink"),
      { id: "insert-page-break", run: () => api.insertPageBreak() },
      { id: "insert-toc", run: () => api.insertTOC() },
    ];
  }
  const cap = capabilitiesFor(doc.format);
  const editable = cap.canReplace;
  const commands: NativeMenuCommand[] = [];
  if (doc.format === "image" && onEditImageExternal)
    commands.push({ id: "edit-image-external", run: onEditImageExternal });
  if (cap.canSwitchView && doc.format === "html") {
    commands.push({
      id: "view-interactive",
      run: () => onChangeView("interactive"),
      checked: view === "interactive",
    });
    commands.push({
      id: "view-safe",
      run: () => onChangeView("preview"),
      checked: view === "preview",
    });
  }
  if (doc.format === "md" && !readOnly) {
    // The Markdown editor applies these; the menu just forwards the command id.
    const md = (id: string) => ({
      id,
      run: () => window.dispatchEvent(new CustomEvent(markdownFormatEvent(), { detail: id })),
    });
    commands.push(md("bold"), md("italic"), md("strikethrough"));
    commands.push(md("insert-link"), md("insert-table"), md("insert-image"));
  }
  if (cap.canSwitchView && doc.format === "md" && !readOnly)
    commands.push({
      id: "view-raw-source",
      run: () => onChangeView(toggledSourceView(view)),
      checked: view === "source",
    });
  if (cap.canSwitchView && doc.format === "mdx" && !readOnly) {
    commands.push({
      id: "view-preview",
      run: () => onChangeView("preview"),
      checked: view === "preview",
    });
    commands.push({
      id: "view-source",
      run: () => onChangeView("source"),
      checked: view === "source",
    });
  }
  if (editable) {
    commands.push({ id: "spellcheck", run: toggleSpellcheck, checked: spellcheck });
    commands.push({ id: "word-wrap", run: toggleWordWrap, checked: wordWrap });
  }
  return commands;
}

/** Which text-menu entries a document shows. `editable` is the text-editing gate (canReplace);
 *  Save and Save As follow the capability flags of the format. */
export interface TextMenuRules {
  saveable: boolean;
  saveAs: boolean;
  editable: boolean;
  viewSwitch: boolean;
  editImage: boolean;
  showEditMenu: boolean;
  showViewMenu: boolean;
  htmlModes: boolean;
  markdownSource: boolean;
  mdxModes: boolean;
}

/** Text + pdf menu visibility. The Edit menu and raw-source items are editing surfaces, hidden in
 *  Read; the HTML Interactive/Safe pair is a viewing control and stays. */
export function textMenuRules(doc: LoadedDocument, readOnly: boolean): TextMenuRules {
  // Text-only Edit menu: image is saveable but edits in its own viewer shell, so canReplace
  // (txt/md/mdx/html) is the right gate here, not canEdit.
  const cap = capabilitiesFor(doc.format);
  const editable = cap.canReplace;
  const viewSwitch = cap.canSwitchView;
  return {
    saveable: cap.canEdit,
    saveAs: cap.canSaveAs,
    editable,
    viewSwitch,
    editImage: doc.format === "image",
    showEditMenu: editable && !readOnly,
    showViewMenu: viewSwitch || editable,
    htmlModes: viewSwitch && doc.format === "html",
    markdownSource: viewSwitch && doc.format === "md" && !readOnly,
    mdxModes: viewSwitch && doc.format === "mdx" && !readOnly,
  };
}

/** A menu title with its Windows Alt-letter hint; macOS has none. */
export function altMenuTitle(label: string, letter: string): string {
  return isMac() ? label : `${label} (Alt+${letter})`;
}

/** Format and Insert are editing menus, so a Word document being read shows neither. */
export function docxMenuRules(readOnly: boolean): { editingMenus: boolean } {
  return { editingMenus: !readOnly };
}

/** Markdown and MDX keep the page/source segmented switch; other formats show none. */
export function usesPageSourceSwitch(format: LoadedDocument["format"]): boolean {
  return format === "md" || format === "mdx";
}

/** Only Markdown can show the page and its source side by side. */
export function hasSideBySideView(format: LoadedDocument["format"]): boolean {
  return format === "md";
}

/** Only an HTML document has the scripts switch. */
export function hasScriptsSwitch(format: LoadedDocument["format"]): boolean {
  return format === "html";
}

/** Which segment of the Markdown page/source switch is pressed. */
export function pageSourceSwitchStates(view: ViewMode): {
  sourceOpen: boolean;
  bothOn: boolean;
  pageOn: boolean;
} {
  const sourceOpen = view === "source";
  const bothOn = view === "both";
  return { sourceOpen, bothOn, pageOn: !sourceOpen && !bothOn };
}

/** The view a raw-source toggle moves to. */
export function toggledSourceView(view: ViewMode): ViewMode {
  return view === "source" ? "preview" : "source";
}

/** The switch stays in the same place while reading; raw source only shows while editing, so
 *  reading always marks the page side as current. */
export function effectiveSwitchView(view: ViewMode, readOnly: boolean): ViewMode {
  return readOnly ? "preview" : view;
}

/** Mirrors HtmlDocument's `mode` (view === "preview" ? Safe : Interactive) exactly, so the knob
 *  never disagrees with what the preview is actually doing. HTML's `view` is only ever
 *  "interactive" or "preview" (the source drawer is separate internal state), so
 *  `view !== "preview"` cleanly means scripts ON. */
export function htmlScriptsOn(view: ViewMode): boolean {
  return view !== "preview";
}

/** The view the scripts switch moves to when clicked. */
export function scriptsToggleTarget(view: ViewMode): ViewMode {
  return htmlScriptsOn(view) ? "preview" : "interactive";
}

/** Dispatches a document-level editor command (undo, redo) to the focused editor. */
export function dispatchDocumentEditorCommand(name: "undo" | "redo"): void {
  window.dispatchEvent(new Event(documentEvent(name), { cancelable: true }));
}

/** Runs a legacy execCommand edit action (cut, copy, paste) on the focused source editor. The menu
 *  items are focus-safe (onMouseDown), so the editor keeps focus + selection while the menu is used. */
export function execEditCommand(cmd: "cut" | "copy" | "paste"): void {
  document.execCommand(cmd);
}

/** Select All: the HTML document may take it for its own selection first, otherwise the focused
 *  editor selects everything. */
export function selectAllInDocument(format: LoadedDocument["format"]): void {
  if (format === "html") {
    const event = new Event(documentEvent("html-select-all"), { cancelable: true });
    window.dispatchEvent(event);
    if (event.defaultPrevented) return;
  }
  document.execCommand("selectAll");
}
