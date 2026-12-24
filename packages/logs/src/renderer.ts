import { installWindowCrashCapture } from './crash.js';
import type { LogsClient, LogsInvoke } from './index.js';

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

/** The part of a window that webview logging listens on. */
export interface WebviewLoggingTarget {
  addEventListener(type: 'error' | 'unhandledrejection' | 'pagehide', listener: (event: any) => void): void;
  removeEventListener(type: 'error' | 'unhandledrejection', listener: (event: any) => void): void;
}

export interface WebviewLoggingOptions {
  logs: Pick<LogsClient, 'info' | 'warn' | 'flush'>;
  /** Where the crash reports of `installWindowCrashCapture` go. */
  invoke: LogsInvoke;
  /** Which webview this is, sent as the `surface` field; the client's allow-list must name it. */
  surface: string;
  /** Resolves the device id; a host that cannot make one says so in the log. */
  deviceId(): Promise<unknown>;
  target?: WebviewLoggingTarget;
}

const started = new WeakSet<object>();

/**
 * Starts a webview's logging once per window: crash reports, a flush when the page goes away, `webview_started`, and
 * `device_id_unavailable` where the device id cannot be made.
 */
export function installWebviewLogging({ logs, invoke, surface, deviceId, target = globalThis as unknown as WebviewLoggingTarget }: WebviewLoggingOptions): void {
  if (started.has(target)) return;
  started.add(target);
  installWindowCrashCapture({ invoke, target });
  target.addEventListener('pagehide', () => void logs.flush());
  logs.info('webview_started', { surface });
  void deviceId().catch(() => logs.warn('device_id_unavailable', { surface }));
}
