/** Text of a rejection: an `Error`, a host error envelope (`{ code, message }`, as the shell host commands reject) or any value. */
export const errText = (e: unknown): string => {
  if (e instanceof Error) return e.message;
  if (e && typeof e === "object" && typeof (e as { message?: unknown }).message === "string") return (e as { message: string }).message;
  return String(e);
};

/** True when the host refused a command it does not have or does not allow. */
export const isMissingCommand = (error: unknown): boolean => /command .* not found|not allowed|unknown command/i.test(errText(error));
