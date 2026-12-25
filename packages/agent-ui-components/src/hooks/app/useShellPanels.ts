import { useCallback, useState } from "react";
import { useWorkspaceStore } from "@rightkit/agent-ui-core/state/workspaceStore";
import { relativeWorkspacePath } from "../../lib/shellLayout.js";

/** Open state of the shell's overlays. `?search=1` opens workspace search on load. */
export function useShellPanels() {
  const [worktreesOpen, setWorktreesOpen] = useState(false);
  const [shortcutsOpen, setShortcutsOpen] = useState(false);
  const [searchOpen, setSearchOpen] = useState(
    () => new URLSearchParams(window.location.search).get("search") === "1",
  );
  return {
    worktreesOpen,
    setWorktreesOpen,
    shortcutsOpen,
    setShortcutsOpen,
    searchOpen,
    setSearchOpen,
  };
}

/** Shows the runtime pane on its observability tab, where diagnostics are read. */
export function useOpenDiagnostics(
  openPane: (pane: "runtime") => void,
  runtime: { onRuntimeTab: (tab: "observability") => void },
) {
  return useCallback(() => {
    openPane("runtime");
    runtime.onRuntimeTab("observability");
  }, [openPane, runtime]);
}

/** The workspace file open in the Files dock, and the ways another surface puts one there. */
export function useWorkspaceFileReveal(
  workspaceRoot: string,
  openSurface: (surface: "files", tab: "files") => void,
) {
  const openedPath = useWorkspaceStore((state) => state.openedFilePath);
  const openFile = useWorkspaceStore((state) => state.openFile);
  /** Takes a path as a tool reports it and opens it relative to the workspace. */
  const revealPath = (path: string) => openFile(relativeWorkspacePath(path, workspaceRoot));
  return {
    openedPath,
    openFile,
    revealPath,
    showFile: (path: string) => {
      openFile(path);
      openSurface("files", "files");
    },
    showRevealedPath: (path: string) => {
      revealPath(path);
      openSurface("files", "files");
    },
  };
}
