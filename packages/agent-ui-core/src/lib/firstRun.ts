import { commands } from "../host/commands.js";

export async function readSetupPending(): Promise<boolean> {
  try {
    const state = await commands.onboarding_state();
    return state.complete !== true;
  } catch {
    return false;
  }
}

export function reopenSetup(): Promise<void> {
  return commands.reopen_onboarding();
}
