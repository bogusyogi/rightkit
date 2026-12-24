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
    notices: {
      cancelled: hasQuery && search.status === "cancelled",
      capped: hasQuery && search.status === "ready" && Boolean(search.truncated),
      empty: hasQuery && !isSearching && search.status === "ready" && groups.length === 0,
    },
  };
}

/** Which status line a workspace search shows. */
export function searchStatusKind(
  connected: boolean,
  workspaceRoot: string,
  hasQuery: boolean,
  isSearching: boolean,
  status: string,
) {
  if (!connected) return "disconnected";
  if (!workspaceRoot.trim()) return "noWorkspace";
  if (!hasQuery) return "idle";
  if (isSearching) return "searching";
  if (status === "error") return "error";
  if (status === "cancelled") return "cancelled";
  return "results";
}

/** Content hits in one file's group; a path match is not counted. */
export function contentHitCount(hits: readonly { kind: string }[]): number {
  return hits.filter((hit) => hit.kind === "content").length;
}

/** Where the query first occurs in the snippet, ignoring case; -1 for no query or no match. */
export function matchStart(snippet: string, query: string): number {
  return query ? snippet.toLocaleLowerCase().indexOf(query.toLocaleLowerCase()) : -1;
}

/** A file's match count, or null when only its path matched. */
export function groupMatchCount(group: { hits: readonly { kind: string }[]; hasPathMatch: boolean }): number | null {
  const count = contentHitCount(group.hits);
  return count === 0 && group.hasPathMatch ? null : count;
}

/** A hit's line and the text shown for it: a path match shows the path and has no line. */
export function searchHitRow(hit: Pick<WorkspaceSearchHit, "kind" | "line" | "path" | "snippet">): {
  line: number | null;
  text: string;
} {
  return {
    line: hit.kind === "content" ? hit.line : null,
    text: hit.kind === "file" ? hit.path : hit.snippet,
  };
}
