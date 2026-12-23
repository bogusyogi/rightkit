// The meaning-search model is fetched without a visit to Settings: the first unlocked start of a computer that lacks it.
import { useEffect } from "react";
import { installSemanticModel, semanticIndexStatus, semanticModelStatus } from "./ipc/semantic.js";
import { reportFailure } from "./reportFailure.js";

export const MODEL_RETRY_MS = 60 * 60 * 1000;

export interface SemanticModelDownloadDeps {
  indexStatus: typeof semanticIndexStatus;
  modelStatus: typeof semanticModelStatus;
  install: typeof installSemanticModel;
  onError: (error: unknown) => void;
}

/**
 * One download at a time, and at most one waiting retry. `start` checks now; `stop` drops the waiting retry and lets a
 * running download end. A metered connection, a failure, and an install that somebody else already started are looked
 * at again an hour later. Once the model is here, or this computer cannot use one, nothing is asked again.
 */
export function createSemanticModelDownload(deps: SemanticModelDownloadDeps) {
  let settled = false;
  let running = false;
  let wanted = false;
  let timer: ReturnType<typeof setTimeout> | undefined;

  /** True when there is nothing left to do. */
  async function attempt(): Promise<boolean> {
    if (!(await deps.indexStatus()).can_install) return true;
    const model = await deps.modelStatus();
    // Without the runtime the model cannot be used, so it is not worth the download.
    if (model.installed || !model.runtime_available) return true;
    if (model.metered) return false;
    // The engine answers null when an install is already running: how that one ends is not known here.
    return (await deps.install()) !== null;
  }

  async function start(): Promise<void> {
    wanted = true;
    if (settled || running) return;
    clearTimeout(timer);
    running = true;
    try {
      settled = await attempt();
    } catch (error) {
      deps.onError(error);
    } finally {
      running = false;
    }
    if (!settled && wanted) timer = setTimeout(() => void start(), MODEL_RETRY_MS);
  }

  function stop(): void {
    wanted = false;
    clearTimeout(timer);
  }

  return { start, stop };
}

const download = createSemanticModelDownload({
  indexStatus: semanticIndexStatus,
  modelStatus: semanticModelStatus,
  install: installSemanticModel,
  onError: (error) => reportFailure("semantic.model-download", error),
});

/**
 * Downloads the model in the background while `enabled`; pass the app lock's `unlocked`, since a locked database cannot
 * be read. The Download button in Settings does not wait for any of this.
 */
export function useSemanticModelDownload(enabled: boolean): void {
  useEffect(() => {
    if (!enabled) return;
    void download.start();
    return () => download.stop();
  }, [enabled]);
}
