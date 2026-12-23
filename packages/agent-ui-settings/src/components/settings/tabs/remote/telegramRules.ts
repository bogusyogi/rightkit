import type { TelegramRemoteStatus } from "@rightkit/agent-ui-core/lib/types";

export type Readiness = "pass" | "warn" | "block";

export function telegramReadiness(status: TelegramRemoteStatus) {
  const runtime = status.runtime;
  return {
    bot: (status.tokenConfigured ? (status.allowedUserCount > 0 ? "pass" : "warn") : "block") as Readiness,
    allowedUsers: (status.allowedUserCount > 0 ? "pass" : "warn") as Readiness,
    longPoll: (status.longPollRequested ? "pass" : "warn") as Readiness,
    bindings: (status.bindingStoreReadable ? "pass" : "warn") as Readiness,
    pollSuccess: (runtime?.lastSuccessAt ? "pass" : status.longPollRequested ? "warn" : "block") as Readiness,
    activeChats: ((runtime?.activeChatCount ?? 0) > 0 ? "pass" : "warn") as Readiness,
  };
}

/** Adds a user id to a comma or space separated allowlist, without duplicates. */
export function appendTelegramUserId(allowedUsersText: string, userId: number): string {
  const values = allowedUsersText
    .split(/[\s,]+/)
    .map((value) => value.trim())
    .filter(Boolean);
  const next = String(userId);
  if (!values.includes(next)) values.push(next);
  return values.join(", ");
}

/** Choosing to clear the saved token also drops a token typed but not yet saved. */
export function setClearTelegramToken<
  Draft extends { remote: { telegramToken: string; clearTelegramToken: boolean } },
>(draft: Draft, clear: boolean): Draft {
  return {
    ...draft,
    remote: {
      ...draft.remote,
      clearTelegramToken: clear,
      telegramToken: clear ? "" : draft.remote.telegramToken,
    },
  };
}
