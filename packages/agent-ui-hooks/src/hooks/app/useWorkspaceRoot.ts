import { useCallback, useEffect, useState } from "react";

/** The current workspace path. `setWorkspace` also remembers it under `storageKey`. */
export function useWorkspaceRoot(storageKey: string, requested: string | null) {
  const [workspaceRoot, setWorkspaceRoot] = useState(
    requested ?? localStorage.getItem(storageKey) ?? "",
  );
  const setWorkspace = useCallback(
    (path: string) => {
      setWorkspaceRoot(path);
      localStorage.setItem(storageKey, path);
    },
    [storageKey],
  );
  return { workspaceRoot, setWorkspaceRoot, setWorkspace };
}

/** Moves to the open session's own workspace when it names one. */
export function useFollowSessionWorkspace(
  sessionRoot: string | null | undefined,
  workspaceRoot: string,
  setWorkspace: (path: string) => void,
) {
  useEffect(() => {
    if (sessionRoot?.trim() && sessionRoot !== workspaceRoot) {
      setWorkspace(sessionRoot);
    }
  }, [sessionRoot, workspaceRoot, setWorkspace]);
}
