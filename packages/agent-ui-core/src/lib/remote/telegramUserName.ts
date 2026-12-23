/** Joins a Telegram user's handle and names; empty when none is known. */
export function telegramUserName(user: {
  username?: string | null;
  firstName?: string | null;
  lastName?: string | null;
}): string {
  return [user.username ? `@${user.username}` : null, user.firstName, user.lastName]
    .filter(Boolean)
    .join(" ");
}
