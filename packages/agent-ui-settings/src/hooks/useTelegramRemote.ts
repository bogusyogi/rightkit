import { useCallback, useEffect, useState } from "react";
import { DaemonApiError } from "@rightkit/agent-ui-core/lib/generated/daemon-openapi";
import { useTelegramStore } from "@rightkit/agent-ui-core/state/telegramStore";
import { telegramReadiness, telegramRemoteFacts } from "../components/settings/tabs/remote/telegramRules.js";

/** A read that failed: `reason` is the HTTP status when the daemon answered one, else the error's text. */
export interface TelegramReadFailure {
  read: "status" | "test" | "users";
  reason: string;
}

function failureReason(failure: unknown): string {
  if (failure instanceof DaemonApiError && failure.status) return String(failure.status);
  return failure instanceof Error ? failure.message : String(failure);
}

/**
 * Telegram status, test and users, read when shown and again on `refresh`. A read that failed shows
 * no earlier value, and the failures are held back while a refresh runs.
 */
export function useTelegramRemote(base: string, token: string) {
  const telegram = useTelegramStore();
  const { failures: thrown, loadStatus, loadUsers, reset } = telegram;
  const [refreshing, setRefreshing] = useState(false);
  const status = thrown.status ? null : telegram.status;
  const test = thrown.test ? null : telegram.test;
  const users = thrown.users ? null : telegram.users;
  const readiness = status ? telegramReadiness(status) : null;
  const failures: TelegramReadFailure[] = refreshing
    ? []
    : (["status", "test", "users"] as const).flatMap((read) =>
        thrown[read] ? [{ read, reason: failureReason(thrown[read]) }] : [],
      );

  const load = useCallback(async () => {
    const config = { url: base, token };
    await Promise.all([loadStatus(config), loadUsers(config)]);
  }, [base, token, loadStatus, loadUsers]);

  useEffect(() => {
    void load();
    return reset;
  }, [load, reset]);

  async function refresh() {
    setRefreshing(true);
    await load();
    setRefreshing(false);
  }

  const facts = telegramRemoteFacts(status, test, users);

  return { status, test, users, readiness, facts, failures, refreshing, refresh };
}
