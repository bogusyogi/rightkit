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
  /** Reads the file again. Text the user is typing (`isDirty`) stays: a changed file is then a conflict. */
  refresh: () => Promise<void>;
  /** Keeps the user's text over the version in `remoteConflict`, which the next save replaces. */
  keepLocal: () => Promise<void>;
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
  // Which file the hook shows now. The answer to a save of another one must not land here.
  const target = `${workspaceRoot}\u0000${path}`;
  const targetRef = useRef(target);
  targetRef.current = target;
  const savingRef = useRef<Promise<unknown>>(Promise.resolve());

  // The next queued save reads the ref before React renders again.
  const adopt = useCallback((next: WorkspaceFileResponse | null, conflict: WorkspaceFileResponse | null) => {
    responseRef.current = next;
    remoteConflictRef.current = conflict;
    setResponse(next);
    setRemoteConflict(conflict);
  }, []);

  const load = useCallback(
    async () => {
      if (!config || !workspaceRoot.trim() || !path.trim()) {
        setStatus("idle");
        adopt(null, null);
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
        if (isDirtyRef.current?.()) {
          const prev = responseRef.current;
          const changed = next.fingerprint != null && prev?.fingerprint !== next.fingerprint;
          adopt(prev, changed ? next : null);
          setStatus(changed ? "stale" : mapKind(prev?.kind ?? next.kind));
          return;
        }
        adopt(next, null);
        setReason(null);
        setStatus(mapKind(next.kind));
      } catch (error) {
        if (controller.signal.aborted) return;
        const message = (error as Error).message || "read failed";
        setStatus("error");
        setReason(message);
      }
    },
    [adopt, config, workspaceRoot, path],
  );

  const refresh = load;

  const keepLocal = useCallback(async () => {
    const remote = remoteConflictRef.current;
    if (!remote) return load();
    // The version the user saw, not whatever is there by now: a newer one is a new conflict.
    adopt(remote, null);
    setStatus(mapKind(remote.kind));
  }, [adopt, load]);

  useEffect(() => {
    void reloadToken;
    void load();
  }, [load, reloadToken]);

  useEffect(
    () => () => {
      inFlight.current?.abort();
    },
    [],
  );

  const saveNow = useCallback(
    async (
      content: string,
      options: { baseRevision?: string | null; typedSince?: () => boolean } = {},
    ): Promise<WorkspaceFileSaveOutcome> => {
      if (!config) return { kind: "unsupported", reason: "daemon offline" };
      const shown = () => targetRef.current === target;
      if (!shown()) return { kind: "unsupported", reason: "another file is open" };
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
          if (!shown()) return { kind: "saved", response: next };
          if (options.typedSince?.() && refreshed.fingerprint !== next.fingerprint) {
            // Someone else wrote in between: the draft stands on what was saved, not on that.
            adopt(saved, refreshed);
            setStatus("stale");
            return { kind: "saved", response: next };
          }
          adopt(refreshed, null);
          setReason(null);
          setStatus(mapKind(refreshed.kind));
        } catch (error) {
          if (!shown()) return { kind: "saved", response: next };
          const message = (error as Error).message || "post-save refresh failed";
          adopt(saved, null);
          setStatus("error");
          setReason(message);
        }
        return { kind: "saved", response: next };
      } catch (error) {
        const statusCode = (error as { status?: number }).status ?? 0;
        if (statusCode === 409) {
          if (shown()) setStatus("stale");
          try {
            const remote = await getWorkspaceFile(config, workspaceRoot, path);
            if (shown() && remote.fingerprint !== current.fingerprint) adopt(current, remote);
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
    [adopt, config, target, workspaceRoot, path],
  );

  // One save at a time: a second one sent on the same fingerprint would be refused as a conflict.
  const save = useCallback<UseWorkspaceFileResult["save"]>(
    (content, options) => {
      const run = savingRef.current.then(() => saveNow(content, options));
      savingRef.current = run.catch(() => undefined);
      return run;
    },
    [saveNow],
  );

  return { status, response, reason, remoteConflict, refresh, keepLocal, save };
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
