import { createNativeBootProbation } from "@rightkit/app-update/native";
import { useEffect, useRef } from "react";
import { logs } from "./logs.js";
import { getAppVersion, invoke, listen } from "../host/tauriHost.js";

export const bootProbation = createNativeBootProbation({ invoke, listen });

export async function beginBootProbation(toVersion: string): Promise<void> {
  try {
    await bootProbation.begin(toVersion);
  } catch {
  }
}

type BootDecision = Awaited<ReturnType<typeof bootProbation.evaluateBoot>>;
export type BootFailure = Extract<BootDecision, { kind: "reinstall_required" }>;

let evaluated: Promise<BootDecision | null> | null = null;
let told = false;
let acknowledged = false;

/**
 * Reports a healthy start once `ready`. When the update never started properly, `onReinstallRequired` is called once
 * with the failed version and the one to reinstall: the app has to show it, because nothing is restored by itself.
 */
export function useBootProbation(ready: boolean, onReinstallRequired?: (failure: BootFailure) => void): void {
  const tell = useRef(onReinstallRequired);
  tell.current = onReinstallRequired;
  const listening = onReinstallRequired !== undefined;

  useEffect(() => {
    let mounted = true;
    evaluated ??= getAppVersion()
      .then((version) => bootProbation.evaluateBoot(version))
      .then((decision) => {
        if (decision.kind === "reinstall_required") {
          logs.error("boot_failed", { surface: "updater", kind: "reinstall_required" });
        }
        return decision;
      })
      .catch(() => null);
    void evaluated.then((decision) => {
      if (!mounted || told || decision?.kind !== "reinstall_required" || !tell.current) return;
      told = true;
      tell.current(decision);
    });
    return () => { mounted = false; };
  }, [listening]);

  useEffect(() => {
    // Once per page: a later report, after a reconnect, would erase the record of an update installed since.
    if (!ready || acknowledged) return;
    acknowledged = true;
    void (evaluated ?? Promise.resolve())
      .then(() => bootProbation.acknowledgeHealthy())
      .catch(() => { acknowledged = false; });
  }, [ready]);
}
