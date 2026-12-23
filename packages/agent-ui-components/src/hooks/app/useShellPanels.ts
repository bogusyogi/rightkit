import { useState } from "react";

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
