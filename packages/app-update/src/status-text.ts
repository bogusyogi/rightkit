import type { AutoUpdateStatus } from './index.js';

export interface UpdateStatusTextLabels {
  upToDate: string;
  patchAvailable: (version: string) => string;
  eligibleAvailable: (version: string) => string;
  upgradeRequired: (version: string) => string;
  ready: string;
  checking: string;
  downloading: (pct: number) => string;
  /** A patch that cannot be installed right now. Unset: the `patchAvailable` line, as before. */
  patchBlocked?: (version: string) => string;
  /** A downloaded update waiting to install. Unset: an empty line, as before. */
  staged?: string;
  /** The idle state. Unset: an empty line, as before. */
  idle?: string;
  /** Shown when an error carries no message. Unset: the (empty) message, as before. */
  errorFallback?: string;
}

/** One line for an update status, in the app's words; empty for states that show nothing. */
export function updateStatusText(update: AutoUpdateStatus, text: UpdateStatusTextLabels): string {
  switch (update.kind) {
    case 'up_to_date':
      return text.upToDate;
    case 'available':
      if (update.tier === 'patch') {
        return !update.eligible && text.patchBlocked ? text.patchBlocked(update.version) : text.patchAvailable(update.version);
      }
      if (update.eligible) return text.eligibleAvailable(update.version);
      return text.upgradeRequired(update.version);
    case 'error':
      return update.message || text.errorFallback || update.message;
    case 'ready':
      return text.ready;
    case 'checking':
      return text.checking;
    case 'downloading':
      return text.downloading(Math.round(update.pct));
    case 'staged':
      return text.staged ?? '';
    case 'deferred':
      return update.reason;
    case 'idle':
      return text.idle ?? '';
    default:
      return '';
  }
}
