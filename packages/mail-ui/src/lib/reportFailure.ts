import { flushTelemetry, trace } from "./telemetry.js";

/**
 * Records a call that failed without a visible result: a console trail plus an
 * error breadcrumb carrying only the error name and the call site, never the message.
 */
export function reportFailure(site: string, error: unknown): void {
  console.error(`[${site}]`, error);
  trace("error", "ui.call_failed", {
    kind: error instanceof Error && error.name ? error.name : typeof error,
    code: site,
  });
}

/**
 * For an error boundary. Only the error name and the boundary's name are recorded, never the message
 * (could hold user data) or the component stack (could hold paths under the user's home). Flushes at
 * once so the record survives a renderer that hangs right after.
 */
export function reportRenderError(boundary: string | undefined, error: Error, componentStack?: unknown): void {
  console.error("[ErrorBoundary]", boundary ?? "root", error, componentStack);
  trace("error", "render.error", { kind: error.name || "Error", code: boundary ?? "root" });
  void flushTelemetry();
}
