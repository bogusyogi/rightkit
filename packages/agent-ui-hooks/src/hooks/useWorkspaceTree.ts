import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import { getWorkspaceTree, postWorkspaceTreeExpand } from "@rightkit/agent-ui-core/lib/daemon/workspace-files";
import type { DaemonConfig } from "@rightkit/agent-ui-core/lib/types/settings-plugins";
import type { WorkspaceEntry, WorkspaceTreeResponse } from "@rightkit/agent-ui-core/lib/types/workspace-files";
import { useWorkspaceStore } from "@rightkit/agent-ui-core/state/workspaceStore";

export type WorkspaceTreeStatus = "idle" | "loading" | "ready" | "unavailable" | "error";

export interface UseWorkspaceTreeOptions {
  config: DaemonConfig | null;
  workspaceRoot: string;
  path?: string;
  reloadToken?: number;
  force?: boolean;
}

export interface UseWorkspaceTreeResult {
  status: WorkspaceTreeStatus;
  entries: WorkspaceEntry[];
  truncated: boolean;
  lastKnown: boolean;
  reason: string | null;
  refresh: () => Promise<void>;
}

export function useWorkspaceTree({
  config,
  workspaceRoot,
  path = "",
  reloadToken = 0,
  force = false,
}: UseWorkspaceTreeOptions): UseWorkspaceTreeResult {
  const cached = useWorkspaceStore((state) =>
    state.workspaceRoot === workspaceRoot ? state.expanded[normalize(path)] : undefined,
  );
  const rememberPath = useWorkspaceStore((state) => state.rememberPath);
  const markPathLastKnown = useWorkspaceStore((state) => state.markPathLastKnown);
  const [status, setStatus] = useState<WorkspaceTreeStatus>(cached ? "ready" : "idle");
  const [reason, setReason] = useState<string | null>(null);
  const [entries, setEntries] = useState<WorkspaceEntry[]>(cached?.entries ?? []);
  const [truncated, setTruncated] = useState<boolean>(cached?.truncated ?? false);
  const [lastKnown, setLastKnown] = useState<boolean>(cached?.lastKnown ?? false);
  const inFlight = useRef<AbortController | null>(null);
  const fetched = useRef<{ config: unknown; key: string }>({ config: null, key: "" });

  const stablePath = useMemo(() => normalize(path), [path]);

  const refresh = useCallback(async () => {
    if (!config || !workspaceRoot.trim()) {
      setStatus("idle");
      setReason(null);
      setEntries([]);
      setLastKnown(false);
      return;
    }
    inFlight.current?.abort();
    const controller = new AbortController();
    inFlight.current = controller;
    setStatus("loading");
    setReason(null);
    try {
      const response: WorkspaceTreeResponse =
        stablePath === ""
          ? await getWorkspaceTree(config, workspaceRoot, stablePath, { signal: controller.signal })
          : await postWorkspaceTreeExpand(config, workspaceRoot, stablePath, {
              signal: controller.signal,
            });
      if (controller.signal.aborted) return;
      rememberPath(stablePath, response.entries, response.truncated, { lastKnown: false });
      setEntries(response.entries);
      setTruncated(response.truncated);
      setLastKnown(false);
      setStatus("ready");
    } catch (error) {
      if (controller.signal.aborted) return;
      const message = (error as Error).message ?? "tree failed";
      if (cached && cached.entries.length > 0) {
        markPathLastKnown(stablePath);
        setLastKnown(true);
        setStatus("unavailable");
        setReason(message);
        return;
      }
      setStatus("error");
      setReason(message);
      setEntries([]);
      setLastKnown(false);
    }
  }, [config, workspaceRoot, stablePath, rememberPath, markPathLastKnown, cached]);

  useEffect(() => {
    if (!config || !workspaceRoot.trim()) {
      setStatus("idle");
      setEntries([]);
      setLastKnown(false);
      return;
    }
    if (cached && !force && cached.loadedAt > 0 && reloadToken === 0) {
      setEntries(cached.entries);
      setTruncated(cached.truncated);
      setLastKnown(cached.lastKnown);
      setStatus(cached.lastKnown ? "unavailable" : "ready");
      return;
    }
    const key = `${workspaceRoot}\u0000${stablePath}\u0000${reloadToken}\u0000${force}`;
    if (fetched.current.config === config && fetched.current.key === key) return;
    fetched.current = { config, key };
    void refresh();
  }, [config, workspaceRoot, stablePath, force, reloadToken, refresh, cached]);

  useEffect(
    () => () => {
      inFlight.current?.abort();
    },
    [],
  );

  return { status, entries, truncated, lastKnown, reason, refresh };
}

function normalize(path: string): string {
  return path
    .trim()
    .replace(/\\/g, "/")
    .replace(/^\/+|\/+$/g, "");
}
