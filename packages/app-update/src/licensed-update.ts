import {
  createAutoUpdateClient,
  type AutoUpdateClient,
  type AutoUpdateStatus,
  type CheckForUpdate,
} from './index.js';
import { isUpdateTierEligible } from './session-helpers.js';

export interface LicensedUpdaterOptions<License> {
  /** The app's update check. Credentials are attached on the native side, so no headers are sent from here. */
  check: CheckForUpdate;
  /** Read the licence at the start of each check. */
  loadLicense: () => Promise<License>;
  /** Whether that licence covers a feature (`update` tier) release. Patches need none. */
  isLicensed: (license: License) => boolean;
  /**
   * Run before a feature update installs: a fresh signed entitlement is needed, which the native install reads
   * from the credential store. Patches never carry credentials, so it is not run for them.
   */
  refreshLicense: () => Promise<unknown>;
  /** Metadata-only feature release version used to nudge an install that is not eligible. */
  getProUpdateVersion?: () => Promise<string | null> | string | null;
  /** Restart the app once an install is `ready`. */
  relaunch: () => Promise<void> | void;
  /** `error` text when `install()` is called without an eligible update found by `check()`. */
  notCheckedMessage: string;
}

export interface LicensedUpdater {
  check(): Promise<AutoUpdateStatus>;
  install(): Promise<AutoUpdateStatus>;
}

/**
 * Manual check-then-install for a licensed app: `check()` keeps the client of an eligible update, and
 * `install()` installs that one and restarts. Nothing installs on its own.
 */
export function createLicensedUpdater<License>(options: LicensedUpdaterOptions<License>): LicensedUpdater {
  let pending: AutoUpdateClient | null = null;
  return {
    async check() {
      const license = await options.loadLicense();
      const client = createAutoUpdateClient({
        check: options.check,
        getHeaders: () => undefined,
        getInstallHeaders: async (tier) => {
          if (tier !== 'patch') await options.refreshLicense();
          return undefined;
        },
        getProUpdateVersion: options.getProUpdateVersion,
        isEligible: (tier) => isUpdateTierEligible(tier, () => options.isLicensed(license)),
        shouldAutoInstall: () => false,
      });
      pending = client;
      const status = await client.checkOnce();
      if (status.kind !== 'available' || !status.eligible) pending = null;
      return status;
    },
    async install() {
      if (!pending) return { kind: 'error', message: options.notCheckedMessage };
      const status = await pending.installAvailable();
      if (status.kind === 'ready') await options.relaunch();
      return status;
    },
  };
}
