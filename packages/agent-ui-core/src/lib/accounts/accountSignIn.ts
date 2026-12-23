import type { Account } from "./accounts.js";

export type AccountSignInState = "platform" | "email" | "ready" | "signed-out";

/** Which sign-in fact describes an account: a cloud platform, an email, ready, or signed out. */
export function accountSignInState(account: Pick<Account, "platform" | "email" | "ready">): AccountSignInState {
  if (account.platform) return "platform";
  if (account.email) return "email";
  return account.ready ? "ready" : "signed-out";
}
