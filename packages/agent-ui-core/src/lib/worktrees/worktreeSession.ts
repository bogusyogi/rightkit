import { samePath } from "./samePath.js";

/** The project a worktree list is read for, or null when the workspace root is blank. */
export function worktreeProjectFor(
  projectId: string,
  workspaceRoot: string,
): { id: string; path: string } | null {
  return workspaceRoot.trim() ? { id: projectId, path: workspaceRoot } : null;
}

/** The session whose workspace is the given worktree folder, compared with samePath. */
export function findWorktreeSession<T extends { workspaceRoot: string }>(
  sessions: readonly T[],
  worktreePath: string,
): T | undefined {
  return sessions.find((row) => samePath(row.workspaceRoot) === samePath(worktreePath));
}

/** What an empty worktree list means for the projection's status. */
export function worktreeEmptyState(status: string): "failed" | "empty" | "loading" {
  if (status === "error" || status === "unavailable") return "failed";
  return status === "ready" ? "empty" : "loading";
}

/** A worktree is named by its branch, else by its label. */
export function worktreeName(worktree: { branch?: string | null; label: string }): string {
  return worktree.branch || worktree.label;
}
