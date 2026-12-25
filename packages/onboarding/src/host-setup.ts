import { useCallback, useEffect, useMemo, useState } from "react";
import { licenseBackendFromView } from "./adapters.js";
import { onboardingStateKey } from "./Onboarding.js";
import type { LicenseBackend, SettingsBackend, SettingsRevision } from "./types.js";

export type HostProStatus = "activated" | "trial" | "skipped";

function asProStatus(value: unknown): HostProStatus | null {
  return value === "activated" || value === "trial" || value === "skipped" ? value : null;
}

export interface UseHostLicenseStepOptions {
  settings: SettingsBackend<SettingsRevision>;
  /** Settings key the chosen status is remembered under. */
  storageKey: string;
  client: Parameters<typeof licenseBackendFromView>[0];
  messageText: NonNullable<Parameters<typeof licenseBackendFromView>[1]>["messageText"];
  wording: {
    activeLabel: string;
    trialStatus: string;
    trialDetail: string;
    noLicenceDetail: string;
    notAccepted: string;
  };
}

/** The licence step's backend over a host licence client, remembering whether the person activated, tried or skipped. */
export function useHostLicenseStep({ settings, storageKey, client, messageText, wording }: UseHostLicenseStepOptions) {
  const { activeLabel, trialStatus, trialDetail, noLicenceDetail, notAccepted } = wording;
  const [proStatus, setProStatus] = useState<HostProStatus>("skipped");
  useEffect(() => {
    void settings
      .load()
      .then(({ values }) => {
        const stored = asProStatus(values[storageKey]);
        if (stored) setProStatus(stored);
      })
      .catch(() => undefined);
  }, [settings, storageKey]);
  const choosePro = useCallback(
    (next: HostProStatus) => {
      setProStatus(next);
      void settings.patch({ [storageKey]: next }).catch(() => undefined);
    },
    [settings, storageKey],
  );
  const shared = useMemo(
    () => licenseBackendFromView(client, { messageText, labels: { active: activeLabel, trial: trialStatus } }),
    [client, messageText, activeLabel, trialStatus],
  );
  const licenseBackend = useMemo<LicenseBackend>(
    () => ({
      async load() {
        const state = await shared
          .load()
          .catch(() => ({ status: "none" as const, detail: noLicenceDetail }));
        if (state.status === "active") choosePro("activated");
        return state;
      },
      async activate(key) {
        if (!shared.activate) throw new Error(notAccepted);
        const state = await shared.activate(key);
        if (state.status !== "active") throw new Error(state.detail || notAccepted);
        choosePro("activated");
        return state;
      },
      async startTrial() {
        choosePro("trial");
        return { status: "trial", label: trialStatus, detail: trialDetail };
      },
    }),
    [shared, choosePro, noLicenceDetail, notAccepted, trialStatus, trialDetail],
  );
  return { proStatus, licenseBackend };
}

export interface HostRoster<Model extends { id: string }> {
  models: Model[];
  primaryId?: string | null;
}

/**
 * Loads the models the setup may choose from and, when the current choice is not among them, picks the primary one
 * (else the first). `load` is null until the host can be asked and must keep its identity until that changes.
 */
export function useHostRoster<Model extends { id: string }>({
  load,
  chosen,
  choose,
  describeError,
}: {
  load: (() => Promise<HostRoster<Model>>) | null;
  chosen: string;
  choose: (id: string) => void;
  describeError: (error: unknown) => string;
}) {
  const [models, setModels] = useState<Model[]>([]);
  const [error, setError] = useState<string | null>(null);
  useEffect(() => {
    if (!load) return;
    let cancelled = false;
    void load()
      .then((roster) => {
        if (cancelled) return;
        setModels(roster.models);
        if (roster.models.length > 0 && !roster.models.some((model) => model.id === chosen)) {
          const primary = roster.models.find((model) => model.id === roster.primaryId);
          choose((primary ?? roster.models[0]).id);
        }
      })
      .catch((err) => {
        if (!cancelled) setError(describeError(err));
      });
    return () => {
      cancelled = true;
    };
  }, [load, chosen, choose, describeError]);
  const chosenSelectable = models.length === 0 || models.some((model) => model.id === chosen);
  return { models, error, chosenSelectable };
}

/** The line a host's last setup step shows: a model roster that failed to load matters more than the connection. */
export function rosterStatusLine(rosterError: string | null, connectionStatus: string | null | undefined): string {
  return rosterError ?? connectionStatus ?? "";
}

/** Tells the host setup is done, drops the stored progress (and the host's own keys) and closes the window. */
export async function completeHostSetup({
  settings,
  complete,
  forget,
}: {
  settings: SettingsBackend<SettingsRevision>;
  complete: () => Promise<unknown>;
  forget: string[];
}): Promise<void> {
  await complete();
  await settings
    .patch(Object.fromEntries([onboardingStateKey(), ...forget].map((key) => [key, null])))
    .catch(() => undefined);
  window.close();
}
