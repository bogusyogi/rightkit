import { useListNavigation } from "@rightkit/platform-ui/headless";
import { useEffect, useMemo, useState } from "react";
import { postWorkspaceSearch } from "@rightkit/agent-ui-core/lib/daemon/workspace-files";
import type { DaemonConfig } from "@rightkit/agent-ui-core/lib/types/settings-plugins";
import type { WorkspaceEntry } from "@rightkit/agent-ui-core/lib/types/workspace-files";
import { useWorkspaceStore } from "@rightkit/agent-ui-core/state/workspaceStore";

const MAX_VISIBLE = 64;

/**
 * File picker by workspace path: case-insensitive substring filter and keyboard cursor. It offers the
 * files of the folders read so far; with `search`, a typed query also asks the daemon for the rest.
 */
export function useQuickOpen(
  entries: WorkspaceEntry[],
  onPick: (path: string) => void,
  search?: { config: DaemonConfig | null | undefined; workspaceRoot: string },
) {
  const [query, setQuery] = useState("");
  const expanded = useWorkspaceStore((state) => state.expanded);
  const [found, setFound] = useState<{ query: string; paths: string[] }>({ query: "", paths: [] });
  const config = search?.config;
  const workspaceRoot = search?.workspaceRoot;
  const normalized = query.trim().toLowerCase();

  useEffect(() => {
    if (!config || !workspaceRoot || !normalized) return;
    const controller = new AbortController();
    const timer = setTimeout(() => {
      void postWorkspaceSearch(config, { workspaceRoot, query: normalized, kind: "file" }, { signal: controller.signal })
        .then(({ hits }) => {
          if (controller.signal.aborted) return;
          setFound({ query: normalized, paths: hits.filter((hit) => hit.kind === "file").map((hit) => hit.path) });
        })
        .catch(() => undefined);
    }, 150);
    return () => {
      clearTimeout(timer);
      controller.abort();
    };
  }, [config, workspaceRoot, normalized]);

  const candidates = useMemo(() => {
    const loaded = [...entries, ...Object.values(expanded).flatMap((folder) => folder.entries)];
    return [...new Set(loaded.filter((entry) => entry.kind === "file").map((entry) => entry.path))];
  }, [entries, expanded]);
  const filtered = useMemo(() => {
    if (!normalized) return candidates;
    const local = candidates.filter((candidate) => candidate.toLowerCase().includes(normalized));
    return found.query === normalized ? [...new Set([...local, ...found.paths])] : local;
  }, [candidates, found, normalized]);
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
