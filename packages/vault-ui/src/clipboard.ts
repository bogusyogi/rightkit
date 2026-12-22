/**
 * Copies a secret and clears it again after a delay, but only if the clipboard still holds what this page put there.
 *
 * Two backends. With a `concealed` backend (a host that can mark clipboard content as concealed or transient) secrets
 * go only there: a failed copy fails, because the page clipboard would keep the secret in history unmarked. Without
 * one, the page clipboard is used and only a keyed digest of the value is kept for the wait (HMAC with a random,
 * non-extractable per-instance key). If the read is refused, the clipboard is left alone.
 */

export const CLIPBOARD_CLEAR_MS = 30_000;

export type ClearOutcome = "cleared" | "changed" | "unverified" | "nothing";

/** Plain text access to the clipboard of the page or window. */
export interface TextClipboard {
  writeText(text: string): Promise<void>;
  readText(): Promise<string>;
}

/** A host's concealed clipboard. The host keeps the verification; the page never reads the value back. */
export interface ConcealedClipboard {
  /** Puts `value` on the clipboard, marked concealed. Rejects when it cannot; then nothing is scheduled. */
  copy(value: string): Promise<void>;
  /** Clears the clipboard if it still holds what was copied. False when newer content was there. */
  clear(): Promise<boolean>;
}

export interface SecretClipboardOptions {
  /** Page clipboard. Used for text that is not secret, and for secrets when there is no `concealed` backend. */
  text: TextClipboard;
  concealed?: ConcealedClipboard;
  /** How long a copied secret stays. Defaults to `CLIPBOARD_CLEAR_MS`. */
  clearMs?: number;
}

export interface SecretClipboard {
  /** Copy something that is not secret (a user name, a site). No clear is scheduled. */
  copyText(text: string): Promise<void>;
  /** Copy a secret and schedule the verified clear. A later copy replaces the earlier schedule. */
  copySecret(value: string): Promise<void>;
  /** Clear the clipboard if, and only if, it still holds the last secret copied. Runs on the timer and on lock. */
  clearIfOurs(): Promise<ClearOutcome>;
}

type Pending = { timer: ReturnType<typeof setTimeout>; clear: () => Promise<ClearOutcome> };

export function createSecretClipboard(options: SecretClipboardOptions): SecretClipboard {
  const { text, concealed } = options;
  const clearMs = options.clearMs ?? CLIPBOARD_CLEAR_MS;
  let keyPromise: Promise<CryptoKey> | undefined;
  let pending: Pending | undefined;

  const sessionKey = () => (keyPromise ??= crypto.subtle.generateKey({ name: "HMAC", hash: "SHA-256" }, false, ["sign"]));

  async function tagOf(value: string): Promise<string> {
    const mac = await crypto.subtle.sign("HMAC", await sessionKey(), new TextEncoder().encode(value));
    return Array.from(new Uint8Array(mac), (b) => b.toString(16).padStart(2, "0")).join("");
  }

  async function clearIfOurs(): Promise<ClearOutcome> {
    const mine = pending;
    if (!mine) return "nothing";
    clearTimeout(mine.timer);
    pending = undefined;
    return mine.clear();
  }

  async function copyText(value: string): Promise<void> {
    await text.writeText(value);
  }

  async function copySecret(value: string): Promise<void> {
    if (concealed) await concealed.copy(value);
    else await text.writeText(value);
    if (pending) clearTimeout(pending.timer);
    const timer = setTimeout(() => void clearIfOurs(), clearMs);
    if (concealed) {
      pending = {
        timer,
        clear: async () => {
          try {
            return (await concealed.clear()) ? "cleared" : "changed";
          } catch {
            return "unverified";
          }
        },
      };
      return;
    }
    const tag = await tagOf(value);
    pending = {
      timer,
      clear: async () => {
        try {
          const now = await text.readText();
          if ((await tagOf(now)) !== tag) return "changed";
          await text.writeText("");
          return "cleared";
        } catch {
          return "unverified";
        }
      },
    };
  }

  return { copyText, copySecret, clearIfOurs };
}
