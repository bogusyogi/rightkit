// What an explorer row's context menu offers, and what each action does.
import { toast, useLatest } from "@rightkit/platform-ui/headless";
import { useMemo } from "react";
import type { MenuItem } from "@rightkit/react-shell/react";
import { explorerOpenFile, explorerReveal } from "../../../state/explorer.js";
import { grantKnownFileToken, revealInFileExplorer } from "@rightkit/document-core/state/tauriBridge";
import { errorMessage } from "@rightkit/document-core/state/errors";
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

export type ExplorerRowMenuActionId = "open" | "search" | "reveal" | "pin" | "copy-path";

/** A menu item without its words; the host labels it by id. */
export type ExplorerRowMenuEntry = Omit<MenuItem, "id" | "label"> & { id: ExplorerRowMenuActionId };

export function useExplorerRowMenuModel({
  menu,
  onTogglePin,
  onTogglePinDir,
  unavailableMessage,
}: {
  menu: ExplorerRowMenuState;
  onTogglePin: (path: string) => void;
  onTogglePinDir: (path: string, label: string) => void;
  /** Shown when a row to be pinned can no longer be granted. */
  unavailableMessage: string;
}) {
  // Callbacks (and menu.onOpen) change identity per render; items must not (exitMs treats a new
  // items identity as a re-open), so run() reads the latest through a ref.
  const cb = useLatest({ onOpen: menu.onOpen, onSearch: menu.onSearch, onTogglePin, onTogglePinDir, unavailableMessage });
  const { target, name, pinned } = menu;
  const hasOpen = !!menu.onOpen;
  const hasSearch = !!menu.onSearch;
  const entries = useMemo<ExplorerRowMenuEntry[]>(() => {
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
          if (!file) throw new Error(cb.current.unavailableMessage);
          await cb.current.onTogglePin(file);
        }
      } catch (error) {
        toast(errorMessage(error), "error");
      }
    }
    return [
      ...(hasOpen ? [{ id: "open" as const, run: () => cb.current.onOpen?.() }] : []),
      ...(hasSearch ? [{ id: "search" as const, run: () => cb.current.onSearch?.() }] : []),
      {
        id: "reveal",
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
              id: "pin" as const,
              run: togglePin,
            },
          ]
        : []),
      {
        id: "copy-path", separatorBefore: true,
        disabled: !path,
        run: () => { if (path) return copyText(path); },
      },
    ];
  }, [cb, hasOpen, hasSearch, target, name, pinned]);
  return { entries };
}
