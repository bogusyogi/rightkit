import type {
  TelegramRemoteStatus,
  TelegramRemoteTest,
  TelegramRemoteUsers,
} from "@rightkit/agent-ui-core/lib/types";

export type Readiness = "pass" | "warn" | "block";

/** A verdict as reported, read as `warn` when it is missing or not one of the three. */
export function readinessOrWarn(verdict: string | undefined): Readiness {
  return verdict === "pass" || verdict === "block" ? verdict : "warn";
}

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

/**
 * What a remote status page shows of the three Telegram reads, any of which may be missing. A
 * value that was not reported counts as none; a text that was not reported stays undefined.
 */
export function telegramRemoteFacts(
  status: TelegramRemoteStatus | null | undefined,
  test: TelegramRemoteTest | null | undefined,
  users: TelegramRemoteUsers | null | undefined,
) {
  const readiness = status ? telegramReadiness(status) : null;
  return {
    state: status?.state ? status.state.replace(/_/g, " ") : undefined,
    allowedUsers: status?.allowedUserCount ?? 0,
    longPollRequested: Boolean(status?.longPollRequested),
    bindings: status?.bindingCount ?? 0,
    activeChats: status?.runtime?.activeChatCount ?? 0,
    lastError: status?.runtime?.lastError || undefined,
    verdict: test?.verdict,
    checks: test?.checks ?? [],
    usersVerdict: users?.verdict,
    userCount: users?.userCount ?? 0,
    usersNotice: users?.detail || users?.error ? (users.detail ?? users.error ?? undefined) : undefined,
    recentUsers: users?.users ?? [],
    tones: {
      bot: readinessOrWarn(readiness?.bot),
      allowedUsers: readinessOrWarn(readiness?.allowedUsers),
      longPoll: readinessOrWarn(readiness?.longPoll),
      bindings: readinessOrWarn(readiness?.bindings),
      activeChats: readinessOrWarn(readiness?.activeChats),
      verdict: readinessOrWarn(test?.verdict),
    },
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

/** The binding store path, or why it could not be read. */
export function telegramBindingDetail(status: TelegramRemoteStatus) {
  return status.bindingStoreReadable ? status.bindingStorePath : status.bindingStoreError || status.bindingStorePath;
}

export function telegramHasActiveChats(status: TelegramRemoteStatus): boolean {
  return (status.runtime?.activeChatCount ?? 0) > 0;
}

/** A readiness check's detail, followed by its fix when it has one. */
export function telegramCheckDetail(check: { detail: string; fix?: string | null }): string {
  return check.fix ? `${check.detail} - ${check.fix}` : check.detail;
}

/** A token about to be cleared is not used to look users up. */
export function canDiscoverTelegramUsers(loading: boolean, clearToken: boolean): boolean {
  return !loading && !clearToken;
}
