import { useRef, useState } from "react";
import type { PinEntry } from "../../state/library.js";
import { pathFolder } from "./SidebarPathUtils.js";

export type SidebarRailMenu = "new" | "recents";

export interface SidebarRailOptions {
  activePath: string | null | undefined;
  /** Show the full sidebar. */
  setOpen: (open: boolean) => void;
  onSearchFolder: (folder: string) => void;
  onOpenPath: (path: string) => void;
}

/** Searching the text of the folder the open document is in; there is none without a document. */
export function folderSearch(activePath: string | null | undefined, onSearchFolder: (folder: string) => void) {
  const folder = activePath ? pathFolder(activePath) : null;
  return {
    canSearchFolder: Boolean(folder),
    searchFolder(): boolean {
      if (!folder) return false;
      onSearchFolder(folder);
      return true;
    },
  };
}

/** The collapsed sidebar: its one open menu, and what a folder search or a pinned entry does. */
export function useSidebarRailModel({ activePath, setOpen, onSearchFolder, onOpenPath }: SidebarRailOptions) {
  const [menu, setMenu] = useState<SidebarRailMenu | null>(null);
  const anchorRef = useRef<HTMLElement | null>(null);
  const search = folderSearch(activePath, onSearchFolder);
  return {
    menu,
    anchorRef,
    toggleMenu(which: SidebarRailMenu, anchor: HTMLElement) {
      anchorRef.current = anchor;
      setMenu((open) => (open === which ? null : which));
    },
    closeMenu: () => setMenu(null),
    canSearchFolder: search.canSearchFolder,
    searchFolder() {
      if (search.searchFolder()) setOpen(true);
    },
    // A pinned folder needs the explorer to browse it; a file opens directly.
    openPinned(pin: Pick<PinEntry, "kind" | "path">) {
      if (pin.kind === "dir") setOpen(true);
      else onOpenPath(pin.path);
    },
  };
}
