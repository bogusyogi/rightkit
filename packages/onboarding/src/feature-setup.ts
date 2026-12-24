// A setup where the user picks features: what was picked is kept as a draft with the setup progress, the permissions the
// picked features need are asked for or put off, and at the end the picks are written as settings. The features, the
// permissions, the markup and every word are the host's.
import { useCallback, useEffect, useRef, useState } from "react";
import type { SettingsBackend } from "./types.js";

const PROGRESS_VERSION = 1;
const PUBLISH_TRIES = 8;
const PUBLISH_WAIT_MS = 600;
/** How long after the user came back a permission still counts as granted while away. */
const RETURN_WINDOW_MS = 15_000;

export type SetupValue = boolean | string;

export interface SetupProgress {
  version: typeof PROGRESS_VERSION;
  /** The first run on this computer, where every feature starts picked. */
  first: boolean;
  draft: Record<string, SetupValue>;
  /** Ids of the permissions the user put off. */
  deferred: string[];
  commit: { status: "idle" | "writing" | "partial" | "done"; failed: Record<string, string> };
}

export const freshSetupProgress = (first: boolean): SetupProgress => ({ version: PROGRESS_VERSION, first, draft: {}, deferred: [], commit: { status: "idle", failed: {} } });

const READ_AGAIN_MS = 2_000;

/** Progress kept from before setup was finished (a skip, or a save that failed) is not replayed. */
const unreplayed = (p: SetupProgress, done: boolean): SetupProgress => (done && p.first ? { ...p, first: false, draft: {} } : p);

/** The progress stored under `key`; null when there is none or it is of another version. Rejects when it cannot be read,
 * so that fresh progress is never saved over it. */
export async function loadSetupProgress(settings: SettingsBackend, key: string): Promise<SetupProgress | null> {
  const snapshot = await settings.load();
  const raw = snapshot.values[key] as Partial<SetupProgress> | undefined;
  if (!raw || raw.version !== PROGRESS_VERSION || typeof raw.first !== "boolean") return null;
  const commit = raw.commit && typeof raw.commit === "object" ? raw.commit : undefined;
  const done = commit?.status === "done";
  return {
    version: PROGRESS_VERSION,
    // A finished setup starts again from the stored settings: nothing picked then is written a second time.
    first: done ? false : raw.first,
    draft: !done && raw.draft && typeof raw.draft === "object" ? raw.draft : {},
    deferred: Array.isArray(raw.deferred) ? raw.deferred.filter((id): id is string => typeof id === "string") : [],
    commit: { status: done ? "done" : commit?.status === "partial" ? "partial" : "idle", failed: commit?.failed ?? {} },
  };
}

export interface SetupSettingsHost {
  read(): Promise<Record<string, unknown>>;
  set(key: string, value: SetupValue): Promise<{ status?: string; reason?: string } | null>;
}

const sleep = (ms: number) => new Promise((resolve) => setTimeout(resolve, ms));

async function published(host: SetupSettingsHost, key: string, value: SetupValue): Promise<boolean> {
  for (let attempt = 0; attempt < PUBLISH_TRIES; attempt++) {
    const settings = await host.read().catch(() => null);
    if (settings && settings[key] === value) return true;
    await sleep(PUBLISH_WAIT_MS);
  }
  return false;
}

/** Writes one setting. Null when it was saved, else why not; `noConfirm` when the host took it and never showed it. */
export async function writeSetupSetting(host: SetupSettingsHost, key: string, value: SetupValue, noConfirm: string): Promise<string | null> {
  let answer: { status?: string; reason?: string } | null;
  try {
    answer = await host.set(key, value);
  } catch (error) {
    return String(error);
  }
  if (answer?.status === "rejected" || answer?.status === "not_saved") return answer.reason ?? answer.status;
  if (answer?.status === "committed" || answer?.status === "unchanged" || answer?.status === "applied") return null;
  return (await published(host, key, value)) ? null : noConfirm;
}

/** Writes the settings that differ from the stored ones, one after another. Returns why each failed one failed. */
export async function writeSetupSettings(host: SetupSettingsHost, plan: readonly [string, SetupValue][], noConfirm: string): Promise<Record<string, string>> {
  const failed: Record<string, string> = {};
  const current = await host.read().catch((): Record<string, unknown> => ({}));
  for (const [key, value] of plan) {
    if (current[key] === value) continue;
    const reason = await writeSetupSetting(host, key, value, noConfirm);
    if (reason) failed[key] = reason;
  }
  return failed;
}

export interface SetupFeature {
  /** The setting that turns it on. */
  key: string;
  /** Ids of the permissions it needs. */
  needs?: readonly string[];
}

/** The permissions the standard features need, by the setting that turns each on. */
export const STANDARD_FEATURE_NEEDS: Readonly<Record<string, readonly string[]>> = {
  hubAutoScan: ["fullDiskAccess"],
  hubFileIndex: ["fullDiskAccess"],
  launcherEnabled: ["accessibility"],
  launcherClipboard: ["accessibility"],
  windowManagementEnabled: ["accessibility"],
  hubDriveHealth: ["notifications"],
  nearbyEnabled: ["localNetwork"],
};

/** The features with what each standard one needs; another keeps its own. */
export const withStandardNeeds = <F extends SetupFeature>(features: readonly F[]): F[] =>
  features.map((feature) => {
    const needs = STANDARD_FEATURE_NEEDS[feature.key];
    return needs ? { ...feature, needs } : feature;
  });

export interface SetupPermission {
  id: string;
  title: string;
  status: string;
}

export interface UseFeatureSetupOptions<F extends SetupFeature, P extends SetupPermission> {
  /** Keeps the progress, under `progressKey`. */
  progress: SettingsBackend;
  progressKey: string;
  host: SetupSettingsHost;
  /** The host's settings; null while it does not run. A feature or choice whose key is not among them is left out. */
  stored: Record<string, unknown> | null;
  /** True once the first read of `stored` ended, also when it failed. */
  settled: boolean;
  /** The setting that says setup was finished. */
  doneKey: string;
  features: readonly F[];
  /** The settings with more than two values. */
  choices: readonly { key: string }[];
  permissions: readonly P[];
  /** False for a permission the host has no text for; it is not shown. */
  explains: (id: string) => boolean;
  request: (permission: P) => Promise<unknown>;
  /** Reads `stored` and `permissions` again; called when the user comes back to the window. */
  reload: () => void;
  words: { saveFailed: string; notRunning: string; noConfirm: string; notSaved(count: number): string; markFailed(reason: string): string };
}

/** The state and the actions of the setup. `progress` is null until it was loaded. */
/** What a review still asks of the user: each missing permission, the optional items it lists and startup when off. */
export const outstandingSetupCount = (missing: number, optional: number, startupOff: boolean): number => missing + optional + (startupOff ? 1 : 0);

export function useFeatureSetup<F extends SetupFeature, P extends SetupPermission>(options: UseFeatureSetupOptions<F, P>) {
  const latest = useRef(options);
  latest.current = options;
  const { progress: backend, progressKey, stored, settled, features, choices, permissions, explains } = options;
  const [progress, setProgress] = useState<SetupProgress | null>(null);
  const [saveError, setSaveError] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);
  const current = useRef<SetupProgress | null>(null);
  const saves = useRef<Promise<void>>(Promise.resolve());
  const loading = useRef(false);
  const mounted = useRef(true);
  // True while the progress says first run and the host has not answered, so it is unknown whether setup was finished.
  const unknown = useRef(false);
  const again = useRef<ReturnType<typeof setTimeout>>(undefined);
  const [attempt, setAttempt] = useState(0);

  const show = useCallback((next: SetupProgress, save: boolean) => {
    current.current = next;
    setProgress(next);
    if (!save || unknown.current) return;
    saves.current = saves.current
      .then(() => latest.current.progress.patch({ [latest.current.progressKey]: next }))
      .then(() => setSaveError(null))
      .catch(() => setSaveError(latest.current.words.saveFailed));
  }, []);
  const update = (change: (p: SetupProgress) => SetupProgress) => {
    if (current.current) show(change(current.current), true);
  };

  useEffect(() => {
    mounted.current = true;
    return () => {
      mounted.current = false;
      clearTimeout(again.current);
    };
  }, []);
  // A failed read is tried again after a while, and whenever the host's settings are read again.
  useEffect(() => {
    if (current.current || loading.current || !settled) return;
    loading.current = true;
    void loadSetupProgress(backend, progressKey).then((saved) => {
      loading.current = false;
      if (!mounted.current || current.current) return;
      setSaveError(null);
      const host = latest.current.stored;
      const kept = saved ?? freshSetupProgress(true);
      const next = unreplayed(kept, host?.[latest.current.doneKey] === true);
      unknown.current = !host && next.first;
      show(next, !saved || next !== kept);
    }, () => {
      loading.current = false;
      if (!mounted.current) return;
      setSaveError(latest.current.words.saveFailed);
      clearTimeout(again.current);
      again.current = setTimeout(() => setAttempt((n) => n + 1), READ_AGAIN_MS);
    });
  }, [settled, backend, progressKey, show, stored, attempt]);
  useEffect(() => {
    if (!unknown.current || !stored || !current.current) return;
    unknown.current = false;
    show(unreplayed(current.current, stored[latest.current.doneKey] === true), true);
  }, [stored, progress, show]);

  const values = stored ?? {};
  const draft = progress?.draft ?? {};
  const first = progress?.first ?? true;
  const deferred = progress?.deferred ?? [];
  const has = (key: string): boolean => key in values;
  const on = (key: string): boolean => {
    const drafted = draft[key];
    return typeof drafted === "boolean" ? drafted : first || Boolean(values[key]);
  };
  const pick = (key: string): string => {
    const drafted = draft[key];
    return typeof drafted === "string" ? drafted : String(values[key] ?? "");
  };
  const enabled = features.filter((f) => has(f.key) && on(f.key));
  const needsOf = (ids: readonly string[]): P[] => ids.map((id) => permissions.find((p) => p.id === id)).filter((p): p is P => p !== undefined && explains(p.id));
  const lacking = (list: P[]): P[] => list.filter((p) => p.status !== "granted");
  const needed = needsOf([...new Set(enabled.flatMap((f) => f.needs ?? []))]);

  const [returned, setReturned] = useState<string[]>([]);
  const away = useRef<{ before: Record<string, string>; from: number | null } | null>(null);
  useEffect(() => {
    const blur = () => {
      away.current = { before: Object.fromEntries(latest.current.permissions.map((p) => [p.id, p.status])), from: null };
      setReturned([]);
    };
    const focus = () => {
      latest.current.reload();
      if (away.current) away.current.from = Date.now();
    };
    window.addEventListener("blur", blur);
    window.addEventListener("focus", focus);
    return () => {
      window.removeEventListener("blur", blur);
      window.removeEventListener("focus", focus);
    };
  }, []);
  useEffect(() => {
    const watch = away.current;
    if (!watch || watch.from === null) return;
    const gained = permissions.filter((p) => p.status === "granted" && watch.before[p.id] !== undefined && watch.before[p.id] !== "granted");
    if (gained.length > 0) setReturned(gained.map((p) => p.title));
    if (gained.length > 0 || Date.now() - watch.from > RETURN_WINDOW_MS) away.current = null;
  }, [permissions]);

  const writeDone = () => writeSetupSetting(options.host, options.doneKey, true, options.words.noConfirm);

  return {
    progress,
    first,
    /** Why the progress could not be kept. */
    saveError,
    /** True while the picks are written. */
    busy,
    has,
    on,
    pick,
    set: (key: string, value: SetupValue) => update((p) => ({ ...p, draft: { ...p.draft, [key]: value }, commit: { ...p.commit, status: p.commit.status === "done" ? "idle" : p.commit.status } })),
    enabled,
    off: features.filter((f) => has(f.key) && !on(f.key)),
    /** The permissions the picked features need, and those not granted yet. */
    needed,
    missing: lacking(needed),
    /** The permissions one feature still lacks. */
    lacks: (feature: F): P[] => lacking(needsOf(feature.needs ?? [])),
    /** Titles of the permissions granted while the user was in another window. */
    returned,
    isDeferred: (permission: P): boolean => deferred.includes(permission.id) && permission.status !== "granted",
    grant: (permission: P) => {
      void options.request(permission).catch(() => undefined);
      update((p) => ({ ...p, deferred: p.deferred.filter((id) => id !== permission.id) }));
    },
    /** Puts a permission off, or takes that back. */
    later: (id: string) => update((p) => ({ ...p, deferred: p.deferred.includes(id) ? p.deferred.filter((d) => d !== id) : [...p.deferred, id] })),
    /** Writes the picks, then marks setup finished once all of them were saved. Throws when one was not. */
    commit: async (): Promise<void> => {
      if (!stored) throw new Error(options.words.notRunning);
      setBusy(true);
      try {
        update((p) => ({ ...p, commit: { status: "writing", failed: {} } }));
        const plan: [string, SetupValue][] = [
          ...features.filter((f) => has(f.key)).map((f): [string, SetupValue] => [f.key, on(f.key)]),
          ...choices.filter((c) => has(c.key) && typeof draft[c.key] === "string").map((c): [string, SetupValue] => [c.key, draft[c.key]!]),
        ];
        const failed = await writeSetupSettings(options.host, plan, options.words.noConfirm);
        if (Object.keys(failed).length === 0) {
          const reason = await writeDone();
          if (reason) failed[options.doneKey] = reason;
        }
        const count = Object.keys(failed).length;
        update((p) => ({ ...p, ...(count === 0 ? { first: false, draft: {} } : {}), commit: { status: count === 0 ? "done" : "partial", failed } }));
        if (count === 0) options.reload();
        if (count > 0) throw new Error(options.words.notSaved(count));
      } finally {
        setBusy(false);
      }
    },
    /** Marks setup finished without writing the picks. */
    markDone: async (): Promise<void> => {
      const reason = await writeDone();
      if (reason) throw new Error(options.words.markFailed(reason));
      update((p) => ({ ...p, first: false, draft: {}, commit: { status: "done", failed: {} } }));
    },
  };
}
