import type { AutoUpdateStatus } from './index.js';

export interface UpdateStatusTextLabels {
  upToDate: string;
  patchAvailable: (version: string) => string;
  eligibleAvailable: (version: string) => string;
  upgradeRequired: (version: string) => string;
  ready: string;
  checking: string;
  downloading: (pct: number) => string;
}

/** One line for an update status, in the app's words; empty for states that show nothing. */
export function updateStatusText(update: AutoUpdateStatus, text: UpdateStatusTextLabels): string {
  switch (update.kind) {
    case 'up_to_date':
      return text.upToDate;
    case 'available':
      if (update.tier === 'patch') return text.patchAvailable(update.version);
      if (update.eligible) return text.eligibleAvailable(update.version);
      return text.upgradeRequired(update.version);
    case 'error':
      return update.message;
    case 'ready':
      return text.ready;
    case 'checking':
      return text.checking;
    case 'downloading':
      return text.downloading(Math.round(update.pct));
    case 'deferred':
      return update.reason;
    default:
      return '';
  }
}
