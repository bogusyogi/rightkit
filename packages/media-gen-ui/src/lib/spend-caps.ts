/**
 * Reads a typed spend-cap amount (USD) from a text field.
 *
 * Three different things can be in the field, and they must not collapse into one number:
 * - empty: no amount was given. The caller decides what that means (keep the current cap, or let the
 *   engine use its default). It is never zero.
 * - a typed 0: an amount of zero. It stays zero; a zero cap blocks spend, so it is sent as typed.
 * - anything else that is not a plain non-negative decimal (letters, a sign, an exponent, "NaN",
 *   "Infinity"): refused, so no amount is sent that the user did not type.
 */

export type SpendCapParse = { ok: true; usd: number | null } | { ok: false; error: string };

/** A plain decimal: digits with an optional fraction, such as `10`, `2.50`, `.5` or `0`. */
const PLAIN_DECIMAL = /^(\d+(\.\d*)?|\.\d+)$/;

/**
 * Parse one cap field. `usd: null` means the field was empty; any other `usd` is the typed amount
 * (0 included). A value that is not a plain non-negative decimal is refused with `ok: false`.
 */
export function parseSpendCapUsd(raw: string | null | undefined): SpendCapParse {
  const text = (raw ?? '').trim();
  if (text === '') return { ok: true, usd: null };
  if (!PLAIN_DECIMAL.test(text)) return { ok: false, error: 'Enter a dollar amount such as 10 or 2.50, or leave the field empty.' };
  const usd = Number(text);
  if (!Number.isFinite(usd)) return { ok: false, error: 'Enter a dollar amount such as 10 or 2.50, or leave the field empty.' };
  return { ok: true, usd };
}
