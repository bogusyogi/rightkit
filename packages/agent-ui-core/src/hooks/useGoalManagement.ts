import { useCallback, useEffect, useRef, useState } from "react";
import {
  clearGoal,
  editGoal as editGoalApi,
  getGoalSnapshot,
  orchestrate,
  pauseGoal as pauseGoalApi,
  permissionModeSettled,
  resumeGoal as resumeGoalApi,
  setGoal,
} from "../lib/daemon.js";
import type { DaemonConfig, GoalSnapshotV1, ProtocolEvent } from "../lib/types.js";

interface UseGoalManagementOptions {
  config: DaemonConfig | null;
  sessionId: string | null;
  formatError: (error: unknown, fallback: string) => string;
  onStatus: (status: string) => void;
}

export function useGoalManagement({
  config,
  sessionId,
  formatError,
  onStatus,
}: UseGoalManagementOptions) {
  const [activeGoal, setActiveGoal] = useState<GoalSnapshotV1 | null>(null);
  const [goalComposer, setGoalComposer] = useState("");
  const [showGoalComposer, setShowGoalComposer] = useState(false);
  const sessionGeneration = useRef(0);
  const currentSessionId = useRef(sessionId);

  const resetGoal = useCallback(() => {
    setActiveGoal(null);
    setGoalComposer("");
    setShowGoalComposer(false);
  }, []);

  const toggleGoalComposer = useCallback(() => {
    if (!sessionId) {
      onStatus("Send a first message, then set a goal");
      return;
    }
    setShowGoalComposer((visible) => !visible);
  }, [onStatus, sessionId]);

  const hydrateGoal = useCallback(async () => {
    if (!config || !sessionId) return;
    const capturedSessionId = sessionId;
    const capturedGeneration = sessionGeneration.current;
    // An action finishes with the callbacks of the session it started in, which may be left.
    const stillShown = () =>
      sessionGeneration.current === capturedGeneration && currentSessionId.current === capturedSessionId;
    try {
      const snapshot = await getGoalSnapshot(config, capturedSessionId);
      if (stillShown()) setActiveGoal(snapshot);
    } catch (error) {
      if (stillShown()) onStatus(formatError(error, "Load goal failed"));
    }
  }, [config, formatError, onStatus, sessionId]);

  useEffect(() => {
    if (currentSessionId.current === sessionId) return;
    currentSessionId.current = sessionId;
    sessionGeneration.current += 1;
    resetGoal();
  }, [resetGoal, sessionId]);

  useEffect(() => {
    void hydrateGoal();
  }, [hydrateGoal]);

  const applyGoalEvent = useCallback(
    (event: ProtocolEvent) => {
      if (event.$kind !== "goalProgressUpdated" || event.sessionId !== sessionId) return;
      const {
        $kind: _kind,
        sessionId: _sessionId,
        seq: _seq,
        createdAt: _createdAt,
        ...snapshot
      } = event;
      setActiveGoal(snapshot);
    },
    [sessionId],
  );

  const createGoal = useCallback(
    async (textOverride?: string) => {
      const text = (textOverride ?? goalComposer).trim();
      if (!text || !config || !sessionId) return;
      setGoalComposer("");
      setShowGoalComposer(false);
      try {
        // Before the goal is stored: a failed pick must leave none behind.
        await permissionModeSettled(sessionId);
        await setGoal(config, sessionId, text);
        await orchestrate(config, sessionId, text);
        await hydrateGoal();
      } catch (err) {
        onStatus(formatError(err, "Set goal failed"));
      }
    },
    [config, formatError, goalComposer, hydrateGoal, onStatus, sessionId],
  );

  const clearActiveGoal = useCallback(async () => {
    if (!config || !sessionId) return;
    try {
      await clearGoal(config, sessionId);
      if (currentSessionId.current === sessionId) setActiveGoal(null);
    } catch (err) {
      onStatus(formatError(err, "Clear goal failed"));
    }
  }, [config, formatError, onStatus, sessionId]);

  const pauseGoal = useCallback(async () => {
    if (!config || !sessionId) return;
    try {
      await pauseGoalApi(config, sessionId);
      await hydrateGoal();
    } catch (err) {
      onStatus(formatError(err, "Pause goal failed"));
    }
  }, [config, formatError, hydrateGoal, onStatus, sessionId]);

  const resumeGoal = useCallback(async () => {
    if (!config || !sessionId) return;
    try {
      await resumeGoalApi(config, sessionId);
      await hydrateGoal();
    } catch (err) {
      onStatus(formatError(err, "Resume goal failed"));
    }
  }, [config, formatError, hydrateGoal, onStatus, sessionId]);

  const editGoal = useCallback(
    async (text: string) => {
      if (!config || !sessionId) return;
      try {
        await editGoalApi(config, sessionId, { text });
        await hydrateGoal();
      } catch (err) {
        onStatus(formatError(err, "Edit goal failed"));
      }
    },
    [config, formatError, hydrateGoal, onStatus, sessionId],
  );

  return {
    activeGoal,
    goalComposer,
    showGoalComposer,
    setGoalComposer,
    toggleGoalComposer,
    createGoal,
    clearActiveGoal,
    pauseGoal,
    resumeGoal,
    editGoal,
    applyGoalEvent,
    hydrateGoal,
    resetGoal,
  };
}

export type UseGoalManagementReturn = ReturnType<typeof useGoalManagement>;
