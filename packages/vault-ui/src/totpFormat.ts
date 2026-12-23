/** How a one-time code reads on screen, and when it is about to expire. */

/** At this many seconds left or fewer, a code is about to expire. */
export const TOTP_WARNING_SECONDS = 5;

export const totpExpiring = (secondsLeft: number): boolean => secondsLeft <= TOTP_WARNING_SECONDS;

/** Six and eight digit codes are shown in two halves; others as they are. */
export function formatTotpCode(code: string): string {
  if (code.length === 6) return `${code.slice(0, 3)} ${code.slice(3)}`;
  if (code.length === 8) return `${code.slice(0, 4)} ${code.slice(4)}`;
  return code;
}
