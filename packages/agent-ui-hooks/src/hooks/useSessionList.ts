import { useEffect, useMemo, useState } from "react";
import { searchSessions } from "@rightkit/agent-ui-core/lib/daemon";
import type { SessionSearchHit } from "@rightkit/agent-ui-core/lib/daemon";
import type { DaemonConfig, SessionRow } from "@rightkit/agent-ui-core/lib/types";
import { registerShortcut } from "@rightkit/agent-ui-core/lib/shortcuts/dispatcher";
import { visibleWorkspacePaths } from "@rightkit/agent-ui-core/lib/utils";
import { isPlaceholderSessionTitle } from "@rightkit/agent-ui-core/lib/sessionTitle";

interface UseSessionListOptions {
  config: DaemonConfig | null;
  initialSelectedId: string | null;
  formatError: (error: unknown, fallback: string) => string;
  onStatus: (status: string) => void;
}

export function useSessionList({
  config,
  initialSelectedId,
  formatError,
  onStatus,
}: UseSessionListOptions) {
  const [sessions, setSessions] = useState<SessionRow[]>([]);
  const [selectedId, setSelectedId] = useState<string | null>(initialSelectedId);
  const [sessionSearch, setSessionSearch] = useState("");
  const [sessionSearchHits, setSessionSearchHits] = useState<SessionSearchHit[]>([]);
  const [sessionSearchResultsFor, setSessionSearchResultsFor] = useState("");
  const [sessionSearchPending, setSessionSearchPending] = useState(false);

  const currentSearchHits = useMemo(
    () =>
      sessionSearch.trim() && sessionSearchResultsFor === sessionSearch.trim()
        ? sessionSearchHits
        : [],
    [sessionSearch, sessionSearchHits, sessionSearchResultsFor],
  );

  const uniqueWorkspaces = useMemo(
    () => visibleWorkspacePaths(sessions.map((session) => session.workspaceRoot)),
    [sessions],
  );

  const sidebarSessions = useMemo(() => {
    const searching = sessionSearch.trim() !== "";
    return visibleSidebarSessions(
      searching ? sessionRowsForSearch(currentSearchHits, sessions, sessionSearch) : sessions,
      selectedId,
      searching,
    );
  }, [currentSearchHits, selectedId, sessionSearch, sessions]);
  const sessionSearchSnippets = useMemo(
    () => sessionSearchSnippetsBySession(currentSearchHits),
    [currentSearchHits],
  );

  const selected = useMemo(
    () =>
      sessions.find((session) => session.id === selectedId) ??
      sidebarSessions.find((session) => session.id === selectedId) ??
      visibleSidebarSessions(sessions)[0] ??
      null,
    [selectedId, sessions, sidebarSessions],
  );

  useEffect(() => {
    if (!config) {
      setSessionSearchHits([]);
      setSessionSearchResultsFor("");
      setSessionSearchPending(false);
      return;
    }
    const q = sessionSearch.trim();
    if (!q) {
      setSessionSearchHits([]);
      setSessionSearchResultsFor("");
      setSessionSearchPending(false);
      return;
    }
    let cancelled = false;
    setSessionSearchPending(true);
    const timer = window.setTimeout(() => {
      void searchSessions(config, q, 30)
        .then((hits) => {
          if (!cancelled) {
            setSessionSearchHits(hits);
            setSessionSearchResultsFor(q);
          }
        })
        .catch((err) => {
          if (!cancelled) onStatus(formatError(err, "Session search failed"));
        })
        .finally(() => {
          if (!cancelled) setSessionSearchPending(false);
        });
    }, 250);
    return () => {
      cancelled = true;
      window.clearTimeout(timer);
    };
  }, [config, formatError, onStatus, sessionSearch]);

  useEffect(() => {
    if (selected && selected.id !== selectedId) setSelectedId(selected.id);
  }, [selected, selectedId]);

  useEffect(
    () =>
      registerShortcut({
        id: "sessions.select_nth",
        chord: "ctrl+digit",
        label: "Select visible session by number",
        hidden: true,
        ignoreExtraModifiers: true,
        allowComposing: true,
        allowDefaultPrevented: true,
        run: (event) => {
          const n = Number(event.key);
          const visibleSession = n >= 1 && n <= 9 ? sidebarSessions[n - 1] : undefined;
          if (!visibleSession) return false;
          setSelectedId(visibleSession.id);
          return true;
        },
      }),
    [sidebarSessions],
  );

  return {
    sessions,
    setSessions,
    selected,
    selectedId,
    setSelectedId,
    sessionSearch,
    setSessionSearch,
    sessionSearchPending,
    sessionSearchSnippets,
    sidebarSessions,
    uniqueWorkspaces,
  };
}

export function sessionRowsForSearch(
  hits: SessionSearchHit[],
  sessions: SessionRow[],
  query: string,
) {
  const byId = new Map(sessions.map((session) => [session.id, session]));
  const rows: SessionRow[] = [];
  const seen = new Set<string>();

  for (const hit of hits) {
    const existing = byId.get(hit.sessionId);
    if (!existing && !hit.title.trim()) continue;
    const row =
      existing ??
      ({
        id: hit.sessionId,
        title: hit.title || hit.sessionId,
        model: "history",
        workspaceRoot: "Search results",
        createdAt: "",
        updatedAt: "",
        status: "dormant",
        hasHistory: true,
      } satisfies SessionRow);
    if (!seen.has(row.id)) {
      rows.push(row);
      seen.add(row.id);
    }
  }

  const localQuery = query.trim().toLowerCase();
  for (const session of sessions) {
    if (seen.has(session.id)) continue;
    if (
      session.title.toLowerCase().includes(localQuery) ||
      session.workspaceRoot.toLowerCase().includes(localQuery)
    ) {
      rows.push(session);
      seen.add(session.id);
    }
  }

  return rows;
}

function readableSnippet(raw: string) {
  const plain = (text: string) =>
    text
      .replaceAll("\u0001", "")
      .replaceAll("\u0002", "")
      .replace(/\\[nrt]/g, " ")
      .replace(/\\(["\\/])/g, "$1")
      .replace(/\s+/g, " ")
      .trim();
  if (!/"[A-Za-z_]+"\s*:/.test(raw)) return plain(raw);
  const strings = raw.match(/(?:[^"\\]|\\.)+/g) ?? [];
  const marks = (part: string) => part.split("\u0001").length;
  const best = strings.reduce((top, part) => (marks(part) > marks(top) ? part : top), "");
  const text = /"text"\s*:\s*"((?:[^"\\]|\\.)*)/.exec(raw)?.[1];
  return plain(best || text || "");
}

export function sessionSearchSnippetsBySession(hits: SessionSearchHit[]) {
  const snippets = new Map<string, string[]>();
  for (const hit of hits) {
    const snippet = readableSnippet(hit.snippet);
    if (!snippet) continue;
    const existing = snippets.get(hit.sessionId) ?? [];
    existing.push(snippet);
    snippets.set(hit.sessionId, existing);
  }
  return snippets;
}

export function visibleSidebarSessions(
  rows: SessionRow[],
  selectedId: string | null = null,
  includeArchived = false,
) {
  return rows.filter((row) => {
    if (row.id === "default" || row.parentSessionId) return false;
    if (!includeArchived && isArchivedSession(row)) return false;
    if (row.id === selectedId) return true;
    return (
      (row.hasHistory !== false || (row.driverKind ?? "native") !== "native") &&
      !(isPlaceholderSessionTitle(row.title) && !row.preview?.trim())
    );
  });
}

function isArchivedSession(row: SessionRow) {
  const tags = row.tags ?? [];
  if (tags.includes("archived") || tags.includes("archive")) return true;
  return (row.status ?? "").toLowerCase() === "archived";
}
