import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import { useWorkspaceSearch } from "@rightkit/agent-ui-hooks/hooks/useWorkspaceSearch";
import type { DaemonConfig } from "@rightkit/agent-ui-core/lib/types/settings-plugins";
import type { WorkspaceSearchHit } from "@rightkit/agent-ui-core/lib/types/workspace-files";

const SEARCH_DELAY_MS = 180;
const SEARCH_LIMIT = 500;

export interface SearchFileGroup {
  path: string;
  name: string;
  hits: WorkspaceSearchHit[];
  hasPathMatch: boolean;
}

export function highlightMatch(
  line: string,
  startChar: number,
  endChar: number,
): { before: string; match: string; after: string } {
  return {
    before: line.slice(0, startChar),
    match: line.slice(startChar, endChar),
    after: line.slice(endChar),
  };
}

export function debounce<T extends (...args: never[]) => void>(fn: T, ms: number): T {
  let timer: ReturnType<typeof setTimeout> | null = null;
  const debounced = (...args: Parameters<T>) => {
    if (timer) clearTimeout(timer);
    timer = setTimeout(() => fn(...args), ms);
  };
  return debounced as T;
}

export function groupSearchHits(hits: WorkspaceSearchHit[]): SearchFileGroup[] {
  const groups = new Map<string, SearchFileGroup>();
  for (const hit of hits) {
    const existing = groups.get(hit.path);
    if (existing) {
      existing.hits.push(hit);
      existing.hasPathMatch ||= hit.kind === "file";
      continue;
    }
    groups.set(hit.path, {
      path: hit.path,
      name: hit.name,
      hits: [hit],
      hasPathMatch: hit.kind === "file",
    });
  }
  return [...groups.values()];
}

/** Workspace search: debounced query, grouped hits, collapsed files and retry. */
export function useSearchPanel({ config, workspaceRoot }: { config: DaemonConfig | null; workspaceRoot: string }) {
  const [query, setQuery] = useState("");
  const [debouncedQuery, setDebouncedQuery] = useState("");
  const [collapsedFiles, setCollapsedFiles] = useState<Set<string>>(new Set());
  const [requestNonce, setRequestNonce] = useState(0);
  const inputRef = useRef<HTMLInputElement | null>(null);

  useEffect(() => {
    inputRef.current?.focus();
  }, []);

  useEffect(() => {
    const timer = window.setTimeout(() => setDebouncedQuery(query.trim()), SEARCH_DELAY_MS);
    return () => window.clearTimeout(timer);
  }, [query]);

  const requestId = debouncedQuery
    ? `search-panel:${requestNonce}:${workspaceRoot}:${debouncedQuery}`
    : undefined;
  const search = useWorkspaceSearch({
    config,
    workspaceRoot,
    query: debouncedQuery,
    kind: "all",
    limit: SEARCH_LIMIT,
    requestId,
  });
  const groups = useMemo(() => groupSearchHits(search.hits), [search.hits]);
  const hasQuery = query.trim().length > 0;
  const isDebouncing = query.trim() !== debouncedQuery;
  const isSearching = hasQuery && (isDebouncing || search.status === "loading");

  const toggleCollapse = useCallback((path: string) => {
    setCollapsedFiles((previous) => {
      const next = new Set(previous);
      if (next.has(path)) next.delete(path);
      else next.add(path);
      return next;
    });
  }, []);

  const retry = useCallback(() => {
    setRequestNonce((nonce) => nonce + 1);
  }, []);

  return {
    query,
    setQuery,
    debouncedQuery,
    collapsedFiles,
    inputRef,
    search,
    groups,
    hasQuery,
    isSearching,
    toggleCollapse,
    retry,
    resultLimit: SEARCH_LIMIT,
  };
}
