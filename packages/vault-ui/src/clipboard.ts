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
  /**
   * Page clipboard, `navigator.clipboard` when omitted. Used for text that is not secret, and for secrets when there is
   * no `concealed` backend.
   */
  text?: TextClipboard;
  concealed?: ConcealedClipboard;
  /** How long a copied secret stays. Defaults to `CLIPBOARD_CLEAR_MS`. */
  clearMs?: number;
}

export interface SecretClipboard {
  /** Copy something that is not secret (a user name, a site). No clear is scheduled. */
  copyText(text: string): Promise<void>;
  /**
   * Copy a secret and schedule the verified clear. A later copy replaces the earlier schedule. Give the function that
   * reads the secret, not its result, when there is one: then a lock during the read stops the copy too. Rejects when
   * `clearIfOurs` ran before the copy finished; the secret is off the clipboard by then.
   */
  copySecret(secret: string | (() => Promise<string>)): Promise<void>;
  /**
   * Clear the clipboard if, and only if, it still holds the last secret copied. Call it on lock: a copy still under way
   * is undone as soon as it lands.
   */
  clearIfOurs(): Promise<ClearOutcome>;
}

/** Why a copy did not stay: the clipboard was cleared, for a lock as a rule, before the copy finished. */
const OVERTAKEN = "The clipboard was cleared before the copy finished.";

// The page is looked up at each use, so building a clipboard needs none.
const pageClipboard: TextClipboard = {
  writeText: (value) => navigator.clipboard.writeText(value),
  readText: () => navigator.clipboard.readText(),
};

type Pending = { timer: ReturnType<typeof setTimeout>; clear: () => Promise<ClearOutcome> };

export function createSecretClipboard(options: SecretClipboardOptions): SecretClipboard {
  const { text = pageClipboard, concealed } = options;
  const clearMs = options.clearMs ?? CLIPBOARD_CLEAR_MS;
  let keyPromise: Promise<CryptoKey> | undefined;
  let pending: Pending | undefined;
  // Counts the calls of `clearIfOurs`. A copy that started before one must not outlive it.
  let cleared = 0;

  const sessionKey = () => (keyPromise ??= crypto.subtle.generateKey({ name: "HMAC", hash: "SHA-256" }, false, ["sign"]));

  async function tagOf(value: string): Promise<string> {
    const mac = await crypto.subtle.sign("HMAC", await sessionKey(), new TextEncoder().encode(value));
    return Array.from(new Uint8Array(mac), (b) => b.toString(16).padStart(2, "0")).join("");
  }

  async function clearIfOurs(): Promise<ClearOutcome> {
    cleared += 1;
    return clearPending();
  }

  async function clearPending(): Promise<ClearOutcome> {
    const mine = pending;
    if (!mine) return "nothing";
    clearTimeout(mine.timer);
    pending = undefined;
    return mine.clear();
  }

  async function copyText(value: string): Promise<void> {
    await text.writeText(value);
  }

  async function copySecret(secret: string | (() => Promise<string>)): Promise<void> {
    const startedAt = cleared;
    const value = typeof secret === "string" ? secret : await secret();
    if (cleared !== startedAt) throw new Error(OVERTAKEN);
    await put(value);
    if (cleared === startedAt) return;
    // The clear ran while the host was still copying, so it found nothing. Do now what it could not.
    await clearPending();
    throw new Error(OVERTAKEN);
  }

  async function put(value: string): Promise<void> {
    if (concealed) await concealed.copy(value);
    else await text.writeText(value);
    if (pending) clearTimeout(pending.timer);
    const timer = setTimeout(() => void clearPending(), clearMs);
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
