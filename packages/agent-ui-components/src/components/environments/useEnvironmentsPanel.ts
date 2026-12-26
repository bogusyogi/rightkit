import { useEffect, useState } from "react";
import { useEnvironmentsStore } from "@rightkit/agent-ui-core/state/environmentsStore";
import type { DaemonConfig } from "@rightkit/agent-ui-core/lib/types";

/** The environment work runs in: the selected one, once its runtime is supported. */
export function activeEnvironmentId(
  environments: readonly { id: string; runtimeSupported: boolean }[],
  selectedId: string | null,
): string | null {
  return environments.find((environment) => environment.id === selectedId && environment.runtimeSupported)?.id ?? null;
}

/** An unfinished run can be cancelled; any other can only be run again. */
export function isScriptRunUnfinished(run: { state: string }): boolean {
  return run.state === "running" || run.state === "pending";
}

export function environmentRuntimeState(
  selected: { runtimeSupported: boolean } | undefined,
  fallbackRequired: boolean,
): "ready" | "fallback" | "unselected" {
  if (selected?.runtimeSupported) return "ready";
  return fallbackRequired ? "fallback" : "unselected";
}

export function scriptRunOutcome(state: string): "succeeded" | "failed" | "open" {
  if (state === "completed") return "succeeded";
  return state === "failed" || state === "timedOut" || state === "unsupported" ? "failed" : "open";
}

export function formatScriptLog(
  lines: readonly { ts: string | number; stream: string; line: string }[],
): string {
  return lines.map((line) => `[${line.ts}] ${line.stream}: ${line.line}`).join("\n");
}

/** Environment pane behaviour: list loading, availability and fallback derivation, and every environment and script action. */
export function useEnvironmentsPanel(config: DaemonConfig | null, workspaceRoot: string) {
  const store = useEnvironmentsStore();
  const { list, selectedId, fallbackId, reset, loadList, loadScripts } = store;

  const [expandedRunId, setExpandedRunId] = useState<string | null>(null);
  const allEnvironments = list?.environments ?? [];
  const notYetAvailable = allEnvironments.filter(
    (environment) => !environment.runtimeSupported && environment.setupState === "unsupported",
  );
  const environments = allEnvironments.filter((environment) => !notYetAvailable.includes(environment));
  const selectedEnvironment = environments.find((environment) => environment.id === selectedId);
  const fallbackEnvironment = environments.find((environment) => environment.id === fallbackId);
  const fallbackRequired = Boolean(
    fallbackEnvironment && selectedEnvironment && !selectedEnvironment.runtimeSupported,
  );

  useEffect(() => {
    reset();
    if (!config || !workspaceRoot.trim()) return;
    void loadList(config, workspaceRoot);
    void loadScripts(config, workspaceRoot);
  }, [config, workspaceRoot, reset, loadList, loadScripts]);

  const actions = {
    select: (environmentId: string) => config && void store.select(config, workspaceRoot, environmentId),
    test: (environmentId: string) => config && void store.test(config, workspaceRoot, environmentId),
    runScript: (scriptId: string) => config && void store.runScript(config, workspaceRoot, scriptId),
    loadRunLogs: (runId: string) => config && void store.loadRunLogs(config, workspaceRoot, runId),
    cancelRun: (runId: string, scriptId: string) =>
      config && void store.cancelRun(config, workspaceRoot, runId, scriptId),
    rerunRun: (runId: string, scriptId: string) =>
      config && void store.rerunRun(config, workspaceRoot, runId, scriptId),
  };

  type ActionKind = "select" | "test" | "run" | "logs" | "cancel" | "rerun";
  /** Whether that action on that environment, script or run is in flight. */
  const isActionPending = (action: ActionKind, id: string) => store.actionPending === `${action}:${id}`;
  /** An action needs a connection and cannot be started while it is already in flight. */
  const canAct = (action: ActionKind, id: string) => Boolean(config) && !isActionPending(action, id);

  return {
    listPending: store.listPending,
    selectedId,
    activeId: activeEnvironmentId(environments, selectedId),
    testResults: store.testResults,
    scripts: store.scripts,
    scriptsPending: store.scriptsPending,
    scriptRuns: store.scriptRuns,
    actionPending: store.actionPending,
    error: store.error,
    expandedRunId,
    setExpandedRunId,
    notYetAvailable,
    environments,
    selectedEnvironment,
    fallbackEnvironment,
    fallbackRequired,
    runtimeState: environmentRuntimeState(selectedEnvironment, fallbackRequired),
    isActionPending,
    canAct,
    /** Only an environment with a supported runtime can be selected or tested from its own entry. */
    canUse: (action: "select" | "test", environment: { id: string; runtimeSupported: boolean }) =>
      environment.runtimeSupported && canAct(action, environment.id),
    /** Shows a run's log, or hides it when it is the one shown. */
    toggleRunLogs: (runId: string) => setExpandedRunId((current) => (current === runId ? null : runId)),
    actions,
  };
}
