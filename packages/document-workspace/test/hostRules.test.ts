// @vitest-environment jsdom
import { describe, expect, it } from "vitest";
import type { LoadedDocument } from "@rightkit/document-core/documents/types";
import { documentMenuKind, hasScriptsSwitch, hasSideBySideView } from "../src/app/documentMenuModel.js";
import { contentPlaneState, recentMenuRows } from "../src/app/shell/startPageModel.js";
import { recentRowState } from "../src/app/sidebar/explorer/useExplorerSectionsModel.js";
import { explorerRowState } from "../src/app/sidebar/explorer/useExplorerTreeModel.js";
import {
  flattenFolderSearchRows,
  groupFolderSearchHits,
} from "../src/app/sidebar/search/folderSearchModel.js";
import {
  encodingNotice,
  inactiveDocxToolbar,
  paneGatedProps,
} from "../src/app/useDocumentRouterTableModel.js";

const doc = (format: string) => ({ format, path: `/d/a.${format}` }) as LoadedDocument;

describe("menu and view rules", () => {
  it("picks the Word menus only with a mounted editor, and none for a web page", () => {
    const api = {} as NonNullable<Parameters<typeof documentMenuKind>[1]>;
    expect(documentMenuKind(doc("docx"), api)).toEqual({ kind: "docx", api });
    expect(documentMenuKind(doc("docx"), null).kind).toBe("text");
    expect(documentMenuKind(doc("web"), api).kind).toBe("none");
    expect(documentMenuKind(doc("txt"), null).kind).toBe("text");
  });

  it("offers side by side for Markdown only and the scripts switch for HTML only", () => {
    expect(["md", "mdx", "html"].map((f) => hasSideBySideView(doc(f).format))).toEqual([true, false, false]);
    expect(["md", "mdx", "html"].map((f) => hasScriptsSwitch(doc(f).format))).toEqual([false, false, true]);
  });

  it("warns about a lossy decode or a kept non-UTF-8 encoding in text documents", () => {
    expect(encodingNotice({ lossy: true, encoding: "UTF-8" }, true)).toBe("lossy");
    expect(encodingNotice({ encoding: "windows-1252" }, true)).toBe("detected");
    expect(encodingNotice({ encoding: "UTF-8" }, true)).toBeNull();
    expect(encodingNotice({}, true)).toBeNull();
    expect(encodingNotice({ lossy: true, encoding: "windows-1252" }, false)).toBeNull();
  });
});

describe("active pane gating", () => {
  const props = {
    contentScrollRef: { current: null },
    onContentScroll: () => {},
    onDocumentWheel: () => {},
    setDocxMenu: () => {},
    setPdfPrint: () => {},
    setMarkdownExport: () => {},
    onPdfViewState: () => {},
    findBarEl: "bar",
    findMode: "find" as const,
    canReplaceSearch: true,
    toggleFind: () => {},
  };

  it("gives an inactive pane nothing that publishes or scrolls", () => {
    const { scroll, router } = paneGatedProps({ isActive: false, markdownOwnsScroll: false }, props);
    expect(scroll).toEqual({ ref: undefined, onScroll: undefined, onWheelCapture: undefined });
    expect(router.onDocxToolbar).toBe(inactiveDocxToolbar);
    expect([router.findBar, router.findMode, router.onRequestReplace, router.markdownScrollRef]).toEqual(
      [undefined, undefined, undefined, undefined],
    );
  });

  it("lets an active Markdown page own the scroll, not its pane", () => {
    const { scroll, router } = paneGatedProps({ isActive: true, markdownOwnsScroll: true }, props);
    expect(scroll).toEqual({ ref: undefined, onScroll: undefined, onWheelCapture: props.onDocumentWheel });
    expect(router.markdownScrollRef).toBe(props.contentScrollRef);
    expect(router.onDocxToolbar).toBe(props.setDocxMenu);
  });

  it("gives any other active pane the scroll ref", () => {
    const { scroll, router } = paneGatedProps({ isActive: true, markdownOwnsScroll: false }, props);
    expect(scroll).toEqual({
      ref: props.contentScrollRef,
      onScroll: props.onContentScroll,
      onWheelCapture: props.onDocumentWheel,
      "data-document-scroll": "",
    });
    expect(router.markdownScrollRef).toBeUndefined();
  });
});

describe("screen and row state", () => {
  it("shows the restore indicator only once restore has made tabs", () => {
    expect(contentPlaneState(doc("txt"), true, [1])).toBe("document");
    expect(contentPlaneState(null, true, [1])).toBe("restoring");
    expect(contentPlaneState(null, true, [])).toBe("start");
    expect(contentPlaneState(null, false, [1])).toBe("start");
  });

  it("caps the sidebar's Recent menu at 12", () => {
    const recents = Array.from({ length: 20 }, (_, i) => ({ token: String(i) })) as Parameters<
      typeof recentMenuRows
    >[0];
    expect(recentMenuRows(recents)).toHaveLength(12);
  });

  it("marks an open file that is not the selected one, and keeps one tab stop", () => {
    const view = {
      expanded: new Set(["/d"]),
      activePath: "/d/a",
      openPaths: new Set(["/d/a", "/d/b"]),
      focusPath: null,
      firstPath: "/d",
    };
    expect(explorerRowState({ path: "/d", name: "d", kind: "dir" }, view)).toEqual({
      expanded: true,
      selected: false,
      open: false,
      tabbed: true,
    });
    expect(explorerRowState({ path: "/d/a", name: "a", kind: "file" }, view).open).toBe(false);
    expect(explorerRowState({ path: "/d/b", name: "b", kind: "file" }, view).open).toBe(true);
    const entry = { displayPath: "/d/b" } as Parameters<typeof recentRowState>[0];
    expect(recentRowState(entry, "/d/b", view.openPaths)).toEqual({ selected: true, open: false });
    expect(recentRowState(entry, null, view.openPaths)).toEqual({ selected: false, open: true });
  });

  it("numbers grouped search matches in the flat keyboard order", () => {
    const match = (line: number) => ({ line, text: "x", start: 0, end: 1 });
    const hits = [
      { path: "/d/a", matches: [match(1), match(2)] },
      { path: "/d/b", matches: [match(3)] },
    ];
    const flat = flattenFolderSearchRows(hits);
    for (const group of groupFolderSearchHits(hits))
      for (const { match: m, index } of group.matches)
        expect(flat[index]).toEqual({ path: group.path, match: m });
  });
});
