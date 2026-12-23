/**
 * The recovery screens, driven: the recovery code, the Emergency Kit, the encrypted backup export and the restore. The
 * engine holds every key and makes every check. A secret is in state only while the person needs it. No wording lives
 * here: the app says what each refusal reads as.
 */
import { useRef } from "react";
import { EngineError, errorText } from "./engine.js";
import { spendSecrets, type BackupWritten, type EmergencyKit, type IssuedCode, type RecoveryClient, type RecoveryStatus } from "./recovery.js";
import type { ViewGuard } from "./records.js";
import { createStore, useController } from "./requestQueue.js";
import { useTimedSecret } from "./reveal.js";

/** The refusals of the recovery and backup calls a person can be told something about. */
export type RecoveryRefusal = "offline" | "server_newer" | "not_configured" | "exists" | "vault_exists" | "unlock_failed" | "other";

export function classifyRecoveryRefusal(e: unknown): RecoveryRefusal {
  if (!(e instanceof EngineError)) return "other";
  switch (e.code) {
    case "offline": return "offline";
    case "recovery_server_newer": return "server_newer";
    case "not_configured": return "not_configured";
    case "exists": return "exists";
    case "vault_exists": return "vault_exists";
    case "unlock_failed": return "unlock_failed";
    default: return "other";
  }
}

export interface RecoveryWords {
  /** The words for a refusal. An empty answer is shown as `failed`. */
  refusal: (reason: RecoveryRefusal, error: unknown) => string;
  failed: string;
}

/** `guard`, with a refusal shown in the app's words for its reason. Undefined when the call was refused. */
export async function guardRefusal<T>(guard: ViewGuard, work: () => Promise<T>, words: RecoveryWords, show: (text: string) => void): Promise<T | undefined> {
  let refused = "";
  return guard(async () => {
    try {
      return await work();
    } catch (e) {
      refused = words.refusal(classifyRecoveryRefusal(e), e);
      throw e;
    }
  }, () => show(refused || words.failed));
}

export interface AccessCodeOptions {
  recovery: Pick<RecoveryClient, "status" | "setup" | "rotate">;
  guard: ViewGuard;
  words: RecoveryWords;
}

export interface AccessCodeState {
  status: RecoveryStatus | undefined;
  /** A new code, held until the person says it is written down. */
  issued: IssuedCode | undefined;
  busy: boolean;
  notice: string;
}

export function createAccessCode({ recovery, guard, words }: AccessCodeOptions) {
  const store = createStore<AccessCodeState>({ status: undefined, issued: undefined, busy: false, notice: "" });
  const load = async () => {
    const next = await guard(() => recovery.status(), (message) => store.set({ notice: message || words.failed }));
    if (next) store.set({ status: next });
  };
  return {
    get: store.get,
    subscribe: store.subscribe,
    start: () => void load(),
    stop: () => store.set({ issued: undefined }),
    load,
    /** Sets the first code, or rotates the one there is. Ask the person before a rotation. */
    issue: async (rotate: boolean) => {
      store.set({ busy: true, notice: "" });
      const done = await guardRefusal(guard, () => (rotate ? recovery.rotate() : recovery.setup()), words, (notice) => store.set({ notice }));
      store.set({ busy: false, ...(done ? { issued: done } : {}) });
      // A refused or lost call changes the status too, so it is read again either way.
      await load();
    },
    written: () => store.set({ issued: undefined }),
  };
}

export type AccessCodeController = ReturnType<typeof createAccessCode>;

export const useAccessCode = (options: AccessCodeOptions) => useController<AccessCodeState, AccessCodeController>(() => createAccessCode(options));

export interface EmergencyKitOptions {
  recovery: Pick<RecoveryClient, "kit">;
  guard: ViewGuard;
}

export interface EmergencyKitState {
  /** The kit without its Secret Key. */
  kit: EmergencyKit | undefined;
  notice: string;
}

export function createEmergencyKit({ recovery, guard }: EmergencyKitOptions) {
  const store = createStore<EmergencyKitState>({ kit: undefined, notice: "" });
  let epoch = 0;
  const fail = (notice: string) => store.set({ notice });
  return {
    get: store.get,
    subscribe: store.subscribe,
    start: () => {
      const mine = ++epoch;
      void guard(() => recovery.kit(false), fail).then((next) => { if (mine === epoch && next) store.set({ kit: next }); });
    },
    stop: () => { epoch += 1; },
    /** Hides a shown Secret Key, or fetches it into `show`, which holds it (`useTimedSecret` in a React host). */
    toggle: async (revealed: boolean, show: (load: () => Promise<string>) => Promise<void>, hide: () => void) => {
      store.set({ notice: "" });
      if (revealed) { hide(); return; }
      await guard(() => show(async () => (await recovery.kit(true)).secret_key ?? ""), fail);
    },
  };
}

export type EmergencyKitController = ReturnType<typeof createEmergencyKit>;

/** The kit for one view. The Secret Key is fetched only on `toggle`, and dropped by `useTimedSecret`'s rules. */
export function useEmergencyKit(options: EmergencyKitOptions) {
  const { value, secondsLeft, show, hide } = useTimedSecret();
  const [state, controller] = useController<EmergencyKitState, EmergencyKitController>(() => createEmergencyKit(options));
  const revealed = value !== undefined;
  return { ...state, value, secondsLeft, revealed, toggle: () => controller.toggle(revealed, show, hide) } as const;
}

export interface BackupExportOptions {
  recovery: Pick<RecoveryClient, "exportBackup">;
  guard: ViewGuard;
  /** A full path to write to, or undefined when the person cancels. */
  pickPath: () => Promise<string | undefined>;
  words: RecoveryWords;
}

export interface BackupExportState {
  path: string;
  overwrite: boolean;
  busy: boolean;
  notice: string;
  written: BackupWritten | undefined;
}

export function createBackupExport({ recovery, guard, pickPath, words }: BackupExportOptions) {
  const store = createStore<BackupExportState>({ path: "", overwrite: false, busy: false, notice: "", written: undefined });
  return {
    get: store.get,
    subscribe: store.subscribe,
    start: () => {},
    stop: () => {},
    setPath: (path: string) => store.set({ path }),
    setOverwrite: (overwrite: boolean) => store.set({ overwrite }),
    ready: () => store.get().path.trim() !== "",
    browse: async () => {
      store.set({ notice: "" });
      try {
        const chosen = await pickPath();
        if (chosen) store.set({ path: chosen });
      } catch (e) {
        store.set({ notice: errorText(e) || words.failed });
      }
    },
    run: async () => {
      store.set({ busy: true, notice: "", written: undefined });
      const { path, overwrite } = store.get();
      const done = await guardRefusal(guard, () => recovery.exportBackup(path.trim(), overwrite), words, (notice) => store.set({ notice }));
      store.set({ busy: false, ...(done ? { written: done } : {}) });
    },
  };
}

export type BackupExportController = ReturnType<typeof createBackupExport>;

export const useBackupExport = (options: BackupExportOptions) => useController<BackupExportState, BackupExportController>(() => createBackupExport(options));

export interface RestoreOptions {
  recovery: Pick<RecoveryClient, "restoreBackup">;
  /** A full path to read, or undefined when the person cancels. */
  pickPath: () => Promise<string | undefined>;
  words: RecoveryWords;
  onRestored?: (() => void) | undefined;
}

export interface RestoreState {
  path: string;
  password: string;
  secretKey: string;
  busy: boolean;
  notice: string;
  /** `movedOldState`: this device had sync state, and it was moved aside. */
  done: { movedOldState: boolean } | undefined;
}

/** A restore runs before any vault exists, so no guard: there is no session to lock. */
export function createRestore({ recovery, pickPath, words, onRestored }: RestoreOptions) {
  const store = createStore<RestoreState>({ path: "", password: "", secretKey: "", busy: false, notice: "", done: undefined });
  const drop = () => store.set({ password: "", secretKey: "" });
  return {
    get: store.get,
    subscribe: store.subscribe,
    start: () => {},
    stop: drop,
    setPath: (path: string) => store.set({ path }),
    setPassword: (password: string) => store.set({ password }),
    setSecretKey: (secretKey: string) => store.set({ secretKey }),
    ready: () => {
      const { path, password, secretKey } = store.get();
      return path.trim() !== "" && password !== "" && secretKey.trim() !== "";
    },
    browse: async () => {
      store.set({ notice: "" });
      try {
        const picked = await pickPath();
        if (picked) store.set({ path: picked });
      } catch (e) {
        store.set({ notice: errorText(e) || words.failed });
      }
    },
    run: async () => {
      store.set({ busy: true, notice: "", done: undefined });
      const { path, password, secretKey } = store.get();
      try {
        // The password and Secret Key leave state on success and on refusal alike.
        const restored = await spendSecrets(password, secretKey, (typed, key) => recovery.restoreBackup(path.trim(), typed, key), drop);
        store.set({ done: { movedOldState: restored.old_sync_state !== null }, path: "" });
        onRestored?.();
      } catch (e) {
        store.set({ notice: words.refusal(classifyRecoveryRefusal(e), e) || words.failed });
      } finally {
        store.set({ busy: false });
      }
    },
  };
}

export type RestoreController = ReturnType<typeof createRestore>;

/** The restore for one view. The options are read when the view mounts; `onRestored` is always the latest. */
export function useRestore(options: RestoreOptions) {
  const restored = useRef(options.onRestored);
  restored.current = options.onRestored;
  return useController<RestoreState, RestoreController>(() => createRestore({ ...options, onRestored: () => restored.current?.() }));
}
