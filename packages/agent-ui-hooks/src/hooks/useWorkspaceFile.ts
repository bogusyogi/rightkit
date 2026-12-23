import { useCallback, useEffect, useRef, useState } from "react";
import { getWorkspaceFile, putWorkspaceFile } from "@rightkit/agent-ui-core/lib/daemon/workspace-files";
import type { DaemonConfig } from "@rightkit/agent-ui-core/lib/types/settings-plugins";
import type {
  WorkspaceFileKind,
  WorkspaceFileResponse,
  WorkspaceFileSaveOutcome,
} from "@rightkit/agent-ui-core/lib/types/workspace-files";

export type WorkspaceFileStatus = "idle" | "loading" | "ready" | "stale" | "unsupported" | "error";

export interface UseWorkspaceFileOptions {
  config: DaemonConfig | null;
  workspaceRoot: string;
  path: string;
  reloadToken?: number;
  isDirty?: () => boolean;
}

export interface UseWorkspaceFileResult {
  status: WorkspaceFileStatus;
  response: WorkspaceFileResponse | null;
  reason: string | null;
  remoteConflict: WorkspaceFileResponse | null;
  refresh: () => Promise<void>;
  save: (
    content: string,
    options?: {
      baseRevision?: string | null;
      /** Whether the user typed since `content` was sent. */
      typedSince?: () => boolean;
    },
  ) => Promise<WorkspaceFileSaveOutcome>;
}

export function useWorkspaceFile({
  config,
  workspaceRoot,
  path,
  reloadToken = 0,
  isDirty,
}: UseWorkspaceFileOptions): UseWorkspaceFileResult {
  const [status, setStatus] = useState<WorkspaceFileStatus>("idle");
  const [response, setResponse] = useState<WorkspaceFileResponse | null>(null);
  const [reason, setReason] = useState<string | null>(null);
  const [remoteConflict, setRemoteConflict] = useState<WorkspaceFileResponse | null>(null);
  const inFlight = useRef<AbortController | null>(null);
  const responseRef = useRef<WorkspaceFileResponse | null>(null);
  const remoteConflictRef = useRef<WorkspaceFileResponse | null>(null);
  const isDirtyRef = useRef<(() => boolean) | undefined>(isDirty);
  responseRef.current = response;
  remoteConflictRef.current = remoteConflict;
  isDirtyRef.current = isDirty;

  const load = useCallback(
    async (preserveDirty: boolean) => {
      if (!config || !workspaceRoot.trim() || !path.trim()) {
        setStatus("idle");
        setResponse(null);
        setRemoteConflict(null);
        setReason(null);
        return;
      }
      inFlight.current?.abort();
      const controller = new AbortController();
      inFlight.current = controller;
      setStatus("loading");
      setReason(null);
      try {
        const next = await getWorkspaceFile(config, workspaceRoot, path, {
          signal: controller.signal,
        });
        if (controller.signal.aborted) return;
        if (preserveDirty && isDirtyRef.current?.()) {
          const prev = responseRef.current;
          const fingerprintChanged =
            prev?.fingerprint != null &&
            next.fingerprint != null &&
            prev.fingerprint !== next.fingerprint;
          if (fingerprintChanged) {
            setRemoteConflict(next);
            setStatus("stale");
          } else {
            setStatus(remoteConflictRef.current ? "stale" : mapKind(prev?.kind ?? next.kind));
          }
          return;
        }
        setRemoteConflict(null);
        setResponse(next);
        setReason(null);
        setStatus(mapKind(next.kind));
      } catch (error) {
        if (controller.signal.aborted) return;
        const message = (error as Error).message || "read failed";
        setStatus("error");
        setReason(message);
      }
    },
    [config, workspaceRoot, path],
  );

  const refresh = useCallback(() => load(false), [load]);

  useEffect(() => {
    void reloadToken;
    void load(true);
  }, [load, reloadToken]);

  useEffect(
    () => () => {
      inFlight.current?.abort();
    },
    [],
  );

  const save = useCallback(
    async (
      content: string,
      options: { baseRevision?: string | null; typedSince?: () => boolean } = {},
    ): Promise<WorkspaceFileSaveOutcome> => {
      if (!config) return { kind: "unsupported", reason: "daemon offline" };
      const current = responseRef.current;
      if (current?.kind !== "file" || !current.fingerprint) {
        return { kind: "unsupported", reason: "file not loaded" };
      }
      try {
        const next = await putWorkspaceFile(
          config,
          {
            workspaceRoot,
            path,
            content,
            expectedFingerprint: current.fingerprint,
            baseRevision: options.baseRevision ?? null,
          },
          { signal: undefined },
        );
        const saved: WorkspaceFileResponse = {
          ...current,
          content,
          fingerprint: next.fingerprint,
          sizeBytes: next.sizeBytes,
          modifiedAt: next.modifiedAt,
        };
        try {
          const refreshed = await getWorkspaceFile(config, workspaceRoot, path);
          if (options.typedSince?.() && refreshed.fingerprint !== next.fingerprint) {
            // Someone else wrote in between: the draft stands on what was saved, not on that.
            setResponse(saved);
            setRemoteConflict(refreshed);
            setStatus("stale");
            return { kind: "saved", response: next };
          }
          setRemoteConflict(null);
          setResponse(refreshed);
          setReason(null);
          setStatus(mapKind(refreshed.kind));
        } catch (error) {
          const message = (error as Error).message || "post-save refresh failed";
          setRemoteConflict(null);
          setResponse(saved);
          setStatus("error");
          setReason(message);
        }
        return { kind: "saved", response: next };
      } catch (error) {
        const statusCode = (error as { status?: number }).status ?? 0;
        if (statusCode === 409) {
          setStatus("stale");
          try {
            const remote = await getWorkspaceFile(config, workspaceRoot, path);
            if (remote.fingerprint !== current.fingerprint) setRemoteConflict(remote);
          } catch {
          }
          return { kind: "stale" };
        }
        if (statusCode === 403) {
          return { kind: "forbidden", reason: (error as Error).message || "forbidden" };
        }
        if (statusCode === 404) {
          return { kind: "missing" };
        }
        return {
          kind: "unsupported",
          reason: (error as Error).message || "save failed",
        };
      }
    },
    [config, workspaceRoot, path],
  );

  return { status, response, reason, remoteConflict, refresh, save };
}

function mapKind(kind: WorkspaceFileKind): WorkspaceFileStatus {
  switch (kind) {
    case "file":
      return "ready";
    case "directory":
      return "unsupported";
    case "binary":
    case "tooLarge":
      return "unsupported";
    case "missing":
      return "error";
    default:
      return "idle";
  }
}
