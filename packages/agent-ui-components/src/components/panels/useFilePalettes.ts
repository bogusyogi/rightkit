import { useListNavigation } from "@rightkit/platform-ui/headless";
import { useMemo, useState } from "react";
import type { WorkspaceEntry } from "@rightkit/agent-ui-core/lib/types/workspace-files";
import { useWorkspaceStore } from "@rightkit/agent-ui-core/state/workspaceStore";

const MAX_VISIBLE = 64;

/** File picker over the entries already loaded: case-insensitive substring filter and keyboard cursor. */
export function useQuickOpen(entries: WorkspaceEntry[], onPick: (path: string) => void) {
  const [query, setQuery] = useState("");

  const candidates = useMemo(() => entries.map((entry) => entry.name), [entries]);
  const filtered = useMemo(() => {
    const normalized = query.trim().toLowerCase();
    if (!normalized) return candidates;
    return candidates.filter((candidate) => candidate.toLowerCase().includes(normalized));
  }, [candidates, query]);
  const visible = useMemo(() => filtered.slice(0, MAX_VISIBLE), [filtered]);

  const nav = useListNavigation({
    count: visible.length,
    resetKey: query,
    homeEnd: false,
    scrollIntoView: true,
    idPrefix: "quick-open",
    onActivate: (index) => {
      const pick = visible[index];
      if (pick) onPick(pick);
    },
  });

  return { query, setQuery, visible, nav };
}

/** The workspace's recently opened files as a keyboard menu. */
export function useRecentFiles(onPick: (path: string) => void) {
  const recents = useWorkspaceStore((state) => state.recents);
  const list = useMemo(() => recents ?? [], [recents]);

  const nav = useListNavigation({
    count: list.length,
    focusOwner: "list",
    role: "menu",
    activateKeys: ["Enter"],
    idPrefix: "recent-files",
    scrollIntoView: true,
    onActivate: (index) => {
      const pick = list[index];
      if (pick) onPick(pick.path);
    },
  });

  return { list, nav };
}
