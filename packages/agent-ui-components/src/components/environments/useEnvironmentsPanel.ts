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
    actions,
  };
}
