import { createNativeBootProbation } from "@rightkit/app-update/native";
import { useEffect } from "react";
import { logs } from "./logs.js";
import { getAppVersion, invoke, listen } from "../host/tauriHost.js";

export const bootProbation = createNativeBootProbation({ invoke, listen });

export async function beginBootProbation(toVersion: string): Promise<void> {
  try {
    await bootProbation.begin(toVersion);
  } catch {
  }
}

let evaluated: Promise<unknown> | null = null;

export function useBootProbation(ready: boolean): void {
  useEffect(() => {
    evaluated ??= getAppVersion()
      .then((version) => bootProbation.evaluateBoot(version))
      .then((decision) => {
        if (decision.kind === "reinstall_required") {
          logs.error("boot_failed", { surface: "updater", kind: "reinstall_required" });
        }
      })
      .catch(() => undefined);
  }, []);
  useEffect(() => {
    if (!ready) return;
    void (evaluated ?? Promise.resolve())
      .then(() => bootProbation.acknowledgeHealthy())
      .catch(() => undefined);
  }, [ready]);
}
