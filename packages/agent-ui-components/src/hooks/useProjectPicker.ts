import type { DaemonConfig } from "@rightkit/agent-ui-core/lib/types";
import { getWorkspaceRecent } from "@rightkit/agent-ui-core/lib/daemon/workspace-files";
import {
  groupProjectRecents,
  normalizeProjectPath,
  useProjectRecentsStore,
} from "@rightkit/agent-ui-core/state/projectRecentsStore";
import { useEffect, useMemo, useRef, useState } from "react";

export interface UseProjectPickerOptions {
  config?: DaemonConfig | null;
  workspaceRoot: string;
  onWorkspaceChange: (path: string) => void;
  disabled?: boolean;
  /** The host's native folder dialog; resolves to the picked path. */
  pickDirectory: () => Promise<unknown>;
  emptyPathMessage: string;
}

/** Recent projects, recording of the open one, and opening by dialog or typed path. */
export function useProjectPicker({
  config = null,
  workspaceRoot,
  onWorkspaceChange,
  disabled = false,
  pickDirectory,
  emptyPathMessage,
}: UseProjectPickerOptions) {
  const projects = useProjectRecentsStore((state) => state.projects);
  const activePath = useProjectRecentsStore((state) => state.activePath);
  const addOrTouch = useProjectRecentsStore((state) => state.addOrTouch);
  const remove = useProjectRecentsStore((state) => state.remove);
  const togglePinned = useProjectRecentsStore((state) => state.togglePinned);
  const setGroup = useProjectRecentsStore((state) => state.setGroup);
  const syncRecents = useProjectRecentsStore((state) => state.syncRecents);
  const [opening, setOpening] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [typedPath, setTypedPath] = useState("");

  const groups = useMemo(() => groupProjectRecents(projects), [projects]);
  const recordedRoot = useRef<string | null>(null);
  useEffect(() => {
    const current = normalizeProjectPath(workspaceRoot ?? "");
    if (!current || recordedRoot.current === current) return;
    recordedRoot.current = current;
    const known = useProjectRecentsStore
      .getState()
      .projects.some((project) => normalizeProjectPath(project.path) === current);
    if (!known) addOrTouch(current);
  }, [workspaceRoot, addOrTouch]);
  useEffect(() => {
    if (!config || !workspaceRoot) return;
    const controller = new AbortController();
    getWorkspaceRecent(config, workspaceRoot, { signal: controller.signal })
      .then((answer) => {
        if (!controller.signal.aborted) syncRecents(answer?.recents, workspaceRoot);
      })
      .catch(() => undefined);
    return () => controller.abort();
  }, [config, workspaceRoot, syncRecents]);
  const active = normalizeProjectPath(activePath ?? workspaceRoot);

  function selectProject(path: string) {
    const project = addOrTouch(path);
    if (!project) return;
    onWorkspaceChange(project.path);
  }

  async function openProjectDirectory() {
    if (opening || disabled) return;
    setOpening(true);
    setError(null);
    try {
      const picked = await pickDirectory();
      if (typeof picked !== "string" || !picked.trim()) return;
      selectProject(picked);
    } catch (reason) {
      setError(reason instanceof Error ? reason.message : String(reason));
    } finally {
      setOpening(false);
    }
  }

  function openTypedPath() {
    if (disabled) return;
    const path = typedPath.trim();
    if (!path) {
      setError(emptyPathMessage);
      return;
    }
    setError(null);
    selectProject(path);
    setTypedPath("");
  }

  return {
    projects,
    groups,
    active,
    remove,
    togglePinned,
    setGroup,
    opening,
    error,
    typedPath,
    setTypedPath,
    selectProject,
    openProjectDirectory,
    openTypedPath,
  };
}
