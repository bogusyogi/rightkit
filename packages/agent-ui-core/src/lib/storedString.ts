import { reportFailure } from "./failures.js";

/** Keeps one string under a localStorage key; a failed read is reported under `readFailureCode`. */
export function createStoredStringPersistence(key: string, readFailureCode: string) {
  return {
    async load(): Promise<string | undefined> {
      try {
        return localStorage.getItem(key) ?? undefined;
      } catch {
        reportFailure(readFailureCode, "storage");
        return undefined;
      }
    },
    async save(value: string): Promise<void> {
      localStorage.setItem(key, value);
    },
  };
}
