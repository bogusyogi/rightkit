import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import {
  getWorkspaceFile,
  putWorkspaceFile,
} from "@rightkit/agent-ui-core/lib/daemon/workspace-files";
import type { DaemonConfig } from "@rightkit/agent-ui-core/lib/types/settings-plugins";
import type {
  WorkspaceFileKind,
  WorkspaceFileResponse,
  WorkspaceFileSaveOutcome,
} from "@rightkit/agent-ui-core/lib/types/workspace-files";
import {
  decideExternalChange,
  getEditorBuffer,
  registerEditorBuffer,
  useEditorBufferStore,
  type EditorViewState,
} from "@rightkit/agent-ui-core/state/editorBufferStore";

export type EditorBufferStatus = "idle" | "loading" | "ready" | "stale" | "unsupported" | "error";

export interface UseEditorBufferOptions {
  config: DaemonConfig | null;
  bufferId?: string;
  workspaceRoot: string;
  path: string;
  reloadToken?: number;
}

export interface UseEditorBufferResult {
  buffer: ReturnType<typeof getEditorBuffer>;
  status: EditorBufferStatus;
  response: WorkspaceFileResponse | null;
  remoteConflict: WorkspaceFileResponse | null;
  reason: string | null;
  content: string;
  dirty: boolean;
  loaded: boolean;
  loading: boolean;
  externalChanged: boolean;
  /** `status` is "error" because a save failed, not a read: saving again is safe. */
  saveFailed: boolean;
  viewState: EditorViewState | null;
  setContent: (content: string) => void;
  setViewState: (viewState: EditorViewState | null) => void;
  refresh: () => Promise<void>;
  reloadExternal: () => Promise<void>;
  keepLocal: () => void;
  revert: () => void;
  save: (content?: string) => Promise<WorkspaceFileSaveOutcome>;
}

function mapKind(kind: WorkspaceFileKind): EditorBufferStatus {
  switch (kind) {
    case "file":
      return "ready";
    case "directory":
    case "binary":
    case "tooLarge":
      return "unsupported";
    case "missing":
      return "error";
    default:
      return "idle";
  }
}

function errorMessage(error: unknown, fallback: string): string {
  return error instanceof Error && error.message ? error.message : fallback;
}

export function useEditorBuffer({
  config,
  bufferId,
  workspaceRoot,
  path,
  reloadToken = 0,
}: UseEditorBufferOptions): UseEditorBufferResult {
  const stableBufferId = useMemo(
    () => bufferId?.trim() || `${workspaceRoot}\u0000${path}`,
    [bufferId, path, workspaceRoot],
  );
  const buffer = useEditorBufferStore((state) => state.buffers[stableBufferId]);
  const ensureBuffer = useEditorBufferStore((state) => state.ensureBuffer);
  const updateContent = useEditorBufferStore((state) => state.updateContent);
  const setViewStateInStore = useEditorBufferStore((state) => state.setViewState);
  const setLoading = useEditorBufferStore((state) => state.setLoading);
  const hydrate = useEditorBufferStore((state) => state.hydrate);
  const preserveDirtyRemote = useEditorBufferStore((state) => state.preserveDirtyRemote);
  const markSaved = useEditorBufferStore((state) => state.markSaved);
  const restoreBaseline = useEditorBufferStore((state) => state.restoreBaseline);
  const clearExternalChange = useEditorBufferStore((state) => state.clearExternalChange);

  const [status, setStatus] = useState<EditorBufferStatus>("idle");
  const [reason, setReason] = useState<string | null>(null);
  const requestRef = useRef<{ controller: AbortController; serial: number } | null>(null);
  const serialRef = useRef(0);
  // Which buffer the hook shows now. The outcome of a save of another one is not its status.
  const shownRef = useRef(stableBufferId);
  shownRef.current = stableBufferId;
  const savingRef = useRef<Promise<unknown>>(Promise.resolve());
  // The status shows a failed save, until the next edit or save.
  const refusedRef = useRef(false);

  useEffect(() => {
    if (!stableBufferId) return;
    ensureBuffer(stableBufferId, workspaceRoot, path);
    refusedRef.current = false;
    setStatus("idle");
    setReason(null);
  }, [ensureBuffer, path, stableBufferId, workspaceRoot]);

  const load = useCallback(
    async (force: boolean): Promise<void> => {
      void reloadToken;
      if (!config || !workspaceRoot.trim() || !path.trim()) {
        requestRef.current?.controller.abort();
        setLoading(stableBufferId, false);
        setStatus("idle");
        setReason(null);
        return;
      }

      requestRef.current?.controller.abort();
      refusedRef.current = false;
      setLoading(stableBufferId, true);
      const controller = new AbortController();
      const serial = ++serialRef.current;
      requestRef.current = { controller, serial };
      setStatus("loading");
      setReason(null);
      const contentBefore = getEditorBuffer(stableBufferId)?.content;

      try {
        const next = await getWorkspaceFile(config, workspaceRoot, path, {
          signal: controller.signal,
        });
        const current = getEditorBuffer(stableBufferId);
        if (controller.signal.aborted || serial !== serialRef.current || !current) return;

        // A forced read drops the draft the user saw when asking for it, not what they typed since.
        const typedSince = current.content !== contentBefore;
        if (current.dirty && (!force || typedSince)) {
          const outcome = decideExternalChange(
            current.externalBaselineFingerprint ?? current.fingerprint,
            next.fingerprint,
            true,
          );
          // Something that is no longer a text file cannot take the draft, whatever its fingerprint.
          if (next.kind !== "file" || outcome === "flag" || !current.loaded) {
            preserveDirtyRemote(stableBufferId, next);
            setStatus("stale");
          } else {
            setLoading(stableBufferId, false);
            setStatus("ready");
          }
          return;
        }

        hydrate(stableBufferId, next);
        setStatus(mapKind(next.kind));
      } catch (error) {
        if (controller.signal.aborted || serial !== serialRef.current) return;
        setLoading(stableBufferId, false);
        setStatus("error");
        setReason(errorMessage(error, "file read failed"));
      }
    },
    [config, hydrate, path, preserveDirtyRemote, reloadToken, setLoading, stableBufferId, workspaceRoot],
  );

  const refresh = useCallback(() => load(false), [load]);

  useEffect(() => {
    void refresh();
  }, [refresh]);

  useEffect(
    () => () => {
      requestRef.current?.controller.abort();
      serialRef.current += 1;
    },
    [],
  );

  const reloadExternal = useCallback(async () => {
    const current = getEditorBuffer(stableBufferId);
    if (current?.remoteConflict) {
      hydrate(stableBufferId, current.remoteConflict);
      setStatus(mapKind(current.remoteConflict.kind));
      return;
    }
    await load(true);
  }, [hydrate, load, stableBufferId]);

  const setContent = useCallback(
    (content: string) => {
      updateContent(stableBufferId, content);
      if (!refusedRef.current) return;
      refusedRef.current = false;
      setStatus("ready");
      setReason(null);
    },
    [stableBufferId, updateContent],
  );

  const setViewState = useCallback(
    (viewState: EditorViewState | null) => setViewStateInStore(stableBufferId, viewState),
    [setViewStateInStore, stableBufferId],
  );

  const keepLocal = useCallback(
    () => {
      const remote = getEditorBuffer(stableBufferId)?.remoteConflict;
      clearExternalChange(stableBufferId);
      if (remote) setStatus(mapKind(remote.kind));
    },
    [clearExternalChange, stableBufferId],
  );

  const revert = useCallback(
    () => restoreBaseline(stableBufferId),
    [restoreBaseline, stableBufferId],
  );

  const saveNow = useCallback(
    async (): Promise<WorkspaceFileSaveOutcome> => {
      const show = (next: EditorBufferStatus, why?: string) => {
        if (shownRef.current !== stableBufferId) return;
        setStatus(next);
        if (why !== undefined) setReason(why);
      };
      const current = getEditorBuffer(stableBufferId);
      if (!config) return { kind: "unsupported", reason: "daemon offline" };
      if (current?.response?.kind !== "file" || !current.fingerprint) {
        return { kind: "unsupported", reason: "file not loaded" };
      }

      if (refusedRef.current) {
        refusedRef.current = false;
        show("ready");
        setReason(null);
      }
      try {
        const saved = await putWorkspaceFile(
          config,
          {
            workspaceRoot,
            path,
            content: current.content,
            expectedFingerprint: current.fingerprint,
            baseRevision: null,
          },
          {},
        );
        try {
          const refreshed = await getWorkspaceFile(config, workspaceRoot, path);
          if (refreshed.fingerprint !== saved.fingerprint) {
            // Someone else wrote in between: that is a conflict, also when nothing was typed since.
            markSaved(stableBufferId, saved, current.content);
            preserveDirtyRemote(stableBufferId, refreshed);
            show("stale");
          } else if (getEditorBuffer(stableBufferId)?.content === current.content) {
            hydrate(stableBufferId, refreshed);
            show(mapKind(refreshed.kind));
          } else {
            // Typed while the save ran: the typed text stays a draft on top of what was saved.
            markSaved(stableBufferId, saved, current.content);
            show("ready");
          }
        } catch (error) {
          markSaved(stableBufferId, saved, current.content);
          show("error", errorMessage(error, "post-save refresh failed"));
        }
        return { kind: "saved", response: saved };
      } catch (error) {
        const statusCode = (error as { status?: number }).status ?? 0;
        if (statusCode === 409) {
          show("stale");
          try {
            // The file as it is now: re-reading must not bring back the text that was opened.
            preserveDirtyRemote(stableBufferId, await getWorkspaceFile(config, workspaceRoot, path));
          } catch (readError) {
            show("stale", errorMessage(readError, "file read failed"));
          }
          return { kind: "stale" };
        }
        const why = errorMessage(error, "file save failed");
        if (shownRef.current === stableBufferId) refusedRef.current = true;
        show("error", why);
        if (statusCode === 403) return { kind: "forbidden", reason: why };
        if (statusCode === 404) return { kind: "missing" };
        return { kind: "unsupported", reason: why };
      }
    },
    [config, hydrate, markSaved, path, preserveDirtyRemote, stableBufferId, workspaceRoot],
  );

  // One save at a time: a second one sent on the same fingerprint would be refused as a conflict.
  const save = useCallback(
    (nextContent?: string): Promise<WorkspaceFileSaveOutcome> => {
      if (nextContent !== undefined) updateContent(stableBufferId, nextContent);
      const run = savingRef.current.then(saveNow);
      savingRef.current = run.catch(() => undefined);
      return run;
    },
    [saveNow, stableBufferId, updateContent],
  );

  return {
    buffer,
    status,
    response: buffer?.response ?? null,
    remoteConflict: buffer?.remoteConflict ?? null,
    reason,
    content: buffer?.content ?? "",
    dirty: buffer?.dirty ?? false,
    loaded: buffer?.loaded ?? false,
    loading: buffer?.loading ?? false,
    externalChanged: buffer?.externalChanged ?? false,
    saveFailed: status === "error" && refusedRef.current,
    viewState: buffer?.viewState ?? null,
    setContent,
    setViewState,
    refresh,
    reloadExternal,
    keepLocal,
    revert,
    save,
  };
}

export { registerEditorBuffer };
