// `useSettings` typed by the host's settings shape: read a key with a fallback, patch one key. Imports only `react`.
import { useCallback } from "react";
import { settingOr } from "./settings-page.js";
import type { SettingsBackend, SettingsRevision, SettingsValues } from "./types.js";
import { useSettings } from "./useSettings.js";

export interface TypedSettings<T extends object> {
  /** The stored values as the host's type. */
  data: T;
  loaded: boolean;
  /** The load or write failure, or an empty string. */
  error: string;
  clearError(): void;
  patch<V>(key: keyof T & string, value: V): Promise<void>;
  /** The stored value, or `fallback` when unset (null or undefined). */
  get<V>(key: keyof T & string, fallback: V): V;
}

export function useTypedSettings<T extends object, R extends SettingsRevision = number>(backend: SettingsBackend<R>): TypedSettings<T> {
  const { values, loaded, error, clearError, patch } = useSettings(backend);
  const patchKey = useCallback(<V>(key: keyof T & string, value: V) => patch({ [key]: value }), [patch]);
  const get = useCallback(<V>(key: keyof T & string, fallback: V): V => settingOr<V>(values as SettingsValues, key, fallback), [values]);
  return { data: values as T, loaded, error: error ?? "", clearError, patch: patchKey, get };
}
