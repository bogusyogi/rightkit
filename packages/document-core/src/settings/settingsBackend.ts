import type { SettingsBackend, SettingsSnapshot, SettingsValues } from "@rightkit/settings-ui";

/** The ports the backend needs. `native` is the shell's settings bridge (`rightkit_settings_*`
 *  over `createShellBackends`); the cache is the synchronous boot copy in localStorage. */
export interface SettingsBackendDeps {
  /** The settings document and its revision. `load` and `patch` reject on failure, and a stale
   *  `expectedRevision` rejects with `code: "revision_conflict"` (the bridge's own code, which the
   *  settings store retries on). Null when there is no native host (browser QA, unit tests): the
   *  boot cache is then the only store. */
  native: SettingsBackend | null;
  /** Defaults, normalisation and clamps over a settings object (the app schema lives in settings.tsx). */
  parse(values: SettingsValues): SettingsValues;
  /** The boot copy, or null when absent or unreadable. */
  readCache(): SettingsValues | null;
  writeCache(values: SettingsValues): void;
  /** The top-level keys the native schema accepts: the boot-cache seed carries only these, so a key
   *  the schema does not know can never make the seed (and with it the first load) fail. */
  keys: readonly string[];
}

function isRevisionConflict(error: unknown): boolean {
  return (
    typeof error === "object" &&
    error !== null &&
    (error as { code?: unknown }).code === "revision_conflict"
  );
}

/**
 * `SettingsBackend` over the shell's settings bridge (the `rightkit_settings_*` commands on the
 * `rightkit-app-settings` Document).
 *
 * - The native document is authoritative and so is its revision. `load()` reads both; the first
 *   read is memoised and seeds the document from the boot cache only when the document holds
 *   nothing, so a localStorage boot copy is carried into it. Later `load()` calls re-read the
 *   document, which is how the settings store picks up another writer's commit after a conflict.
 * - `patch` is applied by the bridge itself (a top-level merge) under its write lock, with the
 *   caller's `expectedRevision` as compare-and-swap. A stale revision rejects with
 *   `revision_conflict` and nothing is written, so a second window or process can never be
 *   overwritten by a stale merge. Every write waits for the first read; if that read failed, writes
 *   are refused and the error reaches the caller (no silent second store, no write over unread data).
 * - The boot cache is written only after a native commit.
 */
export function createSettingsBackend(
  deps: SettingsBackendDeps,
  initial?: SettingsValues,
): SettingsBackend {
  const { native } = deps;
  let current: SettingsValues | null = initial ?? null;
  let revision = 0;
  let hydration: Promise<void> | null = null;
  let hydrated = false;

  const adopt = (values: SettingsValues, committedRevision: number) => {
    current = deps.parse(values);
    revision = committedRevision;
    deps.writeCache(current);
  };

  /** The native document, or an empty one at revision 0 when there is no native host. */
  const read = async (): Promise<SettingsSnapshot> =>
    native ? await native.load() : { values: {}, revision: 0 };

  const isEmpty = (state: SettingsSnapshot): boolean => Object.keys(state.values).length === 0;

  const hydrate = (): Promise<void> => {
    hydration ??= (async () => {
      const state = await read();
      if (!isEmpty(state)) {
        adopt(state.values, state.revision);
        return;
      }
      const cached = deps.readCache();
      current = deps.parse(cached ?? {});
      revision = state.revision;
      if (cached != null && native) {
        const seed: SettingsValues = {};
        for (const key of deps.keys) if (key in current) seed[key] = current[key];
        try {
          // Seed an empty document only: expecting the revision just read, so a document another
          // writer created in between is not replaced.
          const written = await native.patch(seed, state.revision);
          adopt(written.values, written.revision);
        } catch (error) {
          if (!isRevisionConflict(error)) throw error;
          const fresh = await read();
          if (isEmpty(fresh)) throw error;
          adopt(fresh.values, fresh.revision);
        }
      }
      deps.writeCache(current);
    })()
      .then(() => {
        hydrated = true;
      })
      .catch((error: unknown) => {
        hydration = null; // a later load or write retries the read
        throw error;
      });
    return hydration;
  };

  const snapshot = (): SettingsSnapshot => ({ values: current ?? {}, revision });

  const backend: SettingsBackend = {
    async load() {
      const wasHydrated = hydrated;
      await hydrate();
      if (wasHydrated) {
        const state = await read();
        if (!isEmpty(state)) adopt(state.values, state.revision);
      }
      return snapshot();
    },
    async patch(patch, expectedRevision) {
      await hydrate();
      if (native) {
        const written = await native.patch(patch, expectedRevision);
        adopt(written.values, written.revision);
      } else {
        // No native store (browser QA): merge locally.
        const next: SettingsValues = { ...current };
        for (const [key, value] of Object.entries(patch)) {
          if (value === null) delete next[key];
          else next[key] = value;
        }
        current = next;
        revision += 1;
        deps.writeCache(next);
      }
      return snapshot();
    },
  };
  if (native?.subscribe) backend.subscribe = native.subscribe.bind(native);
  return backend;
}
