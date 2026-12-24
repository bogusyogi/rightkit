import { type AuthStatus, isSignedIn, type WhisperRuntimeStatus } from "../contract.js";

/** Which state a source's account row shows; the host words it. */
export function accountState(status: AuthStatus | undefined): "checking" | "signed-in" | "signed-out" {
  if (!status) return "checking";
  return isSignedIn(status) ? "signed-in" : "signed-out";
}

/** Which state the speech service row shows; a refresh keeps the last report on screen. */
export function speechRuntimeState(
  status: WhisperRuntimeStatus | null,
  loading: boolean,
): "checking" | "running" | "stopped" | "unreported" {
  if (!status) return loading ? "checking" : "unreported";
  return status.tdt_model_ok ? "running" : "stopped";
}
