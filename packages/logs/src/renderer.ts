import type { LogsClient } from './index.js';

/** The part of a window that renderer logging listens on. */
export interface RendererLoggingTarget {
  addEventListener(type: 'error' | 'unhandledrejection', listener: () => void): void;
}

const installed = new WeakSet<RendererLoggingTarget>();

/**
 * Logs `app_started` once, then `renderer_error` for each uncaught error and unhandled rejection of the window. Only the
 * fields `surface` and `kind` are sent, so the client's allow-list must name both; no message or stack leaves. Calling it
 * again for the same window does nothing. Crash reports with text are `installWindowCrashCapture`'s job.
 */
export function installRendererLogging(
  logs: Pick<LogsClient, 'info' | 'error'>,
  target: RendererLoggingTarget = globalThis as unknown as RendererLoggingTarget,
): void {
  if (installed.has(target)) return;
  installed.add(target);
  logs.info('app_started', { surface: 'renderer' });
  target.addEventListener('error', () => logs.error('renderer_error', { surface: 'renderer', kind: 'uncaught' }));
  target.addEventListener('unhandledrejection', () => logs.error('renderer_error', { surface: 'renderer', kind: 'rejection' }));
}
