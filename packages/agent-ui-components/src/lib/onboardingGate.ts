// A normal engine boot with a known workspace is not an onboarding moment:
// flashing the start-point chooser (with a Retry button) during the first
// seconds of every launch reads as a failure and swaps layouts once the
// engine arrives. The chooser is only for "no workspace yet" or "engine failed".
//
// It must NOT key off a "starting/connecting" allowlist: the real boot status
// is often a session-level string like "Ready in <workspace>" that matches no
// such word, so an allowlist wrongly treats a healthy boot as a failure and
// flashes the chooser. Instead, with a known workspace, stay quiet through the
// entire boot and surface the chooser only on an explicit engine-failure status.
const ENGINE_FAILURE =
  /unavailable|unreachable|failed|refused|\berror\b|stopped|disconnect|offline/i;

export function shouldShowOnboardingPanel(args: {
  engineReady: boolean;
  status: string;
  workspaceRoot: string;
}): boolean {
  if (args.engineReady) return false;
  if (args.workspaceRoot.trim() === "") return true;
  return ENGINE_FAILURE.test(args.status);
}

/** A free trial counts as the Pro step done; only skipping it does not. */
export function isProStepDone(pro: string): boolean {
  return pro !== "skipped";
}
