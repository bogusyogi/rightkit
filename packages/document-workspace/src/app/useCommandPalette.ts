import { useMemo } from "react";
import { capabilitiesFor } from "../documents/capabilities.js";
import { displayTitle, type LoadedDocument, type ViewMode } from "@rightkit/document-core/documents/types";
import { documentThemes } from "@rightkit/document-core/settings/appearance";
import type { FileEntry } from "../state/library.js";
import type { Settings } from "@rightkit/document-core/settings/settings";
import type { DocxMenuApi } from "@rightkit/docx-editor/documents/docx/menuApi";

/** What each command carries besides `command`, `key` and `run`. */
export interface PaletteCommandData {
  tab: { path: string; format: LoadedDocument["format"]; title: string };
  recent: { title: string };
  new: Record<never, never>;
  open: Record<never, never>;
  "open-url": Record<never, never>;
  reopen: Record<never, never>;
  settings: Record<never, never>;
  shortcuts: Record<never, never>;
  contrast: { high: boolean };
  wrap: { on: boolean };
  theme: { themeId: string };
  "copy-contents": Record<never, never>;
  "copy-rendered": Record<never, never>;
  "copy-as-markdown": Record<never, never>;
  duplicate: Record<never, never>;
  "export-html": Record<never, never>;
  "export-txt": Record<never, never>;
  "toggle-edit": { editing: boolean };
  save: Record<never, never>;
  saveas: Record<never, never>;
  "save-as-pdf": Record<never, never>;
  print: Record<never, never>;
  "view-interactive": Record<never, never>;
  "view-safe": Record<never, never>;
  "view-preview": Record<never, never>;
  "view-source": Record<never, never>;
}

export type PaletteCommandId = keyof PaletteCommandData;

/** One available command: which it is, its data and what it does. The host words and orders them. */
export type PaletteEntry<K extends PaletteCommandId = PaletteCommandId> = {
  [P in K]: {
    command: P;
    /** Unique id of the palette row. */
    key: string;
    run: () => void;
  } & PaletteCommandData[P];
}[K];

interface PaletteDeps {
  openDocs: LoadedDocument[];
  recents: FileEntry[];
  active: LoadedDocument | null;
  activeEditable: boolean;
  editing: boolean;
  toggleEdit: () => void;
  titleFor: (doc: LoadedDocument) => string;
  activate: (path: string) => void | Promise<void>;
  openRecent: (entry: FileEntry) => undefined | Promise<unknown>;
  newDocument: () => void;
  onOpenDialog: () => void | Promise<void>;
  onOpenUrl: () => void;
  onSave: (doc: LoadedDocument) => undefined | Promise<unknown>;
  onSaveAs: (doc: LoadedDocument) => undefined | Promise<unknown>;
  onPrint: (doc: LoadedDocument | null) => void;
  onSaveAsPdf: (doc: LoadedDocument | null) => void;
  docxMenu: DocxMenuApi | null;
  onChangeView: (next: ViewMode) => void | Promise<void>;
  settings: Settings;
  update: (patch: Partial<Settings>) => void;
  openSettings: () => void;
  reopenClosed: () => void;
  showHelp: () => void;
  /** Copy the active document's text (text-like formats only); null/undefined hides the command. */
  copyContents: (() => void) | null;
  /** Export the active Markdown doc to HTML / plain text; null hides the commands. */
  exportMarkdown: ((target: "html" | "txt") => void) | null;
  /** Copy the active Markdown's RENDERED output to the clipboard (rich HTML + text); null hides it. */
  copyRendered: (() => void) | null;
  /** Copy a PDF/DOCX converted to Markdown; null hides it. */
  copyAsMarkdown: (() => void) | null;
  /** Duplicate the active text doc into a new unsaved draft; null hides the command. */
  duplicate: (() => void) | null;
}

/**
 * Command-palette entries: open tabs + recents + context-aware commands. Routes through the
 * existing document handlers — the palette is just a uniform, cross-format way to reach them.
 * Format-specific commands (save/print/view) gate on `capabilitiesFor`, not ad-hoc format checks.
 */
export function useCommandPalette(d: PaletteDeps): PaletteEntry[] {
  const {
    openDocs,
    recents,
    active,
    activeEditable,
    editing,
    toggleEdit,
    titleFor,
    activate,
    openRecent,
    newDocument,
    onOpenDialog,
    onOpenUrl,
    onSave,
    onSaveAs,
    onPrint,
    onSaveAsPdf,
    docxMenu,
    onChangeView,
    settings,
    update,
    openSettings,
    reopenClosed,
    showHelp,
    copyContents,
    exportMarkdown,
    copyRendered,
    copyAsMarkdown,
    duplicate,
  } = d;
  return useMemo<PaletteEntry[]>(() => {
    const tabItems: PaletteEntry[] = openDocs.map((doc) => ({
      command: "tab",
      key: `tab:${doc.path}`,
      path: doc.path,
      format: doc.format,
      title: titleFor(doc),
      run: () => void activate(doc.path),
    }));
    const recentItems: PaletteEntry[] = recents.map((r) => ({
      command: "recent",
      key: `recent:${r.token}`,
      title: displayTitle(r.displayName),
      run: () => void openRecent(r),
    }));
    const cmds: PaletteEntry[] = [
      { command: "new", key: "cmd:new", run: newDocument },
      { command: "open", key: "cmd:open", run: () => void onOpenDialog() },
      { command: "open-url", key: "cmd:open-url", run: onOpenUrl },
      { command: "reopen", key: "cmd:reopen", run: reopenClosed },
      { command: "settings", key: "cmd:settings", run: openSettings },
      { command: "shortcuts", key: "cmd:shortcuts", run: showHelp },
      {
        command: "contrast",
        key: "cmd:contrast",
        high: settings.contrast === "high",
        run: () => update({ contrast: settings.contrast === "high" ? "normal" : "high" }),
      },
      {
        command: "wrap",
        key: "cmd:wrap",
        on: settings.wordWrap,
        run: () => update({ wordWrap: !settings.wordWrap }),
      },
      ...documentThemes().map(
        ({ id }): PaletteEntry => ({
          command: "theme",
          key: `cmd:theme-${id}`,
          themeId: id,
          run: () => update({ themeId: id }),
        }),
      ),
    ];
    if (active) {
      const c = capabilitiesFor(active.format);
      if (copyContents)
        cmds.push({ command: "copy-contents", key: "cmd:copy-contents", run: copyContents });
      if (copyRendered)
        cmds.push({ command: "copy-rendered", key: "cmd:copy-rendered", run: copyRendered });
      if (copyAsMarkdown)
        cmds.push({ command: "copy-as-markdown", key: "cmd:copy-as-markdown", run: copyAsMarkdown });
      if (duplicate) cmds.push({ command: "duplicate", key: "cmd:duplicate", run: duplicate });
      if (exportMarkdown) {
        cmds.push({ command: "export-html", key: "cmd:export-html", run: () => exportMarkdown("html") });
        cmds.push({ command: "export-txt", key: "cmd:export-txt", run: () => exportMarkdown("txt") });
      }
      if (activeEditable) {
        cmds.push({ command: "toggle-edit", key: "cmd:toggle-edit", editing, run: toggleEdit });
        cmds.push({
          command: "save",
          key: "cmd:save",
          run: () => (active.format === "docx" ? void docxMenu?.save() : void onSave(active)),
        });
      }
      if (c.canSaveAs) {
        cmds.push({ command: "saveas", key: "cmd:saveas", run: () => void onSaveAs(active) });
      }
      if (c.canPrintInApp && active.format !== "pdf")
        cmds.push({ command: "save-as-pdf", key: "cmd:save-as-pdf", run: () => onSaveAsPdf(active) });
      if (c.canPrintInApp)
        cmds.push({ command: "print", key: "cmd:print", run: () => onPrint(active) });
      else if (active.format === "docx")
        cmds.push({ command: "print", key: "cmd:print", run: () => void docxMenu?.print() });
      if (c.canSwitchView) {
        if (active.format === "html") {
          cmds.push({
            command: "view-interactive",
            key: "cmd:view-interactive",
            run: () => void onChangeView("interactive"),
          });
          cmds.push({ command: "view-safe", key: "cmd:view-safe", run: () => void onChangeView("preview") });
        } else {
          cmds.push({
            command: "view-preview",
            key: "cmd:view-preview",
            run: () => void onChangeView("preview"),
          });
          cmds.push({
            command: "view-source",
            key: "cmd:view-source",
            run: () => void onChangeView("source"),
          });
        }
      }
    }
    return [...tabItems, ...recentItems, ...cmds];
  }, [
    openDocs,
    recents,
    active,
    activeEditable,
    editing,
    toggleEdit,
    titleFor,
    activate,
    openRecent,
    newDocument,
    onOpenDialog,
    onOpenUrl,
    onSave,
    onSaveAs,
    onPrint,
    onSaveAsPdf,
    docxMenu,
    onChangeView,
    settings,
    update,
    openSettings,
    reopenClosed,
    showHelp,
    copyContents,
    exportMarkdown,
    duplicate,
    copyRendered,
    copyAsMarkdown,
  ]);
}
