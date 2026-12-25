import { isReleaseStatus } from '../index.js';
import type { AutoUpdateClient, AutoUpdateStatus, DownloadAvailableResult, ReleaseStatus, StagedUpdateHandle, UpdateTier } from '../index.js';
import type { BootProbationDecision } from '../probation.js';
import { createPersistedCheckCache } from '../check-cache.js';
import type { CheckCacheStore, PersistedCheckResult } from '../check-cache.js';
import { proUpdateVersion } from '../pro-update.js';
import { publicInstallerUrl as publicInstallerUrlFor } from '../suite-api.js';
import { isNewerVersion } from '../version.js';
/** Safe renderer DTOs for M12-DESIGN v3.1 section 2 + v3.2 (no cached view). */
export type UpdateKind = 'patch' | 'update';
export type UpdateRefusal = 'notLicensed' | 'expired' | 'revoked' | 'tierIneligible' | 'busy' | 'unresolved' | 'disabledNoPublicPatch' | 'offline' | 'none';
export type UpdateState = 'idle' | 'checking' | 'available' | 'downloading' | 'downloaded' | 'installing' | 'installed' | 'failed';
/**
 * Message text for the fixed message codes of the native update host. The keys are exactly the codes
 * `crates/rightkit-tauri-shell/src/update.rs` sends (`UpdateMessage`, camelCase); a key is added here only
 * with the native enum. Native sends the code, the renderer owns the text, and the text names no licence,
 * key, device or account.
 */
export const UPDATE_MESSAGES = Object.freeze({
  none: '',
  unconfigured: 'Updates are not available in this build.',
  busy: 'Another update operation is in progress. Try again in a moment.',
  deferred: 'The update will install when you are not in the middle of something.',
  restartRequired: 'The update is installed. Restart the app to finish.',
  unresolved: 'The last update did not finish. Try again to complete it.',
  networkUnavailable: 'Could not reach the update server. Check your connection and try again.',
  revoked: 'This update is not available for this installation.',
  expired: 'This update is no longer available.',
  forbidden: 'This window cannot manage updates.',
  unsupported: 'This feature is not available in this app.',
  updateRefused: 'This update cannot be installed on this installation.',
  updateFailed: 'The update could not be downloaded or installed.',
  verifyFailed: 'The update could not be verified.',
  storeFailed: 'The update could not be saved on this device.',
  unknown: 'Something went wrong.',
});
export type UpdateMessageCode = keyof typeof UPDATE_MESSAGES;
export type UpdateErrorCode = 'unconfigured' | 'busy' | 'unresolved' | 'network' | 'store' | 'verify' | 'forbidden' | 'unsupported' | 'unknown';
export interface UpdateCheckView {
  available: boolean; kind?: UpdateKind; version?: string; date?: string; notesSummary?: string;
  tier?: string; eligible: boolean; refusal: UpdateRefusal; handleId?: string; checkedAt: number; fresh: true;
}
export interface UpdateStatusView {
  state: UpdateState; handleId?: string; version?: string; kind?: UpdateKind;
  received?: number; total?: number; message: UpdateMessageCode;
}
export interface UpdateProgress { handleId: string; received: number; total?: number }
export interface UpdateDownloadResult {
  handleId: string; state: 'downloaded' | 'cancelled' | 'failed' | 'refused'; reason?: UpdateRefusal; message: UpdateMessageCode;
}
export interface UpdateInstallResult {
  state: 'installing' | 'refused' | 'failed'; reason?: UpdateRefusal | 'stale' | 'consumed' | 'deferred'; message: UpdateMessageCode;
}
export type Unlisten = () => void;
export interface NativeUpdateTransport {
  invoke<T>(command: string, args?: Record<string, unknown>): Promise<T>;
  listen<T>(event: string, callback: (event: { payload: T }) => void): Promise<Unlisten>;
}
export interface NativeUpdateClient {
  check(): Promise<UpdateCheckView>;
  status(): Promise<UpdateStatusView>;
  download(handleId: string): Promise<UpdateDownloadResult>;
  install(handleId: string): Promise<UpdateInstallResult>;
  cancel(handleId: string): Promise<{ cancelled: boolean }>;
  /**
   * Tell the native host the app is busy with work an install must not interrupt (`rightkit_update_set_busy`,
   * #1019). While busy, `install` answers `refused` with reason `deferred` and keeps the handle and its staged
   * bytes; install again after `setBusy(false)`. A check and a download are unaffected.
   */
  setBusy(busy: boolean): Promise<void>;
  /** Release status for the native app, read by the shell (`rightkit_update_release_status`) and validated against the release status schema. */
  releaseStatus(): Promise<ReleaseStatus>;
  /**
   * Restart the app after an install (`rightkit_update_relaunch`). The host refuses it unless an install completed,
   * and sequences the exit and the restart so the single-instance guard does not kill the replacement; use it
   * instead of a plugin `relaunch()`.
   */
  relaunch(): Promise<void>;
  onProgress(callback: (progress: UpdateProgress) => void): Promise<Unlisten>;
  /** Also cleans registrations whose asynchronous listen call has not resolved. */
  dispose(): void;
}
export class NativeUpdateClientError extends Error {
  readonly code: UpdateErrorCode;
  readonly messageCode: UpdateMessageCode;
  constructor(code: UpdateErrorCode = 'unknown', messageCode: UpdateMessageCode = 'unknown') {
    super(UPDATE_MESSAGES[messageCode]);
    this.name = 'NativeUpdateClientError'; this.code = code; this.messageCode = messageCode;
  }
}
/** The host refuses every operation because an installed update waits for the restart of the app. */
function needsRestart(error: unknown): boolean {
  return error instanceof NativeUpdateClientError && error.messageCode === 'restartRequired';
}
const kinds = ['patch', 'update'] as const;
const refusals = ['notLicensed', 'expired', 'revoked', 'tierIneligible', 'busy', 'unresolved', 'disabledNoPublicPatch', 'offline', 'none'] as const;
const states = ['idle', 'checking', 'available', 'downloading', 'downloaded', 'installing', 'installed', 'failed'] as const;
function releaseStatusView(value: unknown): ReleaseStatus {
  if (!isReleaseStatus(value)) return invalid();
  return value;
}
const errorCodes = ['unconfigured', 'busy', 'unresolved', 'network', 'store', 'verify', 'forbidden', 'unsupported', 'unknown'] as const;
type Data = Record<string, unknown>;
function invalid(): never { throw new NativeUpdateClientError(); }
function record(value: unknown): Data {
  if (value === null || typeof value !== 'object' || Array.isArray(value)) return invalid();
  return value as Data;
}
function member<T extends string>(value: unknown, values: readonly T[]): T {
  if (typeof value !== 'string' || !values.includes(value as T)) return invalid();
  return value as T;
}
function bool(value: unknown): boolean { return typeof value === 'boolean' ? value : invalid(); }
function numeric(value: unknown): number {
  return typeof value === 'number' && Number.isSafeInteger(value) && value >= 0 ? value : invalid();
}
function text(value: unknown, limit: number): string {
  return typeof value === 'string' && value.length <= limit && !/[\u0000-\u0008\u000b\u000c\u000e-\u001f\u007f]/u.test(value) ? value : invalid();
}
function handle(value: unknown): string {
  return typeof value === 'string' && /^[A-Za-z0-9_-]{1,256}$/u.test(value) ? value : invalid();
}
function message(value: unknown): UpdateMessageCode {
  return typeof value === 'string' && Object.hasOwn(UPDATE_MESSAGES, value) ? value as UpdateMessageCode : 'unknown';
}
function releaseFields(source: Data): { kind?: UpdateKind; version?: string } {
  const result: { kind?: UpdateKind; version?: string } = {};
  if (source.kind !== undefined) result.kind = member(source.kind, kinds);
  if (source.version !== undefined) result.version = text(source.version, 256);
  return result;
}
function counts(source: Data): { received?: number; total?: number } {
  const result: { received?: number; total?: number } = {};
  if (source.received !== undefined) result.received = numeric(source.received);
  if (source.total !== undefined) result.total = numeric(source.total);
  if (result.received !== undefined && result.total !== undefined && result.received > result.total) invalid();
  return result;
}
function checkView(value: unknown): UpdateCheckView {
  const source = record(value);
  const result: UpdateCheckView = {
    ...releaseFields(source), available: bool(source.available), eligible: bool(source.eligible),
    refusal: member(source.refusal, refusals), checkedAt: numeric(source.checkedAt), fresh: true,
  };
  if (source.fresh !== true) invalid();
  if ((result.eligible || !result.available) && result.refusal !== 'none') invalid();
  if (source.date !== undefined) result.date = text(source.date, 128);
  if (source.notesSummary !== undefined) result.notesSummary = text(source.notesSummary, 8192);
  if (source.tier !== undefined) result.tier = text(source.tier, 128);
  if (source.handleId !== undefined) {
    if (!result.available || !result.eligible) invalid();
    result.handleId = handle(source.handleId);
  }
  return result;
}
function statusView(value: unknown): UpdateStatusView {
  const source = record(value);
  const result: UpdateStatusView = { ...releaseFields(source), ...counts(source), state: member(source.state, states), message: message(source.message) };
  if (source.handleId !== undefined) result.handleId = handle(source.handleId);
  return result;
}
function progressView(value: unknown): UpdateProgress {
  const source = record(value);
  return { ...counts(source), handleId: handle(source.handleId), received: numeric(source.received) };
}
function downloadResult(value: unknown): UpdateDownloadResult {
  const source = record(value);
  const result: UpdateDownloadResult = { handleId: handle(source.handleId), state: member(source.state, ['downloaded', 'cancelled', 'failed', 'refused']), message: message(source.message) };
  if (source.reason !== undefined) result.reason = member(source.reason, refusals);
  return result;
}
function installResult(value: unknown): UpdateInstallResult {
  const source = record(value);
  const result: UpdateInstallResult = { state: member(source.state, ['installing', 'refused', 'failed']), message: message(source.message) };
  if (source.reason !== undefined) result.reason = member(source.reason, [...refusals, 'stale', 'consumed', 'deferred'] as const);
  return result;
}
function safeError(value: unknown): NativeUpdateClientError {
  // Even Error instances and string rejections lose their native text and cause.
  try {
    const source = record(value);
    const code = member(source.code, errorCodes);
    const defaults: Record<typeof code, UpdateMessageCode> = {
      unconfigured: 'unconfigured', busy: 'busy', unresolved: 'unresolved', network: 'networkUnavailable',
      store: 'storeFailed', verify: 'verifyFailed', forbidden: 'forbidden', unsupported: 'unsupported',
      unknown: 'unknown',
    };
    return new NativeUpdateClientError(code, source.message === undefined ? defaults[code] : message(source.message));
  } catch { return new NativeUpdateClientError(); }
}
/** Native owns authorization, generations and lifecycle. Every call reads native state. */
export function createNativeUpdateClient(transport: NativeUpdateTransport): NativeUpdateClient {
  let disposed = false;
  const registrations = new Set<{ active: boolean; unlisten?: Unlisten }>();
  async function request<T>(command: string, project: (value: unknown) => T, args?: Record<string, unknown>): Promise<T> {
    if (disposed) throw new NativeUpdateClientError('unsupported', 'unsupported');
    let value: unknown;
    try { value = await transport.invoke<unknown>(command, args); }
    catch (error) { throw safeError(error); }
    try { return project(value); } catch { throw new NativeUpdateClientError(); }
  }
  function stop(registration: { active: boolean; unlisten?: Unlisten }): void {
    registration.active = false;
    registrations.delete(registration);
    const unlisten = registration.unlisten;
    registration.unlisten = undefined;
    if (unlisten) { try { unlisten(); } catch { /* Native cleanup text is never exposed. */ } }
  }
  return {
    check: () => request('rightkit_update_check', checkView),
    status: () => request('rightkit_update_status', statusView),
    releaseStatus: () => request('rightkit_update_release_status', releaseStatusView),
    async download(handleId) { return request('rightkit_update_download', downloadResult, { handleId: handle(handleId) }); },
    async install(handleId) { return request('rightkit_update_install', installResult, { handleId: handle(handleId) }); },
    async cancel(handleId) { return request('rightkit_update_cancel', value => ({ cancelled: bool(record(value).cancelled) }), { handleId: handle(handleId) }); },
    async relaunch() { await request('rightkit_update_relaunch', () => undefined); },
    async setBusy(busy) { await request('rightkit_update_set_busy', () => undefined, { busy: bool(busy) }); },
    async onProgress(callback) {
      if (disposed) throw new NativeUpdateClientError('unsupported', 'unsupported');
      const registration: { active: boolean; unlisten?: Unlisten } = { active: true };
      registrations.add(registration);
      try {
        registration.unlisten = await transport.listen<unknown>('rightkit://update-progress', event => {
          if (!registration.active) return;
          let progress: UpdateProgress;
          try { progress = progressView(event.payload); } catch { return; }
          callback(progress);
        });
        if (typeof registration.unlisten !== 'function') throw new NativeUpdateClientError();
        if (!registration.active) stop(registration);
        return () => stop(registration);
      } catch (error) { stop(registration); throw safeError(error); }
    },
    dispose() { disposed = true; for (const registration of registrations) stop(registration); },
  };
}



/**
 * Refusals that mean the licence does not entitle this update: the update is shown as available but not eligible,
 * with reason `pro_required` for a feature update and no reason for a patch. `disabledNoPublicPatch` is an app without a licence product asked for a non-public update.
 */
const licenceRefusals: ReadonlySet<UpdateRefusal> = new Set<UpdateRefusal>([
  'notLicensed', 'expired', 'revoked', 'tierIneligible', 'disabledNoPublicPatch',
]);

/** Refusals that are not an entitlement state; each becomes an error status with the native message text. */
const refusalMessages: Partial<Record<UpdateRefusal, UpdateMessageCode>> = {
  busy: 'busy', unresolved: 'unresolved', offline: 'networkUnavailable',
};

function progressPercent(received: number, total: number | undefined): number {
  if (total === undefined || total <= 0) return 0;
  return Math.max(0, Math.min(100, Math.round((received / total) * 100)));
}

/** A native check the renderer may download and install; the native `handleId` never leaves this module. */
interface PendingUpdate {
  readonly handleId: string;
  readonly version: string;
  readonly tier: UpdateTier;
  readonly generation: number;
  /** `Date.now()` when the check that found it began. */
  readonly checkedAt: number;
  prepared: boolean;
}

/** A found update is looked up again before an install once it is this old: the host forgets it after an hour. */
const RENEW_AFTER_MS = 50 * 60_000;

export interface NativeAutoUpdateOptions {
  /** Metadata-only Pro release version that nudges an ineligible install when the native check finds nothing. */
  proUpdateVersion?: () => Promise<string | null> | string | null;
  /** Runs before the native install starts and records boot probation for `toVersion`. A throw refuses the install. */
  beginBootProbation?: (toVersion: string) => Promise<void> | void;
  /** Runs once the native install accepted the handle (state `installing`), so the install is already under way. */
  relaunch?: () => Promise<void> | void;
  /**
   * When true, a `relaunch` that fails leaves the status `ready`, since the install is already under way, and only
   * calls `onError`. Default false: the failure becomes an `error` status.
   */
  keepReadyOnRelaunchFailure?: boolean;
  /** False defers an install before anything is downloaded; the update stays available. Default: always. */
  canInstall?: () => Promise<boolean> | boolean;
  /** Asked after a check found an eligible update: true installs it at once. Default: never. */
  shouldAutoInstall?: () => Promise<boolean> | boolean;
  /** The `reason` of a status deferred by `canInstall`. Default `host_not_idle`. */
  deferReason?: () => string;
  /** Receives every status, including `downloading` progress, as `createAutoUpdateClient` does. */
  onStatus?: (status: AutoUpdateStatus) => void;
  onError?: (error: unknown) => void;
  /**
   * The app's own words for any message code (#1019): `{ deferred: 'Update waits until your export finishes.' }`.
   * A code not listed keeps the default text from `UPDATE_MESSAGES`. Text only; no code is added or removed.
   */
  messages?: Partial<Record<UpdateMessageCode, string>>;
}

/**
 * An `AutoUpdateClient` over the native update host. The native side owns the check, the verified download, the
 * swap and the generation fence; this maps its views onto the shared status vocabulary, so `deriveUpdateOverlay`
 * and `createUpdateConsentRunner` run unchanged. `checkOnce` installs only when `shouldAutoInstall` says so, so the
 * hooks of `createUpdateSession` work here as they do in `createAutoUpdateClient`.
 */
export function createNativeAutoUpdateClient(native: NativeUpdateClient, options: NativeAutoUpdateOptions = {}): AutoUpdateClient {
  let generation = 0;
  let current: PendingUpdate | null = null;
  /** Downloads and installs under way. The host runs one update operation at a time. */
  let working = 0;
  /** An update is installed and the app still runs: installing means restarting. */
  let installed: { version: string; tier: UpdateTier | null } | null = null;
  /** The install under way; a second request joins it. */
  let installing: Promise<AutoUpdateStatus> | null = null;
  const pendingByHandle = new WeakMap<StagedUpdateHandle, PendingUpdate>();

  function emit(status: AutoUpdateStatus): AutoUpdateStatus {
    options.onStatus?.(status);
    return status;
  }

  function words(code: UpdateMessageCode): string {
    const own = options.messages?.[code];
    return typeof own === 'string' ? own : UPDATE_MESSAGES[code];
  }

  function fail(error: unknown): AutoUpdateStatus {
    options.onError?.(error);
    return emit({ kind: 'error', message: words(error instanceof NativeUpdateClientError ? error.messageCode : 'unknown') });
  }

  /** `ready` when the host refuses because an installed update waits for the restart; otherwise the error. */
  async function failOrReady(error: unknown): Promise<AutoUpdateStatus> {
    if (needsRestart(error)) {
      const view = await native.status().catch(() => null);
      if (view?.version !== undefined) installed = { version: view.version, tier: view.kind ?? null };
      if (installed) return emit({ kind: 'ready', ...installed });
    }
    return fail(error);
  }

  /** Emits `ready` for the installed update and restarts the app when the host gave a `relaunch`. */
  async function restart(done: { version: string; tier: UpdateTier | null }): Promise<AutoUpdateStatus> {
    const ready = emit({ kind: 'ready', version: done.version, tier: done.tier });
    try {
      if (options.relaunch) await options.relaunch();
    } catch (error) {
      if (!options.keepReadyOnRelaunchFailure) return fail(error);
      options.onError?.(error);
    }
    return ready;
  }

  function handleFor(pending: PendingUpdate): StagedUpdateHandle {
    const handle: StagedUpdateHandle = Object.freeze({
      version: pending.version,
      tier: pending.tier,
      generation: pending.generation,
      prepared: pending.prepared,
    });
    pendingByHandle.set(handle, pending);
    return handle;
  }

  function checkOnce(): Promise<AutoUpdateStatus> {
    return check(true);
  }

  async function check(mayInstall: boolean): Promise<AutoUpdateStatus> {
    // Answered without `emit` and without a new generation, so the running operation keeps its status and its update.
    if (working > 0) return { kind: 'error', message: words('busy') };
    const checkGeneration = ++generation;
    const checkedAt = Date.now();
    current = null;
    emit({ kind: 'checking' });
    try {
      const view = await native.check();
      if (generation !== checkGeneration) return { kind: 'idle' };
      if (!view.available) {
        const proVersion = options.proUpdateVersion ? await options.proUpdateVersion() : null;
        if (generation !== checkGeneration) return { kind: 'idle' };
        return proVersion
          ? emit({ kind: 'available', version: proVersion, tier: 'update', eligible: false, reason: 'pro_required' })
          : emit({ kind: 'up_to_date' });
      }
      if (view.version === undefined || view.kind === undefined) throw new Error('native update check names no version or tier');
      const version = view.version;
      const tier = view.kind;
      if (!view.eligible) {
        if (licenceRefusals.has(view.refusal)) {
          // A patch is free for every install, so its refusal never prompts an upgrade.
          return emit({ kind: 'available', version, tier, eligible: false, ...(tier === 'update' ? { reason: 'pro_required' as const } : {}) });
        }
        return emit({ kind: 'error', message: words(refusalMessages[view.refusal] ?? 'unknown') });
      }
      if (view.handleId === undefined) throw new Error('native update check names no handle');
      current = { handleId: view.handleId, version, tier, generation: checkGeneration, checkedAt, prepared: false };
      const available = emit({ kind: 'available', version, tier, eligible: true });
      const autoInstall = mayInstall && ((await options.shouldAutoInstall?.()) ?? false);
      if (generation !== checkGeneration) return { kind: 'idle' };
      return autoInstall ? await installAvailable() : available;
    } catch (error) {
      if (generation !== checkGeneration) return { kind: 'idle' };
      current = null;
      return failOrReady(error);
    }
  }

  /** Runs the native download for one pending update, reporting its progress while it runs. */
  async function downloadPending(pending: PendingUpdate): Promise<UpdateDownloadResult> {
    let unlisten: Unlisten | undefined;
    try {
      unlisten = await native.onProgress((progress) => {
        if (progress.handleId !== pending.handleId || pending.generation !== generation) return;
        emit({ kind: 'downloading', version: pending.version, tier: pending.tier, pct: progressPercent(progress.received, progress.total) });
      });
      emit({ kind: 'downloading', version: pending.version, tier: pending.tier, pct: 0 });
      return await native.download(pending.handleId);
    } finally {
      try { unlisten?.(); } catch { /* Native cleanup text is never exposed. */ }
    }
  }

  /** Downloads and verifies the current update once; emits no `staged` status. */
  async function prepare(): Promise<{ ok: true; handle: StagedUpdateHandle } | { ok: false; status: AutoUpdateStatus }> {
    const pending = current;
    if (!pending) return { ok: false, status: emit(installed ? { kind: 'ready', ...installed } : { kind: 'up_to_date' }) };
    if (!pending.prepared) {
      let result: UpdateDownloadResult;
      try {
        working++;
        result = await downloadPending(pending);
      } catch (error) {
        if (generation !== pending.generation) return { ok: false, status: { kind: 'idle' } };
        return { ok: false, status: await failOrReady(error) };
      } finally {
        working--;
      }
      if (generation !== pending.generation || current !== pending) return { ok: false, status: { kind: 'idle' } };
      if (result.state === 'cancelled') return { ok: false, status: emit({ kind: 'idle' }) };
      if (result.state !== 'downloaded') {
        return { ok: false, status: emit({ kind: 'error', message: words(result.message) }) };
      }
      pending.prepared = true;
    }
    return { ok: true, handle: handleFor(pending) };
  }

  async function downloadAvailable(): Promise<DownloadAvailableResult> {
    const prepared = await prepare();
    if (!prepared.ok) return prepared;
    const status = emit({ kind: 'staged', version: prepared.handle.version, tier: prepared.handle.tier });
    return { ok: true, handle: prepared.handle, status };
  }

  function discardStaged(staged: StagedUpdateHandle): boolean {
    const pending = pendingByHandle.get(staged);
    if (!pending || current !== pending) return false;
    current = null;
    native.cancel(pending.handleId).then(undefined, (error: unknown) => options.onError?.(error));
    return true;
  }

  async function installStaged(staged: StagedUpdateHandle): Promise<AutoUpdateStatus> {
    const pending = pendingByHandle.get(staged);
    // Claimed synchronously before any await: an overlapping install of the same handle finds nothing current.
    if (!pending || current !== pending) {
      return emit({ kind: 'error', message: 'staged update is no longer current; check for updates again' });
    }
    current = null;
    // An install that did not start leaves the update pending, so it can be tried again without a new download.
    const keepPending = (): void => { if (generation === pending.generation) current = pending; };
    working++;
    try {
      let result: UpdateInstallResult;
      try {
        if (options.beginBootProbation) await options.beginBootProbation(pending.version);
        result = await native.install(pending.handleId);
      } catch (error) {
        keepPending();
        throw error;
      }
      // `stale` and `consumed` say the host has no such handle any more.
      if (result.state === 'refused' && result.reason !== 'stale' && result.reason !== 'consumed') keepPending();
      if (result.state === 'refused' && result.reason === 'deferred') {
        return emit({ kind: 'deferred', version: pending.version, tier: pending.tier, reason: words('deferred') });
      }
      if (result.state !== 'installing') return emit({ kind: 'error', message: words(result.message) });
      installed = { version: pending.version, tier: pending.tier };
      return await restart(installed);
    } catch (error) {
      const status = await failOrReady(error);
      return installed && status.kind === 'ready' ? restart(installed) : status;
    } finally {
      working--;
    }
  }

  /** The status of an install the app cannot take now, or null when it can. The update stays available. */
  async function deferred(): Promise<AutoUpdateStatus | null> {
    const pending = current;
    if (!pending || ((await options.canInstall?.()) ?? true)) return null;
    if (generation !== pending.generation) return { kind: 'idle' };
    return emit({
      kind: 'deferred', version: pending.version, tier: pending.tier, reason: options.deferReason?.() ?? 'host_not_idle',
    });
  }

  function installAvailable(): Promise<AutoUpdateStatus> {
    installing ??= installCurrent().finally(() => { installing = null; });
    return installing;
  }

  async function installCurrent(): Promise<AutoUpdateStatus> {
    if (installed) return restart(installed);
    const beforeDownload = await deferred();
    if (beforeDownload) return beforeDownload;
    if (current && Date.now() - current.checkedAt > RENEW_AFTER_MS) {
      const status = await check(false);
      if (status.kind !== 'available' || !status.eligible) return status;
    }
    const prepared = await prepare();
    // The host may have told only now that another window installed the update.
    if (!prepared.ok) return installed ? restart(installed) : prepared.status;
    // The user may have started something during the download. The downloaded update waits.
    return (await deferred()) ?? installStaged(prepared.handle);
  }

  return { checkOnce, downloadAvailable, installStaged, installAvailable, discardStaged };
}

/**
 * Boot probation for the native host. The native host evaluates the sentinel once when it starts, before any
 * renderer runs (a renderer that cannot start cannot record it), and the renderer reads that answer. The commands
 * are the ones `rightkit-tauri-shell` registers: `rightkit_boot_status`, `rightkit_boot_stage`,
 * `rightkit_boot_ok` and `rightkit_boot_begin`.
 */
export interface NativeBootProbation {
  /**
   * The boot evaluation of this start (`rightkit_boot_status`). The native host knows the running version, so
   * `currentVersion` is only checked for shape. A start the host could not evaluate answers `{ kind: 'none' }`.
   */
  evaluateBoot(currentVersion: string): Promise<BootProbationDecision>;
  /**
   * Record how far this boot got (`rightkit_boot_stage`, #448): 1 to 64 letters, digits, `_`, `-` or
   * `.`. Native does nothing when no update is on probation; a failed boot reports the last stage it reached.
   */
  reportStage(stage: string): Promise<void>;
  /** The new version is healthy (`rightkit_boot_ok`): end its probation. */
  acknowledgeHealthy(): Promise<void>;
  /** Put the install of `toVersion` on probation (`rightkit_boot_begin`); call it right before the relaunch. */
  begin(toVersion: string): Promise<void>;
}

function bootDecision(value: unknown): BootProbationDecision {
  const source = record(value);
  // `unknown`: the host could not read the sentinel; it never stops the app from starting and holds no probation.
  if (source.kind === 'none' || source.kind === 'unknown') return { kind: 'none' };
  if (source.kind === 'stale') return { kind: 'stale' };
  if (source.kind === 'probation') {
    return { kind: 'probation', toVersion: text(source.toVersion, 256), bootAttempts: numeric(source.bootAttempts) };
  }
  if (source.kind === 'reinstallRequired') {
    const failedVersion = text(source.failedVersion, 256);
    const fromVersion = text(source.fromVersion, 256);
    const bootAttempts = numeric(source.bootAttempts);
    const lastStage = source.lastStage === undefined ? {} : { lastStage: text(source.lastStage, 64) };
    return { kind: 'reinstall_required', failedVersion, fromVersion, bootAttempts, ...lastStage, guidance: 'reinstall' };
  }
  return invalid();
}

export function createNativeBootProbation(transport: NativeUpdateTransport): NativeBootProbation {
  async function call<T>(command: string, project: (value: unknown) => T, args?: Record<string, unknown>): Promise<T> {
    let value: unknown;
    try { value = await transport.invoke<unknown>(command, args); }
    catch (error) { throw safeError(error); }
    try { return project(value); } catch { throw new NativeUpdateClientError(); }
  }
  return {
    async evaluateBoot(currentVersion) {
      text(currentVersion, 256);
      return call('rightkit_boot_status', bootDecision);
    },
    async reportStage(stage) {
      if (typeof stage !== 'string' || !/^[A-Za-z0-9_.-]{1,64}$/u.test(stage)) throw new NativeUpdateClientError();
      await call('rightkit_boot_stage', () => undefined, { stage });
    },
    async acknowledgeHealthy() {
      await call('rightkit_boot_ok', () => undefined);
    },
    async begin(toVersion) {
      await call('rightkit_boot_begin', () => undefined, { toVersion: text(toVersion, 256) });
    },
  };
}

/** The shell command that restarts the app PID-ordered after an update (`rightkit_tauri_shell::relaunch::rightkit_relaunch_for_update`). */
export const RELAUNCH_FOR_UPDATE_COMMAND = 'rightkit_relaunch_for_update';

export interface RelaunchForUpdateOptions {
  /**
   * Runs, awaited, when the command is not registered or rejects, with the rejection (for example a plugin `relaunch()`;
   * the caller logs here). Without it the rejection is rethrown.
   */
  fallback?: (error: unknown) => Promise<void> | void;
  /**
   * The shell has no restart helper on Linux: when the command fails and `platform()` answers `linux`, `relaunch` (a
   * plugin `relaunch()`) restarts the app instead. On every other platform the rejection is rethrown. `fallback`, when
   * given, decides alone and this is not read.
   */
  linux?: { platform: () => string; relaunch: () => Promise<void> | void };
}

/**
 * Restart the app after an update installed, for hosts that install through their own updater (for example `plugin-updater`)
 * and so have no native update host: the shell's detached helper waits for this process to exit, then launches the
 * replacement. A plugin `relaunch()` spawns first, which the single-instance guard answers by killing the newcomer.
 * `NativeUpdateClient.relaunch` is the variant for the native update host and refuses unless that host completed an install.
 */
export async function relaunchForUpdate(transport: Pick<NativeUpdateTransport, 'invoke'>, options: RelaunchForUpdateOptions = {}): Promise<void> {
  try {
    await transport.invoke<void>(RELAUNCH_FOR_UPDATE_COMMAND);
  } catch (error) {
    if (options.fallback) await options.fallback(error);
    else if (options.linux?.platform() === 'linux') await options.linux.relaunch();
    else throw error;
  }
}

// ── Update flow: the check, the last-known-good cache, the manual-download fallback and the explicit
//    download + install + relaunch, for a Right Suite Tauri app. The app supplies its key, version, installer
//    paths, storage and opener; the policy lives here. Hosts never see a token, a handle or a licence record. ──
/** Key-value storage for the check record and the legacy purge. The default is `globalThis.localStorage`. */
export interface UpdateFlowStorage {
  getItem(key: string): string | null;
  setItem(key: string, value: string): void;
  removeItem(key: string): void;
}
export interface UpdateFlowOptions {
  /** The native update host transport (Tauri invoke and listen). */
  transport: NativeUpdateTransport;
  /** The running app version, from the build. Must be non-empty; the flow throws without it. */
  appVersion: string;
  /** Right Suite app key. The suite owner derives the release status and installer URLs from it. */
  appKey: string;
  /** Public installer paths under the suite download origin, one per platform. */
  installerPaths: { macos: string; windows: string };
  /** True on macOS; picks the installer path. */
  isMacOS: () => boolean;
  /** Opens a manual-download URL in the system browser. */
  openExternal: (url: string) => Promise<void>;
  /** Storage for the last-known-good check record. Default `globalThis.localStorage`. A failing read counts as absent. */
  storage?: UpdateFlowStorage;
  /** Storage key of the check record. Required. */
  checkCacheKey: string;
  /** A persisted check younger than this is served without a network round-trip. Default 30000. */
  checkCacheTtlMs?: number;
  /** Storage keys removed once when the flow is created (records an earlier build left behind). */
  legacyStorageKeys?: readonly string[];
  /** Receives a fixed event name when an install fails, for example `update:install-failed`. */
  logEvent?: (event: 'update:install-failed') => void;
  /**
   * The app sells nothing: the release status never raises `license-required`, and its newer version is offered as
   * the manual download whichever tier it names. Pair it with the native free update host.
   */
  everyReleaseIsFree?: boolean;
}
/** The flow's own state. The host maps it to its UI; the native `UpdateState` above is the host's status. */
export type UpdateFlowState =
  | 'idle' | 'checking' | 'current' | 'available' | 'available-external' | 'installing' | 'install-failed' | 'failed' | 'license-required';
export interface UpdateFlow {
  readonly appVersion: string;
  /** Step 1: check only. Sets the version, tier and state through the callbacks and returns the new state. */
  checkForUpdate(
    setLatestVersion: (version: string) => void,
    setUpdateState: (state: UpdateFlowState) => void,
    setLatestTier?: (tier: UpdateTier | null) => void,
  ): Promise<UpdateFlowState>;
  /** Step 2: explicit download and install of the update the last check found, then relaunch. */
  installPendingUpdate(
    setUpdateState: (state: UpdateFlowState) => void,
    setInstallError?: (message: string) => void,
  ): Promise<UpdateFlowState>;
  /** Opens the staged manual-download URL, if one is staged. */
  openPendingExternalUpdate(): Promise<void>;
  /** True while a manual-download installer URL is staged (public fallback or failed patch install). */
  hasPendingExternalUpdate(): boolean;
  /** Startup check through the native host: a paid update announced only for an eligible licence; failures are advisory. */
  checkForBackgroundUpdate(): Promise<{ version: string; tier: UpdateTier | null } | null>;
  /** The function-style client a settings section expects: check() and install() resolve to an AutoUpdateStatus. */
  createUpdatesAdapter(onChange?: () => void): {
    check(): Promise<AutoUpdateStatus>;
    install(): Promise<AutoUpdateStatus>;
    /** The staged manual download, for a settings section to offer. */
    manualDownload: { pending(): boolean; open(): Promise<void> };
  };
}

type FlowCheckedResult = { state: 'current' | 'available-external'; tier?: UpdateTier | null; version: string };
type FlowCheckResult =
  | FlowCheckedResult
  | { state: 'available'; tier: UpdateTier | null; version: string; handleId: string }
  | { state: 'license-required'; tier: UpdateTier | null; version: string }
  | { state: 'failed' };

/** Refusals that mean "this licence does not entitle the update" (nudge to the licence panel). */
const FLOW_LICENSE_REFUSALS = new Set<UpdateRefusal | 'stale' | 'consumed' | 'deferred'>([
  'notLicensed', 'expired', 'revoked', 'tierIneligible', 'disabledNoPublicPatch',
]);

function browserStorage(): UpdateFlowStorage | null {
  return (globalThis as { localStorage?: UpdateFlowStorage }).localStorage ?? null;
}

export function createUpdateFlow(options: UpdateFlowOptions): UpdateFlow {
  const appVersion = options.appVersion.trim();
  if (!appVersion) throw new Error('update flow: the build did not set the app version; release and update version truth is unavailable.');
  const native = createNativeUpdateClient(options.transport);
  const storage = (): UpdateFlowStorage | null => options.storage ?? browserStorage();
  const appKey = options.appKey;

  for (const legacyKey of options.legacyStorageKeys ?? []) {
    try { storage()?.removeItem(legacyKey); } catch { /* ignore */ }
  }

  let pendingUpdate: { handleId: string; tier: UpdateTier | null } | null = null;
  let pendingExternalUpdateUrl: string | null = null;
  /** An update is installed and the app still runs: installing again means restarting. */
  let restartPending = false;

  const publicInstallerUrl = (): string =>
    publicInstallerUrlFor(appKey, options.isMacOS() ? options.installerPaths.macos : options.installerPaths.windows);

  // Published isNewerVersion throws on garbage; an unparseable version never counts as newer.
  const isNewerThanRunning = (candidate: string): boolean => {
    try { return isNewerVersion(candidate, appVersion); } catch { return false; }
  };

  const latestProVersion = (): Promise<string | null> =>
    options.everyReleaseIsFree
      ? Promise.resolve(null)
      : proUpdateVersion({ currentVersion: appVersion, readStatus: () => native.releaseStatus() });

  const checkCacheStore: CheckCacheStore = {
    async read() {
      try { return storage()?.getItem(options.checkCacheKey) ?? null; } catch { return null; }
    },
    async write(text) {
      const target = storage();
      if (!target) throw new Error('update flow: no storage for the check record');
      target.setItem(options.checkCacheKey, text);
    },
  };

  // Last-known-good update-check cache. A network hiccup after an earlier good check shows that result
  // instead of "failed". Only results that need no process-local handle are persisted.
  const updateCheckCache = createPersistedCheckCache<FlowCheckResult>({
    store: checkCacheStore,
    minIntervalMs: options.checkCacheTtlMs ?? 30_000,
    // Also the write gate: a result that fails validation is returned but never persisted.
    validate: (value): value is FlowCheckResult => {
      const v = value as Partial<FlowCheckedResult> | null;
      return typeof v === 'object' && v !== null && (v.state === 'current' || v.state === 'available-external') && typeof v.version === 'string';
    },
  });

  const applyCached = (
    cached: FlowCheckedResult,
    setLatestVersion: (version: string) => void,
    setUpdateState: (state: UpdateFlowState) => void,
    setLatestTier?: (tier: UpdateTier | null) => void,
  ): void => {
    setLatestVersion(cached.version);
    setLatestTier?.(cached.tier ?? null);
    if (cached.state === 'available-external') pendingExternalUpdateUrl = publicInstallerUrl();
    setUpdateState(cached.state);
  };

  const resultFromCheck = async (view: UpdateCheckView): Promise<FlowCheckResult> => {
    if (!view.available) {
      const nudge = await latestProVersion();
      return nudge
        ? { state: 'license-required', tier: 'update', version: nudge }
        : { state: 'current', tier: null, version: appVersion };
    }
    const tier: UpdateTier | null = view.kind ?? null;
    const version = view.version ?? '';
    if (view.eligible && view.handleId) return { state: 'available', tier, version, handleId: view.handleId };
    if (view.refusal === 'offline') throw new Error('offline');
    if (FLOW_LICENSE_REFUSALS.has(view.refusal)) return { state: 'license-required', tier, version };
    return { state: 'failed' };
  };

  const checkPublicReleaseFallback = async (
    setLatestVersion: (version: string) => void,
    setUpdateState: (state: UpdateFlowState) => void,
    setLatestTier?: (tier: UpdateTier | null) => void,
  ): Promise<UpdateFlowState> => {
    try {
      const status = await native.releaseStatus();
      let version = status.patchVersion?.trim() ?? '';
      const feature = status.updateVersion?.trim() ?? '';
      if (options.everyReleaseIsFree && feature && isNewerThanRunning(feature)) {
        if (!isNewerThanRunning(version) || isNewerVersion(feature, version)) version = feature;
      }
      if (!version || !isNewerThanRunning(version)) {
        if (!options.everyReleaseIsFree && status.updateVersion && isNewerThanRunning(status.updateVersion)) {
          setLatestVersion(status.updateVersion);
          setLatestTier?.('update');
          setUpdateState('license-required');
          return 'license-required';
        }
        setUpdateState('current');
        return 'current';
      }

      pendingExternalUpdateUrl = publicInstallerUrl();
      setLatestVersion(version);
      setLatestTier?.(null);
      setUpdateState('available-external');
      await updateCheckCache.run(async () => ({ state: 'available-external' as const, tier: null, version }), { force: true });
      return 'available-external';
    } catch {
      setUpdateState('failed');
      return 'failed';
    }
  };

  const relaunchAfterInstall = async (setInstallError?: (message: string) => void): Promise<void> => {
    restartPending = true;
    // The manual download staged earlier is older than what is installed now.
    pendingExternalUpdateUrl = null;
    try {
      // The native host sequences the exit and restart; it refuses unless this install completed.
      await native.relaunch();
    } catch {
      // The install itself succeeded, so the user only has to restart the app.
      setInstallError?.(UPDATE_MESSAGES.restartRequired);
    }
  };

  const showRestart = async (
    setLatestVersion: (version: string) => void,
    setUpdateState: (state: UpdateFlowState) => void,
    setLatestTier?: (tier: UpdateTier | null) => void,
  ): Promise<UpdateFlowState> => {
    restartPending = true;
    const installed = await native.status().catch(() => null);
    if (installed?.version !== undefined) setLatestVersion(installed.version);
    setLatestTier?.(installed?.kind ?? null);
    setUpdateState('installing');
    return 'installing';
  };

  const checkForUpdate: UpdateFlow['checkForUpdate'] = async (setLatestVersion, setUpdateState, setLatestTier) => {
    pendingUpdate = null;
    pendingExternalUpdateUrl = null;
    if (restartPending) return showRestart(setLatestVersion, setUpdateState, setLatestTier);
    setUpdateState('checking');

    let outcome: PersistedCheckResult<FlowCheckResult>;
    try {
      outcome = await updateCheckCache.run(async () => resultFromCheck(await native.check()));
    } catch (error) {
      if (needsRestart(error)) return showRestart(setLatestVersion, setUpdateState, setLatestTier);
      return checkPublicReleaseFallback(setLatestVersion, setUpdateState, setLatestTier);
    }

    const result = outcome.value;
    if (outcome.source === 'last-known-good') {
      if (needsRestart(outcome.error)) return showRestart(setLatestVersion, setUpdateState, setLatestTier);
      // The live check failed, so a stored result is not a check that ran now: ask the public release status.
      return checkPublicReleaseFallback(setLatestVersion, setUpdateState, setLatestTier);
    }
    if (outcome.source === 'cache' && (result.state === 'current' || result.state === 'available-external')) {
      applyCached(result, setLatestVersion, setUpdateState, setLatestTier);
      return result.state;
    }

    if (result.state === 'available') {
      setLatestVersion(result.version);
      setLatestTier?.(result.tier);
      pendingUpdate = { handleId: result.handleId, tier: result.tier };
      setUpdateState('available');
      return 'available';
    }
    if (result.state === 'license-required') {
      setLatestVersion(result.version);
      setLatestTier?.(result.tier);
      setUpdateState('license-required');
      return 'license-required';
    }
    if (result.state === 'current') {
      setLatestTier?.(null);
      setUpdateState('current');
      return 'current';
    }
    setUpdateState('failed');
    return 'failed';
  };

  const installPendingUpdate: UpdateFlow['installPendingUpdate'] = async (setUpdateState, setInstallError) => {
    if (restartPending) {
      setUpdateState('installing');
      await relaunchAfterInstall(setInstallError);
      return 'installing';
    }
    if (!pendingUpdate) return 'idle';
    const { handleId, tier } = pendingUpdate;
    pendingUpdate = null;
    setUpdateState('installing');

    let failure: string = UPDATE_MESSAGES.updateFailed;
    try {
      const downloaded = await native.download(handleId);
      if (downloaded.state === 'downloaded') {
        const installed = await native.install(handleId);
        if (installed.state === 'installing') {
          await relaunchAfterInstall(setInstallError);
          return 'installing';
        }
        if (installed.state === 'refused' && installed.reason && FLOW_LICENSE_REFUSALS.has(installed.reason)) {
          setUpdateState('license-required');
          return 'license-required';
        }
        failure = UPDATE_MESSAGES[installed.message] || failure;
      } else {
        if (downloaded.state === 'refused' && downloaded.reason && FLOW_LICENSE_REFUSALS.has(downloaded.reason)) {
          setUpdateState('license-required');
          return 'license-required';
        }
        failure = UPDATE_MESSAGES[downloaded.message] || failure;
      }
    } catch (error) {
      if (needsRestart(error)) {
        // Another window installed an update meanwhile.
        await relaunchAfterInstall(setInstallError);
        return 'installing';
      }
      // NativeUpdateClientError text is a fixed, closed message; native detail never crosses IPC.
      if (error instanceof Error && error.message) failure = error.message;
    }
    // Surface the failure two ways: setInstallError feeds the UI (ephemeral) and logEvent records it durably.
    // On a patch, also stage the public installer URL so the user can recover via a manual download.
    if (tier === 'patch') pendingExternalUpdateUrl = publicInstallerUrl();
    // Keep the handle so Install can retry; the native host refuses a handle it has already consumed.
    pendingUpdate = { handleId, tier };
    setInstallError?.(failure);
    options.logEvent?.('update:install-failed');
    setUpdateState('install-failed');
    return 'install-failed';
  };

  const openPendingExternalUpdate = async (): Promise<void> => {
    if (pendingExternalUpdateUrl) await options.openExternal(pendingExternalUpdateUrl);
  };
  const hasPendingExternalUpdate = (): boolean => pendingExternalUpdateUrl !== null;

  const createUpdatesAdapter: UpdateFlow['createUpdatesAdapter'] = (onChange) => {
    let version = '';
    let tier: UpdateTier | null = null;
    const toStatus = (state: UpdateFlowState, error = ''): AutoUpdateStatus => {
      switch (state) {
        case 'current':
          return { kind: 'up_to_date' };
        case 'available':
          return { kind: 'available', version, tier, eligible: true };
        case 'license-required':
          return { kind: 'available', version, tier, eligible: false, reason: 'pro_required' };
        case 'available-external':
          return { kind: 'deferred', version, tier: null, reason: 'manual_download' };
        case 'installing':
          return { kind: 'ready', version, tier };
        case 'install-failed':
          return { kind: 'error', message: error || 'The updater could not finish installing this release.' };
        case 'failed':
          return { kind: 'error', message: "Couldn't check releases." };
        default:
          return { kind: 'idle' };
      }
    };
    return {
      async check() {
        try {
          const state = await checkForUpdate((v) => (version = v), () => {}, (t) => (tier = t));
          return toStatus(state);
        } finally {
          onChange?.();
        }
      },
      async install() {
        let error = '';
        try {
          const state = await installPendingUpdate(() => {}, (m) => (error = m));
          return state === 'idle'
            ? { kind: 'error', message: 'No update is ready to install. Check for updates first.' }
            : toStatus(state, error);
        } finally {
          onChange?.();
        }
      },
      manualDownload: { pending: hasPendingExternalUpdate, open: openPendingExternalUpdate },
    };
  };

  return {
    appVersion,
    checkForUpdate,
    installPendingUpdate,
    openPendingExternalUpdate,
    hasPendingExternalUpdate,
    async checkForBackgroundUpdate() {
      let view: UpdateCheckView;
      try {
        view = await native.check();
      } catch (error) {
        if (needsRestart(error)) return null;
        throw error;
      }
      return view.available && view.eligible && view.version
        ? { version: view.version, tier: view.kind ?? null }
        : null;
    },
    createUpdatesAdapter,
  };
}

export interface AppUpdateClientOptions extends NativeAutoUpdateOptions {
  /** The running app's version. */
  currentVersion: string;
  /** Told why the restart after an install failed. */
  onRelaunchError?: (error: unknown) => void;
}

/**
 * The update client a Right Suite app runs: the Pro version from the host's release status, a restart after an
 * explicit install, and a restart that fails leaves the update `ready`. Any other option overrides these.
 */
export function createAppUpdateClient(native: NativeUpdateClient, options: AppUpdateClientOptions): AutoUpdateClient {
  const { currentVersion, onRelaunchError, ...rest } = options;
  return createNativeAutoUpdateClient(native, {
    proUpdateVersion: () => proUpdateVersion({ readStatus: () => native.releaseStatus(), currentVersion }),
    // On Windows the installer ends this process before the restart is reached.
    relaunch: () =>
      native.relaunch().catch((error: unknown) => {
        onRelaunchError?.(error);
        throw error;
      }),
    keepReadyOnRelaunchFailure: true,
    ...rest,
  });
}
