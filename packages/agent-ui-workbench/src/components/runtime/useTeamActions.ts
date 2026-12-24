import { useState } from "react";

export function useTeamActions({
  selectedSessionId,
  pendingName,
  runPendingName,
  onRun,
  onDelete,
}: {
  selectedSessionId?: string | null;
  pendingName: string | null;
  runPendingName: string | null;
  onRun: (name: string, goal: string) => void;
  onDelete: (name: string) => void;
}) {
  const [expandedTeam, setExpandedTeam] = useState<string | null>(null);
  const [goalDrafts, setGoalDrafts] = useState<Record<string, string>>({});
  const [pendingDelete, setPendingDelete] = useState<string | null>(null);

  const goal = (name: string) => goalDrafts[name] ?? "";

  return {
    expandedTeam,
    pendingDelete,
    goal,
    setGoal: (name: string, value: string) =>
      setGoalDrafts((drafts) => ({ ...drafts, [name]: value })),
    toggle: (name: string) => setExpandedTeam((current) => (current === name ? null : name)),
    canOpen: (name: string) => Boolean(selectedSessionId) && runPendingName !== name,
    canRun: (name: string) =>
      Boolean(selectedSessionId) && runPendingName !== name && Boolean(goal(name).trim()),
    isRunning: (name: string) => runPendingName === name,
    canDelete: (name: string) => pendingName !== name,
    run: (name: string) => {
      onRun(name, goal(name).trim());
      setExpandedTeam(null);
    },
    requestDelete: (name: string) => setPendingDelete(name),
    cancelDelete: () => setPendingDelete(null),
    confirmDelete: () => {
      if (pendingDelete) onDelete(pendingDelete);
      setPendingDelete(null);
    },
  } as const;
}
