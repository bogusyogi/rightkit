/** Text of a rejection: an `Error`, a host error envelope (`{ code, message }`, as the shell host commands reject) or any value. */
export const errText = (e: unknown): string => {
  if (e instanceof Error) return e.message;
  if (e && typeof e === "object" && typeof (e as { message?: unknown }).message === "string") return (e as { message: string }).message;
  return String(e);
};

/** True when the host refused a command it does not have or does not allow. */
export const isMissingCommand = (error: unknown): boolean => /command .* not found|not allowed|unknown command/i.test(errText(error));

const plainText = (error: unknown): string | null => (typeof error === "string" ? error : error instanceof Error ? error.message : null);

/** Splits a failure written as `code: message`, or null. With `codes`, any other code reads as part of the text. */
export function codedError(error: unknown, codes?: readonly string[]): { code: string; message: string } | null {
  const [, code, message] = /^([a-z_]+): (.*)$/s.exec(plainText(error) ?? "") ?? [];
  return code === undefined || message === undefined || (codes && !codes.includes(code)) ? null : { code, message };
}

/** Whether a failure's text starts with `code:`. */
export const hasErrorCode = (error: unknown, code: string): boolean => plainText(error)?.startsWith(`${code}:`) === true;

/** The message of a coded failure without its code, else its text; `fallback` when it has none. */
export const codedErrorText = (error: unknown, fallback: string, codes?: readonly string[]): string =>
  codedError(error, codes)?.message ?? plainText(error) ?? fallback;
