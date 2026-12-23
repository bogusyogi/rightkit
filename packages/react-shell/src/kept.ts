/** A string kept in this webview across reloads. A store the webview refuses reads as nothing kept. */
export function readKept(key: string): string | null {
  try {
    return localStorage.getItem(key);
  } catch (e) {
    if (!(e instanceof DOMException)) throw e;
    return null;
  }
}

/** Keep `value` under `key` as written; an empty value or `null` removes the key. */
export function writeKept(key: string, value: string | null): void {
  try {
    if (value) localStorage.setItem(key, value);
    else localStorage.removeItem(key);
  } catch (e) {
    if (!(e instanceof DOMException)) throw e;
  }
}
