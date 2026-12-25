// What every mail app does around its first render.
import { configureMailHost, type MailHostConfig } from "../lib/host.js";
import { configureLegalManifest } from "../lib/legal.js";
import { startPerfMonitor } from "../lib/perfMonitor.js";
import { perfEvent } from "../lib/telemetry.js";
import { showPreferenceWriteErrors, startMailStoreTrace } from "./mailActions.js";

/**
 * The host and the legal manifest (the file's exact text), before the preferences are booted and before anything
 * that reads the store is imported.
 */
export async function bootMailHost(host: MailHostConfig, legalManifestText: string): Promise<void> {
  await configureMailHost(host);
  await configureLegalManifest(legalManifestText);
}

/** Once the preferences are booted: refused preference writes are shown, store changes and UI stalls are traced. */
export function startMailDiagnostics(): void {
  showPreferenceWriteErrors();
  startMailStoreTrace();
  startPerfMonitor(perfEvent);
}
