import { useCallback, useEffect, useMemo, useState } from "react";
import { stagePaths, unstagePaths } from "@rightkit/agent-ui-core/lib/daemon/delivery-environments-attention";
import type { DaemonConfig } from "@rightkit/agent-ui-core/lib/types/settings-plugins";
import {
  type ChangeEntry,
  type ChangeStage,
  type DiffBodyResponse,
  type RevisionUpdateResponse,
  type RunChangesInventory,
  decideProposal,
  getDiffBody,
  getRunChangesInventory,
  getRunChangesSummary,
  recordRevisionComment,
  undoRunChange,
} from "./runChangesClient.js";
import type { CommentTarget } from "./reviewDiffModel.js";
import type { RevisionComment } from "./runChangesStore.js";
import { dispatch, useRunChangesState } from "./useRunChangesState.js";

export interface UseReviewPaneOptions {
  config: DaemonConfig | null;
  workspaceRoot: string | null;
  initialInventory?: RunChangesInventory | null;
  onRequestClose?: () => void;
  onDraftRevisionRequest?: (prompt: string) => void;
  /** Author recorded on saved review comments. */
  author: string;
  /** The host's wording for the revision request built from the saved comments. */
  formatRevisionRequest: (comments: RevisionComment[]) => string;
}

/** Numbers the saved comments under the host's lead sentence, each with its place in the file. */
export function formatRevisionRequest(comments: readonly RevisionComment[], lead: string): string {
  const notes = comments.map(
    (comment, index) =>
      `${index + 1}. ${comment.path}${comment.lineLabel ? `, ${comment.lineLabel}` : ""} (anchor ${comment.anchorOffset}, ${comment.anchorStatus}): ${comment.body}`,
  );
  return [lead, "", ...notes].join("\n");
}

/** One recorded change in the state of the file it was seen in. */
function versionKey(entry: ChangeEntry): string {
  return `${entry.mutationId}:${entry.fingerprint}`;
}

/** Review pane behaviour: inventory, paged diff loading, comments, keep and undo. */
/** A change is kept or undone only with an engine to ask and no other decision in flight. */
export function canDecideChanges(config: object | null, busy: boolean): boolean {
  return Boolean(config) && !busy;
}

export function useReviewPane({
  config,
  workspaceRoot,
  initialInventory,
  onRequestClose,
  onDraftRevisionRequest,
  author,
  formatRevisionRequest,
}: UseReviewPaneOptions) {
  const state = useRunChangesState();
  const inventory = state.inventory ?? initialInventory ?? null;
  const entries = inventory?.entries ?? [];
  const [localStage, setLocalStage] = useState<Map<string, ChangeStage>>(new Map());
  const [busy, setBusy] = useState(false);
  const [confirmUndo, setConfirmUndo] = useState<string | null>(null);

  const selectedPath = state.selectedPath ?? entries[0]?.path ?? null;
  const runId = state.runId ?? inventory?.runId ?? null;
  const selectedEntry = entries.find((entry) => entry.path === selectedPath) ?? null;

  // A repeat edit keeps the mutation id, so what was kept or undone here is tied to the content too.
  const stageOf = useCallback(
    (entry: ChangeEntry): ChangeStage =>
      localStage.get(versionKey(entry)) ??
      (entry.proposal?.state === "discarded" ? "reverted" : undefined) ??
      (entry.proposal?.state === "kept" ? "staged" : undefined) ??
      state.stages.get(entry.mutationId) ??
      entry.stage,
    [localStage, state.stages],
  );

  const live = useMemo(
    () => entries.filter((entry) => stageOf(entry) !== "reverted"),
    [entries, stageOf],
  );
  const totals = useMemo(
    () =>
      live.reduce(
        (sum, entry) => ({
          additions: sum.additions + entry.additions,
          deletions: sum.deletions + entry.deletions,
        }),
        { additions: 0, deletions: 0 },
      ),
    [live],
  );

  const refreshDiff = useCallback(
    async (path: string) => {
      if (!config || !runId || !workspaceRoot) return;
      dispatch({ type: "selectPath", path });
      try {
        let cursor: string | null = null;
        let payload: DiffBodyResponse | null = null;
        const rows: DiffBodyResponse["rows"] = [];
        let truncated = false;
        for (let page = 0; page < 32; page += 1) {
          const next = await getDiffBody(config, {
            runId,
            workspaceRoot,
            path,
            split: false,
            cursor,
            window: 1000,
            search: state.search || null,
          });
          payload = next;
          rows.push(...next.rows);
          truncated ||= next.truncated;
          if (!next.nextCursor) break;
          cursor = next.nextCursor;
          if (page === 31) truncated = true;
        }
        if (payload) {
          dispatch({
            type: "diff/ok",
            path,
            payload: { ...payload, rows, truncated },
          });
        }
      } catch (err) {
        dispatch({ type: "capture/fail", message: errorMessage(err) });
      }
    },
    [config, runId, state.search, workspaceRoot],
  );

  // Also after every new capture: the file on screen may have been edited again.
  useEffect(() => {
    if (selectedPath) void refreshDiff(selectedPath);
  }, [refreshDiff, selectedPath, state.inventory]);

  async function refreshInventory() {
    if (!config || !runId || !workspaceRoot) return;
    try {
      const request = { runId, workspaceRoot };
      const [inv, summary] = await Promise.all([
        getRunChangesInventory(config, request),
        getRunChangesSummary(config, request),
      ]);
      dispatch({ type: "capture/ok", payload: inv, summary });
      const nextPath =
        inv.entries.find((entry) => entry.path === selectedPath)?.path ??
        inv.entries[0]?.path ??
        null;
      if (nextPath) dispatch({ type: "selectPath", path: nextPath });
    } catch (err) {
      dispatch({ type: "capture/fail", message: errorMessage(err) });
    }
  }

  async function recordComment(
    entry: ChangeEntry,
    { anchorOffset, rowKey, lineLabel }: CommentTarget,
    body: string,
  ): Promise<boolean> {
    if (!config || !runId || !workspaceRoot) return false;
    if (!body.trim()) return false;
    try {
      const response: RevisionUpdateResponse = await recordRevisionComment(config, {
        runId,
        workspaceRoot,
        mutationId: entry.mutationId,
        path: entry.path,
        anchorOffset,
        kind: "revision",
        body: body.trim(),
        author: author,
      });
      const comment: RevisionComment = {
        commentId: response.commentId,
        mutationId: entry.mutationId,
        path: entry.path,
        anchorOffset,
        anchorStatus: response.anchorStatus,
        kind: "revision",
        body: body.trim(),
        author: author,
        createdAt: new Date().toISOString(),
        resolvedAt: null,
        rowKey,
        lineLabel,
      };
      dispatch({ type: "comment/add", comment });
      dispatch({
        type: "staleAnchor/observe",
        anchor: {
          path: entry.path,
          mutationId: entry.mutationId,
          anchorOffset,
          anchorStatus: response.anchorStatus,
          observedAt: new Date().toISOString(),
        },
      });
      return true;
    } catch (err) {
      dispatch({ type: "capture/fail", message: errorMessage(err) });
      return false;
    }
  }

  async function performUndo(entry: ChangeEntry) {
    setConfirmUndo(null);
    if (!config || !runId || !workspaceRoot) return;
    try {
      const response = entry.proposal
        ? await decideProposal(config, {
            runId,
            workspaceRoot,
            mutationId: entry.mutationId,
            action: "discard",
            observedFingerprint: entry.fingerprint,
          })
        : await undoRunChange(config, {
            runId,
            workspaceRoot,
            mutationId: entry.mutationId,
            observedFingerprint: entry.fingerprint,
          });
      if (!response.applied) {
        dispatch({
          type: "undoConflict/set",
          mutationId: entry.mutationId,
          message: response.conflictReason ?? "fingerprint conflict",
        });
        return;
      }
      dispatch({ type: "undoConflict/clear", mutationId: entry.mutationId });
      dispatch({ type: "stage/set", mutationId: entry.mutationId, stage: "reverted" });
      setLocalStage((prev) => new Map(prev).set(versionKey(entry), "reverted"));
      await refreshInventory();
    } catch (err) {
      dispatch({
        type: "undoConflict/set",
        mutationId: entry.mutationId,
        message: errorMessage(err),
      });
    }
  }

  async function keep(targets: ChangeEntry[]) {
    if (!config || !workspaceRoot || targets.length === 0 || busy) return;
    setBusy(true);
    try {
      const proposals = targets.filter((entry) => entry.proposal);
      const own = targets.filter((entry) => !entry.proposal);
      const refused = new Set<string>();
      for (const entry of proposals) {
        if (!runId) break;
        const response = await decideProposal(config, {
          runId,
          workspaceRoot,
          mutationId: entry.mutationId,
          action: "keep",
        });
        if (response.conflictReason) {
          refused.add(entry.mutationId);
          dispatch({ type: "capture/fail", message: response.conflictReason });
        }
      }
      if (own.length > 0) {
        await stagePaths(
          config,
          workspaceRoot,
          own.map((entry) => entry.path),
        );
      }
      const done = targets.filter((entry) => !refused.has(entry.mutationId));
      for (const entry of done) {
        dispatch({ type: "stage/set", mutationId: entry.mutationId, stage: "staged" });
      }
      setLocalStage((prev) => {
        const next = new Map(prev);
        for (const entry of done) next.set(versionKey(entry), "staged");
        return next;
      });
    } catch (err) {
      dispatch({ type: "capture/fail", message: errorMessage(err) });
    } finally {
      setBusy(false);
    }
  }

  function draftRevisionRequest() {
    if (!onDraftRevisionRequest || state.comments.length === 0) return;
    onDraftRevisionRequest(formatRevisionRequest(state.comments));
    onRequestClose?.();
  }

  const diff = state.diffByPath.get(selectedPath ?? "");
  const nameOf = (path: string) => path.slice(path.lastIndexOf("/") + 1);
  const sharedNames = new Set(
    entries
      .map((entry) => nameOf(entry.path))
      .filter((name, index, names) => names.indexOf(name) !== index),
  );
  const viewedKey = versionKey;
  const selectedViewed = selectedEntry ? state.viewed.has(viewedKey(selectedEntry)) : false;
  const commentCount = state.comments.length;

  const selectPath = (path: string) => {
    setConfirmUndo(null);
    dispatch({ type: "selectPath", path });
  };
  const toggleViewed = (entry: ChangeEntry) =>
    dispatch({ type: "viewed/toggle", key: viewedKey(entry) });
  const setSearch = (query: string) => dispatch({ type: "search/set", query });

  /** The file name alone, or the whole path when another changed file has the same name. */
  const entryLabel = (path: string) => (sharedNames.has(nameOf(path)) ? path : nameOf(path));
  /** A row's trailing mark: reverted outranks viewed, which outranks the line counts. */
  const entryMark = (entry: ChangeEntry) => {
    const stage = stageOf(entry);
    const tail =
      stage === "reverted" ? "reverted" : state.viewed.has(viewedKey(entry)) ? "viewed" : "counts";
    return { kept: stage === "staged", tail } as const;
  };
  const canDecide = canDecideChanges(config, busy);
  const canKeepAll = canDecide && live.length > 0;
  /** The selected entry's anchor status when it no longer points at the live file. */
  const staleAnchor =
    selectedEntry && selectedEntry.anchorStatus !== "live" ? selectedEntry.anchorStatus : null;

  return {
    state,
    inventory,
    entries,
    busy,
    confirmUndo,
    setConfirmUndo,
    selectedPath,
    runId,
    selectedEntry,
    stageOf,
    live,
    totals,
    recordComment,
    performUndo,
    keep,
    draftRevisionRequest,
    diff,
    nameOf,
    sharedNames,
    entryLabel,
    entryMark,
    canDecide,
    canKeepAll,
    staleAnchor,
    viewedKey,
    selectedViewed,
    commentCount,
    selectPath,
    toggleViewed,
    setSearch,
  };
}

/** Stages or unstages one changed file, then reloads its diff. A reverted entry is left alone. */
export async function applyEntryStage(
  config: DaemonConfig | null,
  workspaceRoot: string | null,
  entry: ChangeEntry,
  stage: ChangeStage,
  refreshDiff: (path: string) => unknown,
): Promise<void> {
  if (!config || !workspaceRoot || stage === "reverted") return;
  try {
    if (stage === "staged") {
      await stagePaths(config, workspaceRoot, [entry.path]);
    } else {
      await unstagePaths(config, workspaceRoot, [entry.path]);
    }
    dispatch({ type: "stage/set", mutationId: entry.mutationId, stage });
    await refreshDiff(entry.path);
  } catch (err) {
    dispatch({ type: "capture/fail", message: errorMessage(err) });
  }
}

function errorMessage(err: unknown): string {
  if (err instanceof Error) return err.message;
  return "unexpected error";
}
