// A `SettingsBackend` over a host's own settings commands: one command reads the blob with its revision, one applies a
// patch against an expected revision. The command names, the changed-event name and any stored-name mapping are the
// host's. Imports only this package's backends and types.
import { asRevisionConflict } from "./backends.js";
import type { SettingsBackend, SettingsRevision, SettingsSnapshot, SettingsValues } from "./types.js";

/** The host's command call (a Tauri `invoke`, say). */
export type CommandInvoke = <T>(command: string, args?: Record<string, unknown>) => Promise<T>;

/** One stored theme name shown to the shared appearance setting as the shell's `light`, `dark` or `system`. */
export interface AppearanceAlias {
  /** The key of the stored blob that holds the app's theme name. */
  storedKey: string;
  toShell(stored: string | undefined): "light" | "dark" | "system";
  fromShell(choice: "light" | "dark" | "system"): string;
  /** Thrown when a patch carries any other choice. */
  invalidMessage: string;
}

export interface CommandSettingsBackendOptions {
  invoke: CommandInvoke;
  /** Resolves `{ values, revision }`. */
  loadCommand: string;
  /** Takes `{ patch, expectedRevision }` and resolves `{ values, revision }`. */
  patchCommand: string;
  /** A window `CustomEvent` dispatched after a successful patch, with the stored values as `detail`. */
  changedEvent?: string;
  /** Maps the shared `appearance.theme` setting to and from the app's stored theme name. */
  appearance?: AppearanceAlias;
}

const APPEARANCE_KEY = "appearance.theme";

export function createCommandSettingsBackend<R extends SettingsRevision = string>(
  options: CommandSettingsBackendOptions,
): SettingsBackend<R> {
  const { invoke, loadCommand, patchCommand, changedEvent, appearance } = options;

  const snapshot = ({ values, revision }: SettingsSnapshot<R>): SettingsSnapshot<R> => {
    if (!appearance) return { values, revision };
    const stored = values[appearance.storedKey] as string | undefined;
    return { values: { ...values, [APPEARANCE_KEY]: appearance.toShell(stored) }, revision };
  };

  const storedPatch = (patch: SettingsValues): SettingsValues => {
    const next: SettingsValues = { ...patch };
    if (appearance && APPEARANCE_KEY in next) {
      const choice = String(next[APPEARANCE_KEY]);
      if (choice !== "system" && choice !== "light" && choice !== "dark") throw new Error(appearance.invalidMessage);
      next[appearance.storedKey] = appearance.fromShell(choice);
      delete next[APPEARANCE_KEY];
    }
    return next;
  };

  return {
    async load() {
      return snapshot(await invoke<SettingsSnapshot<R>>(loadCommand));
    },
    async patch(patch, expectedRevision) {
      const nativePatch = storedPatch(patch);
      let native: SettingsSnapshot<R>;
      try {
        native = await invoke<SettingsSnapshot<R>>(patchCommand, {
          patch: nativePatch,
          expectedRevision: expectedRevision ?? null,
        });
      } catch (error) {
        throw asRevisionConflict(error);
      }
      if (changedEvent) window.dispatchEvent(new CustomEvent(changedEvent, { detail: native.values }));
      return snapshot(native);
    },
  };
}
