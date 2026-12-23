import { onboardingStateKey } from "./Onboarding.js";
import type { SettingsBackend, SettingsSnapshot, SettingsValues } from "./types.js";

/**
 * Session-only step progress. Durable state lives with the host: the accepted agreement
 * in the shell's receipt and completion in its onboarding flag.
 */
export function createSessionOnboardingSettings(): SettingsBackend {
  const key = onboardingStateKey();
  let state: Record<string, unknown> = {};
  let revision = 0;
  const snapshot = (): SettingsSnapshot => ({ values: { [key]: state }, revision });
  return {
    load: async () => snapshot(),
    patch: async (patch: SettingsValues) => {
      const next = patch[key] as Record<string, unknown> | undefined;
      if (next) {
        state = { ...state, ...next };
        revision += 1;
      }
      return snapshot();
    },
  };
}
