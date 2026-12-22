// Right-click / "…" context menu for explorer tree rows (locations, listing entries, pinned rows)
// and recent rows: Open, Reveal in Finder/File Explorer, Pin/Unpin, Copy Path.
// Same chrome as the document tab menu (SidebarDocumentMenu): the shell's ContextMenu with the
// glass panel and compact rows.
import { toast, useLatest } from "@rightkit/platform-ui/headless";
import { useMemo } from "react";
import { ContextMenu, type MenuItem } from "@rightkit/react-shell/react";
import { explorerOpenFile, explorerReveal } from "../../../state/explorer.js";
import { grantKnownFileToken, revealInFileExplorer } from "@rightkit/document-core/state/tauriBridge";
import { errorMessage } from "@rightkit/document-core/state/errors";
import { isMac } from "@rightkit/document-core/platform";
import { compactMenuItemClass, menuPanelClass } from "../SidebarPrimitives.js";
import { copyText } from "../SidebarPathUtils.js";

export interface ExplorerRowMenuState {
  x: number;
  y: number;
  name: string;
  target:
    | { kind: "recent"; token: string; displayPath?: string }
    | { kind: "file" | "dir" | "other"; path: string };
  pinned: boolean;
  /** "Open" handler — expand for dirs, open/activate for files. Absent for "other" rows. */
  onOpen?: () => void;
  /** "Search in this folder" — present for folder rows only. */
  onSearch?: () => void;
}

export function ExplorerRowMenu({
  menu,
  onClose,
  onTogglePin,
  onTogglePinDir,
}: {
  menu: ExplorerRowMenuState;
  onClose: () => void;
  onTogglePin: (path: string) => void;
  onTogglePinDir: (path: string, label: string) => void;
}) {
  // Callbacks (and menu.onOpen) change identity per render; items must not (exitMs treats a new
  // items identity as a re-open), so run() reads the latest through a ref.
  const cb = useLatest({ onOpen: menu.onOpen, onSearch: menu.onSearch, onTogglePin, onTogglePinDir });
  const { target, name, pinned } = menu;
  const hasOpen = !!menu.onOpen;
  const hasSearch = !!menu.onSearch;
  const items = useMemo<MenuItem[]>(() => {
    const path = target.kind === "recent" ? target.displayPath : target.path;
    async function togglePin() {
      try {
        if (target.kind === "dir") {
          await cb.current.onTogglePinDir(target.path, name);
        } else {
          // A listed file carries no grant yet, so pinning grants it first (as opening does).
          const file =
            target.kind === "recent"
              ? await grantKnownFileToken(target.token)
              : await explorerOpenFile(target.path);
          if (!file) throw new Error("This file is no longer available.");
          await cb.current.onTogglePin(file);
        }
      } catch (error) {
        toast(errorMessage(error), "error");
      }
    }
    return [
      ...(hasOpen ? [{ id: "open", label: "Open", run: () => cb.current.onOpen?.() }] : []),
      ...(hasSearch
        ? [{ id: "search", label: "Search in this folder", run: () => cb.current.onSearch?.() }]
        : []),
      {
        id: "reveal",
        label: isMac() ? "Reveal in Finder" : "Reveal in File Explorer",
        disabled: !path,
        run: () => {
          if (!path) return;
          // Listed files have no grant, so they reveal through the grant-free OS reveal like dirs.
          const reveal = target.kind === "recent" ? revealInFileExplorer : explorerReveal;
          return reveal(path).catch((error) => toast(errorMessage(error), "error"));
        },
      },
      ...(target.kind !== "other"
        ? [
            {
              id: "pin",
              label: pinned ? "Unpin" : "Pin",
              run: togglePin,
            },
          ]
        : []),
      {
        id: "copy-path", label: "Copy Path", separatorBefore: true,
        disabled: !path,
        run: () => { if (path) return copyText(path); },
      },
    ];
  }, [cb, hasOpen, hasSearch, target, name, pinned]);

  return (
    <ContextMenu
      x={menu.x}
      y={menu.y}
      items={items}
      onClose={onClose}
      label={`${menu.name} options`}
      width={224}
      itemAs="button"
      showLead={false}
      renderItem={(item) => item.label}
      className={`${menuPanelClass} overflow-y-auto py-0.5`}
      scrimClassName="no-print"
      exitMs={80}
      exitClassName="vr-pop-exit"
      slots={{
        item: `${compactMenuItemClass} [&.is-active]:bg-ink/50 [&.is-active]:text-paper`,
        separator: "my-1 h-px bg-line",
      }}
    />
  );
}
