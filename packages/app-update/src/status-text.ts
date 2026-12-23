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

export const DEFAULT_UPDATE_STATUS_TEXT: UpdateStatusTextLabels = {
  upToDate: 'Up to date',
  patchAvailable: (version) => `Patch ${version} available`,
  eligibleAvailable: (version) => `Update ${version} available`,
  upgradeRequired: (version) => `Update ${version} requires an upgrade`,
  ready: 'Update installed — restarting',
  checking: 'Checking…',
  downloading: (pct) => `Downloading ${pct}%`,
};

/** One line for an update status; empty for states that show nothing. */
export function updateStatusText(update: AutoUpdateStatus, labels: Partial<UpdateStatusTextLabels> = {}): string {
  const text = { ...DEFAULT_UPDATE_STATUS_TEXT, ...labels };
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
