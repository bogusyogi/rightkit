import type { AppLockStatus } from "./ipc.js";

/** The mail is open: there is no app lock, or it is unlocked. Null: the status is not read yet. */
export const isUnlocked = (lock: AppLockStatus | null): boolean =>
  !lock || lock.state === "disabled" || lock.state === "unlocked";
