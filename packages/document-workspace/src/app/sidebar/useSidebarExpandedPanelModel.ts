// The expanded sidebar's rules: opening a folder-search hit, and the document-name search field.
import { useEffect, useRef, useState, type KeyboardEvent as ReactKeyboardEvent } from "react";
import { useDismiss } from "@rightkit/platform-ui/headless";
import { formatFromPath } from "@rightkit/document-core/documents/types";
import { explorerOpenFile } from "../../state/explorer.js";
import type { FolderSearchOptions } from "./search/folderSearchModel.js";
import {
  sameDisplayPath,
  setPendingSearchJump,
} from "./search/pendingSearchJump.js";

/** Markdown, MDX and HTML results open in Source, where the text editor shows the line. */
function needsSourceView(path: string): boolean {
  const format = formatFromPath(path);
  return format === "md" || format === "mdx" || format === "html";
}

export function useSidebarExpandedPanelModel({
  openPaths,
  onActivate,
  onOpenPath,
}: {
  openPaths: ReadonlySet<string>;
  onActivate: (path: string) => void;
  onOpenPath: (path: string) => void;
}) {
  // Open a search hit: queue the jump first (the editor may mount during activation), then open the
  // file the way the explorer does. An already-open file is activated under its own spelling.
  const openSearchMatch = (
    path: string,
    line: number,
    query: string,
    options: FolderSearchOptions,
  ) => {
    setPendingSearchJump({
      path,
      line,
      query,
      options,
      view: needsSourceView(path) ? "source" : "keep",
    });
    const openedPath = [...openPaths].find((open) => sameDisplayPath(open, path));
    if (openedPath !== undefined) onActivate(openedPath);
    else void explorerOpenFile(path).then(onOpenPath, () => onOpenPath(path));
  };
  const [searchOpen, setSearchOpen] = useState(false);
  const [searchQuery, setSearchQuery] = useState("");
  const searchInputRef = useRef<HTMLInputElement>(null);
  const searchButtonRef = useRef<HTMLButtonElement>(null);
  useEffect(() => {
    if (searchOpen) searchInputRef.current?.focus();
  }, [searchOpen]);
  const closeSearch = () => {
    setSearchOpen(false);
    setSearchQuery("");
    searchButtonRef.current?.focus();
  };
  // Escape in the search field closes it (bubble phase on the input; stops propagation as before).
  useDismiss(closeSearch, {
    enabled: searchOpen,
    escapeTarget: searchInputRef,
    outside: false,
    imeGuard: false,
  });
  const onSearchKeyDown = (event: ReactKeyboardEvent<HTMLInputElement>) => {
    if (event.key === "ArrowDown" || event.key === "Enter") {
      const first = event.currentTarget
        .closest("aside")
        ?.querySelector<HTMLButtonElement>("[data-vr-document-search-results] button");
      if (first) {
        event.preventDefault();
        if (event.key === "Enter") first.click();
        else first.focus();
      }
    }
  };
  return {
    openSearchMatch,
    searchOpen,
    setSearchOpen,
    searchQuery,
    setSearchQuery,
    searchInputRef,
    searchButtonRef,
    closeSearch,
    onSearchKeyDown,
  };
}
