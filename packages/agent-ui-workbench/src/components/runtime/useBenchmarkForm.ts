import { useState } from "react";

import type { BenchmarkReport, BenchmarkRunRequest, TerminalBenchTask } from "@rightkit/agent-ui-core/lib/types";

export const MIN_BENCHMARK_REPEATS = 1;
export const MAX_BENCHMARK_REPEATS = 20;

export function benchmarkRepeatsAllowed(repeats: number): boolean {
  return Number.isInteger(repeats) && repeats >= MIN_BENCHMARK_REPEATS && repeats <= MAX_BENCHMARK_REPEATS;
}

export function useBenchmarkForm({
  defaultRole,
  defaultAgent,
  selectedSessionId,
  pending,
  terminalBenchTasks,
  terminalBenchPending,
  onRunBenchmark,
  onRunTerminalBench,
}: {
  defaultRole: string;
  defaultAgent: string;
  selectedSessionId?: string | null;
  pending: boolean;
  terminalBenchTasks: TerminalBenchTask[];
  terminalBenchPending: boolean;
  onRunBenchmark: (body: BenchmarkRunRequest) => void;
  onRunTerminalBench: (taskId: string, agent: string) => void;
}) {
  const [role, setRole] = useState(defaultRole);
  const [model, setModel] = useState("");
  const [goal, setGoal] = useState("");
  const [repeats, setRepeats] = useState(3);
  const [terminalTaskId, setTerminalTaskId] = useState("");
  const [terminalAgent, setTerminalAgent] = useState(defaultAgent);
  const effectiveTaskId = terminalTaskId || terminalBenchTasks[0]?.id || "";
  const selectedTerminalTask = terminalBenchTasks.find((task) => task.id === effectiveTaskId);
  const canRun =
    Boolean(selectedSessionId) &&
    role.trim().length > 0 &&
    goal.trim().length > 0 &&
    benchmarkRepeatsAllowed(repeats) &&
    !pending;
  const canRunTerminal =
    Boolean(selectedSessionId) &&
    Boolean(effectiveTaskId) &&
    terminalAgent.trim().length > 0 &&
    !terminalBenchPending;
  const run = () =>
    onRunBenchmark({
      role: role.trim(),
      model: model.trim() || undefined,
      goal: goal.trim(),
      repeats,
    });
  const runTerminal = () => onRunTerminalBench(effectiveTaskId, terminalAgent.trim());

  return {
    role,
    setRole,
    model,
    setModel,
    goal,
    setGoal,
    repeats,
    setRepeats,
    setTerminalTaskId,
    terminalAgent,
    setTerminalAgent,
    effectiveTaskId,
    selectedTerminalTask,
    canRun,
    canRunTerminal,
    run,
    runTerminal,
  } as const;
}

export function benchmarkRowSummary(row: BenchmarkReport) {
  return {
    rate: Number.isFinite(row.successRate) ? row.successRate : 0,
    modelSlug: row.model.includes("/") ? row.model.split("/").slice(-1)[0] : row.model,
  };
}

/** What the verifier printed, else what it failed with; null when it said nothing. */
export function benchmarkVerifierOutput(result: {
  verifyOutput?: string | null;
  verifyError?: string | null;
}): string | null {
  return result.verifyOutput || result.verifyError || null;
}

/** The model a benchmark row names. */
export function benchmarkModelLabel(row: BenchmarkReport): string {
  return benchmarkRowSummary(row).modelSlug || row.model;
}
